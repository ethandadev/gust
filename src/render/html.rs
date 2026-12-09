pub(super) const MAX_NODES: usize = 100_000;
pub(super) const MAX_DEPTH: usize = 128;

#[derive(Debug, Clone)]
pub enum Kind {
    Root,
    Element {
        name: String,
        attributes: Vec<(String, String)>,
    },
    Text(String),
}

#[derive(Debug, Clone)]
pub struct Node {
    pub kind: Kind,
    pub children: Vec<usize>,
    pub parent: Option<usize>,
}

impl Node {
    pub fn name(&self) -> &str {
        match &self.kind {
            Kind::Element { name, .. } => name,
            _ => "",
        }
    }

    pub fn attribute(&self, key: &str) -> Option<&str> {
        let Kind::Element { attributes, .. } = &self.kind else {
            return None;
        };
        attributes
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    pub fn attribute_ignore_ascii_case(&self, key: &str) -> Option<&str> {
        let Kind::Element { attributes, .. } = &self.kind else {
            return None;
        };
        attributes
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, value)| value.as_str())
    }
}

pub fn preorder(nodes: &[Node], start: usize) -> impl Iterator<Item = usize> + '_ {
    let mut stack = vec![start];
    std::iter::from_fn(move || {
        let index = stack.pop()?;
        stack.extend(nodes[index].children.iter().rev().copied());
        Some(index)
    })
}

pub fn parse(mut input: &str) -> Result<Vec<Node>, String> {
    let mut nodes = vec![Node {
        kind: Kind::Root,
        children: Vec::new(),
        parent: None,
    }];
    let mut open = vec![0];
    while !input.is_empty() {
        if let Some(comment) = input.strip_prefix("<!--") {
            input = comment.find("-->").map_or("", |end| &comment[end + 3..]);
        } else if input.starts_with("<!") || input.starts_with("<?") {
            input = input.find('>').map_or("", |end| &input[end + 1..]);
        } else if let Some(rest) = input.strip_prefix("</") {
            let (name, _) = read_name(rest);
            if !name.is_empty() {
                if let Some(index) = open
                    .iter()
                    .rposition(|&id| nodes[id].name().eq_ignore_ascii_case(name))
                {
                    open.truncate(index);
                }
                input = rest.find('>').map_or("", |end| &rest[end + 1..]);
            } else {
                push_text(&mut nodes, *open.last().unwrap(), "<")?;
                input = &input[1..];
            }
        } else if input.as_bytes()[0] == b'<'
            && input.as_bytes().get(1).is_some_and(u8::is_ascii_alphabetic)
        {
            let (raw, rest) = read_name(&input[1..]);
            let name = raw.to_ascii_lowercase();
            let (attributes, rest, self_closing) = read_attributes(rest);
            input = rest;
            autoclose(&name, &nodes, &mut open);
            let parent = *open.last().unwrap();
            let raw_text = matches!(name.as_str(), "style" | "script" | "title" | "textarea");
            let void = is_void(&name)
                || self_closing
                    && (name == "svg" || open.iter().any(|&id| nodes[id].name() == "svg"));
            let id = push_node(&mut nodes, parent, Kind::Element { name, attributes })?;
            if raw_text {
                let tag = nodes[id].name();
                let (contents, rest) = raw_contents(input, tag);
                if matches!(tag, "style" | "script") {
                    push_node(&mut nodes, id, Kind::Text(contents.to_owned()))?;
                } else {
                    push_text(&mut nodes, id, contents)?;
                }
                input = rest;
            } else if !void {
                if open.len() == MAX_DEPTH {
                    return Err("HTML nesting exceeds the renderer limit".into());
                }
                open.push(id);
            }
        } else {
            let search_start = usize::from(input.starts_with('<'));
            let end = input[search_start..]
                .find('<')
                .map_or(input.len(), |n| n + search_start);
            push_text(&mut nodes, *open.last().unwrap(), &input[..end])?;
            input = &input[end..];
        }
    }
    Ok(nodes)
}

fn autoclose(name: &str, nodes: &[Node], open: &mut Vec<usize>) {
    if matches!(
        name,
        "p" | "div" | "main" | "section" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol"
    ) {
        if let Some(pos) = open.iter().rposition(|&id| nodes[id].name() == "p") {
            open.truncate(pos);
        }
    }
    if name == "li" {
        for (pos, &id) in open.iter().enumerate().rev() {
            match nodes[id].name() {
                "li" => {
                    open.truncate(pos);
                    break;
                }
                "ul" | "ol" => break,
                _ => {}
            }
        }
    }
}

fn push_text(nodes: &mut Vec<Node>, parent: usize, text: &str) -> Result<(), String> {
    if !text.is_empty() {
        push_node(nodes, parent, Kind::Text(decode_entities(text)))?;
    }
    Ok(())
}

fn push_node(nodes: &mut Vec<Node>, parent: usize, kind: Kind) -> Result<usize, String> {
    let id = nodes.len();
    if id == MAX_NODES {
        return Err("HTML exceeds the renderer node limit".into());
    }
    nodes.push(Node {
        kind,
        children: Vec::new(),
        parent: Some(parent),
    });
    nodes[parent].children.push(id);
    Ok(id)
}

fn read_name(input: &str) -> (&str, &str) {
    let end = input
        .as_bytes()
        .iter()
        .position(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'-' | b':' | b'_')))
        .unwrap_or(input.len());
    input.split_at(end)
}

fn read_attributes(mut input: &str) -> (Vec<(String, String)>, &str, bool) {
    let mut attributes = Vec::new();
    loop {
        input = input.trim_start_matches(html_space);
        if let Some(rest) = input.strip_prefix('>') {
            return (attributes, rest, false);
        }
        if let Some(rest) = input.strip_prefix("/>") {
            return (attributes, rest, true);
        }
        let Some(first) = input.chars().next() else {
            return (attributes, input, false);
        };
        let end = input
            .find(|c| html_space(c) || matches!(c, '=' | '>' | '/'))
            .unwrap_or(input.len());
        if end == 0 {
            input = &input[first.len_utf8()..];
            continue;
        }
        let name = input[..end].to_ascii_lowercase();
        input = input[end..].trim_start_matches(html_space);
        let value = if let Some(rest) = input.strip_prefix('=') {
            input = rest.trim_start_matches(html_space);
            let quote = input.chars().next().filter(|c| matches!(c, '\'' | '"'));
            let raw = if let Some(quote) = quote {
                input = &input[1..];
                let end = input.find(quote).unwrap_or(input.len());
                let raw = &input[..end];
                input = input.get(end + 1..).unwrap_or("");
                raw
            } else {
                let end = input
                    .find(|c| html_space(c) || c == '>')
                    .unwrap_or(input.len());
                let raw = &input[..end];
                input = &input[end..];
                raw
            };
            decode_entities(raw)
        } else {
            String::new()
        };
        if !attributes.iter().any(|(key, _)| key == &name) {
            attributes.push((name, value));
        }
    }
}

fn raw_contents<'a>(input: &'a str, tag: &str) -> (&'a str, &'a str) {
    for (index, _) in input.match_indices("</") {
        let (candidate, tail) = read_name(&input[index + 2..]);
        if candidate.eq_ignore_ascii_case(tag)
            && tail.starts_with(|c| c == '>' || c == '/' || html_space(c))
        {
            let rest = tail.find('>').map_or("", |end| &tail[end + 1..]);
            return (&input[..index], rest);
        }
    }
    (input, "")
}

fn is_void(name: &str) -> bool {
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

pub fn html_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{000C}')
}

fn decode_entities(mut input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    while let Some(start) = input.find('&') {
        result.push_str(&input[..start]);
        input = &input[start + 1..];
        let limit = input
            .as_bytes()
            .iter()
            .take(32)
            .position(|b| !b.is_ascii_alphanumeric() && !matches!(b, b'#'))
            .unwrap_or(0);
        if limit != 0 && input.as_bytes().get(limit) == Some(&b';') {
            let name = &input[..limit];
            let character = match name {
                "amp" | "AMP" => Some('&'),
                "lt" | "LT" => Some('<'),
                "gt" | "GT" => Some('>'),
                "quot" | "QUOT" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{00A0}'),
                "copy" => Some('©'),
                "hellip" => Some('…'),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                _ => numeric_entity(name),
            };
            if let Some(character) = character {
                result.push(character);
                input = &input[limit + 1..];
                continue;
            }
        }
        result.push('&');
    }
    result.push_str(input);
    result
}

fn numeric_entity(name: &str) -> Option<char> {
    let digits = name.strip_prefix('#')?;
    let (digits, radix) = match digits.strip_prefix(['x', 'X']) {
        Some(hex) => (hex, 16),
        None => (digits, 10),
    };
    let value = u32::from_str_radix(digits, radix).ok()?;
    Some(
        char::from_u32(value)
            .filter(|&c| c != '\0')
            .unwrap_or('\u{FFFD}'),
    )
}
