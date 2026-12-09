use super::html::{preorder, Kind, Node};
use super::selectors::{self, Selector};

#[derive(Clone, Copy, Debug)]
pub enum Length {
    Auto,
    Px(f64),
    Em(f64),
    Rem(f64),
    Percent(f64),
    Vw(f64),
    Vh(f64),
}

impl Length {
    pub fn resolve(self, basis: f64, font: f64, viewport: (f64, f64)) -> Option<f64> {
        match self {
            Self::Auto => None,
            Self::Px(n) => Some(n),
            Self::Em(n) => Some(n * font),
            Self::Rem(n) => Some(n * 16.0),
            Self::Percent(n) => Some(n * basis / 100.0),
            Self::Vw(n) => Some(n * viewport.0 / 100.0),
            Self::Vh(n) => Some(n * viewport.1 / 100.0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Display {
    Block,
    Inline,
    Flex,
    None,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

#[derive(Clone, Copy)]
pub enum Justify {
    Start,
    End,
    Center,
    Between,
    Around,
    Evenly,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Stretch,
    Start,
    End,
    Center,
}

#[derive(Clone, Copy)]
pub struct FlexStyle {
    pub direction: FlexDirection,
    pub justify: Justify,
    pub align_items: Align,
    pub align_self: Option<Align>,
    pub basis: Length,
    pub grow: f64,
    pub shrink: f64,
    pub gap: [Length; 2],
}

impl Default for FlexStyle {
    fn default() -> Self {
        Self {
            direction: FlexDirection::Row,
            justify: Justify::Start,
            align_items: Align::Stretch,
            align_self: None,
            basis: Length::Auto,
            grow: 0.0,
            shrink: 1.0,
            gap: [Length::Px(0.0); 2],
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct TextStyle {
    pub size: f64,
    pub line_height: Option<f64>,
    pub color: u32,
    pub flags: u32,
    pub align: TextAlign,
}

#[derive(Clone, Copy, PartialEq)]
pub enum TextAlign {
    Start,
    Center,
    End,
}

#[derive(Clone, Copy)]
pub struct Style {
    pub display: Display,
    pub text: TextStyle,
    pub own_color: Option<u32>,
    pub background: Option<u32>,
    pub opacity: f64,
    pub width: Length,
    pub min_width: Length,
    pub max_width: Length,
    pub height: Length,
    pub min_height: Length,
    pub max_height: Length,
    pub margin: [Length; 4],
    pub padding: [Length; 4],
    pub flex: FlexStyle,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            display: Display::Inline,
            text: TextStyle {
                size: 16.0,
                line_height: None,
                color: 0x000000ff,
                flags: 0,
                align: TextAlign::Start,
            },
            own_color: None,
            background: None,
            opacity: 1.0,
            width: Length::Auto,
            min_width: Length::Auto,
            max_width: Length::Auto,
            height: Length::Auto,
            min_height: Length::Auto,
            max_height: Length::Auto,
            margin: [Length::Px(0.0); 4],
            padding: [Length::Px(0.0); 4],
            flex: FlexStyle::default(),
        }
    }
}

#[derive(Clone, Copy)]
enum Value {
    Display(Display),
    Size(Length),
    LineHeight(Option<Length>),
    Color(u32),
    Background(Option<u32>),
    Opacity(f64),
    Family(u32),
    Bold(bool),
    Italic(bool),
    Underline(bool),
    Align(TextAlign),
    Width(Length),
    MinWidth(Length),
    MaxWidth(Length),
    Height(Length),
    MinHeight(Length),
    MaxHeight(Length),
    Margin(usize, Length),
    Padding(usize, Length),
    FlexDirection(FlexDirection),
    FlexJustify(Justify),
    FlexAlignItems(Align),
    FlexAlignSelf(Option<Align>),
    FlexBasis(Length),
    FlexGrow(f64),
    FlexShrink(f64),
    FlexGap(usize, Length),
}

struct Rule<'a> {
    selectors: Vec<Selector<'a>>,
    declarations: Vec<(bool, Value)>,
}

pub fn compute<'a>(
    nodes: &[Node],
    viewport: (f64, f64),
    linked_stylesheet: impl Fn(usize) -> Option<&'a str>,
) -> Vec<Style> {
    let mut rules = Vec::new();
    let mut sheets = Vec::new();
    for id in preorder(nodes, 0) {
        let node = &nodes[id];
        match node.name() {
            "style" => {
                for &child in &node.children {
                    if let Kind::Text(text) = &nodes[child].kind {
                        sheets.push(strip_comments(text));
                    }
                }
            }
            "link" => sheets.extend(linked_stylesheet(id).map(strip_comments)),
            _ => {}
        }
    }
    for sheet in &sheets {
        parse_sheet(sheet, &mut rules);
    }

    let mut styles = vec![Style::default(); nodes.len()];
    let mut matched = Vec::new();
    for index in preorder(nodes, 0) {
        let node = &nodes[index];
        let parent = node
            .parent
            .map_or_else(Style::default, |parent| styles[parent]);
        let mut style = Style {
            text: parent.text,
            ..Style::default()
        };
        if matches!(node.kind, Kind::Text(_)) {
            if super::input_kind(node) == Some(super::InputKind::Hidden) {
                style.display = Display::None;
            }
            styles[index] = style;
            continue;
        }
        defaults(node, &mut style);
        if let Some(opacity) = node.attribute("opacity").and_then(opacity) {
            style.opacity = opacity;
        }
        matched.clear();
        for (order, rule) in rules.iter().enumerate() {
            if let Some(specificity) = rule
                .selectors
                .iter()
                .filter(|selector| selector.matches(nodes, index))
                .map(|selector| selector.specificity)
                .max()
            {
                matched.push((specificity, order));
            }
        }
        matched.sort_unstable();
        let inline = node.attribute("style").map_or_else(Vec::new, declarations);
        let values = || {
            [false, true].into_iter().flat_map(|important| {
                matched
                    .iter()
                    .flat_map(|(_, index)| rules[*index].declarations.iter())
                    .chain(&inline)
                    .filter(move |(is_important, _)| *is_important == important)
                    .map(|(_, value)| value)
            })
        };
        // Relative font sizes always use the parent size, independent of other
        // declarations. Apply line height after the final font size.
        for &value in values() {
            if let Value::Size(length) = value {
                if let Some(size) = length.resolve(parent.text.size, parent.text.size, viewport) {
                    style.text.size = size.clamp(1.0, 256.0);
                }
            }
        }
        for &value in values() {
            apply(value, &mut style, viewport);
        }
        if super::input_kind(node) == Some(super::InputKind::Hidden) {
            style.display = Display::None;
        }
        styles[index] = style;
    }
    styles
}

fn defaults(node: &Node, style: &mut Style) {
    match node.name() {
        "head" | "title" | "meta" | "link" | "style" | "script" | "template" | "base" => {
            style.display = Display::None;
        }
        "" | "html" | "body" | "div" | "section" | "main" | "header" | "footer" | "article"
        | "aside" | "nav" | "form" | "ul" | "ol" | "li" | "pre" | "blockquote" | "hr" => {
            style.display = Display::Block;
        }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            style.display = Display::Block;
            let (size, margin) = match node.name() {
                "h1" => (2.0, 0.67),
                "h2" => (1.5, 0.83),
                "h3" => (1.17, 1.0),
                "h4" => (1.0, 1.33),
                "h5" => (0.83, 1.67),
                _ => (0.67, 2.33),
            };
            style.text.size *= size;
            style.text.flags |= 1;
            style.margin[0] = Length::Em(margin);
            style.margin[2] = Length::Em(margin);
        }
        "input" | "button" => {
            style.background = Some(if node.name() == "button" {
                0xf2f2f2ff
            } else {
                0xffffffff
            });
            style.padding = [
                Length::Px(4.0),
                Length::Px(8.0),
                Length::Px(4.0),
                Length::Px(8.0),
            ];
            if node.name() == "button" {
                style.text.align = TextAlign::Center;
            }
        }
        "p" => {
            style.display = Display::Block;
            style.margin[0] = Length::Em(1.0);
            style.margin[2] = Length::Em(1.0);
        }
        "b" | "strong" => style.text.flags |= 1,
        "i" | "em" => style.text.flags |= 2,
        "u" => style.text.flags |= 4,
        "a" if node.attribute("href").is_some() => {
            style.text.flags |= 4;
            style.text.color = 0x0000eeff;
        }
        "code" | "kbd" | "samp" => style.text.flags = (style.text.flags & !24) | 16,
        _ => {}
    }
    if node.name() == "body" {
        style.margin = [Length::Px(8.0); 4];
    }
    if node.attribute("hidden").is_some() {
        style.display = Display::None;
    }
}

fn strip_comments(mut input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    while let Some(start) = input.find("/*") {
        result.push_str(&input[..start]);
        let rest = &input[start + 2..];
        let Some(end) = rest.find("*/") else {
            return result;
        };
        input = &rest[end + 2..];
    }
    result.push_str(input);
    result
}

fn parse_sheet<'a>(mut sheet: &'a str, rules: &mut Vec<Rule<'a>>) {
    while let Some(start) = sheet.find('{') {
        let selector_list = sheet[..start].trim();
        sheet = &sheet[start + 1..];
        let Some(end) = closing_brace(sheet) else {
            break;
        };
        if !selector_list.starts_with('@') {
            let selectors = selectors::list(selector_list).unwrap_or_default();
            let declarations = declarations(&sheet[..end]);
            if !selectors.is_empty() && !declarations.is_empty() {
                rules.push(Rule {
                    selectors,
                    declarations,
                });
            }
        }
        sheet = &sheet[end + 1..];
    }
}

fn closing_brace(input: &str) -> Option<usize> {
    let mut depth = 0;
    for (index, byte) in input.bytes().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' if depth == 0 => return Some(index),
            b'}' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn declarations(input: &str) -> Vec<(bool, Value)> {
    input
        .split(';')
        .flat_map(|item| {
            let Some((name, raw_value)) = item.split_once(':') else {
                return Vec::new();
            };
            let value = raw_value.trim();
            let (value, important) = match value.rsplit_once('!') {
                Some((value, suffix)) if suffix.trim().eq_ignore_ascii_case("important") => {
                    (value, true)
                }
                _ => (value, false),
            };
            declarations_plain(&format!("{name}:{value}"))
                .into_iter()
                .map(|value| (important, value))
                .collect()
        })
        .collect()
}

fn declarations_plain(input: &str) -> Vec<Value> {
    let mut result = Vec::new();
    for (name, value) in input.split(';').filter_map(|item| item.split_once(':')) {
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim().to_ascii_lowercase();
        let v = value.as_str();
        let declaration = match name.as_str() {
            "display" => match v {
                "none" => Some(Value::Display(Display::None)),
                "block" | "flow-root" => Some(Value::Display(Display::Block)),
                "flex" => Some(Value::Display(Display::Flex)),
                "inline" | "inline-block" => Some(Value::Display(Display::Inline)),
                _ => None,
            },
            "font-size" => size(v).map(Value::Size),
            "font" => {
                font(v, &mut result);
                None
            }
            "line-height" => {
                if v == "normal" {
                    Some(Value::LineHeight(None))
                } else {
                    length(v, false)
                        .or_else(|| number(v).map(Length::Em))
                        .map(|n| Value::LineHeight(Some(n)))
                }
            }
            "color" => color(v).map(Value::Color),
            "background" | "background-color" => color(v).map(|n| Value::Background(Some(n))),
            "opacity" => opacity(v).map(Value::Opacity),
            "font-family" => Some(Value::Family(family(v))),
            "font-weight" => match v {
                "normal" | "lighter" => Some(Value::Bold(false)),
                "bold" | "bolder" => Some(Value::Bold(true)),
                _ => number(v).map(|n| Value::Bold(n >= 600.0)),
            },
            "font-style" => match v {
                "normal" => Some(Value::Italic(false)),
                "italic" | "oblique" => Some(Value::Italic(true)),
                _ => None,
            },
            "text-decoration" | "text-decoration-line" => Some(Value::Underline(
                v.split_ascii_whitespace().any(|part| part == "underline"),
            )),
            "text-align" => match v {
                "start" | "left" => Some(Value::Align(TextAlign::Start)),
                "center" => Some(Value::Align(TextAlign::Center)),
                "end" | "right" => Some(Value::Align(TextAlign::End)),
                _ => None,
            },
            "width" => length(v, true).map(Value::Width),
            "min-width" => length(v, true).map(Value::MinWidth),
            "max-width" if v == "none" => Some(Value::MaxWidth(Length::Auto)),
            "max-width" => length(v, false).map(Value::MaxWidth),
            "height" => length(v, true).map(Value::Height),
            "min-height" => length(v, true).map(Value::MinHeight),
            "max-height" if v == "none" => Some(Value::MaxHeight(Length::Auto)),
            "max-height" => length(v, false).map(Value::MaxHeight),
            "flex-direction" => flex_direction(v).map(Value::FlexDirection),
            "flex-flow" => v
                .split_ascii_whitespace()
                .find_map(flex_direction)
                .map(Value::FlexDirection),
            "justify-content" => match v {
                "normal" | "start" | "flex-start" => Some(Value::FlexJustify(Justify::Start)),
                "end" | "flex-end" => Some(Value::FlexJustify(Justify::End)),
                "center" => Some(Value::FlexJustify(Justify::Center)),
                "space-between" => Some(Value::FlexJustify(Justify::Between)),
                "space-around" => Some(Value::FlexJustify(Justify::Around)),
                "space-evenly" => Some(Value::FlexJustify(Justify::Evenly)),
                _ => None,
            },
            "align-items" => align(v).map(Value::FlexAlignItems),
            "align-self" if v == "auto" => Some(Value::FlexAlignSelf(None)),
            "align-self" => align(v).map(|align| Value::FlexAlignSelf(Some(align))),
            "flex-basis" => length(v, true).map(Value::FlexBasis),
            "flex-grow" => nonnegative_number(v).map(Value::FlexGrow),
            "flex-shrink" => nonnegative_number(v).map(Value::FlexShrink),
            "flex" => {
                if let Some((grow, shrink, basis)) = flex_shorthand(v) {
                    result.extend([
                        Value::FlexGrow(grow),
                        Value::FlexShrink(shrink),
                        Value::FlexBasis(basis),
                    ]);
                }
                None
            }
            "row-gap" => gap(v).map(|value| Value::FlexGap(0, value)),
            "column-gap" => gap(v).map(|value| Value::FlexGap(1, value)),
            "gap" => {
                let mut tokens = v.split_ascii_whitespace();
                if let Some(row) = tokens.next().and_then(gap) {
                    let column = tokens.next().map_or(Some(row), gap);
                    if let Some(column) = column.filter(|_| tokens.next().is_none()) {
                        result.extend([Value::FlexGap(0, row), Value::FlexGap(1, column)]);
                    }
                }
                None
            }
            "margin" | "padding" => {
                if let Some(edges) = sides(v, name == "margin") {
                    for (index, edge) in edges.into_iter().enumerate() {
                        result.push(if name == "margin" {
                            Value::Margin(index, edge)
                        } else {
                            Value::Padding(index, edge)
                        });
                    }
                }
                None
            }
            _ => {
                let side = match name.rsplit_once('-').map(|(_, side)| side) {
                    Some("top") => Some(0),
                    Some("right") => Some(1),
                    Some("bottom") => Some(2),
                    Some("left") => Some(3),
                    _ => None,
                };
                if name.starts_with("margin-") {
                    side.and_then(|side| length(v, true).map(|length| Value::Margin(side, length)))
                } else if name.starts_with("padding-") {
                    side.and_then(|side| {
                        length(v, false).map(|length| Value::Padding(side, length))
                    })
                } else {
                    None
                }
            }
        };
        if let Some(declaration) = declaration {
            result.push(declaration);
        }
    }
    result
}

fn family(input: &str) -> u32 {
    for name in input
        .split(',')
        .map(|part| part.trim_matches([' ', '"', '\'']))
    {
        match name {
            "system-ui" | "sans-serif" | "-apple-system" | "arial" | "helvetica" => return 8,
            "serif" | "times" | "times new roman" => return 0,
            "monospace" | "menlo" | "courier" => return 16,
            _ => {}
        }
    }
    0
}

fn font(input: &str, result: &mut Vec<Value>) {
    let mut style = Vec::new();
    let mut remaining = input;
    while let Some(index) = remaining.find(char::is_whitespace) {
        let part = &remaining[..index];
        remaining = remaining[index..].trim_start();
        let (font_size, line_height) = part
            .split_once('/')
            .map_or((part, None), |(size, height)| (size, Some(height)));
        if let Some(size) = size(font_size) {
            // The font shorthand resets omitted font-style and font-weight.
            result.push(Value::Bold(false));
            result.push(Value::Italic(false));
            result.extend(style);
            result.push(Value::Size(size));
            result.push(Value::LineHeight(line_height.and_then(|height| {
                length(height, false).or_else(|| number(height).map(Length::Em))
            })));
            result.push(Value::Family(family(remaining)));
            break;
        }
        match part {
            "normal" => {}
            "bold" => style.push(Value::Bold(true)),
            "italic" | "oblique" => style.push(Value::Italic(true)),
            _ => return,
        }
    }
}

fn number(input: &str) -> Option<f64> {
    input
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .map(|n| n.clamp(-10_000.0, 10_000.0))
}

fn nonnegative_number(input: &str) -> Option<f64> {
    number(input).filter(|number| *number >= 0.0)
}

fn flex_direction(value: &str) -> Option<FlexDirection> {
    match value {
        "row" => Some(FlexDirection::Row),
        "row-reverse" => Some(FlexDirection::RowReverse),
        "column" => Some(FlexDirection::Column),
        "column-reverse" => Some(FlexDirection::ColumnReverse),
        _ => None,
    }
}

fn align(value: &str) -> Option<Align> {
    match value {
        "normal" | "stretch" => Some(Align::Stretch),
        "start" | "flex-start" | "self-start" => Some(Align::Start),
        "end" | "flex-end" | "self-end" => Some(Align::End),
        "center" => Some(Align::Center),
        _ => None,
    }
}

fn flex_shorthand(value: &str) -> Option<(f64, f64, Length)> {
    let zero = Length::Percent(0.0);
    match value {
        "none" => return Some((0.0, 0.0, Length::Auto)),
        "auto" => return Some((1.0, 1.0, Length::Auto)),
        "initial" => return Some((0.0, 1.0, Length::Auto)),
        _ => {}
    }
    let mut tokens = value.split_ascii_whitespace();
    let first = tokens.next()?;
    let second = tokens.next();
    let third = tokens.next();
    if tokens.next().is_some() {
        return None;
    }
    match (nonnegative_number(first), second, third) {
        (Some(grow), None, None) => Some((grow, 1.0, zero)),
        (Some(grow), Some(part), None) => {
            if let Some(shrink) = nonnegative_number(part) {
                Some((grow, shrink, zero))
            } else {
                Some((grow, 1.0, length(part, true)?))
            }
        }
        (Some(grow), Some(shrink), Some(basis)) => {
            Some((grow, nonnegative_number(shrink)?, length(basis, true)?))
        }
        (None, None, None) => Some((1.0, 1.0, length(first, true)?)),
        _ => None,
    }
}

fn gap(value: &str) -> Option<Length> {
    if value == "normal" {
        Some(Length::Px(0.0))
    } else {
        length(value, false)
    }
}

fn size(input: &str) -> Option<Length> {
    match input {
        "small" => Some(Length::Px(13.0)),
        "medium" => Some(Length::Px(16.0)),
        "large" => Some(Length::Px(18.0)),
        "larger" => Some(Length::Em(1.2)),
        "smaller" => Some(Length::Em(0.83333)),
        _ => length(input, false),
    }
}

fn length(input: &str, auto: bool) -> Option<Length> {
    if auto && input == "auto" {
        return Some(Length::Auto);
    }
    if input == "0" {
        return Some(Length::Px(0.0));
    }
    let split = input
        .bytes()
        .position(|b| !(b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-')))?;
    let n = number(&input[..split])?;
    match &input[split..] {
        "px" => Some(Length::Px(n)),
        "em" => Some(Length::Em(n)),
        "rem" => Some(Length::Rem(n)),
        "%" => Some(Length::Percent(n)),
        "vw" => Some(Length::Vw(n)),
        "vh" => Some(Length::Vh(n)),
        _ => None,
    }
}

fn sides(input: &str, auto: bool) -> Option<[Length; 4]> {
    let parts: Vec<_> = input
        .split_ascii_whitespace()
        .map(|part| length(part, auto))
        .collect::<Option<_>>()?;
    match parts[..] {
        [a] => Some([a; 4]),
        [a, b] => Some([a, b, a, b]),
        [a, b, c] => Some([a, b, c, b]),
        [a, b, c, d] => Some([a, b, c, d]),
        _ => None,
    }
}

pub(super) fn opacity(input: &str) -> Option<f64> {
    let value = input.trim();
    let parsed = if let Some(percent) = value.strip_suffix('%') {
        number(percent)? / 100.0
    } else {
        number(value)?
    };
    Some(parsed.clamp(0.0, 1.0))
}

pub(super) fn color(input: &str) -> Option<u32> {
    // This first renderer uses a light canvas.
    let input = match input
        .strip_prefix("light-dark(")
        .and_then(|value| value.strip_suffix(')'))
    {
        Some(values) => values.split_once(',')?.0.trim(),
        None => input,
    };
    if let Some(hex) = input.strip_prefix('#') {
        let n = u32::from_str_radix(hex, 16).ok()?;
        let expand = |shift: u32| ((n >> shift) & 15) * 17;
        return match hex.len() {
            3 => Some(expand(8) << 24 | expand(4) << 16 | expand(0) << 8 | 255),
            4 => Some(expand(12) << 24 | expand(8) << 16 | expand(4) << 8 | expand(0)),
            6 => Some(n << 8 | 255),
            8 => Some(n),
            _ => None,
        };
    }
    if let Some(args) = input
        .strip_prefix("rgb(")
        .or_else(|| input.strip_prefix("rgba("))
        .and_then(|s| s.strip_suffix(')'))
    {
        let normalized = args.replace([',', '/'], " ");
        let parts: Vec<_> = normalized.split_ascii_whitespace().collect();
        if !(3..=4).contains(&parts.len()) {
            return None;
        }
        let channel = |s: &str| -> Option<u32> {
            let value = if let Some(percent) = s.strip_suffix('%') {
                number(percent)? * 255.0 / 100.0
            } else {
                number(s)?
            };
            Some(value.clamp(0.0, 255.0).round() as u32)
        };
        let alpha = if parts.len() == 4 {
            (opacity(parts[3])? * 255.0).round() as u32
        } else {
            255
        };
        return Some(
            channel(parts[0])? << 24 | channel(parts[1])? << 16 | channel(parts[2])? << 8 | alpha,
        );
    }
    match input {
        "transparent" => Some(0),
        "black" => Some(0x000000ff),
        "white" => Some(0xffffffff),
        "red" => Some(0xff0000ff),
        "green" => Some(0x008000ff),
        "blue" => Some(0x0000ffff),
        "navy" => Some(0x000080ff),
        "gray" | "grey" => Some(0x808080ff),
        _ => None,
    }
}

fn apply(value: Value, style: &mut Style, viewport: (f64, f64)) {
    let flag = |flags: &mut u32, mask: u32, enabled: bool| {
        *flags = (*flags & !mask) | if enabled { mask } else { 0 };
    };
    match value {
        Value::Display(display) => style.display = display,
        Value::LineHeight(size) => {
            style.text.line_height = size
                .and_then(|n| n.resolve(style.text.size, style.text.size, viewport))
                .map(|n| n.clamp(1.0, 1024.0))
        }
        Value::Color(color) => {
            style.text.color = color;
            style.own_color = Some(color);
        }
        Value::Background(color) => style.background = color,
        Value::Opacity(opacity) => style.opacity = opacity,
        Value::Family(family) => style.text.flags = (style.text.flags & !24) | family,
        Value::Bold(enabled) => flag(&mut style.text.flags, 1, enabled),
        Value::Italic(enabled) => flag(&mut style.text.flags, 2, enabled),
        Value::Underline(enabled) => flag(&mut style.text.flags, 4, enabled),
        Value::Align(align) => style.text.align = align,
        Value::Width(length) => style.width = length,
        Value::MinWidth(length) => style.min_width = length,
        Value::MaxWidth(length) => style.max_width = length,
        Value::Height(length) => style.height = length,
        Value::MinHeight(length) => style.min_height = length,
        Value::MaxHeight(length) => style.max_height = length,
        Value::Margin(side, length) => style.margin[side] = length,
        Value::Padding(side, length) => style.padding[side] = length,
        Value::FlexDirection(direction) => style.flex.direction = direction,
        Value::FlexJustify(justify) => style.flex.justify = justify,
        Value::FlexAlignItems(align) => style.flex.align_items = align,
        Value::FlexAlignSelf(align) => style.flex.align_self = align,
        Value::FlexBasis(length) => style.flex.basis = length,
        Value::FlexGrow(grow) => style.flex.grow = grow,
        Value::FlexShrink(shrink) => style.flex.shrink = shrink,
        Value::FlexGap(axis, length) => style.flex.gap[axis] = length,
        Value::Size(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::html::parse;

    #[test]
    fn important_declarations_override_normal_inline_styles() {
        let nodes = parse("<style>#target { color: red !important; margin: 3px !important } div { color: blue }</style><div id='target' style='color: blue; margin-left: 9px'></div>").unwrap();
        let index = nodes.iter().position(|n| n.name() == "div").unwrap();
        let style = compute(&nodes, (800.0, 600.0), |_| None)[index];
        assert_eq!(style.text.color, 0xff0000ff);
        assert_eq!(
            style.margin[3].resolve(0.0, 16.0, (800.0, 600.0)),
            Some(3.0)
        );
    }

    #[test]
    fn font_shorthand_resets_inherited_style_and_weight() {
        let nodes = parse("<div style='font-weight:bold; font-style:italic'><span style='font: 16px sans-serif'>text</span></div>").unwrap();
        let index = nodes.iter().position(|node| node.name() == "span").unwrap();
        let style = compute(&nodes, (800.0, 600.0), |_| None)[index];
        assert_eq!(style.text.flags & 3, 0);
    }

    #[test]
    fn parses_rgb_colors_and_alpha() {
        assert_eq!(color("rgb(255, 0, 128)"), Some(0xff0080ff));
        assert_eq!(color("rgb(100% 0% 50% / 50%)"), Some(0xff008080));
        assert_eq!(color("rgba(0, 128, 255, .25)"), Some(0x0080ff40));
        assert_eq!(color("rgb(1, 2)"), None);
    }
}
