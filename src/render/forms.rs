use super::dom::{Document, NodeId};
use super::html::{self, Node};

const MAX_INPUT_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormMethod {
    Get,
    Post,
}

pub struct FormSubmission {
    pub action: String,
    pub method: FormMethod,
    pub fields: Vec<(String, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InputKind {
    Text,
    Password,
    Hidden,
    Checkable,
    Submit,
    Other,
}

pub(super) fn input_kind(node: &Node) -> Option<InputKind> {
    if node.name() != "input" {
        return None;
    }
    Some(
        match node
            .attribute("type")
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "password" => InputKind::Password,
            "hidden" => InputKind::Hidden,
            "checkbox" | "radio" => InputKind::Checkable,
            "submit" => InputKind::Submit,
            "button" | "reset" | "image" | "file" | "color" | "range" | "date"
            | "datetime-local" | "month" | "week" | "time" => InputKind::Other,
            _ => InputKind::Text,
        },
    )
}

pub(super) fn is_submitter(node: &Node) -> bool {
    if node.name() == "button" {
        let button_type = node.attribute("type").unwrap_or("");
        !button_type.eq_ignore_ascii_case("button") && !button_type.eq_ignore_ascii_case("reset")
    } else {
        input_kind(node) == Some(InputKind::Submit)
    }
}

impl Document {
    pub fn is_editable_input(&self, id: NodeId) -> bool {
        self.node(id).is_some_and(|node| {
            matches!(
                input_kind(node),
                Some(InputKind::Text | InputKind::Password)
            ) && node.attribute("readonly").is_none()
                && !self.disabled(id)
                && !self.in_template(id)
                && self.contains(0, id)
        })
    }

    pub fn input_value(&self, id: NodeId) -> Option<&str> {
        let node = self.node(id)?;
        let kind = input_kind(node)?;
        if kind == InputKind::Other
            && node
                .attribute("type")
                .is_some_and(|kind| kind.eq_ignore_ascii_case("file"))
        {
            return Some("");
        }
        Some(
            self.input_values
                .get(&id)
                .map(String::as_str)
                .or_else(|| node.attribute("value"))
                .unwrap_or(if kind == InputKind::Checkable {
                    "on"
                } else {
                    ""
                }),
        )
    }

    pub fn set_input_value(&mut self, id: NodeId, value: String) -> Result<(), String> {
        if !self.is_editable_input(id) {
            return Err("Input cannot be edited".into());
        }
        self.set_live_input_value(id, value, true)
    }

    pub(super) fn set_script_input_value(
        &mut self,
        id: NodeId,
        value: String,
    ) -> Result<(), String> {
        let node = self.node(id).ok_or("Invalid input")?;
        let kind = input_kind(node).ok_or("Invalid input")?;
        match kind {
            InputKind::Hidden | InputKind::Checkable | InputKind::Submit => {
                self.set_attribute(id, "value", value)
            }
            InputKind::Other => match node
                .attribute("type")
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str()
            {
                "button" | "reset" | "image" => self.set_attribute(id, "value", value),
                "file" if value.is_empty() => Ok(()),
                "file" => Err("Cannot set a file input value".into()),
                _ => Err("Unsupported input value type".into()),
            },
            InputKind::Text | InputKind::Password => self.set_live_input_value(id, value, false),
        }
    }

    fn set_live_input_value(
        &mut self,
        id: NodeId,
        mut value: String,
        user_edit: bool,
    ) -> Result<(), String> {
        if value.len() > MAX_INPUT_BYTES {
            return Err("Input value exceeds the renderer size limit".into());
        }
        value.retain(|c| !matches!(c, '\r' | '\n'));
        let node = &self.nodes[id];
        if node.attribute("type").is_some_and(|value| {
            value.eq_ignore_ascii_case("email") || value.eq_ignore_ascii_case("url")
        }) {
            value = value.trim_matches(html::html_space).to_owned();
        }
        if let Some(limit) = node
            .attribute("maxlength")
            .filter(|_| user_edit)
            .and_then(|s| s.parse::<usize>().ok())
        {
            let mut used = 0;
            for (index, c) in value.char_indices() {
                used += c.len_utf16();
                if used > limit {
                    value.truncate(index);
                    break;
                }
            }
        }
        self.store_input_value(id, value)
    }

    pub fn form_submission(&self, id: NodeId, implicit: bool) -> Option<FormSubmission> {
        self.node(id)?;
        if self.meta_csp_blocks_forms() {
            return None;
        }
        let id = if implicit {
            self.is_editable_input(id).then_some(id)?
        } else {
            std::iter::once(id)
                .chain(self.ancestors(id))
                .find(|&id| is_submitter(&self.nodes[id]))?
        };
        if self.disabled(id) || self.in_template(id) || !self.contains(0, id) {
            return None;
        }
        let owner = self.form_owner(id)?;
        let form = &self.nodes[owner];
        let owner_id = form
            .attribute("id")
            .filter(|name| self.by_id(name) == Some(owner));
        let controls = html::preorder(&self.nodes, 0)
            .filter(|&id| {
                matches!(
                    self.nodes[id].name(),
                    "input" | "button" | "select" | "textarea"
                ) && !self.in_template(id)
                    && self.nodes[id].attribute("form").map_or_else(
                        || {
                            self.ancestors(id)
                                .find(|&id| self.nodes[id].name() == "form")
                                == Some(owner)
                        },
                        |name| Some(name) == owner_id,
                    )
            })
            .collect::<Vec<_>>();
        let submit_id = if !implicit {
            Some(id)
        } else {
            match controls
                .iter()
                .copied()
                .find(|&id| is_submitter(&self.nodes[id]))
            {
                Some(default) if self.disabled(default) => return None,
                Some(default) => Some(default),
                None if controls
                    .iter()
                    .filter(|&&id| {
                        matches!(
                            input_kind(&self.nodes[id]),
                            Some(InputKind::Text | InputKind::Password)
                        )
                    })
                    .count()
                    > 1 =>
                {
                    return None
                }
                None => None,
            }
        };
        let submitter = submit_id.map(|id| &self.nodes[id]);
        let setting = |override_name, form_name| {
            submitter
                .and_then(|node| node.attribute(override_name))
                .or_else(|| form.attribute(form_name))
                .unwrap_or_default()
        };
        let method = match setting("formmethod", "method")
            .to_ascii_lowercase()
            .as_str()
        {
            "dialog" => return None,
            "post" => FormMethod::Post,
            _ => FormMethod::Get,
        };
        let encoding = setting("formenctype", "enctype");
        if method == FormMethod::Post
            && (encoding.eq_ignore_ascii_case("multipart/form-data")
                || encoding.eq_ignore_ascii_case("text/plain"))
        {
            return None;
        }
        if form.attribute("novalidate").is_none()
            && submitter.is_none_or(|node| node.attribute("formnovalidate").is_none())
            && controls.iter().any(|&id| {
                let node = &self.nodes[id];
                matches!(
                    input_kind(node),
                    Some(InputKind::Text | InputKind::Password)
                ) && node.attribute("required").is_some()
                    && self.is_editable_input(id)
                    && self.input_value(id) == Some("")
            })
        {
            return None;
        }

        let mut fields = Vec::new();
        for control in controls {
            let node = &self.nodes[control];
            let Some(name) = node.attribute("name").filter(|name| !name.is_empty()) else {
                continue;
            };
            if self.disabled(control) || self.has_ancestor(control, "datalist") {
                continue;
            }
            if Some(control) == submit_id {
                fields.push((
                    name.to_owned(),
                    node.attribute("value").unwrap_or_default().to_owned(),
                ));
                continue;
            }
            match node.name() {
                "input" => {
                    let value = match input_kind(node)? {
                        InputKind::Submit => continue,
                        InputKind::Password if method == FormMethod::Get => return None,
                        InputKind::Checkable if node.attribute("checked").is_none() => continue,
                        InputKind::Other
                            if node.attribute("type").is_some_and(|kind| {
                                ["button", "reset", "image"]
                                    .iter()
                                    .any(|skip| kind.eq_ignore_ascii_case(skip))
                            }) =>
                        {
                            continue
                        }
                        InputKind::Other => return None,
                        InputKind::Hidden if name.eq_ignore_ascii_case("_charset_") => "UTF-8",
                        _ => self.input_value(control)?,
                    };
                    fields.push((name.to_owned(), value.to_owned()));
                }
                "textarea" => fields.push((name.to_owned(), self.text_content(control)?)),
                "select" => self.select_fields(control, name, &mut fields),
                _ => {}
            }
        }
        Some(FormSubmission {
            action: setting("formaction", "action")
                .trim_matches(html::html_space)
                .to_owned(),
            method,
            fields,
        })
    }

    fn select_fields(&self, control: NodeId, name: &str, fields: &mut Vec<(String, String)>) {
        let options = html::preorder(&self.nodes, control)
            .skip(1)
            .filter(|&id| self.nodes[id].name() == "option")
            .collect::<Vec<_>>();
        let disabled = |id: NodeId| {
            self.nodes[id].attribute("disabled").is_some()
                || self.nodes[id].parent.is_some_and(|parent| {
                    let node = &self.nodes[parent];
                    node.name() == "optgroup" && node.attribute("disabled").is_some()
                })
        };
        let selected = |id: NodeId| self.nodes[id].attribute("selected").is_some();
        let mut append = |id: NodeId| {
            if disabled(id) {
                return;
            }
            let value = self.nodes[id]
                .attribute("value")
                .map(String::from)
                .unwrap_or_else(|| {
                    self.text_content(id)
                        .unwrap_or_default()
                        .split(html::html_space)
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ")
                });
            fields.push((name.to_owned(), value));
        };

        let node = &self.nodes[control];
        if node.attribute("multiple").is_some() {
            options
                .into_iter()
                .filter(|&id| selected(id))
                .for_each(append);
        } else if let Some(id) = options.iter().copied().rfind(|&id| selected(id)) {
            append(id);
        } else if node
            .attribute("size")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(1)
            <= 1
        {
            if let Some(id) = options.into_iter().find(|&id| !disabled(id)) {
                append(id);
            }
        }
    }

    fn form_owner(&self, id: NodeId) -> Option<NodeId> {
        if let Some(owner) = self.nodes[id].attribute("form") {
            self.by_id(owner)
                .filter(|&id| self.nodes[id].name() == "form" && !self.in_template(id))
        } else {
            self.ancestors(id)
                .find(|&id| self.nodes[id].name() == "form")
        }
    }

    fn disabled(&self, id: NodeId) -> bool {
        self.nodes[id].attribute("disabled").is_some()
            || self.ancestors(id).any(|ancestor| {
                let node = &self.nodes[ancestor];
                node.name() == "fieldset"
                    && node.attribute("disabled").is_some()
                    && node
                        .children
                        .iter()
                        .find(|&&child| self.nodes[child].name() == "legend")
                        .is_none_or(|&legend| !self.contains(legend, id))
            })
    }

    fn has_ancestor(&self, id: NodeId, name: &str) -> bool {
        self.ancestors(id).any(|id| self.nodes[id].name() == name)
    }

    fn ancestors(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.nodes[id].parent, |&id| self.nodes[id].parent)
    }
}
