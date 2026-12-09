use super::html::{self, Kind, Node, MAX_DEPTH, MAX_NODES};
use super::selectors;
use std::collections::{HashMap, HashSet};

const MAX_DOM_BYTES: usize = 8 * 1024 * 1024;
/// External scripts collected from one document. YouTube's mobile page needs a few dozen.
pub(super) const MAX_EXTERNAL_SCRIPTS: usize = 64;
/// Inline scripts collected from one document.
const MAX_INLINE_SCRIPTS: usize = 512;
/// One inline script, and all inline scripts together (the engine caps a source at 4 MiB).
const MAX_INLINE_SCRIPT_BYTES: usize = 4 * 1024 * 1024;
const MAX_INLINE_TOTAL_BYTES: usize = 16 * 1024 * 1024;
const MAX_EXTERNAL_STYLESHEETS: usize = 32;

pub type NodeId = usize;

/// Tag names of the pseudo-elements that stand for comments and document fragments.
pub(super) const COMMENT: &str = "#comment";
pub(super) const FRAGMENT: &str = "#document-fragment";

pub enum PageScript {
    Inline(String),
    External {
        src: String,
        source: Option<String>,
        resolved_url: Option<String>,
    },
    Module {
        input: String,
        inline: bool,
        key: Option<String>,
    },
}

/// The `crossorigin` attribute of a script: CORS without or with credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrossOrigin {
    Anonymous,
    UseCredentials,
}

/// One `<script>` element as the loader sees it, before any policy is applied.
#[derive(Clone, Debug)]
pub struct ScriptElement {
    /// The element, so a script can be matched with the DOM node that produced it.
    #[allow(dead_code)] // read by tests; the loader matches scripts by position
    pub node: NodeId,
    /// The element's place in document order, for meta-CSP positioning.
    pub position: usize,
    pub module: bool,
    pub src: Option<String>,
    /// The text of an inline script. Empty for external scripts.
    pub text: String,
    pub nonce: Option<String>,
    pub integrity: Option<String>,
    pub crossorigin: Option<CrossOrigin>,
    pub is_async: bool,
    pub defer: bool,
}

pub struct Document {
    pub(super) nodes: Vec<Node>,
    retained_mutation_bytes: usize,
    pub(super) input_values: HashMap<NodeId, String>,
    /// Script elements made by `createElement` that have not run yet.
    dynamic_scripts: HashSet<NodeId>,
    /// Dynamic scripts that were inserted into the document, in insertion order.
    inserted_scripts: Vec<NodeId>,
    /// Bumped by every change to the tree, attributes or text.
    pub(super) revision: u64,
    /// Mutation records (as JSON) for `MutationObserver`, kept only once one observes.
    recording: bool,
    mutation_log: Vec<String>,
}

impl Document {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_DOM_BYTES {
            return Err("Document exceeds the renderer size limit".into());
        }

        let input = String::from_utf8_lossy(bytes);
        let input = input.strip_prefix('\u{FEFF}').unwrap_or(&input);
        Ok(Self {
            nodes: html::parse(input)?,
            retained_mutation_bytes: bytes.len(),
            input_values: HashMap::new(),
            dynamic_scripts: HashSet::new(),
            inserted_scripts: Vec::new(),
            revision: 0,
            recording: false,
            mutation_log: Vec::new(),
        })
    }

    pub fn has_meta_csp(&self) -> bool {
        html::preorder(&self.nodes, 0).any(|id| is_meta_csp(&self.nodes[id]))
    }

    pub(super) fn meta_csp_allows_stylesheets(&self) -> bool {
        html::preorder(&self.nodes, 0)
            .filter(|&id| is_meta_csp(&self.nodes[id]))
            .all(|id| {
                // Apply every policy to all links. Only accept allowances from a
                // document-level head, where the meaning of the meta is clear.
                let node = &self.nodes[id];
                let in_head = node.parent.is_some_and(|parent| {
                    let head = &self.nodes[parent];
                    head.name() == "head"
                        && head.parent.is_some_and(|parent| {
                            let container = &self.nodes[parent];
                            parent == 0
                                || (container.name() == "html" && container.parent == Some(0))
                        })
                });
                in_head
                    && node
                        .attribute("content")
                        .is_some_and(|content| content.split(',').all(policy_allows_stylesheets))
            })
    }

    pub(super) fn meta_csp_blocks_forms(&self) -> bool {
        html::preorder(&self.nodes, 0).any(|id| {
            let node = &self.nodes[id];
            node.name() == "meta"
                && !self.in_template(id)
                && node.attribute("http-equiv").is_some_and(|value| {
                    value.trim().eq_ignore_ascii_case("content-security-policy")
                })
                && node.attribute("content").is_some_and(|value| {
                    value.split([';', ',']).any(|directive| {
                        directive
                            .split_ascii_whitespace()
                            .next()
                            .is_some_and(|name| {
                                name.eq_ignore_ascii_case("form-action")
                                    || name.eq_ignore_ascii_case("sandbox")
                            })
                    })
                })
        })
    }

    pub(super) fn in_template(&self, id: NodeId) -> bool {
        let mut current = self.nodes[id].parent;
        while let Some(parent) = current {
            let node = &self.nodes[parent];
            if node.name() == "template" {
                return true;
            }
            current = node.parent;
        }
        false
    }

    /// Describes one `<script>` element, or `None` when it is not a JavaScript script
    /// (a data block, an import map, a `nomodule` script, an empty inline script).
    pub fn script_element(&self, id: NodeId) -> Option<ScriptElement> {
        let node = self.nodes.get(id)?;
        if node.name() != "script" {
            return None;
        }
        let module = node
            .attribute("type")
            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("module"));
        if !module
            && (!node.attribute("type").is_none_or(is_classic_script)
                || node.attribute("nomodule").is_some())
        {
            return None;
        }
        let src = node.attribute("src").map(str::to_owned);
        if let Some(src) = &src {
            if src.trim().is_empty() || src.len() > 8192 {
                return None;
            }
        }
        let text = if src.is_some() {
            String::new()
        } else {
            let text = self.text_content(id).unwrap_or_default();
            if text.is_empty() || text.len() > MAX_INLINE_SCRIPT_BYTES {
                return None;
            }
            text
        };
        let crossorigin = node.attribute("crossorigin").map(|value| {
            if value.trim().eq_ignore_ascii_case("use-credentials") {
                CrossOrigin::UseCredentials
            } else {
                CrossOrigin::Anonymous
            }
        });
        let position = html::preorder(&self.nodes, 0)
            .position(|candidate| candidate == id)
            .unwrap_or(usize::MAX);
        Some(ScriptElement {
            node: id,
            position,
            module,
            src,
            text,
            nonce: node.attribute("nonce").map(str::to_owned),
            integrity: node.attribute("integrity").map(str::to_owned),
            crossorigin,
            is_async: node.attribute("async").is_some(),
            defer: node.attribute("defer").is_some(),
        })
    }

    /// The scripts of the parsed document in document order, within the script budgets.
    /// With `scripting` on, a `<noscript>` element's contents are not scripts. Scripts in
    /// `<template>` contents are never collected.
    pub fn script_elements(&self, scripting: bool) -> Vec<ScriptElement> {
        let mut external = 0;
        let mut inline = 0;
        let mut inline_bytes = 0usize;
        let mut collected = Vec::new();
        for (position, id) in html::preorder(&self.nodes, 0).enumerate() {
            if self.nodes[id].name() != "script" || self.in_template(id) {
                continue;
            }
            if scripting && self.in_noscript(id) {
                continue;
            }
            let Some(mut element) = self.script_element(id) else {
                continue;
            };
            element.position = position;
            if element.src.is_some() {
                external += 1;
                if external > MAX_EXTERNAL_SCRIPTS {
                    continue;
                }
            } else {
                inline += 1;
                inline_bytes = inline_bytes.saturating_add(element.text.len());
                if inline > MAX_INLINE_SCRIPTS || inline_bytes > MAX_INLINE_TOTAL_BYTES {
                    continue;
                }
            }
            collected.push(element);
        }
        collected
    }

    fn in_noscript(&self, id: NodeId) -> bool {
        let mut current = self.nodes[id].parent;
        while let Some(parent) = current {
            if self.nodes[parent].name() == "noscript" {
                return true;
            }
            current = self.nodes[parent].parent;
        }
        false
    }

    /// The scripts of the document as they would run, without any policy applied.
    #[cfg(test)]
    pub fn scripts(&self) -> Vec<PageScript> {
        self.script_elements(false)
            .into_iter()
            .map(|element| match (element.module, element.src) {
                (true, Some(input)) => PageScript::Module {
                    input,
                    inline: false,
                    key: None,
                },
                (true, None) => PageScript::Module {
                    input: element.text,
                    inline: true,
                    key: None,
                },
                (false, Some(src)) => PageScript::External {
                    src,
                    source: None,
                    resolved_url: None,
                },
                (false, None) => PageScript::Inline(element.text),
            })
            .collect()
    }

    /// The `<meta http-equiv="Content-Security-Policy">` policies of the document head with
    /// their positions in document order.
    pub fn meta_csp_policies(&self) -> Vec<(usize, String)> {
        html::preorder(&self.nodes, 0)
            .enumerate()
            .filter_map(|(position, id)| {
                let node = &self.nodes[id];
                if !is_meta_csp(node) || self.in_template(id) {
                    return None;
                }
                let in_head = node
                    .parent
                    .is_some_and(|parent| self.nodes[parent].name() == "head");
                in_head.then(|| Some((position, node.attribute("content")?.to_owned())))?
            })
            .collect()
    }

    /// Makes `<noscript>` fallback content visible. Used when scripting is off.
    pub fn show_noscript(&mut self) {
        for id in 0..self.nodes.len() {
            if self.nodes[id].name() != "noscript" || self.in_template(id) {
                continue;
            }
            if let Kind::Element { attributes, .. } = &mut self.nodes[id].kind {
                match attributes.iter_mut().find(|(name, _)| name == "style") {
                    Some((_, style)) => *style = format!("display: block; {style}"),
                    None => attributes.push(("style".into(), "display: block".into())),
                }
            }
        }
    }

    /// The `href` of the first `<base>` element that has one.
    pub fn base_href(&self) -> Option<&str> {
        html::preorder(&self.nodes, 0)
            .map(|id| &self.nodes[id])
            .filter(|node| node.name() == "base")
            .find_map(|node| node.attribute("href"))
    }

    /// Script elements created by script and inserted into the document since the last call.
    pub fn take_inserted_scripts(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.inserted_scripts)
    }

    /// Queues script elements of the just-inserted subtree that were made by
    /// `createElement`. Each runs at most once; HTML-parsed and fragment scripts never do.
    fn note_inserted_scripts(&mut self, root: NodeId) {
        if self.dynamic_scripts.is_empty() || !self.is_connected(root) {
            return;
        }
        let ready: Vec<NodeId> = html::preorder(&self.nodes, root)
            .filter(|id| self.dynamic_scripts.contains(id))
            .filter(|&id| {
                let node = &self.nodes[id];
                node.attribute("src").is_some() || !node.children.is_empty()
            })
            .collect();
        for id in ready {
            self.dynamic_scripts.remove(&id);
            self.inserted_scripts.push(id);
        }
    }

    pub fn external_stylesheets(&self) -> impl Iterator<Item = (NodeId, &str)> {
        html::preorder(&self.nodes, 0)
            .filter_map(|id| Some((id, self.stylesheet_href(id)?)))
            .take(MAX_EXTERNAL_STYLESHEETS)
    }

    pub fn stylesheet_href(&self, id: NodeId) -> Option<&str> {
        let node = self.node(id)?;
        if node.name() != "link"
            || node.attribute("disabled").is_some()
            || node.attribute("integrity").is_some()
            || !node.attribute("type").is_none_or(|value| {
                let value = value.trim();
                value.is_empty() || value.eq_ignore_ascii_case("text/css")
            })
            || !node.attribute("media").is_none_or(|value| {
                let value = value.trim();
                value.is_empty()
                    || value.eq_ignore_ascii_case("all")
                    || value.eq_ignore_ascii_case("screen")
            })
            || self.in_template(id)
        {
            return None;
        }
        let mut relations = node.attribute("rel")?.split_ascii_whitespace();
        if !relations
            .clone()
            .any(|rel| rel.eq_ignore_ascii_case("stylesheet"))
            || relations.any(|rel| rel.eq_ignore_ascii_case("alternate"))
        {
            return None;
        }
        let href = node.attribute("href")?.trim();
        (!href.is_empty() && href.len() <= 8192).then_some(href)
    }

    pub fn body(&self) -> Option<NodeId> {
        html::preorder(&self.nodes, 0).find(|&id| self.nodes[id].name() == "body")
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id)
    }

    pub fn by_id(&self, value: &str) -> Option<NodeId> {
        if value.is_empty() {
            return None;
        }
        html::preorder(&self.nodes, 0).find(|&id| self.nodes[id].attribute("id") == Some(value))
    }

    pub fn query_selector_all(&self, root: NodeId, selector: &str) -> Result<Vec<NodeId>, String> {
        self.node(root).ok_or("Invalid selector root")?;
        let selectors = selectors::list(selector).ok_or("Invalid or unsupported CSS selector")?;
        Ok(html::preorder(&self.nodes, root)
            .skip(1)
            .filter(|&id| {
                selectors
                    .iter()
                    .any(|selector| selector.matches(&self.nodes, id))
            })
            .collect())
    }

    pub fn text_content(&self, id: NodeId) -> Option<String> {
        let node = self.node(id)?;
        if matches!(node.kind, Kind::Root) {
            return None;
        }
        let mut text = String::new();
        for child in html::preorder(&self.nodes, id) {
            if let Kind::Text(part) = &self.nodes[child].kind {
                text.push_str(part);
            }
        }
        Some(text)
    }

    pub fn set_text_content(&mut self, id: NodeId, text: String) -> Result<(), String> {
        self.revision += 1;
        let node = self.node(id).ok_or("Invalid node")?;
        match node.kind {
            Kind::Root => Ok(()),
            Kind::Text(_) => {
                self.reserve(0, text.len())?;
                let old = self.character_data(id);
                self.nodes[id].kind = Kind::Text(text);
                self.record_character_data(id, old);
                Ok(())
            }
            Kind::Element { .. } => {
                let replacement = if text.is_empty() {
                    None
                } else {
                    Some(self.create_text(text)?)
                };
                let removed = std::mem::take(&mut self.nodes[id].children);
                for &child in &removed {
                    self.nodes[child].parent = None;
                }
                if let Some(child) = replacement {
                    self.nodes[child].parent = Some(id);
                    self.nodes[id].children.push(child);
                }
                self.record_child_list(id, replacement.as_slice(), &removed, None, None);
                Ok(())
            }
        }
    }

    pub fn create_element(&mut self, name: &str) -> Result<NodeId, String> {
        let name = valid_name(name)?;
        self.reserve(1, name.len())?;
        let script = name == "script";
        let id = self.add(Kind::Element {
            name,
            attributes: Vec::new(),
        });
        if script {
            self.dynamic_scripts.insert(id);
        }
        Ok(id)
    }

    pub fn create_text(&mut self, text: String) -> Result<NodeId, String> {
        self.reserve(1, text.len())?;
        Ok(self.add(Kind::Text(text)))
    }

    pub fn set_attribute(&mut self, id: NodeId, name: &str, value: String) -> Result<(), String> {
        self.revision += 1;
        let name = valid_name(name)?;
        if !matches!(
            self.node(id).map(|node| &node.kind),
            Some(Kind::Element { .. })
        ) {
            return Err("Node is not an element".into());
        }

        self.reserve(0, name.len().saturating_add(value.len()))?;
        let mut previous = None;
        if let Kind::Element { attributes, .. } = &mut self.nodes[id].kind {
            if let Some((_, old)) = attributes.iter_mut().find(|(key, _)| key == &name) {
                previous = Some(std::mem::replace(old, value));
            } else {
                attributes.push((name.clone(), value));
            }
        }
        if !name.starts_with('#') {
            self.record_attribute(id, &name, previous);
        }
        Ok(())
    }

    pub fn remove_attribute(&mut self, id: NodeId, name: &str) {
        self.revision += 1;
        let mut previous = None;
        if let Some(Node {
            kind: Kind::Element { attributes, .. },
            ..
        }) = self.nodes.get_mut(id)
        {
            previous = attributes
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.clone());
            attributes.retain(|(key, _)| !key.eq_ignore_ascii_case(name));
        }
        if previous.is_some() {
            self.record_attribute(id, &name.to_ascii_lowercase(), previous);
        }
    }

    pub fn insert_child(
        &mut self,
        parent: NodeId,
        child: NodeId,
        front: bool,
    ) -> Result<(), String> {
        let reference = if front {
            self.node(parent)
                .ok_or("Invalid parent node")?
                .children
                .first()
                .copied()
        } else {
            None
        };
        self.insert_before(parent, child, reference)
    }

    pub fn contains(&self, parent: NodeId, child: NodeId) -> bool {
        let mut current = self.node(child).map(|_| child);
        while let Some(id) = current {
            if id == parent {
                return true;
            }
            current = self.nodes[id].parent;
        }
        false
    }

    pub fn insert_before(
        &mut self,
        parent: NodeId,
        child: NodeId,
        reference: Option<NodeId>,
    ) -> Result<(), String> {
        let node = self.node(parent).ok_or("Invalid parent node")?;
        if !matches!(node.kind, Kind::Element { .. }) || child == 0 || self.node(child).is_none() {
            return Err("Invalid child insertion".into());
        }
        if self.nodes[child].name() == FRAGMENT {
            if self.contains(child, parent) {
                return Err("A node cannot contain itself".into());
            }
            for item in std::mem::take(&mut self.nodes[child].children) {
                self.nodes[item].parent = None;
                self.insert_before(parent, item, reference)?;
            }
            return Ok(());
        }
        if reference.is_some_and(|id| self.node(id).is_none_or(|node| node.parent != Some(parent)))
        {
            return Err("Reference node is not a child".into());
        }
        if self.contains(child, parent) {
            return Err("A node cannot contain itself".into());
        }
        self.check_depth(parent, &self.nodes, child)?;
        if reference == Some(child) {
            return Ok(());
        }
        self.remove(child);
        let index = reference.map_or(self.nodes[parent].children.len(), |id| {
            self.nodes[parent]
                .children
                .iter()
                .position(|&item| item == id)
                .expect("reference belongs to parent")
        });
        self.nodes[child].parent = Some(parent);
        self.nodes[parent].children.insert(index, child);
        self.note_inserted_scripts(child);
        self.revision += 1;
        if self.recording {
            let (previous, next) = self.neighbours(parent, child);
            self.record_child_list(parent, &[child], &[], previous, next);
        }
        Ok(())
    }

    pub fn remove_child(&mut self, parent: NodeId, child: NodeId) -> Result<(), String> {
        if self
            .node(child)
            .is_none_or(|node| node.parent != Some(parent))
        {
            return Err("Node is not a child".into());
        }
        self.remove(child);
        Ok(())
    }

    pub fn replace_child(
        &mut self,
        parent: NodeId,
        child: NodeId,
        old: NodeId,
    ) -> Result<(), String> {
        if self
            .node(old)
            .is_none_or(|node| node.parent != Some(parent))
        {
            return Err("Node is not a child".into());
        }
        self.insert_before(parent, child, Some(old))?;
        if child != old {
            self.remove(old);
        }
        Ok(())
    }

    pub fn remove(&mut self, child: NodeId) {
        self.revision += 1;
        if let Some(parent) = self
            .nodes
            .get_mut(child)
            .and_then(|node| node.parent.take())
        {
            let (previous, next) = self.neighbours(parent, child);
            self.nodes[parent].children.retain(|&id| id != child);
            self.record_child_list(parent, &[], &[child], previous, next);
        }
    }

    pub fn insert_adjacent_html(
        &mut self,
        element: NodeId,
        position: &str,
        contents: &str,
    ) -> Result<(), String> {
        let node = self.node(element).ok_or("Invalid element")?;
        if node.name().is_empty() {
            return Err("Node is not an element".into());
        }
        let (parent, index) = if position.eq_ignore_ascii_case("beforebegin")
            || position.eq_ignore_ascii_case("afterend")
        {
            let parent = node.parent.ok_or("Element has no parent")?;
            if matches!(self.nodes[parent].kind, Kind::Root) {
                return Err("Cannot insert adjacent HTML into a document".into());
            }
            let index = self.nodes[parent]
                .children
                .iter()
                .position(|&id| id == element)
                .expect("a parent contains each attached node");
            (
                parent,
                index + usize::from(position.eq_ignore_ascii_case("afterend")),
            )
        } else if position.eq_ignore_ascii_case("afterbegin") {
            (element, 0)
        } else if position.eq_ignore_ascii_case("beforeend") {
            (element, node.children.len())
        } else {
            return Err("Invalid adjacent HTML position".into());
        };
        self.insert_fragment(parent, index, contents)
    }

    pub fn replace_inner_html(&mut self, element: NodeId, contents: &str) -> Result<(), String> {
        let node = self.node(element).ok_or("Invalid element")?;
        if node.name().is_empty() {
            return Err("Node is not an element".into());
        }
        let old_len = node.children.len();
        self.insert_fragment(element, old_len, contents)?;
        let old: Vec<_> = self.nodes[element].children.drain(..old_len).collect();
        for &id in &old {
            self.nodes[id].parent = None;
        }
        self.record_child_list(element, &[], &old, None, None);
        Ok(())
    }

    fn insert_fragment(
        &mut self,
        parent: NodeId,
        index: usize,
        contents: &str,
    ) -> Result<(), String> {
        self.revision += 1;
        self.check_capacity(0, contents.len())?;
        let mut fragment = html::parse(contents)?;
        let roots = std::mem::take(&mut fragment[0].children);
        for &root in &roots {
            self.check_depth(parent, &fragment, root)?;
        }
        self.reserve(fragment.len() - 1, contents.len())?;

        let offset = self.nodes.len() - 1;
        self.nodes
            .extend(fragment.into_iter().skip(1).map(|mut node| {
                node.parent = node
                    .parent
                    .map(|id| if id == 0 { parent } else { offset + id });
                for child in &mut node.children {
                    *child += offset;
                }
                node
            }));
        let added: Vec<NodeId> = roots.into_iter().map(|id| offset + id).collect();
        self.nodes[parent]
            .children
            .splice(index..index, added.iter().copied());
        if self.recording {
            let previous = index.checked_sub(1).map(|i| self.nodes[parent].children[i]);
            let next = self.nodes[parent]
                .children
                .get(index + added.len())
                .copied();
            self.record_child_list(parent, &added, &[], previous, next);
        }
        Ok(())
    }

    fn check_depth(&self, parent: NodeId, tree: &[Node], root: NodeId) -> Result<(), String> {
        let mut depth = 1;
        let mut current = self.nodes[parent].parent;
        while let Some(ancestor) = current {
            depth += 1;
            current = self.nodes[ancestor].parent;
        }

        let mut pending = vec![(root, depth)];
        while let Some((id, depth)) = pending.pop() {
            if depth >= MAX_DEPTH {
                return Err("DOM nesting exceeds the renderer limit".into());
            }
            pending.extend(tree[id].children.iter().map(|&id| (id, depth + 1)));
        }
        Ok(())
    }

    fn check_capacity(&self, nodes: usize, bytes: usize) -> Result<(), String> {
        if nodes > MAX_NODES.saturating_sub(self.nodes.len())
            || bytes > MAX_DOM_BYTES.saturating_sub(self.retained_mutation_bytes)
        {
            return Err("DOM mutation exceeds the renderer limit".into());
        }
        Ok(())
    }

    pub(super) fn store_input_value(&mut self, id: NodeId, value: String) -> Result<(), String> {
        let old_length = self.input_values.get(&id).map_or(0, String::len);
        self.check_capacity(0, value.len().saturating_sub(old_length))?;
        self.retained_mutation_bytes = self.retained_mutation_bytes - old_length + value.len();
        self.input_values.insert(id, value);
        Ok(())
    }

    fn reserve(&mut self, nodes: usize, bytes: usize) -> Result<(), String> {
        self.check_capacity(nodes, bytes)?;
        self.retained_mutation_bytes += bytes;
        Ok(())
    }

    fn add(&mut self, kind: Kind) -> NodeId {
        let id = self.nodes.len();
        self.nodes.push(Node {
            kind,
            children: Vec::new(),
            parent: None,
        });
        id
    }
}

fn escape_text(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            c => out.push(c),
        }
    }
}

fn escape_attribute(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            c => out.push(c),
        }
    }
}

fn is_void_element(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn json_string(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

const MAX_MUTATION_RECORDS: usize = 20_000;

impl Document {
    /// Starts or stops keeping mutation records.
    pub fn record_mutations(&mut self, on: bool) {
        self.recording = on;
        if !on {
            self.mutation_log.clear();
        }
    }

    /// The records since the last call, as a JSON array, if there are any.
    pub fn take_mutations(&mut self) -> Option<String> {
        if self.mutation_log.is_empty() {
            return None;
        }
        let log = std::mem::take(&mut self.mutation_log);
        Some(format!("[{}]", log.join(",")))
    }

    fn neighbours(&self, parent: NodeId, child: NodeId) -> (Option<NodeId>, Option<NodeId>) {
        let children = &self.nodes[parent].children;
        match children.iter().position(|&id| id == child) {
            Some(at) => (
                at.checked_sub(1).map(|i| children[i]),
                children.get(at + 1).copied(),
            ),
            None => (None, None),
        }
    }

    fn record_attribute(&mut self, id: NodeId, name: &str, previous: Option<String>) {
        if !self.recording || self.mutation_log.len() >= MAX_MUTATION_RECORDS {
            return;
        }
        let mut out = format!("[\"attributes\",{id},");
        json_string(name, &mut out);
        out.push(',');
        match previous {
            Some(old) => json_string(&old, &mut out),
            None => out.push_str("null"),
        }
        out.push(']');
        self.mutation_log.push(out);
    }

    fn record_character_data(&mut self, id: NodeId, previous: Option<String>) {
        if !self.recording || self.mutation_log.len() >= MAX_MUTATION_RECORDS {
            return;
        }
        let mut out = format!("[\"characterData\",{id},");
        json_string(&previous.unwrap_or_default(), &mut out);
        out.push(']');
        self.mutation_log.push(out);
    }

    fn record_child_list(
        &mut self,
        target: NodeId,
        added: &[NodeId],
        removed: &[NodeId],
        previous: Option<NodeId>,
        next: Option<NodeId>,
    ) {
        if !self.recording
            || self.mutation_log.len() >= MAX_MUTATION_RECORDS
            || (added.is_empty() && removed.is_empty())
        {
            return;
        }
        let list = |ids: &[NodeId]| {
            ids.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(",")
        };
        self.mutation_log.push(format!(
            "[\"childList\",{target},[{}],[{}],{},{}]",
            list(added),
            list(removed),
            previous.map_or(-1, |id| id as i64),
            next.map_or(-1, |id| id as i64),
        ));
    }

    /// Creates a comment (`#comment`, text in its `data` attribute) or an empty fragment.
    pub fn create_special(&mut self, name: &'static str, data: String) -> Result<NodeId, String> {
        self.reserve(1, name.len() + data.len())?;
        let attributes = if name == COMMENT {
            vec![("#data".to_owned(), data)]
        } else {
            Vec::new()
        };
        Ok(self.add(Kind::Element {
            name: name.to_owned(),
            attributes,
        }))
    }

    pub fn head(&self) -> Option<NodeId> {
        html::preorder(&self.nodes, 0).find(|&id| self.nodes[id].name() == "head")
    }

    /// The `data` of a text node or comment.
    pub fn character_data(&self, id: NodeId) -> Option<String> {
        let node = self.nodes.get(id)?;
        match &node.kind {
            Kind::Text(text) => Some(text.clone()),
            Kind::Element { .. } if node.name() == COMMENT => {
                Some(node.attribute("#data").unwrap_or_default().to_owned())
            }
            _ => None,
        }
    }

    pub fn set_character_data(&mut self, id: NodeId, data: String) -> Result<(), String> {
        self.revision += 1;
        self.reserve(0, data.len())?;
        let old = self.character_data(id);
        match &mut self.nodes[id].kind {
            Kind::Text(text) => *text = data,
            Kind::Element { name, attributes } if name == COMMENT => {
                attributes.retain(|(key, _)| key != "#data");
                attributes.push(("#data".to_owned(), data));
            }
            _ => return Err("Node has no character data".into()),
        }
        self.record_character_data(id, old);
        Ok(())
    }

    /// `innerHTML` (children only) or `outerHTML` (the node too).
    pub fn serialize(&self, id: NodeId, outer: bool) -> String {
        let mut out = String::new();
        let mut budget = MAX_DOM_BYTES;
        if outer {
            self.serialize_node(id, &mut out, &mut budget, false);
        } else if let Some(node) = self.nodes.get(id) {
            let raw = matches!(node.name(), "script" | "style");
            for &child in &node.children {
                self.serialize_node(child, &mut out, &mut budget, raw);
            }
        }
        out
    }

    fn serialize_node(&self, id: NodeId, out: &mut String, budget: &mut usize, raw: bool) {
        if out.len() > *budget {
            return;
        }
        let node = &self.nodes[id];
        match &node.kind {
            Kind::Root => {
                for &child in &node.children {
                    self.serialize_node(child, out, budget, false);
                }
            }
            Kind::Text(text) => {
                if raw {
                    out.push_str(text);
                } else {
                    escape_text(text, out);
                }
            }
            Kind::Element { name, attributes } if name == COMMENT => {
                out.push_str("<!--");
                for (key, value) in attributes {
                    if key == "#data" {
                        out.push_str(value);
                    }
                }
                out.push_str("-->");
            }
            Kind::Element { name, .. } if name == FRAGMENT => {
                for &child in &node.children {
                    self.serialize_node(child, out, budget, false);
                }
            }
            Kind::Element { name, attributes } => {
                out.push('<');
                out.push_str(name);
                for (key, value) in attributes {
                    if key.starts_with('#') {
                        continue;
                    }
                    out.push(' ');
                    out.push_str(key);
                    out.push_str("=\"");
                    escape_attribute(value, out);
                    out.push('"');
                }
                out.push('>');
                if is_void_element(name) {
                    return;
                }
                let raw = matches!(name.as_str(), "script" | "style");
                for &child in &node.children {
                    self.serialize_node(child, out, budget, raw);
                }
                out.push_str("</");
                out.push_str(name);
                out.push('>');
            }
        }
    }

    /// Copies a node (and its subtree when `deep`) as a detached tree.
    pub fn clone_node(&mut self, id: NodeId, deep: bool) -> Result<NodeId, String> {
        let source = self.node(id).ok_or("Invalid node")?;
        if matches!(source.kind, Kind::Root) {
            return Err("A document cannot be cloned".into());
        }
        let kind = source.kind.clone();
        let children = if deep {
            source.children.clone()
        } else {
            Vec::new()
        };
        let weight = match &kind {
            Kind::Text(text) => text.len(),
            Kind::Element { name, attributes } => {
                name.len()
                    + attributes
                        .iter()
                        .map(|(key, value)| key.len() + value.len())
                        .sum::<usize>()
            }
            Kind::Root => 0,
        };
        self.reserve(1, weight)?;
        let copy = self.add(kind);
        if let Some(value) = self.input_values.get(&id).cloned() {
            self.store_input_value(copy, value)?;
        }
        for child in children {
            let duplicate = self.clone_node(child, true)?;
            self.nodes[duplicate].parent = Some(copy);
            self.nodes[copy].children.push(duplicate);
        }
        Ok(copy)
    }

    pub fn matches_selector(&self, id: NodeId, selector: &str) -> Result<bool, String> {
        let selectors = selectors::list(selector).ok_or("Invalid or unsupported CSS selector")?;
        Ok(self.nodes.get(id).is_some_and(|node| node.name() != "")
            && selectors
                .iter()
                .any(|selector| selector.matches(&self.nodes, id)))
    }

    pub fn closest(&self, id: NodeId, selector: &str) -> Result<Option<NodeId>, String> {
        let selectors = selectors::list(selector).ok_or("Invalid or unsupported CSS selector")?;
        let mut current = self.node(id).map(|_| id);
        while let Some(candidate) = current {
            if self.nodes[candidate].name() != ""
                && selectors
                    .iter()
                    .any(|selector| selector.matches(&self.nodes, candidate))
            {
                return Ok(Some(candidate));
            }
            current = self.nodes[candidate].parent;
        }
        Ok(None)
    }

    /// Parses `html` into a fresh detached fragment and returns it.
    pub fn parse_fragment(&mut self, contents: &str) -> Result<NodeId, String> {
        let fragment = self.create_special(FRAGMENT, String::new())?;
        self.insert_fragment(fragment, 0, contents)?;
        Ok(fragment)
    }

    pub fn set_outer_html(&mut self, id: NodeId, contents: &str) -> Result<(), String> {
        let parent = self
            .node(id)
            .and_then(|node| node.parent)
            .ok_or("Element has no parent")?;
        if matches!(self.nodes[parent].kind, Kind::Root) {
            return Err("Cannot replace the document element".into());
        }
        let index = self.nodes[parent]
            .children
            .iter()
            .position(|&child| child == id)
            .expect("a parent contains each attached node");
        self.insert_fragment(parent, index, contents)?;
        self.remove(id);
        Ok(())
    }

    pub fn is_connected(&self, id: NodeId) -> bool {
        let mut current = Some(id);
        while let Some(node) = current {
            if node == 0 {
                return true;
            }
            current = self.nodes.get(node).and_then(|n| n.parent);
        }
        false
    }

    pub fn root_of(&self, id: NodeId) -> NodeId {
        let mut current = id;
        while let Some(parent) = self.nodes.get(current).and_then(|n| n.parent) {
            current = parent;
        }
        current
    }

    pub fn attribute_names(&self, id: NodeId) -> Vec<String> {
        match self.nodes.get(id).map(|node| &node.kind) {
            Some(Kind::Element { attributes, .. }) => attributes
                .iter()
                .filter(|(key, _)| !key.starts_with('#'))
                .map(|(key, _)| key.clone())
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn elements_by_tag(&self, root: NodeId, tag: &str) -> Vec<NodeId> {
        let all = tag == "*";
        html::preorder(&self.nodes, root)
            .skip(1)
            .filter(|&id| {
                let name = self.nodes[id].name();
                !name.starts_with('#')
                    && (all || name.eq_ignore_ascii_case(tag))
                    && !name.is_empty()
            })
            .collect()
    }

    pub fn elements_by_class(&self, root: NodeId, classes: &str) -> Vec<NodeId> {
        let wanted: Vec<&str> = classes.split_ascii_whitespace().collect();
        if wanted.is_empty() {
            return Vec::new();
        }
        html::preorder(&self.nodes, root)
            .skip(1)
            .filter(|&id| {
                let have = self.nodes[id].attribute("class").unwrap_or("");
                !self.nodes[id].name().is_empty()
                    && wanted
                        .iter()
                        .all(|class| have.split_ascii_whitespace().any(|item| item == *class))
            })
            .collect()
    }
}

fn is_meta_csp(node: &Node) -> bool {
    node.name() == "meta"
        && node
            .attribute("http-equiv")
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("content-security-policy"))
}

fn policy_allows_stylesheets(policy: &str) -> bool {
    if policy.trim_ascii().is_empty()
        || policy
            .bytes()
            .any(|byte| !byte.is_ascii_whitespace() && !(b' '..=b'~').contains(&byte))
    {
        return false;
    }

    let mut style_element = None;
    let mut style = None;
    let mut default = None;
    let mut sandbox = None;
    for directive in policy.split(';') {
        let mut words = directive.split_ascii_whitespace();
        let Some(name) = words.next() else { continue };
        if !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return false;
        }
        let slot = match name.to_ascii_lowercase().as_str() {
            "style-src-elem" => &mut style_element,
            "style-src" => &mut style,
            "default-src" => &mut default,
            "sandbox" => &mut sandbox,
            _ => continue,
        };
        slot.get_or_insert(words);
    }

    if sandbox
        .is_some_and(|mut words| !words.any(|word| word.eq_ignore_ascii_case("allow-same-origin")))
    {
        return false;
    }

    style_element.or(style).or(default).is_none_or(|words| {
        let mut has_self = false;
        for word in words {
            let quoted = word
                .strip_prefix('\'')
                .and_then(|word| word.strip_suffix('\''));
            if word.contains('"') || quoted.unwrap_or(word).contains('\'') {
                return false;
            }
            has_self |= word.eq_ignore_ascii_case("'self'");
        }
        has_self
    })
}

fn valid_name(name: &str) -> Result<String, String> {
    if !name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'-' | b'_'))
    {
        return Err("Invalid HTML name".into());
    }
    Ok(name.to_ascii_lowercase())
}

fn is_classic_script(value: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();
    matches!(
        value.as_str(),
        "" | "text/javascript"
            | "application/javascript"
            | "text/ecmascript"
            | "application/ecmascript"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_identity_survives_moves_and_text_replacement() {
        let mut doc =
            Document::parse(b"<body><main id='target'><p id='old'>old</p></main></body>").unwrap();
        let target = doc.by_id("target").unwrap();
        let old = doc.by_id("old").unwrap();
        let replacement = doc.create_element("section").unwrap();
        doc.set_attribute(replacement, "ID", "new".into()).unwrap();
        doc.insert_child(target, replacement, false).unwrap();
        doc.insert_child(replacement, old, false).unwrap();
        assert_eq!(
            doc.query_selector_all(0, "#target > section #old").unwrap(),
            vec![old]
        );
        assert!(doc.insert_child(old, target, false).is_err());
        assert_eq!(doc.text_content(old).as_deref(), Some("old"));
        doc.set_text_content(replacement, "Changed".into()).unwrap();
        assert_eq!(doc.text_content(target).as_deref(), Some("Changed"));
        assert!(doc.by_id("old").is_none());
        assert_eq!(doc.text_content(old).as_deref(), Some("old"));
        doc.remove_attribute(replacement, "ID");
        assert!(doc.by_id("new").is_none());
    }

    #[test]
    fn child_operations_preserve_identity_order_and_tree_on_errors() {
        let mut doc = Document::parse(b"<body><div id='p'><i id='a'></i><i id='b'></i><i id='c'></i></div><div id='other'></div></body>").unwrap();
        let p = doc.by_id("p").unwrap();
        let a = doc.by_id("a").unwrap();
        let b = doc.by_id("b").unwrap();
        let c = doc.by_id("c").unwrap();
        let other = doc.by_id("other").unwrap();
        doc.insert_before(p, c, Some(a)).unwrap();
        assert_eq!(doc.node(p).unwrap().children, vec![c, a, b]);
        doc.insert_before(p, a, Some(a)).unwrap();
        doc.replace_child(p, b, c).unwrap();
        assert_eq!(doc.node(p).unwrap().children, vec![b, a]);
        assert_eq!(doc.node(c).unwrap().parent, None);
        assert!(doc.contains(p, b));
        assert!(doc.contains(p, p));
        assert!(!doc.contains(p, c));
        assert!(doc.insert_before(p, other, Some(c)).is_err());
        assert!(doc.replace_child(p, p, a).is_err());
        assert!(doc.remove_child(p, c).is_err());
        assert_eq!(doc.node(p).unwrap().children, vec![b, a]);
        doc.remove_child(p, b).unwrap();
        assert_eq!(doc.node(b).unwrap().parent, None);
        doc.insert_before(other, b, None).unwrap();
        assert_eq!(doc.node(b).unwrap().parent, Some(other));
    }

    #[test]
    fn fragments_attach_in_order_and_scripts_obey_basic_type() {
        let mut doc = Document::parse(
            br#"
            <body><p id="position">Initial</p><script>1</script>
            <script src="x.js">ignored</script><script type="application/json">{"a":1}</script>
            <script type="application/javascript">2</script></body>
        "#,
        )
        .unwrap();
        let node = doc.by_id("position").unwrap();
        let body = doc.body().unwrap();
        doc.insert_adjacent_html(
            node,
            "afterend",
            "<a href='/somewhere'>Link</a><strong>Bold</strong>",
        )
        .unwrap();
        let nodes = doc
            .query_selector_all(body, "#position + a, a + strong")
            .unwrap();
        assert_eq!(nodes.len(), 2);
        assert_eq!(
            doc.node(nodes[0]).unwrap().attribute("href"),
            Some("/somewhere")
        );
        assert_eq!(doc.text_content(nodes[1]).as_deref(), Some("Bold"));
        let scripts = doc.scripts();
        assert!(
            matches!(&scripts[..], [PageScript::Inline(a), PageScript::External{src, ..},
            PageScript::Inline(b)] if a == "1" && src == "x.js" && b == "2")
        );
    }

    #[test]
    fn adjacent_html_cannot_insert_siblings_of_document_element() {
        let mut doc = Document::parse(b"<html><body></body></html>").unwrap();
        let html = doc.query_selector_all(0, "html").unwrap()[0];
        let children = doc.node(0).unwrap().children.clone();
        assert!(doc
            .insert_adjacent_html(html, "beforebegin", "<p>no</p>")
            .is_err());
        assert!(doc
            .insert_adjacent_html(html, "afterend", "<p>no</p>")
            .is_err());
        assert_eq!(doc.node(0).unwrap().children, children);
    }
}
