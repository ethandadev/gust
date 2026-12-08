use super::html::{self, Kind, Node, MAX_DEPTH, MAX_NODES};
use super::selectors;

const MAX_DOM_BYTES: usize = 8 * 1024 * 1024;
const MAX_SCRIPTS: usize = 64;

pub type NodeId = usize;

pub enum PageScript {
    Inline(String),
    External { src: String, source: Option<String> },
}

pub struct Document {
    pub(super) nodes: Vec<Node>,
    retained_mutation_bytes: usize,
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
        })
    }

    pub fn has_meta_csp(&self) -> bool {
        html::preorder(&self.nodes, 0).any(|id| {
            let node = &self.nodes[id];
            node.name() == "meta"
                && node.attribute("http-equiv").is_some_and(|value| {
                    value.trim().eq_ignore_ascii_case("content-security-policy")
                })
        })
    }

    fn in_template(&self, id: NodeId) -> bool {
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

    pub fn scripts(&self) -> Vec<PageScript> {
        html::preorder(&self.nodes, 0)
            .filter(|&id| {
                let node = &self.nodes[id];
                node.name() == "script"
                    && node.attribute("type").is_none_or(is_classic_script)
                    && !self.in_template(id)
            })
            .take(MAX_SCRIPTS)
            .filter_map(|id| {
                let node = &self.nodes[id];
                if let Some(src) = node.attribute("src") {
                    // Initial classic dependencies are loaded in document order.
                    if src.is_empty()
                        || src.len() > 8192
                        || ["defer", "async", "integrity"]
                            .iter()
                            .any(|attr| node.attribute(attr).is_some())
                    {
                        return None;
                    }
                    Some(PageScript::External {
                        src: src.to_owned(),
                        source: None,
                    })
                } else {
                    self.text_content(node.children.first().copied()?)
                        .map(PageScript::Inline)
                }
            })
            .collect()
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
        let node = self.node(id).ok_or("Invalid node")?;
        match node.kind {
            Kind::Root => Ok(()),
            Kind::Text(_) => {
                self.reserve(0, text.len())?;
                self.nodes[id].kind = Kind::Text(text);
                Ok(())
            }
            Kind::Element { .. } => {
                let replacement = if text.is_empty() {
                    None
                } else {
                    Some(self.create_text(text)?)
                };
                for child in std::mem::take(&mut self.nodes[id].children) {
                    self.nodes[child].parent = None;
                }
                if let Some(child) = replacement {
                    self.nodes[child].parent = Some(id);
                    self.nodes[id].children.push(child);
                }
                Ok(())
            }
        }
    }

    pub fn create_element(&mut self, name: &str) -> Result<NodeId, String> {
        let name = valid_name(name)?;
        self.reserve(1, name.len())?;
        Ok(self.add(Kind::Element {
            name,
            attributes: Vec::new(),
        }))
    }

    pub fn create_text(&mut self, text: String) -> Result<NodeId, String> {
        self.reserve(1, text.len())?;
        Ok(self.add(Kind::Text(text)))
    }

    pub fn set_attribute(&mut self, id: NodeId, name: &str, value: String) -> Result<(), String> {
        let name = valid_name(name)?;
        if !matches!(
            self.node(id).map(|node| &node.kind),
            Some(Kind::Element { .. })
        ) {
            return Err("Node is not an element".into());
        }

        self.reserve(0, name.len().saturating_add(value.len()))?;
        if let Kind::Element { attributes, .. } = &mut self.nodes[id].kind {
            if let Some((_, old)) = attributes.iter_mut().find(|(key, _)| key == &name) {
                *old = value;
            } else {
                attributes.push((name, value));
            }
        }
        Ok(())
    }

    pub fn remove_attribute(&mut self, id: NodeId, name: &str) {
        if let Some(Node {
            kind: Kind::Element { attributes, .. },
            ..
        }) = self.nodes.get_mut(id)
        {
            attributes.retain(|(key, _)| !key.eq_ignore_ascii_case(name));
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
        if let Some(parent) = self
            .nodes
            .get_mut(child)
            .and_then(|node| node.parent.take())
        {
            self.nodes[parent].children.retain(|&id| id != child);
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

    fn insert_fragment(
        &mut self,
        parent: NodeId,
        index: usize,
        contents: &str,
    ) -> Result<(), String> {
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
        self.nodes[parent]
            .children
            .splice(index..index, roots.into_iter().map(|id| offset + id));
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
