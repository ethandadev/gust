use super::html::{html_space, Kind, Node};
use std::cell::RefCell;
use std::collections::HashMap;

const MAX_SELECTOR_BYTES: usize = 4096;
const MAX_COMPOUNDS: usize = 24;

#[derive(Clone, Copy)]
enum Relation {
    Ancestor,
    Parent,
    Previous,
    Sibling,
}

struct Compound<'a> {
    tag: Option<&'a str>,
    tests: Vec<Test<'a>>,
}

enum Test<'a> {
    Id(&'a str),
    Class(&'a str),
    Attribute(&'a str, Option<(AttributeOp, &'a str, bool)>),
    Root,
    Empty,
    First,
    Last,
    NthChild(i64, i64, bool),
    NthOfType(i64, i64, bool),
    FirstOfType,
    LastOfType,
    OnlyChild,
    OnlyOfType,
    Not(Vec<Selector<'a>>),
    Is(Vec<Selector<'a>>),
    Checked,
    Disabled,
    Enabled,
    Required,
    Optional,
    Focus,
    PlaceholderShown,
    /// State that needs user interaction (`:hover`, `:active`, `:visited`).
    Never,
    Link,
}

/// Generated or styled parts of an element that a selector can target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pseudo {
    Before,
    After,
    Placeholder,
    Marker,
    Selection,
}

#[derive(Clone, Copy)]
enum AttributeOp {
    Exact,
    Includes,
    Dash,
    Prefix,
    Suffix,
    Substring,
}

#[derive(Clone, Copy, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct Specificity(u16, u16, u16);

pub struct Selector<'a> {
    compounds: Vec<Compound<'a>>,
    relations: Vec<Relation>,
    pub specificity: Specificity,
    pub pseudo: Option<Pseudo>,
}

/// Position of an element among its siblings, for parents with many children. Answering
/// `:nth-child`, `:last-child` or `+` by scanning the parent's children makes a list of n
/// items cost O(n^2) to style.
#[derive(Clone, Copy, Default)]
struct SiblingInfo {
    /// Index into the parent's `children`.
    child_pos: u32,
    /// Zero for nodes whose parent is small: use the direct scan.
    elem_total: u32,
    elem_pos: u32,
    type_pos: u32,
    type_total: u32,
}

struct SiblingCache {
    nodes: *const Node,
    len: usize,
    info: Vec<SiblingInfo>,
}

thread_local! {
    static SIBLINGS: RefCell<Option<SiblingCache>> = const { RefCell::new(None) };
}

/// Parents with at most this many children are scanned directly.
const SIBLING_CACHE_MIN: usize = 24;

/// Restores the previous cache when dropped.
pub struct SiblingGuard(Option<Option<SiblingCache>>);

impl Drop for SiblingGuard {
    fn drop(&mut self) {
        if let Some(previous) = self.0.take() {
            SIBLINGS.with(|cell| *cell.borrow_mut() = previous);
        }
    }
}

/// Precomputes sibling positions for large child lists while the guard lives. `nodes` must not
/// change meanwhile (the cache is ignored for any other slice).
pub fn sibling_cache(nodes: &[Node]) -> SiblingGuard {
    let mut info = vec![SiblingInfo::default(); nodes.len()];
    let mut any = false;
    for parent in nodes {
        if parent.children.len() <= SIBLING_CACHE_MIN {
            continue;
        }
        any = true;
        let mut elements = 0u32;
        let mut types: HashMap<&str, u32> = HashMap::new();
        for (position, &child) in parent.children.iter().enumerate() {
            let name = nodes[child].name();
            info[child].child_pos = position as u32;
            if name.is_empty() {
                continue;
            }
            info[child].elem_pos = elements;
            elements += 1;
            let seen = types.entry(name).or_insert(0);
            info[child].type_pos = *seen;
            *seen += 1;
        }
        for &child in &parent.children {
            let name = nodes[child].name();
            if name.is_empty() {
                continue;
            }
            info[child].elem_total = elements;
            info[child].type_total = types[name];
        }
    }
    if !any {
        return SiblingGuard(None);
    }
    let previous = SIBLINGS.with(|cell| {
        cell.replace(Some(SiblingCache {
            nodes: nodes.as_ptr(),
            len: nodes.len(),
            info,
        }))
    });
    SiblingGuard(Some(previous))
}

fn sibling_info(nodes: &[Node], index: usize) -> Option<SiblingInfo> {
    SIBLINGS.with(|cell| {
        let cache = cell.borrow();
        let cache = cache.as_ref()?;
        if cache.nodes != nodes.as_ptr() || cache.len != nodes.len() {
            return None;
        }
        cache.info.get(index).copied().filter(|i| i.elem_total != 0)
    })
}

pub fn list(mut input: &str) -> Option<Vec<Selector<'_>>> {
    if input.len() > MAX_SELECTOR_BYTES {
        return None;
    }
    let mut result = Vec::new();
    loop {
        let parsed = selector(&mut input)?;
        result.push(parsed);
        if input.is_empty() {
            return Some(result);
        }
        input = input.strip_prefix(',')?;
    }
}

fn selector<'a>(input: &mut &'a str) -> Option<Selector<'a>> {
    *input = input.trim_start_matches(html_space);
    let mut specificity = Specificity::default();
    let mut pseudo = None;
    let mut compounds = vec![compound(input, &mut specificity, &mut pseudo)?];
    let mut relations = Vec::new();
    loop {
        let rest = input.trim_start_matches(html_space);
        let had_space = rest.len() != input.len();
        *input = rest;
        if input.is_empty() || input.starts_with(',') {
            break;
        }
        let relation = match input.as_bytes()[0] {
            b'>' => Relation::Parent,
            b'+' => Relation::Previous,
            b'~' => Relation::Sibling,
            _ if had_space => Relation::Ancestor,
            _ => return None,
        };
        if !matches!(relation, Relation::Ancestor) {
            *input = input[1..].trim_start_matches(html_space);
        }
        if compounds.len() == MAX_COMPOUNDS || pseudo.is_some() {
            return None;
        }
        relations.push(relation);
        compounds.push(compound(input, &mut specificity, &mut pseudo)?);
    }
    Some(Selector {
        compounds,
        relations,
        specificity,
        pseudo,
    })
}

fn compound<'a>(
    input: &mut &'a str,
    specificity: &mut Specificity,
    pseudo: &mut Option<Pseudo>,
) -> Option<Compound<'a>> {
    let start = input.len();
    let tag = if let Some(rest) = input.strip_prefix('*') {
        *input = rest;
        None
    } else if let Some(tag) = ident(input) {
        specificity.2 += 1;
        Some(tag)
    } else {
        None
    };

    let mut tests = Vec::new();
    while let Some(prefix) = input.as_bytes().first().copied() {
        let test = match prefix {
            b'#' | b'.' => {
                *input = &input[1..];
                let value = ident(input)?;
                if prefix == b'#' {
                    specificity.0 += 1;
                    Test::Id(value)
                } else {
                    specificity.1 += 1;
                    Test::Class(value)
                }
            }
            b'[' => {
                *input = input[1..].trim_start_matches(html_space);
                let name = ident(input)?;
                *input = input.trim_start_matches(html_space);
                let op = [
                    ("~=", AttributeOp::Includes),
                    ("|=", AttributeOp::Dash),
                    ("^=", AttributeOp::Prefix),
                    ("$=", AttributeOp::Suffix),
                    ("*=", AttributeOp::Substring),
                    ("=", AttributeOp::Exact),
                ]
                .into_iter()
                .find_map(|(prefix, op)| input.strip_prefix(prefix).map(|rest| (rest, op)));
                let value = if let Some((rest, op)) = op {
                    *input = rest.trim_start_matches(html_space);
                    let value = attribute_value(input)?;
                    *input = input.trim_start_matches(html_space);
                    let insensitive = if input.starts_with('i') || input.starts_with('I') {
                        *input = &input[1..];
                        true
                    } else if input.starts_with('s') || input.starts_with('S') {
                        *input = &input[1..];
                        false
                    } else {
                        false
                    };
                    Some((op, value, insensitive))
                } else {
                    None
                };
                *input = input.trim_start_matches(html_space).strip_prefix(']')?;
                specificity.1 += 1;
                Test::Attribute(name, value)
            }
            b':' => {
                *input = &input[1..];
                let element = input.starts_with(':');
                if element {
                    *input = &input[1..];
                }
                let name = ident(input)?;
                if element || matches!(name, "before" | "after") {
                    // Pseudo-elements end the selector and count as a type selector.
                    *pseudo = Some(match name {
                        "before" => Pseudo::Before,
                        "after" => Pseudo::After,
                        "placeholder" => Pseudo::Placeholder,
                        "marker" => Pseudo::Marker,
                        "selection" => Pseudo::Selection,
                        _ => return None,
                    });
                    specificity.2 += 1;
                    break;
                }
                specificity.1 += 1;
                match name {
                    "root" => Test::Root,
                    "empty" => Test::Empty,
                    "first-child" => Test::First,
                    "last-child" => Test::Last,
                    "only-child" => Test::OnlyChild,
                    "first-of-type" => Test::FirstOfType,
                    "last-of-type" => Test::LastOfType,
                    "only-of-type" => Test::OnlyOfType,
                    "nth-child" => {
                        let (a, b) = nth_expression(input)?;
                        Test::NthChild(a, b, false)
                    }
                    "nth-last-child" => {
                        let (a, b) = nth_expression(input)?;
                        Test::NthChild(a, b, true)
                    }
                    "nth-of-type" => {
                        let (a, b) = nth_expression(input)?;
                        Test::NthOfType(a, b, false)
                    }
                    "nth-last-of-type" => {
                        let (a, b) = nth_expression(input)?;
                        Test::NthOfType(a, b, true)
                    }
                    "not" | "is" | "where" | "matches" | "-webkit-any" => {
                        let tail = input.strip_prefix('(')?;
                        let end = matching_paren(tail)?;
                        let inner_list = list(tail[..end].trim())?;
                        *input = &tail[end + 1..];
                        let inner = inner_list
                            .iter()
                            .map(|s| s.specificity)
                            .max()
                            .unwrap_or_default();
                        specificity.1 -= 1;
                        if name != "where" {
                            specificity.0 += inner.0;
                            specificity.1 += inner.1;
                            specificity.2 += inner.2;
                        }
                        if name == "not" {
                            Test::Not(inner_list)
                        } else {
                            Test::Is(inner_list)
                        }
                    }
                    "link" | "any-link" => Test::Link,
                    "checked" => Test::Checked,
                    "disabled" => Test::Disabled,
                    "enabled" => Test::Enabled,
                    "required" => Test::Required,
                    "optional" => Test::Optional,
                    "focus" | "focus-visible" | "focus-within" => Test::Focus,
                    "placeholder-shown" => Test::PlaceholderShown,
                    "hover" | "active" | "visited" | "target" => Test::Never,
                    _ => return None,
                }
            }
            _ => break,
        };
        tests.push(test);
    }

    (input.len() < start).then_some(Compound { tag, tests })
}

// Parse the common An+B form, including odd and even. CSS comments, escapes,
// and the Selectors Level 4 `of <selector-list>` extension are not supported.
fn nth_expression(input: &mut &str) -> Option<(i64, i64)> {
    let tail = input.strip_prefix('(')?;
    let end = tail.find(')')?;
    let expression = tail[..end].trim_matches(html_space);
    *input = &tail[end + 1..];
    if expression.eq_ignore_ascii_case("odd") {
        return Some((2, 1));
    }
    if expression.eq_ignore_ascii_case("even") {
        return Some((2, 0));
    }
    if let Some(n) = expression.find(['n', 'N']) {
        let coefficient = &expression[..n];
        let a = match coefficient {
            "" | "+" => 1,
            "-" => -1,
            value => value.parse().ok()?,
        };
        let rest = expression[n + 1..].trim_matches(html_space);
        let b = if rest.is_empty() {
            0
        } else {
            let sign = rest.as_bytes()[0];
            if sign != b'+' && sign != b'-' {
                return None;
            }
            let digits = rest[1..].trim_start_matches(html_space);
            if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let magnitude: i64 = digits.parse().ok()?;
            if sign == b'-' {
                -magnitude
            } else {
                magnitude
            }
        };
        Some((a, b))
    } else {
        Some((0, expression.parse().ok()?))
    }
}

fn matching_paren(input: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (index, byte) in input.bytes().enumerate() {
        match byte {
            b'(' => depth += 1,
            b')' if depth == 0 => return Some(index),
            b')' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn ident<'a>(input: &mut &'a str) -> Option<&'a str> {
    let mut chars = input.char_indices();
    let (_, first) = chars.next()?;
    if !(first.is_ascii_alphabetic() || !first.is_ascii() || matches!(first, '-' | '_')) {
        return None;
    }
    let end = chars
        .find(|&(_, ch)| !(ch.is_alphanumeric() || !ch.is_ascii() || matches!(ch, '-' | '_')))
        .map_or(input.len(), |(index, _)| index);
    let value = &input[..end];
    *input = &input[end..];
    Some(value)
}

fn attribute_value<'a>(input: &mut &'a str) -> Option<&'a str> {
    let quote = input.chars().next()?;
    if !matches!(quote, '\'' | '"') {
        return ident(input);
    }
    let tail = &input[1..];
    let end = tail.find(quote)?;
    let value = &tail[..end];
    if value.contains('\\') {
        return None;
    }
    *input = &tail[end + 1..];
    Some(value)
}

/// What a selector's rightmost compound requires of an element, for indexing rules.
pub enum Key<'a> {
    Id(&'a str),
    Class(&'a str),
    /// Lower-cased tag name.
    Tag(String),
    Any,
}

impl<'a> Selector<'a> {
    /// A condition every matching element satisfies, as cheap to look up as possible.
    pub fn key(&self) -> Key<'a> {
        let last = &self.compounds[self.compounds.len() - 1];
        let mut class = None;
        for test in &last.tests {
            match test {
                Test::Id(id) => return Key::Id(id),
                Test::Class(name) if class.is_none() => class = Some(*name),
                _ => {}
            }
        }
        if let Some(name) = class {
            return Key::Class(name);
        }
        match last.tag {
            Some(tag) => Key::Tag(tag.to_ascii_lowercase()),
            None => Key::Any,
        }
    }
}

impl Selector<'_> {
    pub fn matches(&self, nodes: &[Node], index: usize) -> bool {
        let mut budget = 8_192;
        self.matches_at(nodes, index, self.compounds.len() - 1, &mut budget)
    }

    fn matches_at(&self, nodes: &[Node], index: usize, step: usize, budget: &mut usize) -> bool {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        if !self.compounds[step].matches(nodes, index) {
            return false;
        }
        if step == 0 {
            return true;
        }

        let prior = step - 1;
        let check =
            |candidate, budget: &mut usize| self.matches_at(nodes, candidate, prior, budget);
        match self.relations[prior] {
            Relation::Parent => nodes[index]
                .parent
                .is_some_and(|parent| check(parent, budget)),
            Relation::Ancestor => {
                let mut ancestor = nodes[index].parent;
                while let Some(parent) = ancestor {
                    if check(parent, budget) {
                        return true;
                    }
                    ancestor = nodes[parent].parent;
                }
                false
            }
            Relation::Previous | Relation::Sibling => {
                let Some(parent) = nodes[index].parent else {
                    return false;
                };
                let siblings = &nodes[parent].children;
                let Some(position) = sibling_info(nodes, index)
                    .map(|info| info.child_pos as usize)
                    .or_else(|| siblings.iter().position(|&id| id == index))
                else {
                    return false;
                };
                let mut previous = siblings[..position]
                    .iter()
                    .rev()
                    .copied()
                    .filter(|&id| !nodes[id].name().is_empty());
                if matches!(self.relations[prior], Relation::Previous) {
                    previous
                        .next()
                        .is_some_and(|sibling| check(sibling, budget))
                } else {
                    previous.any(|sibling| check(sibling, budget))
                }
            }
        }
    }
}

fn nth_matches(position: usize, a: i64, b: i64) -> bool {
    let difference = (position as i128 + 1) - i128::from(b);
    let a = i128::from(a);
    if a == 0 {
        difference == 0
    } else {
        difference % a == 0 && difference / a >= 0
    }
}

pub(super) fn is_disabled(nodes: &[Node], index: usize) -> bool {
    let node = &nodes[index];
    if !matches!(
        node.name(),
        "input" | "button" | "select" | "textarea" | "fieldset"
    ) {
        return false;
    }
    if node.attribute("disabled").is_some() {
        return true;
    }
    let mut parent = node.parent;
    while let Some(ancestor) = parent {
        if nodes[ancestor].name() == "fieldset" && nodes[ancestor].attribute("disabled").is_some() {
            return true;
        }
        parent = nodes[ancestor].parent;
    }
    false
}

impl Compound<'_> {
    fn matches(&self, nodes: &[Node], index: usize) -> bool {
        let node = &nodes[index];
        if node.name().is_empty()
            || self
                .tag
                .is_some_and(|tag| !tag.eq_ignore_ascii_case(node.name()))
        {
            return false;
        }

        self.tests.iter().all(|test| match test {
            Test::Id(id) => node.attribute("id") == Some(id),
            Test::Class(class) => node.attribute("class").is_some_and(|classes| {
                classes
                    .split(html_space)
                    .any(|candidate| candidate == *class)
            }),
            Test::Attribute(name, value) => {
                node.attribute_ignore_ascii_case(name)
                    .is_some_and(|attribute| {
                        value.is_none_or(|(op, wanted, insensitive)| {
                            let attribute = if insensitive {
                                attribute.to_ascii_lowercase()
                            } else {
                                attribute.to_owned()
                            };
                            let wanted = if insensitive {
                                wanted.to_ascii_lowercase()
                            } else {
                                wanted.to_owned()
                            };
                            match op {
                                AttributeOp::Exact => attribute == wanted,
                                AttributeOp::Includes => {
                                    !wanted.is_empty()
                                        && attribute.split(html_space).any(|part| part == wanted)
                                }
                                AttributeOp::Dash => {
                                    attribute == wanted
                                        || attribute
                                            .strip_prefix(&wanted)
                                            .is_some_and(|rest| rest.starts_with('-'))
                                }
                                AttributeOp::Prefix => {
                                    !wanted.is_empty() && attribute.starts_with(&wanted)
                                }
                                AttributeOp::Suffix => {
                                    !wanted.is_empty() && attribute.ends_with(&wanted)
                                }
                                AttributeOp::Substring => {
                                    !wanted.is_empty() && attribute.contains(&wanted)
                                }
                            }
                        })
                    })
            }
            Test::Root => node
                .parent
                .is_some_and(|parent| matches!(nodes[parent].kind, Kind::Root)),
            Test::Empty => node
                .children
                .iter()
                .all(|&child| matches!(&nodes[child].kind, Kind::Text(text) if text.is_empty())),
            Test::First | Test::Last if sibling_info(nodes, index).is_some() => {
                let info = sibling_info(nodes, index).unwrap_or_default();
                if matches!(test, Test::First) {
                    info.elem_pos == 0
                } else {
                    info.elem_pos + 1 == info.elem_total
                }
            }
            Test::First | Test::Last => node.parent.is_some_and(|parent| {
                let children = &nodes[parent].children;
                let is_element = |&&candidate: &&usize| !nodes[candidate].name().is_empty();
                let found = if matches!(test, Test::First) {
                    children.iter().find(is_element)
                } else {
                    children.iter().rfind(is_element)
                };
                found == Some(&index)
            }),
            Test::NthChild(a, b, from_end) if sibling_info(nodes, index).is_some() => {
                let info = sibling_info(nodes, index).unwrap_or_default();
                let position = if *from_end {
                    info.elem_total - 1 - info.elem_pos
                } else {
                    info.elem_pos
                };
                nth_matches(position as usize, *a, *b)
            }
            Test::NthChild(a, b, from_end) => node.parent.is_some_and(|parent| {
                let mut elements = nodes[parent]
                    .children
                    .iter()
                    .copied()
                    .filter(|&child| !nodes[child].name().is_empty());
                let position = if *from_end {
                    elements.rev().position(|child| child == index)
                } else {
                    elements.position(|child| child == index)
                };
                position.is_some_and(|position| nth_matches(position, *a, *b))
            }),
            Test::Link => matches!(node.name(), "a" | "area") && node.attribute("href").is_some(),
            Test::Not(list) => !list.iter().any(|s| s.matches(nodes, index)),
            Test::Is(list) => list.iter().any(|s| s.matches(nodes, index)),
            Test::FirstOfType | Test::LastOfType | Test::OnlyChild | Test::OnlyOfType
                if sibling_info(nodes, index).is_some() =>
            {
                let info = sibling_info(nodes, index).unwrap_or_default();
                match test {
                    Test::FirstOfType => info.type_pos == 0,
                    Test::LastOfType => info.type_pos + 1 == info.type_total,
                    Test::OnlyChild => info.elem_total == 1,
                    _ => info.type_total == 1,
                }
            }
            Test::FirstOfType | Test::LastOfType | Test::OnlyChild | Test::OnlyOfType => {
                let Some(parent) = node.parent else {
                    return false;
                };
                let all: Vec<usize> = nodes[parent]
                    .children
                    .iter()
                    .copied()
                    .filter(|&c| {
                        !nodes[c].name().is_empty()
                            && (matches!(test, Test::OnlyChild) || nodes[c].name() == node.name())
                    })
                    .collect();
                match test {
                    Test::FirstOfType => all.first() == Some(&index),
                    Test::LastOfType => all.last() == Some(&index),
                    _ => all == [index],
                }
            }
            Test::NthOfType(a, b, from_end) if sibling_info(nodes, index).is_some() => {
                let info = sibling_info(nodes, index).unwrap_or_default();
                let position = if *from_end {
                    info.type_total - 1 - info.type_pos
                } else {
                    info.type_pos
                };
                nth_matches(position as usize, *a, *b)
            }
            Test::NthOfType(a, b, from_end) => node.parent.is_some_and(|parent| {
                let same: Vec<usize> = nodes[parent]
                    .children
                    .iter()
                    .copied()
                    .filter(|&c| nodes[c].name() == node.name())
                    .collect();
                let position = if *from_end {
                    same.iter().rev().position(|&c| c == index)
                } else {
                    same.iter().position(|&c| c == index)
                };
                position.is_some_and(|p| nth_matches(p, *a, *b))
            }),
            Test::Checked => {
                node.name() == "input" && node.attribute("checked").is_some()
                    || node.name() == "option" && node.attribute("selected").is_some()
            }
            Test::Disabled => is_disabled(nodes, index),
            Test::Enabled => {
                matches!(node.name(), "input" | "button" | "select" | "textarea")
                    && !is_disabled(nodes, index)
            }
            Test::Required => node.attribute("required").is_some(),
            Test::Optional => {
                matches!(node.name(), "input" | "select" | "textarea")
                    && node.attribute("required").is_none()
            }
            Test::Focus => node.attribute("autofocus").is_some(),
            Test::PlaceholderShown => {
                matches!(node.name(), "input" | "textarea")
                    && node.attribute("placeholder").is_some_and(|p| !p.is_empty())
                    && node.attribute("value").is_none_or(str::is_empty)
                    && node.children.is_empty()
            }
            Test::Never => false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::html::parse;

    #[test]
    fn combinators_follow_element_and_document_order() {
        let nodes = parse("<main><section><p class='item'>a</p> text <p data-kind='note, draft'>b</p><a href='/'>link</a></section></main>").unwrap();
        let matches = |selector: &str| {
            let selectors = list(selector).unwrap();
            nodes
                .iter()
                .enumerate()
                .filter(|(id, _)| {
                    selectors
                        .iter()
                        .any(|selector| selector.matches(&nodes, *id))
                })
                .count()
        };
        assert_eq!(matches("main > section .item:first-child"), 1);
        assert_eq!(matches("p.item + p[data-kind='note, draft']"), 1);
        assert_eq!(matches("p.item ~ a:link:last-child"), 1);
        assert_eq!(matches("main > p, a[href]"), 1);
        assert_eq!(matches("p.item + a"), 0);
        assert!(list("p,").is_none());
    }

    #[test]
    fn matches_with_ancestor_backtracking() {
        let nodes = parse(
            "<main><section><article><section><p>hello</p></section></article></section></main>",
        )
        .unwrap();
        let selectors = list("main > section p").unwrap();
        let paragraph = nodes.iter().position(|node| node.name() == "p").unwrap();
        assert!(selectors[0].matches(&nodes, paragraph));
    }
    #[test]
    fn attribute_operators_and_case_flags() {
        let nodes = parse("<a class='result featured' lang='en-US' href='https://example.org/path' data-title='Search Result'></a>").unwrap();
        let a = nodes.iter().position(|node| node.name() == "a").unwrap();
        for selector in [
            "[class~=featured]",
            "[lang|=en]",
            "[href^='https:']",
            "[href$='/path']",
            "[href*='example']",
            "[data-title='search result' i]",
        ] {
            assert!(list(selector).unwrap()[0].matches(&nodes, a), "{selector}");
        }
        for selector in [
            "[class~=feature]",
            "[lang|=e]",
            "[href^='']",
            "[data-title='search result' s]",
        ] {
            assert!(!list(selector).unwrap()[0].matches(&nodes, a), "{selector}");
        }
    }
    #[test]
    fn sibling_cache_agrees_with_scanning_the_children() {
        let mut body = String::from("<ul>");
        for i in 0..90 {
            match i % 5 {
                0 => body.push_str("<li class='a'>x</li> text "),
                1 => body.push_str("<span>y</span>"),
                2 => body.push_str("<li>z</li>"),
                3 => body.push_str("<p>w</p> "),
                _ => body.push_str("<li class='b'>v</li>"),
            }
        }
        body.push_str("</ul>");
        let nodes = parse(&body).unwrap();
        let selectors = [
            "li:nth-child(3n+1)",
            "li:nth-last-child(2)",
            "li:first-child",
            "span:first-of-type",
            "p:last-of-type",
            "li:only-child",
            "li:nth-of-type(4)",
            "li:nth-last-of-type(-n+2)",
            "li + span",
            "p ~ li.b",
            "li.a + span + li",
        ];
        for selector in selectors {
            let parsed = list(selector).unwrap();
            let scan: Vec<bool> = (0..nodes.len())
                .map(|i| parsed[0].matches(&nodes, i))
                .collect();
            let guard = sibling_cache(&nodes);
            let cached: Vec<bool> = (0..nodes.len())
                .map(|i| parsed[0].matches(&nodes, i))
                .collect();
            drop(guard);
            assert_eq!(scan, cached, "{selector}");
        }
    }

    #[test]
    fn nth_child_counts_only_elements_and_supports_formulas() {
        let nodes =
            parse("<ul><li></li> text <li></li><span></span><li></li><li></li></ul>").unwrap();
        let matches = |selector: &str| {
            let selector = &list(selector).unwrap()[0];
            nodes
                .iter()
                .enumerate()
                .filter(|(i, _)| selector.matches(&nodes, *i))
                .count()
        };
        assert_eq!(matches("li:nth-child(odd)"), 2);
        assert_eq!(matches("li:nth-child(2n + 0)"), 2);
        assert_eq!(matches("li:nth-child(-n+3)"), 2);
        assert_eq!(matches("li:nth-child(4)"), 1);
        assert_eq!(matches("li:nth-last-child(2)"), 1);
        assert_eq!(matches("li:nth-child(0n+0)"), 0);
        for invalid in [
            "li:nth-child()",
            "li:nth-child(2n 1)",
            "li:nth-child(n+)",
            "li:nth-child(2n of li)",
        ] {
            assert!(list(invalid).is_none(), "{invalid}");
        }
        assert!(
            list("li:nth-child(2n)").unwrap()[0].specificity > list("li").unwrap()[0].specificity
        );
    }
}
