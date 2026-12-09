//! DOM members the interpreter cannot get from the page library: data-derived properties
//! (`innerHTML`, `classList`, `dataset`, geometry, ...) and the `__gust.dom(op, ...)` native
//! the library's JavaScript methods are built on.

use gust_js::Value;

use super::super::css::{Display, Position, TextAlign};
use super::super::dom::{COMMENT, FRAGMENT};
use super::super::html::Kind;
use super::super::values::Length;
use super::{
    host_node, property_index, string, DocumentHost, NodeId, ATTRS, ATTR_OBJECT, CLASS_LIST,
    DATASET,
};

const MAX_ATTRIBUTES: u64 = 256;

fn number(value: f64) -> Value {
    Value::Number(value)
}

fn text(args: &[Value], index: usize) -> String {
    args.get(index).unwrap_or(&Value::Undefined).to_js_string()
}

fn any_node(value: Option<&Value>) -> Result<NodeId, String> {
    match value {
        Some(Value::HostObject(id)) if *id < super::CHILDREN => Ok(*id as NodeId),
        _ => Err("Expected a DOM node".into()),
    }
}

fn nullish(value: &Value) -> bool {
    matches!(value, Value::Null | Value::Undefined)
}

fn camel_to_data(name: &str) -> String {
    let mut out = String::from("data-");
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            out.push('-');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// The `dataset` key of a `data-*` attribute name: `data-foo-bar` is `fooBar`.
fn data_to_camel(attribute: &str) -> Option<String> {
    let rest = attribute.strip_prefix("data-")?;
    let mut out = String::new();
    let mut upper = false;
    for c in rest.chars() {
        if c == '-' {
            upper = true;
        } else if upper {
            out.push(c.to_ascii_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    Some(out)
}

const EVENT_HANDLERS: &[&str] = &[
    "onabort",
    "onanimationend",
    "onanimationiteration",
    "onanimationstart",
    "onauxclick",
    "onblur",
    "oncanplay",
    "oncanplaythrough",
    "onchange",
    "onclick",
    "onclose",
    "oncontextmenu",
    "oncopy",
    "oncut",
    "ondblclick",
    "ondrag",
    "ondragend",
    "ondragenter",
    "ondragleave",
    "ondragover",
    "ondragstart",
    "ondrop",
    "ondurationchange",
    "onemptied",
    "onended",
    "onerror",
    "onfocus",
    "onfocusin",
    "onfocusout",
    "onfullscreenchange",
    "ongotpointercapture",
    "oninput",
    "oninvalid",
    "onkeydown",
    "onkeypress",
    "onkeyup",
    "onload",
    "onloadeddata",
    "onloadedmetadata",
    "onloadstart",
    "onlostpointercapture",
    "onmousedown",
    "onmouseenter",
    "onmouseleave",
    "onmousemove",
    "onmouseout",
    "onmouseover",
    "onmouseup",
    "onpaste",
    "onpause",
    "onplay",
    "onplaying",
    "onpointercancel",
    "onpointerdown",
    "onpointerenter",
    "onpointerleave",
    "onpointermove",
    "onpointerout",
    "onpointerover",
    "onpointerup",
    "onprogress",
    "onratechange",
    "onreadystatechange",
    "onreset",
    "onresize",
    "onscroll",
    "onseeked",
    "onseeking",
    "onselect",
    "onselectionchange",
    "onselectstart",
    "onstalled",
    "onsubmit",
    "onsuspend",
    "ontimeupdate",
    "ontoggle",
    "ontouchcancel",
    "ontouchend",
    "ontouchmove",
    "ontouchstart",
    "ontransitionend",
    "onvisibilitychange",
    "onvolumechange",
    "onwaiting",
    "onwheel",
];

fn is_event_handler(name: &str) -> bool {
    EVENT_HANDLERS.contains(&name)
}

/// The content attribute a DOM property reflects, and whether it is a boolean one.
fn reflected(tag: &str, name: &str) -> Option<(&'static str, bool)> {
    let media = matches!(tag, "video" | "audio");
    Some(match name {
        "alt" => ("alt", false),
        "rel" => ("rel", false),
        "target" => ("target", false),
        "placeholder" => ("placeholder", false),
        "download" => ("download", false),
        "srcset" => ("srcset", false),
        "sizes" => ("sizes", false),
        "media" => ("media", false),
        "loading" => ("loading", false),
        "crossOrigin" => ("crossorigin", false),
        "referrerPolicy" => ("referrerpolicy", false),
        "htmlFor" => ("for", false),
        "content" if tag == "meta" => ("content", false),
        "httpEquiv" => ("http-equiv", false),
        "href" => ("href", false),
        "src" if !matches!(tag, "video" | "script") => ("src", false),
        "action" => ("action", false),
        "poster" => ("poster", false),
        "type" if !matches!(tag, "input" | "script") => ("type", false),
        "disabled" => ("disabled", true),
        "required" => ("required", true),
        "readOnly" => ("readonly", true),
        "multiple" => ("multiple", true),
        "open" => ("open", true),
        "defer" => ("defer", true),
        "async" => ("async", true),
        "noValidate" => ("novalidate", true),
        "inert" => ("inert", true),
        "playsInline" => ("playsinline", true),
        "loop" if !media => ("loop", true),
        "autoplay" if !media => ("autoplay", true),
        "controls" if !media => ("controls", true),
        _ => return None,
    })
}

fn is_special(name: &str) -> bool {
    name == COMMENT || name == FRAGMENT
}

/// Which of the three per-element views a host object is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum View {
    ClassList,
    Dataset,
    Attributes,
}

pub(super) fn view_kind(object: u64) -> Option<View> {
    let span = super::MAX_RETAINED_NODES as u64;
    if (DATASET..DATASET + span).contains(&object) {
        Some(View::Dataset)
    } else if (CLASS_LIST..CLASS_LIST + span).contains(&object) {
        Some(View::ClassList)
    } else if (ATTRS..ATTRS + span).contains(&object) {
        Some(View::Attributes)
    } else {
        None
    }
}

impl DocumentHost<'_> {
    /// Which node an `attributes`/`classList`/`dataset` object belongs to.
    pub(super) fn owner_of(&self, object: u64) -> Option<NodeId> {
        let base = match view_kind(object)? {
            View::ClassList => CLASS_LIST,
            View::Dataset => DATASET,
            View::Attributes => ATTRS,
        };
        Some((object - base) as NodeId)
    }

    fn rect(&self, id: NodeId) -> [f64; 4] {
        self.state
            .page
            .rects
            .borrow()
            .get(&id)
            .copied()
            .unwrap_or([0.0; 4])
    }

    fn collection_of(&mut self, ids: Vec<NodeId>) -> Result<Value, String> {
        self.save_collection(ids)
    }

    /// Properties computed from the document; `None` when `name` is not one of them.
    pub(super) fn get_ext(&mut self, object: u64, name: &str) -> Result<Option<Value>, String> {
        if let Some(id) = self.owner_of(object) {
            return self.get_view(object, id, name);
        }
        if (ATTR_OBJECT..ATTR_OBJECT + MAX_ATTRIBUTES * super::MAX_RETAINED_NODES as u64)
            .contains(&object)
        {
            return Ok(self.get_attr(object, name));
        }
        if object >= super::CHILDREN {
            return Ok(None);
        }
        let id = object as NodeId;
        let Some(node) = self.document.node(id) else {
            return Ok(None);
        };
        let tag = node.name().to_owned();
        let special = is_special(&tag);
        let is_element = !tag.is_empty() && !special;
        let value = match name {
            // Document-level
            "head" if id == 0 => self.document.head().map_or(Value::Null, host_node),
            "cookie" if id == 0 => string(&self.cookie_string()),
            "forms" if id == 0 => {
                let ids = self.document.elements_by_tag(0, "form");
                self.collection_of(ids)?
            }
            "images" if id == 0 => {
                let ids = self.document.elements_by_tag(0, "img");
                self.collection_of(ids)?
            }
            "scripts" if id == 0 => {
                let ids = self.document.elements_by_tag(0, "script");
                self.collection_of(ids)?
            }
            "links" if id == 0 => {
                let ids = self
                    .document
                    .query_selector_all(0, "a[href], area[href]")
                    .unwrap_or_default();
                self.collection_of(ids)?
            }
            "doctype" if id == 0 => Value::Null,
            "scrollingElement" if id == 0 => self
                .document
                .query_selector_all(0, "html")
                .ok()
                .and_then(|ids| ids.first().copied())
                .map_or(Value::Null, host_node),
            // Every node
            "nodeType" if special => number(if tag == COMMENT { 8.0 } else { 11.0 }),
            "nodeName" if special => string(if tag == COMMENT {
                "#comment"
            } else {
                "#document-fragment"
            }),
            "isConnected" => Value::Bool(self.document.is_connected(id)),
            "nodeValue" => match self.document.character_data(id) {
                Some(data) => Value::String(data),
                None => Value::Null,
            },
            "data" if self.document.character_data(id).is_some() => {
                Value::String(self.document.character_data(id).unwrap_or_default())
            }
            "length" if self.document.character_data(id).is_some() => number(
                self.document
                    .character_data(id)
                    .unwrap_or_default()
                    .encode_utf16()
                    .count() as f64,
            ),
            "textContent" if tag == COMMENT => {
                Value::String(self.document.character_data(id).unwrap_or_default())
            }
            "textContent" if tag == FRAGMENT => Value::String(
                self.document
                    .nodes
                    .get(id)
                    .map(|_| {
                        let mut text = String::new();
                        for child in crate::html::preorder(&self.document.nodes, id) {
                            if let Kind::Text(part) = &self.document.nodes[child].kind {
                                text.push_str(part);
                            }
                        }
                        text
                    })
                    .unwrap_or_default(),
            ),
            "childElementCount" if is_element || id == 0 || tag == FRAGMENT => number(
                self.document.nodes[id]
                    .children
                    .iter()
                    .filter(|&&c| !self.document.nodes[c].name().is_empty())
                    .count() as f64,
            ),
            "firstElementChild" | "lastElementChild" if tag == FRAGMENT => {
                let mut kids = self.document.nodes[id]
                    .children
                    .iter()
                    .copied()
                    .filter(|&c| !self.document.nodes[c].name().is_empty());
                let found = if name == "firstElementChild" {
                    kids.next()
                } else {
                    kids.next_back()
                };
                found.map_or(Value::Null, host_node)
            }
            "children" if tag == FRAGMENT => Value::HostObject(super::CHILDREN + id as u64),
            // Elements
            "innerHTML" if is_element => Value::String(self.document.serialize(id, false)),
            "outerHTML" if is_element => Value::String(self.document.serialize(id, true)),
            "innerText" if is_element => {
                Value::String(self.document.text_content(id).unwrap_or_default())
            }
            "localName" if is_element => string(&tag),
            "namespaceURI" if is_element => string(if tag == "svg" {
                "http://www.w3.org/2000/svg"
            } else {
                "http://www.w3.org/1999/xhtml"
            }),
            "prefix" if is_element => Value::Null,
            "title" | "dir" | "slot" | "accessKey" if is_element => {
                string(self.document.nodes[id].attribute(name).unwrap_or(""))
            }
            "hidden" if is_element => {
                Value::Bool(self.document.nodes[id].attribute("hidden").is_some())
            }
            "draggable" if is_element => {
                Value::Bool(self.document.nodes[id].attribute("draggable") == Some("true"))
            }
            "contentEditable" if is_element => string(
                self.document.nodes[id]
                    .attribute("contenteditable")
                    .map_or("inherit", |v| if v.is_empty() { "true" } else { v }),
            ),
            "isContentEditable" if is_element => Value::Bool(
                self.document.nodes[id]
                    .attribute("contenteditable")
                    .is_some_and(|v| v.is_empty() || v == "true"),
            ),
            "tabIndex" if is_element => number(
                self.document.nodes[id]
                    .attribute("tabindex")
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .unwrap_or(
                        if matches!(
                            tag.as_str(),
                            "a" | "button" | "input" | "select" | "textarea"
                        ) {
                            0.0
                        } else {
                            -1.0
                        },
                    ),
            ),
            "classList" if is_element => Value::HostObject(CLASS_LIST + id as u64),
            "dataset" if is_element => Value::HostObject(DATASET + id as u64),
            "attributes" if is_element => Value::HostObject(ATTRS + id as u64),
            "href" | "src" | "action" | "poster"
                if is_element && reflected(&tag, name).is_some() =>
            {
                match self.document.nodes[id].attribute(name) {
                    Some(raw) => string(&self.resolve_reference(raw)),
                    None => string(""),
                }
            }
            "content" if tag == "template" => {
                let fragment = match self.state.template_content.get(&id) {
                    Some(&fragment) => fragment,
                    None => {
                        let fragment = self.document.create_special(FRAGMENT, String::new())?;
                        self.state.template_content.insert(id, fragment);
                        fragment
                    }
                };
                for child in std::mem::take(&mut self.document.nodes[id].children) {
                    self.document.nodes[child].parent = None;
                    self.document.insert_child(fragment, child, false)?;
                }
                host_node(fragment)
            }
            "assignedSlot" if is_element => Value::Null,
            other if is_element && reflected(&tag, other).is_some() => {
                let (attribute, boolean) = reflected(&tag, other).expect("checked above");
                let value = self.document.nodes[id].attribute(attribute);
                if boolean {
                    Value::Bool(value.is_some())
                } else {
                    string(value.unwrap_or(""))
                }
            }
            "offsetWidth" | "clientWidth" | "scrollWidth" if is_element => {
                number(self.rect(id)[2].round())
            }
            "offsetHeight" | "clientHeight" | "scrollHeight" if is_element => {
                number(self.rect(id)[3].round())
            }
            "offsetLeft" if is_element => number(self.rect(id)[0].round()),
            "offsetTop" if is_element => number(self.rect(id)[1].round()),
            "clientLeft" | "clientTop" | "scrollLeft" | "scrollTop" if is_element => number(0.0),
            "offsetParent" if is_element => self
                .document
                .body()
                .filter(|&body| body != id)
                .map_or(Value::Null, host_node),
            handler if is_event_handler(handler) && (is_element || id == 0) => Value::Null,
            "shadowRoot" if is_element => self
                .state
                .shadow_roots
                .get(&id)
                .copied()
                .map_or(Value::Null, host_node),
            _ => return Ok(None),
        };
        Ok(Some(value))
    }

    /// Resolves a URL attribute against the document URL.
    fn resolve_reference(&self, raw: &str) -> String {
        resolve_url(&self.state.page.url, raw)
    }

    fn cookie_string(&self) -> String {
        self.state
            .cookies
            .iter()
            .map(|(name, value)| {
                if name.is_empty() {
                    value.clone()
                } else {
                    format!("{name}={value}")
                }
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn get_view(&mut self, object: u64, id: NodeId, name: &str) -> Result<Option<Value>, String> {
        let node = self.document.node(id).ok_or("Invalid DOM node")?;
        let kind = view_kind(object);
        if kind == Some(View::Attributes) {
            let names = self.document.attribute_names(id);
            return Ok(match name {
                "length" => Some(number(names.len() as f64)),
                _ => property_index(name).filter(|&i| i < names.len()).map(|i| {
                    Value::HostObject(ATTR_OBJECT + id as u64 * MAX_ATTRIBUTES + i as u64)
                }),
            });
        }
        if kind == Some(View::Dataset) {
            let mut value = None;
            if let Kind::Element { attributes, .. } = &node.kind {
                let wanted = camel_to_data(name);
                value = attributes
                    .iter()
                    .find(|(key, _)| *key == wanted)
                    .map(|(_, v)| string(v));
            }
            return Ok(Some(value.unwrap_or(Value::Undefined)));
        }
        let tokens: Vec<String> = node
            .attribute("class")
            .unwrap_or("")
            .split_ascii_whitespace()
            .map(str::to_owned)
            .collect();
        Ok(match name {
            "length" => Some(number(tokens.len() as f64)),
            "value" => Some(string(node.attribute("class").unwrap_or(""))),
            _ => property_index(name)
                .and_then(|i| tokens.get(i))
                .map(|t| string(t)),
        })
    }

    /// The own enumerable keys of an `attributes`, `classList` or `dataset` object: indices
    /// for the first two, camel-cased `data-*` names for `dataset`.
    pub(super) fn view_keys(&self, object: u64) -> Option<Vec<String>> {
        let id = self.owner_of(object)?;
        let node = self.document.node(id)?;
        Some(match view_kind(object)? {
            View::Attributes => (0..self.document.attribute_names(id).len())
                .map(|index| index.to_string())
                .collect(),
            View::ClassList => (0..node
                .attribute("class")
                .unwrap_or("")
                .split_ascii_whitespace()
                .count())
                .map(|index| index.to_string())
                .collect(),
            View::Dataset => match &node.kind {
                Kind::Element { attributes, .. } => attributes
                    .iter()
                    .filter_map(|(key, _)| data_to_camel(key))
                    .collect(),
                _ => Vec::new(),
            },
        })
    }

    fn get_attr(&self, object: u64, name: &str) -> Option<Value> {
        let rel = object - ATTR_OBJECT;
        let id = (rel / MAX_ATTRIBUTES) as NodeId;
        let index = (rel % MAX_ATTRIBUTES) as usize;
        let key = self.document.attribute_names(id).get(index)?.clone();
        let value = self.document.node(id)?.attribute(&key)?.to_owned();
        Some(match name {
            "name" | "nodeName" | "localName" => Value::String(key),
            "value" | "nodeValue" | "textContent" => Value::String(value),
            "ownerElement" => host_node(id),
            "specified" => Value::Bool(true),
            "namespaceURI" | "prefix" => Value::Null,
            "nodeType" => number(2.0),
            _ => Value::Undefined,
        })
    }

    /// Assignments to the properties of [`Self::get_ext`]. Returns whether it handled one.
    pub(super) fn set_ext(
        &mut self,
        object: u64,
        name: &str,
        value: &Value,
    ) -> Result<bool, String> {
        let as_text = |value: &Value| {
            if nullish(value) {
                String::new()
            } else {
                value.to_js_string()
            }
        };
        if let Some(id) = self.owner_of(object) {
            let kind = view_kind(object);
            if kind == Some(View::Attributes) {
                return Ok(true);
            }
            if kind == Some(View::Dataset) {
                if matches!(value, Value::Undefined) {
                    return Ok(true);
                }
                self.document
                    .set_attribute(id, &camel_to_data(name), as_text(value))?;
                return Ok(true);
            }
            if name == "value" {
                self.document.set_attribute(id, "class", as_text(value))?;
                return Ok(true);
            }
            return Ok(false);
        }
        if (ATTR_OBJECT..ATTR_OBJECT + MAX_ATTRIBUTES * super::MAX_RETAINED_NODES as u64)
            .contains(&object)
        {
            if name == "value" || name == "nodeValue" || name == "textContent" {
                let rel = object - ATTR_OBJECT;
                let id = (rel / MAX_ATTRIBUTES) as NodeId;
                let index = (rel % MAX_ATTRIBUTES) as usize;
                if let Some(key) = self.document.attribute_names(id).get(index).cloned() {
                    self.document.set_attribute(id, &key, as_text(value))?;
                }
            }
            return Ok(true);
        }
        if object >= super::CHILDREN {
            return Ok(false);
        }
        let id = object as NodeId;
        let Some(node) = self.document.node(id) else {
            return Ok(false);
        };
        let tag = node.name().to_owned();
        let is_element = !tag.is_empty() && !is_special(&tag);
        match name {
            "cookie" if id == 0 => {
                self.set_cookie(&as_text(value));
                Ok(true)
            }
            "outerHTML" if is_element => {
                self.document.set_outer_html(id, &as_text(value))?;
                Ok(true)
            }
            "innerText" if is_element => {
                self.document.set_text_content(id, as_text(value))?;
                Ok(true)
            }
            "nodeValue" | "data" | "textContent" if self.document.character_data(id).is_some() => {
                self.document.set_character_data(id, as_text(value))?;
                Ok(true)
            }
            "textContent" if tag == FRAGMENT => {
                for child in std::mem::take(&mut self.document.nodes[id].children) {
                    self.document.nodes[child].parent = None;
                }
                let text = as_text(value);
                if !text.is_empty() {
                    let child = self.document.create_text(text)?;
                    self.document.insert_child(id, child, false)?;
                }
                Ok(true)
            }
            "title" | "dir" | "slot" | "accessKey" if is_element => {
                self.document.set_attribute(id, name, as_text(value))?;
                Ok(true)
            }
            "hidden" | "draggable" if is_element => {
                if matches!(value, Value::Bool(false) | Value::Null | Value::Undefined) {
                    self.document.remove_attribute(id, name);
                } else if name == "draggable" {
                    self.document.set_attribute(id, name, "true".into())?;
                } else {
                    self.document.set_attribute(id, name, String::new())?;
                }
                Ok(true)
            }
            "tabIndex" if is_element => {
                self.document
                    .set_attribute(id, "tabindex", as_text(value))?;
                Ok(true)
            }
            "contentEditable" if is_element => {
                self.document
                    .set_attribute(id, "contenteditable", as_text(value))?;
                Ok(true)
            }
            other if is_element && reflected(&tag, other).is_some() => {
                let (attribute, boolean) = reflected(&tag, other).expect("checked above");
                if boolean {
                    if matches!(
                        value,
                        Value::Bool(false) | Value::Null | Value::Undefined | Value::Number(0.0)
                    ) || matches!(value, Value::String(s) if s.is_empty())
                    {
                        self.document.remove_attribute(id, attribute);
                    } else {
                        self.document.set_attribute(id, attribute, String::new())?;
                    }
                } else {
                    self.document.set_attribute(id, attribute, as_text(value))?;
                    if other == "src"
                        && matches!(
                            tag.as_str(),
                            "img" | "audio" | "source" | "iframe" | "track"
                        )
                        && self.state.deferred_sets.len() < 64
                    {
                        self.state
                            .deferred_sets
                            .push((object, "src".to_owned(), value.clone()));
                    }
                }
                Ok(true)
            }
            "scrollTop" | "scrollLeft" | "classList" | "dataset" | "attributes" | "isConnected"
            | "offsetWidth" | "offsetHeight" | "clientWidth" | "clientHeight"
                if is_element =>
            {
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn set_cookie(&mut self, line: &str) {
        let mut parts = line.split(';');
        let first = parts.next().unwrap_or("").trim();
        let (name, value) = match first.split_once('=') {
            Some((name, value)) => (name.trim().to_owned(), value.trim().to_owned()),
            None => (String::new(), first.to_owned()),
        };
        if first.is_empty() {
            return;
        }
        let expired = parts.any(|attribute| {
            let attribute = attribute.trim().to_ascii_lowercase();
            attribute == "max-age=0"
                || attribute.starts_with("max-age=-")
                || attribute
                    .strip_prefix("expires=")
                    .is_some_and(|date| date.contains("1970") || date.contains(" 01 jan 19"))
        });
        self.state.cookies.retain(|(existing, _)| *existing != name);
        if !expired {
            if self.state.cookies.len() >= 180 {
                self.state.cookies.remove(0);
            }
            self.state.cookies.push((name, value));
        }
        if self.state.outbox.cookies.len() < 256 {
            self.state.outbox.cookies.push(line.to_owned());
        }
    }
}

/// Resolves `raw` against `base` for the reflected URL attributes (`href`, `src`, ...).
pub(super) fn resolve_url(base: &str, raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return base.to_owned();
    }
    let scheme_end = raw.find(':');
    if scheme_end.is_some_and(|i| {
        i > 0
            && raw[..i]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    }) {
        return raw.to_owned();
    }
    let Some(base_scheme) = base.find("://") else {
        return raw.to_owned();
    };
    let origin_end = base[base_scheme + 3..]
        .find(['/', '?', '#'])
        .map_or(base.len(), |i| base_scheme + 3 + i);
    let origin = &base[..origin_end];
    if let Some(rest) = raw.strip_prefix("//") {
        return format!("{}//{}", &base[..base_scheme + 1], rest);
    }
    if raw.starts_with('/') {
        return format!("{origin}{raw}");
    }
    let without_fragment = base.split('#').next().unwrap_or(base);
    if raw.starts_with('#') {
        return format!("{without_fragment}{raw}");
    }
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    if raw.starts_with('?') {
        return format!("{without_query}{raw}");
    }
    let path = &without_query[origin_end.min(without_query.len())..];
    let directory = path.rfind('/').map_or("/", |i| &path[..=i]);
    let mut segments: Vec<&str> = directory.split('/').filter(|s| !s.is_empty()).collect();
    let (target, suffix) = match raw.find(['?', '#']) {
        Some(i) => (&raw[..i], &raw[i..]),
        None => (raw, ""),
    };
    let trailing = target.ends_with('/') || target.ends_with("/.") || target.ends_with("/..");
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let mut out = format!("{origin}/{}", segments.join("/"));
    if trailing && !out.ends_with('/') {
        out.push('/');
    }
    out.push_str(suffix);
    out
}

/// `__gust.dom(op, node, ...)`: one entry point for the tree operations the library needs.
pub(super) fn dom(host: &mut DocumentHost<'_>, args: &[Value]) -> Result<Value, String> {
    let op = text(args, 0);
    match op.as_str() {
        "createComment" => {
            let id = host.document.create_special(COMMENT, text(args, 1))?;
            return Ok(host_node(id));
        }
        "node" => {
            let id = text(args, 1)
                .parse::<usize>()
                .map_err(|_| "Invalid node id")?;
            return Ok(host_node(id));
        }
        "record" => {
            host.document.record_mutations(true);
            return Ok(Value::Undefined);
        }
        "createFragment" => {
            let id = host.document.create_special(FRAGMENT, String::new())?;
            return Ok(host_node(id));
        }
        "createElement" => {
            let id = host.document.create_element(&text(args, 1))?;
            return Ok(host_node(id));
        }
        "parse" => {
            let id = host.document.parse_fragment(&text(args, 1))?;
            return Ok(host_node(id));
        }
        "owner" => {
            return match args.get(1) {
                Some(Value::HostObject(object)) => host
                    .owner_of(*object)
                    .map_or(Ok(Value::Null), |id| Ok(host_node(id))),
                _ => Ok(Value::Null),
            };
        }
        _ => {}
    }
    let id = any_node(args.get(1))?;
    host.document.node(id).ok_or("Invalid DOM node")?;
    Ok(match op.as_str() {
        "html" => Value::String(host.document.serialize(id, false)),
        "outer" => Value::String(host.document.serialize(id, true)),
        "setOuter" => {
            host.document.set_outer_html(id, &text(args, 2))?;
            Value::Undefined
        }
        "clone" => {
            let deep = matches!(args.get(2), Some(Value::Bool(true)));
            host_node(host.document.clone_node(id, deep)?)
        }
        "matches" => Value::Bool(host.document.matches_selector(id, &text(args, 2))?),
        "closest" => host
            .document
            .closest(id, &text(args, 2))?
            .map_or(Value::Null, host_node),
        "attrNames" => Value::String(host.document.attribute_names(id).join("\n")),
        "root" => host_node(host.document.root_of(id)),
        "byTag" => {
            let ids = host.document.elements_by_tag(id, &text(args, 2));
            host.save_collection(ids)?
        }
        "byClass" => {
            let ids = host.document.elements_by_class(id, &text(args, 2));
            host.save_collection(ids)?
        }
        "rect" => {
            let [x, y, w, h] = host.rect(id);
            Value::String(format!("{x},{y},{w},{h}"))
        }
        "position" => {
            let other = any_node(args.get(2))?;
            Value::Number(compare_position(host, id, other) as f64)
        }
        "computed" => Value::String(host.computed_style(id)),
        "isSpecial" => Value::Bool(is_special(host.document.nodes[id].name())),
        "shadow" => {
            // attachShadow: a fragment standing for the shadow root, remembered per host.
            if let Some(&root) = host.state.shadow_roots.get(&id) {
                host_node(root)
            } else {
                let root = host.document.create_special(FRAGMENT, String::new())?;
                host.state.shadow_roots.insert(id, root);
                host_node(root)
            }
        }
        "shadowHost" => host
            .state
            .shadow_roots
            .iter()
            .find(|(_, &root)| root == id)
            .map_or(Value::Null, |(&owner, _)| host_node(owner)),
        _ => return Err(format!("Unknown dom operation {op}")),
    })
}

fn compare_position(host: &DocumentHost<'_>, a: NodeId, b: NodeId) -> u32 {
    if a == b {
        return 0;
    }
    let nodes = &host.document.nodes;
    let path = |mut id: NodeId| {
        let mut out = vec![id];
        while let Some(parent) = nodes[id].parent {
            out.push(parent);
            id = parent;
        }
        out.reverse();
        out
    };
    let (pa, pb) = (path(a), path(b));
    if pa[0] != pb[0] {
        return 1 | 32 | 4;
    }
    if pb.starts_with(&pa) {
        return 16 | 4;
    }
    if pa.starts_with(&pb) {
        return 8 | 2;
    }
    let common = pa.iter().zip(&pb).take_while(|(x, y)| x == y).count();
    let parent = pa[common - 1];
    let order = |id: NodeId| nodes[parent].children.iter().position(|&c| c == id);
    if order(pa[common]) < order(pb[common]) {
        4
    } else {
        2
    }
}

fn color_text(color: u32) -> String {
    let [r, g, b, a] = color.to_be_bytes();
    if a == 255 {
        format!("rgb({r}, {g}, {b})")
    } else {
        format!("rgba({r}, {g}, {b}, {})", f64::from(a) / 255.0)
    }
}

fn length_text(length: Length, reference: f64) -> String {
    match length {
        Length::Auto => "auto".to_owned(),
        Length::Px(px) => format!("{px}px"),
        Length::Em(n) => format!("{}px", n * reference),
        Length::Rem(n) => format!("{}px", n * 16.0),
        Length::Percent(n) => format!("{n}%"),
        _ => "auto".to_owned(),
    }
}

impl DocumentHost<'_> {
    /// The resolved style of `id` as `property: value` lines, from a fresh cascade whenever
    /// the document changed since the last query.
    fn computed_style(&mut self, id: NodeId) -> String {
        let key = (
            self.document.revision,
            self.state.page.viewport.0.to_bits(),
            self.state.page.dark,
        );
        if self.state.computed.as_ref().map(|c| c.0) != Some(key) {
            let computed = crate::css::compute_all(
                &self.document.nodes,
                self.state.page.viewport,
                self.state.page.dark,
                |_| None,
            );
            self.state.computed = Some((key, computed.styles));
        }
        let Some(style) = self
            .state
            .computed
            .as_ref()
            .and_then(|(_, styles)| styles.get(id))
            .copied()
        else {
            return String::new();
        };
        let rect = self.rect(id);
        let size = style.text.size;
        let display = match style.display {
            Display::Block => "block",
            Display::Inline => "inline",
            Display::InlineBlock => "inline-block",
            Display::Flex => "flex",
            Display::InlineFlex => "inline-flex",
            Display::Grid => "grid",
            Display::InlineGrid => "inline-grid",
            Display::ListItem => "list-item",
            Display::Table => "table",
            Display::InlineTable => "inline-table",
            Display::TableRowGroup => "table-row-group",
            Display::TableRow => "table-row",
            Display::TableCell => "table-cell",
            Display::None => "none",
        };
        let position = match style.position {
            Position::Static => "static",
            Position::Relative => "relative",
            Position::Absolute => "absolute",
            Position::Fixed => "fixed",
            Position::Sticky => "sticky",
        };
        let align = match style.text.align {
            TextAlign::Start => "start",
            TextAlign::Center => "center",
            TextAlign::End => "end",
        };
        let hidden = style.display == Display::None;
        let flags = style.text.flags;
        let mut lines = vec![
            format!("display: {display}"),
            format!("position: {position}"),
            format!(
                "visibility: {}",
                if style.text.visible {
                    "visible"
                } else {
                    "hidden"
                }
            ),
            format!("opacity: {}", style.opacity),
            format!("color: {}", color_text(style.text.color)),
            format!(
                "background-color: {}",
                style
                    .background
                    .map_or_else(|| "rgba(0, 0, 0, 0)".to_owned(), color_text)
            ),
            format!("font-size: {size}px"),
            format!(
                "font-weight: {}",
                if flags & crate::css::FLAG_BOLD != 0 {
                    700
                } else {
                    400
                }
            ),
            format!(
                "font-style: {}",
                if flags & crate::css::FLAG_ITALIC != 0 {
                    "italic"
                } else {
                    "normal"
                }
            ),
            format!("text-align: {align}"),
            format!(
                "line-height: {}",
                style
                    .text
                    .line_height
                    .resolve(size)
                    .map_or_else(|| "normal".to_owned(), |px| format!("{px}px"))
            ),
            format!("letter-spacing: {}px", style.text.letter_spacing),
            format!(
                "overflow: {}",
                if style.clip { "hidden" } else { "visible" }
            ),
            format!(
                "box-sizing: {}",
                if style.border_box {
                    "border-box"
                } else {
                    "content-box"
                }
            ),
            format!(
                "z-index: {}",
                style
                    .z_index
                    .map_or_else(|| "auto".to_owned(), |z| z.to_string())
            ),
            format!(
                "width: {}",
                if hidden {
                    "auto".to_owned()
                } else {
                    format!("{}px", rect[2])
                }
            ),
            format!(
                "height: {}",
                if hidden {
                    "auto".to_owned()
                } else {
                    format!("{}px", rect[3])
                }
            ),
        ];
        for (side, index) in [("top", 0), ("right", 1), ("bottom", 2), ("left", 3)] {
            lines.push(format!(
                "margin-{side}: {}",
                length_text(style.margin[index], size)
            ));
            lines.push(format!(
                "padding-{side}: {}",
                length_text(style.padding[index], size)
            ));
            lines.push(format!(
                "border-{side}-width: {}px",
                style.border[index].used_width()
            ));
            lines.push(format!("{side}: {}", length_text(style.inset[index], size)));
        }
        lines.join("\n")
    }
}
