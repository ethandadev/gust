use std::collections::HashMap;
use std::rc::Rc;

use super::html::{preorder, Kind, Node};
use super::selectors::{self, Pseudo, Selector};
use super::values::{
    self, color_or_current, length, linear_gradient, number, shadows, split_top, tracks, Gradient,
    Shadow, Tracks,
};

pub(super) use super::values::{color, opacity};
pub use super::values::{Length, Track};

const MAX_RULES: usize = 60_000;
const MAX_VAR_EXPANSION: usize = 16 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Display {
    Block,
    Inline,
    InlineBlock,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    ListItem,
    Table,
    InlineTable,
    TableRowGroup,
    TableRow,
    TableCell,
    None,
}

impl Display {
    /// Boxes that start on their own line.
    pub fn block_level(self) -> bool {
        matches!(
            self,
            Self::Block
                | Self::Flex
                | Self::Grid
                | Self::ListItem
                | Self::Table
                | Self::TableRowGroup
                | Self::TableRow
                | Self::TableCell
        )
    }

    /// Inline-level boxes that lay out as one atom on a line.
    pub fn atomic_inline(self) -> bool {
        matches!(
            self,
            Self::InlineBlock | Self::InlineFlex | Self::InlineGrid | Self::InlineTable
        )
    }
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
    pub wrap: bool,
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
            wrap: false,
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

#[derive(Clone, Copy, Default)]
pub struct GridLine {
    /// 1-based line number; negative counts from the end; 0 is automatic.
    pub start: i32,
    pub end: i32,
    pub span: u32,
}

#[derive(Clone, Copy)]
pub struct GridStyle {
    pub columns: Tracks,
    pub rows: Tracks,
    pub auto_row: Option<Track>,
    pub column: GridLine,
    pub row: GridLine,
    pub justify_items: Align,
}

impl Default for GridStyle {
    fn default() -> Self {
        Self {
            columns: Tracks::default(),
            rows: Tracks::default(),
            auto_row: None,
            column: GridLine::default(),
            row: GridLine::default(),
            justify_items: Align::Stretch,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BorderStyle {
    None,
    Solid,
    Dashed,
    Dotted,
    Double,
    /// Groove, ridge, inset and outset draw as solid in this renderer.
    Inset,
}

#[derive(Clone, Copy)]
pub struct Border {
    pub width: f64,
    pub style: BorderStyle,
    /// `None` is `currentcolor`.
    pub color: Option<u32>,
}

impl Border {
    pub fn used_width(self) -> f64 {
        if self.style == BorderStyle::None {
            0.0
        } else {
            self.width
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VerticalAlign {
    Baseline,
    Sub,
    Super,
    Middle,
    Top,
    Bottom,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ListStyle {
    None,
    Disc,
    Circle,
    Square,
    Decimal,
    DecimalZero,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WhiteSpace {
    Normal,
    Nowrap,
    Pre,
    PreWrap,
    PreLine,
}

impl WhiteSpace {
    pub fn collapses(self) -> bool {
        matches!(self, Self::Normal | Self::Nowrap | Self::PreLine)
    }

    pub fn wraps(self) -> bool {
        matches!(self, Self::Normal | Self::PreWrap | Self::PreLine)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TextTransform {
    None,
    Upper,
    Lower,
    Capitalize,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LineHeight {
    Normal,
    Px(f64),
    Factor(f64),
}

impl LineHeight {
    pub fn resolve(self, size: f64) -> Option<f64> {
        match self {
            Self::Normal => None,
            Self::Px(px) => Some(px),
            Self::Factor(n) => Some(n * size),
        }
    }
}

pub const FLAG_BOLD: u32 = 1;
pub const FLAG_ITALIC: u32 = 2;
pub const FLAG_UNDERLINE: u32 = 4;
pub const FLAG_STRIKE: u32 = 32;
pub const FAMILY_MASK: u32 = 24;

#[derive(Clone, Copy, PartialEq)]
pub struct TextStyle {
    pub size: f64,
    pub line_height: LineHeight,
    pub color: u32,
    pub flags: u32,
    pub align: TextAlign,
    pub letter_spacing: f64,
    pub white_space: WhiteSpace,
    pub transform: TextTransform,
    pub deco_color: Option<u32>,
    pub visible: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        Style::default().text
    }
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
    pub gradient: Option<Gradient>,
    pub opacity: f64,
    pub width: Length,
    pub min_width: Length,
    pub max_width: Length,
    pub height: Length,
    pub min_height: Length,
    pub max_height: Length,
    pub margin: [Length; 4],
    pub padding: [Length; 4],
    pub border: [Border; 4],
    /// Top-left, top-right, bottom-right, bottom-left.
    pub radius: [Length; 4],
    pub shadow: [Option<Shadow>; 2],
    pub position: Position,
    /// Top, right, bottom, left.
    pub inset: [Length; 4],
    pub z_index: Option<i32>,
    pub border_box: bool,
    pub clip: bool,
    pub flow_root: bool,
    /// Inherited table properties: `border-collapse: collapse` and `border-spacing`.
    pub border_collapse: bool,
    pub border_spacing: (f64, f64),
    pub vertical_align: VerticalAlign,
    pub list_style: ListStyle,
    pub aspect: Option<f64>,
    pub placeholder: Option<u32>,
    pub flex: FlexStyle,
    pub grid: GridStyle,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            display: Display::Inline,
            text: TextStyle {
                size: 16.0,
                line_height: LineHeight::Normal,
                color: 0x000000ff,
                flags: 0,
                align: TextAlign::Start,
                letter_spacing: 0.0,
                white_space: WhiteSpace::Normal,
                transform: TextTransform::None,
                deco_color: None,
                visible: true,
            },
            own_color: None,
            background: None,
            gradient: None,
            opacity: 1.0,
            width: Length::Auto,
            min_width: Length::Auto,
            max_width: Length::Auto,
            height: Length::Auto,
            min_height: Length::Auto,
            max_height: Length::Auto,
            margin: [Length::Px(0.0); 4],
            padding: [Length::Px(0.0); 4],
            border: [Border {
                width: 3.0,
                style: BorderStyle::None,
                color: None,
            }; 4],
            radius: [Length::Px(0.0); 4],
            shadow: [None; 2],
            position: Position::Static,
            inset: [Length::Auto; 4],
            z_index: None,
            border_box: false,
            clip: false,
            flow_root: false,
            border_collapse: false,
            border_spacing: (0.0, 0.0),
            vertical_align: VerticalAlign::Baseline,
            list_style: ListStyle::Disc,
            aspect: None,
            placeholder: None,
            flex: FlexStyle::default(),
            grid: GridStyle::default(),
        }
    }
}

impl Style {
    pub fn border_widths(&self) -> [f64; 4] {
        self.border.map(Border::used_width)
    }
}

#[derive(Clone, Copy)]
enum Value {
    Display(Display, bool),
    Size(Length),
    LineHeight(Option<Length>, Option<f64>),
    Color(u32),
    Background(Option<u32>),
    Gradient(Option<Gradient>),
    Opacity(f64),
    Family(u32, bool),
    Bold(bool),
    Italic(bool),
    Underline(bool),
    Strike(bool),
    DecoColor(Option<u32>),
    Align(TextAlign),
    Width(Length),
    MinWidth(Length),
    MaxWidth(Length),
    Height(Length),
    MinHeight(Length),
    MaxHeight(Length),
    Margin(usize, Length),
    Padding(usize, Length),
    BorderWidth(usize, Length),
    BorderStyle(usize, BorderStyle),
    BorderColor(usize, Option<u32>),
    Radius(usize, Length),
    Shadow([Option<Shadow>; 2]),
    Position(Position),
    Inset(usize, Length),
    ZIndex(Option<i32>),
    BoxSizing(bool),
    Clip(bool),
    BorderCollapse(bool),
    BorderSpacing(Length, Length),
    VerticalAlign(VerticalAlign),
    ListStyle(ListStyle),
    LetterSpacing(Length),
    WhiteSpace(WhiteSpace),
    Transform(TextTransform),
    Visible(bool),
    Aspect(Option<f64>),
    FlexDirection(FlexDirection),
    FlexWrap(bool),
    FlexJustify(Justify),
    FlexAlignItems(Align),
    FlexAlignSelf(Option<Align>),
    FlexBasis(Length),
    FlexGrow(f64),
    FlexShrink(f64),
    FlexGap(usize, Length),
    GridColumns(Tracks),
    GridRows(Tracks),
    GridAutoRow(Option<Track>),
    GridColumn(GridLine),
    GridRow(GridLine),
    JustifyItems(Align),
}

enum Decl {
    Value(Value),
    /// A value containing `var()`; resolved per element.
    Deferred(String, String),
    Custom(String, String),
    Content(String),
}

struct Rule<'a> {
    selectors: Vec<Selector<'a>>,
    declarations: Vec<(bool, Decl)>,
    origin: u8,
}

type Vars = HashMap<String, String>;

/// Rules bucketed by what their selectors' rightmost compound requires (id, class, tag), so an
/// element is only matched against rules that can apply to it instead of every rule.
struct RuleIndex<'a> {
    by_id: HashMap<&'a str, Vec<(u32, u32)>>,
    by_class: HashMap<&'a str, Vec<(u32, u32)>>,
    by_tag: HashMap<String, Vec<(u32, u32)>>,
    any: Vec<(u32, u32)>,
}

impl<'a> RuleIndex<'a> {
    fn new(rules: &[Rule<'a>]) -> Self {
        let mut index = RuleIndex {
            by_id: HashMap::new(),
            by_class: HashMap::new(),
            by_tag: HashMap::new(),
            any: Vec::new(),
        };
        for (order, rule) in rules.iter().enumerate() {
            for (which, selector) in rule.selectors.iter().enumerate() {
                let entry = (order as u32, which as u32);
                match selector.key() {
                    selectors::Key::Id(id) => index.by_id.entry(id).or_default().push(entry),
                    selectors::Key::Class(class) => {
                        index.by_class.entry(class).or_default().push(entry)
                    }
                    selectors::Key::Tag(tag) => index.by_tag.entry(tag).or_default().push(entry),
                    selectors::Key::Any => index.any.push(entry),
                }
            }
        }
        index
    }

    /// Every (rule, selector) that could match `node`, without duplicates.
    fn candidates(&self, node: &Node, lowered: &mut String, out: &mut Vec<(u32, u32)>) {
        out.clear();
        out.extend_from_slice(&self.any);
        if let Some(list) = node.attribute("id").and_then(|id| self.by_id.get(id)) {
            out.extend_from_slice(list);
        }
        if let Some(classes) = node.attribute("class") {
            for class in classes.split(super::html::html_space) {
                if let Some(list) = self.by_class.get(class) {
                    out.extend_from_slice(list);
                }
            }
        }
        lowered.clear();
        lowered.push_str(node.name());
        lowered.make_ascii_lowercase();
        if let Some(list) = self.by_tag.get(lowered.as_str()) {
            out.extend_from_slice(list);
        }
        // A class listed twice on an element would otherwise match its rules twice.
        out.sort_unstable();
        out.dedup();
    }
}

pub struct Computed {
    pub styles: Vec<Style>,
    /// Present when `::before` or `::after` boxes were generated: the original
    /// tree with the generated elements inserted.
    pub nodes: Option<Vec<Node>>,
}

#[cfg(test)]
pub fn compute(nodes: &[Node], viewport: (f64, f64)) -> Vec<Style> {
    compute_all(nodes, viewport, false, |_| None).styles
}

const USER_AGENT: &str = "
html, body, div, section, main, header, footer, article, aside, nav, form, address, figure,
figcaption, details, summary, dl, dt, dd, center, fieldset, legend, hgroup, menu, search { display: block }
head, title, meta, link, style, script, template, base, noscript, area, datalist, param, source,
track, option, optgroup, rp, dialog:not([open]) { display: none }
body { margin: 8px }
h1 { display: block; font-size: 2em; margin: .67em 0; font-weight: bold }
h2 { display: block; font-size: 1.5em; margin: .83em 0; font-weight: bold }
h3 { display: block; font-size: 1.17em; margin: 1em 0; font-weight: bold }
h4 { display: block; font-size: 1em; margin: 1.33em 0; font-weight: bold }
h5 { display: block; font-size: .83em; margin: 1.67em 0; font-weight: bold }
h6 { display: block; font-size: .67em; margin: 2.33em 0; font-weight: bold }
p { display: block; margin: 1em 0 }
ul, ol, menu { display: block; margin: 1em 0; padding-left: 40px }
ul { list-style-type: disc }
ol { list-style-type: decimal }
ul ul, ol ul { list-style-type: circle }
ul ul ul, ol ul ul, ul ol ul, ol ol ul { list-style-type: square }
ul ul, ul ol, ol ul, ol ol { margin: 0 }
li { display: list-item }
dl { margin: 1em 0 }
dd { margin-left: 40px }
blockquote { display: block; margin: 1em 40px }
figure { margin: 1em 40px }
pre, xmp, listing, plaintext { display: block; margin: 1em 0; white-space: pre; font-family: monospace }
code, kbd, samp, tt { font-family: monospace }
hr { display: block; margin: 8px auto; border: 1px inset #9a9a9a; overflow: hidden }
b, strong { font-weight: bold }
i, em, cite, var, dfn { font-style: italic }
u, ins { text-decoration: underline }
s, strike, del { text-decoration: line-through }
small { font-size: smaller }
big { font-size: larger }
sub { font-size: smaller; vertical-align: sub }
sup { font-size: smaller; vertical-align: super }
mark { background: #ffff00; color: #000 }
a:link { color: #0000ee; text-decoration: underline }
center { text-align: center }
img, video, canvas, svg, iframe, embed, object { display: inline }
iframe { border: 2px inset #767676 }
table { display: table; border-spacing: 2px; border-collapse: separate }
thead, tbody, tfoot { display: table-row-group; vertical-align: middle }
tr { display: table-row }
td, th { display: table-cell; padding: 1px }
th { font-weight: bold; text-align: center }
caption { display: block; text-align: center }
col, colgroup { display: none }
fieldset { margin: 0 2px; padding: .35em .75em .625em; border: 2px groove #c0c0c0 }
details:not([open]) > :not(summary) { display: none }
summary { display: block }
[hidden] { display: none }
input[type=hidden i] { display: none }
";

/// Form controls get a clean, modern look that author CSS can override.
fn form_sheet(dark: bool) -> String {
    let (
        field_bg,
        field_fg,
        border,
        border_hover,
        placeholder,
        disabled_bg,
        disabled_fg,
        accent,
        button_bg,
    ) = if dark {
        (
            "#1e1f22", "#e8e8ea", "#5c5f66", "#8a8d94", "#8b8e96", "#2b2c30", "#808389", "#4d8dff",
            "#2f3136",
        )
    } else {
        (
            "#ffffff", "#1b1b1f", "#8f8f9d", "#5f5f6b", "#757580", "#f3f3f5", "#8a8a93", "#0060df",
            "#efeff3",
        )
    };
    let _ = border_hover;
    format!(
        "
input, textarea, select, button {{ font-family: system-ui; font-size: 13.3333px; color: {field_fg};
  text-align: start; letter-spacing: normal; white-space: pre; text-transform: none }}
input, select, button {{ display: inline-block }}
textarea {{ display: inline-block; white-space: pre-wrap }}
input, textarea, select {{ background: {field_bg}; border: 1px solid {border}; border-radius: 4px;
  padding: 2px 6px; box-sizing: border-box; margin: 0 }}
input {{ height: 22px; width: 153px }}
textarea {{ padding: 4px 6px; width: 176px }}
select {{ padding: 2px 22px 2px 6px; height: 22px }}
button, input[type=button], input[type=submit], input[type=reset] {{ background: {button_bg};
  border: 1px solid {border}; border-radius: 4px; padding: 2px 10px; box-sizing: border-box;
  margin: 0; text-align: center; color: {field_fg} }}
button {{ height: auto; min-height: 22px }}
input[type=button], input[type=submit], input[type=reset] {{ width: auto }}
input[type=checkbox], input[type=radio] {{ width: 14px; height: 14px; padding: 0; margin: 3px 3px 3px 4px;
  border-width: 1px; border-radius: 3px; vertical-align: middle }}
input[type=radio] {{ border-radius: 50% }}
input[type=checkbox]:checked, input[type=radio]:checked {{ background: {accent}; border-color: {accent} }}
input[type=range], input[type=color], input[type=file] {{ padding: 0 }}
input[type=image] {{ border: 0; background: transparent }}
input:focus, textarea:focus, select:focus, button:focus {{ outline: 2px solid {accent}; border-color: {accent} }}
input::placeholder, textarea::placeholder {{ color: {placeholder} }}
input:disabled, textarea:disabled, select:disabled {{ background: {disabled_bg}; color: {disabled_fg}; border-color: {disabled_bg} }}
button:disabled, input[type=button]:disabled, input[type=submit]:disabled, input[type=reset]:disabled {{
  background: {disabled_bg}; color: {disabled_fg}; border-color: {disabled_bg} }}
"
    )
}

pub fn compute_all<'a>(
    nodes: &[Node],
    viewport: (f64, f64),
    dark: bool,
    linked_stylesheet: impl Fn(usize) -> Option<&'a str>,
) -> Computed {
    values::set_environment(viewport, dark);
    let mut rules: Vec<Rule> = Vec::new();
    let ua_text = format!("{USER_AGENT}{}", form_sheet(dark));
    parse_sheet(&ua_text, &mut rules, 0, viewport, dark, 0);
    let mut sheets = Vec::new();
    for id in preorder(nodes, 0) {
        let node = &nodes[id];
        if !matches!(node.name(), "style" | "link")
            || node
                .attribute("media")
                .is_some_and(|media| !values::media_matches(media, viewport, dark))
        {
            continue;
        }
        if node.name() == "style" {
            for &child in &node.children {
                if let Kind::Text(text) = &nodes[child].kind {
                    sheets.push(strip_comments(text));
                }
            }
        } else {
            sheets.extend(linked_stylesheet(id).map(strip_comments));
        }
    }
    for sheet in &sheets {
        parse_sheet(sheet, &mut rules, 1, viewport, dark, 0);
    }

    let _siblings = selectors::sibling_cache(nodes);
    let rule_index = RuleIndex::new(&rules);
    let mut candidates: Vec<(u32, u32)> = Vec::new();
    let mut lowered = String::new();
    let mut styles = vec![Style::default(); nodes.len()];
    let mut vars: Vec<Option<Rc<Vars>>> = vec![None; nodes.len()];
    let mut generated: Vec<(usize, Pseudo, Style, String)> = Vec::new();
    let mut matched = Vec::new();
    let mut pseudo_matched: Vec<(Pseudo, u8, selectors::Specificity, usize)> = Vec::new();
    for index in preorder(nodes, 0) {
        let node = &nodes[index];
        let parent_index = node.parent;
        let parent = parent_index.map_or_else(Style::default, |parent| styles[parent]);
        let parent_vars = parent_index
            .and_then(|p| vars[p].clone())
            .unwrap_or_default();
        let mut style = Style {
            text: parent.text,
            list_style: parent.list_style,
            border_collapse: parent.border_collapse,
            border_spacing: parent.border_spacing,
            ..Style::default()
        };
        if matches!(node.kind, Kind::Text(_)) {
            styles[index] = style;
            vars[index] = Some(parent_vars);
            continue;
        }
        if let Some(opacity) = node.attribute("opacity").and_then(opacity) {
            style.opacity = opacity;
        }
        matched.clear();
        pseudo_matched.clear();
        rule_index.candidates(node, &mut lowered, &mut candidates);
        for &(order, which) in &candidates {
            let (order, rule) = (order as usize, &rules[order as usize]);
            let selector = &rule.selectors[which as usize];
            if !selector.matches(nodes, index) {
                continue;
            }
            match selector.pseudo {
                None => matched.push((rule.origin, selector.specificity, order)),
                Some(pseudo) => {
                    pseudo_matched.push((pseudo, rule.origin, selector.specificity, order))
                }
            }
        }
        matched.sort_unstable();
        matched.dedup();
        let inline = node
            .attribute("style")
            .map_or_else(Vec::new, |text| declarations(&strip_comments(text)));
        let mut own_vars = (*parent_vars).clone();
        let mut changed = false;
        let mut order_list: Vec<&Decl> = Vec::new();
        for important in [false, true] {
            for decl in matched
                .iter()
                .flat_map(|(_, _, index)| rules[*index].declarations.iter())
                .chain(&inline)
                .filter(|(is_important, _)| *is_important == important)
                .map(|(_, decl)| decl)
            {
                order_list.push(decl);
            }
        }
        for decl in &order_list {
            if let Decl::Custom(name, value) = decl {
                let resolved = substitute(value, &own_vars, 0).unwrap_or_default();
                own_vars.insert(name.clone(), resolved);
                changed = true;
            }
        }
        let node_vars = if changed {
            Rc::new(own_vars)
        } else {
            parent_vars
        };
        let resolved = resolve_values(&order_list, &node_vars);
        cascade(&resolved, &parent, &mut style, viewport);
        // `::placeholder` colors apply to the control, which draws its own hint.
        pseudo_matched.sort_unstable();
        for &(pseudo, _, _, order) in &pseudo_matched {
            if pseudo == Pseudo::Placeholder {
                for (_, decl) in &rules[order].declarations {
                    if let Decl::Value(Value::Color(c)) = decl {
                        style.placeholder = Some(*c);
                    }
                }
            }
        }
        styles[index] = style;
        vars[index] = Some(node_vars.clone());
        for pseudo in [Pseudo::Before, Pseudo::After] {
            let mut list: Vec<&Decl> = Vec::new();
            let mut ordered: Vec<_> = pseudo_matched.iter().filter(|m| m.0 == pseudo).collect();
            ordered.sort_by_key(|m| (m.1, m.2, m.3));
            for important in [false, true] {
                for &&(_, _, _, order) in &ordered {
                    list.extend(
                        rules[order]
                            .declarations
                            .iter()
                            .filter(|(i, _)| *i == important)
                            .map(|(_, d)| d),
                    );
                }
            }
            let Some(content) = list.iter().rev().find_map(|d| match d {
                Decl::Content(text) => Some(text.as_str()),
                _ => None,
            }) else {
                continue;
            };
            let Some(text) = content_text(content, node) else {
                continue;
            };
            let mut pseudo_style = Style {
                text: style.text,
                list_style: style.list_style,
                ..Style::default()
            };
            let resolved = resolve_values(&list, &node_vars);
            cascade(&resolved, &style, &mut pseudo_style, viewport);
            if pseudo_style.display == Display::None {
                continue;
            }
            generated.push((index, pseudo, pseudo_style, text));
        }
    }

    let mut extra = None;
    if !generated.is_empty() && nodes.len() + generated.len() * 2 < super::html::MAX_NODES {
        let mut copy: Vec<Node> = nodes.to_vec();
        for (parent, pseudo, style, text) in generated {
            let id = copy.len();
            let name = if pseudo == Pseudo::Before {
                "::before"
            } else {
                "::after"
            };
            copy.push(Node {
                kind: Kind::Element {
                    name: name.into(),
                    attributes: Vec::new(),
                },
                children: Vec::new(),
                parent: Some(parent),
            });
            styles.push(style);
            if !text.is_empty() {
                let text_id = copy.len();
                copy.push(Node {
                    kind: Kind::Text(text),
                    children: Vec::new(),
                    parent: Some(id),
                });
                copy[id].children.push(text_id);
                styles.push(Style {
                    text: style.text,
                    ..Style::default()
                });
            }
            if pseudo == Pseudo::Before {
                copy[parent].children.insert(0, id);
            } else {
                copy[parent].children.push(id);
            }
        }
        extra = Some(copy);
    }
    collapse_cell_borders(extra.as_deref().unwrap_or(nodes), &mut styles);
    Computed {
        styles,
        nodes: extra,
    }
}

/// In a `border-collapse: collapse` table neighbouring cells share one border:
/// only the first row and column draw their top and left edges.
fn collapse_cell_borders(nodes: &[Node], styles: &mut [Style]) {
    let mut changes = Vec::new();
    for index in 0..nodes.len() {
        if styles[index].display != Display::TableCell || !styles[index].border_collapse {
            continue;
        }
        let Some(row) = nodes[index].parent else {
            continue;
        };
        let is_cell = |id: usize| styles[id].display == Display::TableCell;
        let has_previous_cell = nodes[row]
            .children
            .iter()
            .take_while(|&&id| id != index)
            .any(|&id| is_cell(id));
        let in_first_row = |row: usize| -> bool {
            let is_row = |id: usize| styles[id].display == Display::TableRow;
            let Some(parent) = nodes[row].parent else {
                return true;
            };
            if nodes[parent]
                .children
                .iter()
                .take_while(|&&id| id != row)
                .any(|&id| is_row(id))
            {
                return false;
            }
            if styles[parent].display == Display::TableRowGroup {
                let Some(table) = nodes[parent].parent else {
                    return true;
                };
                return !nodes[table]
                    .children
                    .iter()
                    .take_while(|&&id| id != parent)
                    .any(|&id| styles[id].display == Display::TableRowGroup);
            }
            true
        };
        changes.push((index, has_previous_cell, !in_first_row(row)));
    }
    for (index, left, top) in changes {
        if left {
            styles[index].border[3].style = BorderStyle::None;
        }
        if top {
            styles[index].border[0].style = BorderStyle::None;
        }
    }
}

fn content_text(raw: &str, node: &Node) -> Option<String> {
    let raw = raw.trim();
    if raw == "none" || raw == "normal" {
        return None;
    }
    let mut result = String::new();
    for token in split_top(raw) {
        if let Some(quoted) = token
            .strip_prefix('"')
            .and_then(|t| t.strip_suffix('"'))
            .or_else(|| token.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')))
        {
            result.push_str(&unescape(quoted));
        } else if let Some(name) = token
            .strip_prefix("attr(")
            .and_then(|t| t.strip_suffix(')'))
        {
            result.push_str(node.attribute(name.trim()).unwrap_or(""));
        } else if token == "open-quote" {
            result.push('\u{201c}');
        } else if token == "close-quote" {
            result.push('\u{201d}');
        }
        if result.len() > 4096 {
            break;
        }
    }
    Some(result)
}

fn unescape(input: &str) -> String {
    let mut result = String::new();
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            result.push(c);
            continue;
        }
        let mut digits = String::new();
        while digits.len() < 6 {
            match chars.peek() {
                Some(d) if d.is_ascii_hexdigit() => {
                    digits.push(*d);
                    chars.next();
                }
                _ => break,
            }
        }
        if digits.is_empty() {
            if let Some(next) = chars.next() {
                result.push(next);
            }
        } else {
            if chars.peek() == Some(&' ') {
                chars.next();
            }
            if let Some(ch) = u32::from_str_radix(&digits, 16)
                .ok()
                .and_then(char::from_u32)
            {
                result.push(ch);
            }
        }
    }
    result
}

fn resolve_values(list: &[&Decl], vars: &Vars) -> Vec<Value> {
    let mut result = Vec::new();
    for decl in list {
        match decl {
            Decl::Value(value) => result.push(*value),
            Decl::Deferred(name, value) => {
                if let Some(text) = substitute(value, vars, 0) {
                    declaration(name, &text.to_ascii_lowercase(), &mut result);
                }
            }
            Decl::Custom(..) | Decl::Content(_) => {}
        }
    }
    result
}

/// Replace every `var(--name, fallback)`. `None` when a reference has no value.
fn substitute(input: &str, vars: &Vars, depth: usize) -> Option<String> {
    if depth > 8 {
        return None;
    }
    let mut result = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("var(") {
        result.push_str(&rest[..start]);
        let tail = &rest[start + 4..];
        let mut level = 0usize;
        let mut end = None;
        for (i, b) in tail.bytes().enumerate() {
            match b {
                b'(' => level += 1,
                b')' if level == 0 => {
                    end = Some(i);
                    break;
                }
                b')' => level -= 1,
                _ => {}
            }
        }
        let end = end?;
        let args = &tail[..end];
        let (name, fallback) = match args.split_once(',') {
            Some((name, fallback)) => (name.trim(), Some(fallback.trim())),
            None => (args.trim(), None),
        };
        let value = match vars.get(name) {
            Some(v) if !v.is_empty() => substitute(v, vars, depth + 1)?,
            _ => substitute(fallback?, vars, depth + 1)?,
        };
        result.push_str(&value);
        if result.len() > MAX_VAR_EXPANSION {
            return None;
        }
        rest = &tail[end + 1..];
    }
    result.push_str(rest);
    Some(result)
}

fn cascade(values: &[Value], parent: &Style, style: &mut Style, viewport: (f64, f64)) {
    // Relative font sizes always use the parent size, independent of other
    // declarations. Apply line height after the final font size.
    let mut explicit_size = false;
    for &value in values {
        if let Value::Size(length) = value {
            if let Some(size) = length.resolve(parent.text.size, parent.text.size, viewport) {
                style.text.size = size.clamp(1.0, 256.0);
                explicit_size = true;
            }
        }
    }
    let mut generic_monospace = false;
    for &value in values {
        if let Value::Family(family, generic) = value {
            generic_monospace = generic && family == 16;
        }
        apply(value, style, viewport);
    }
    if generic_monospace && !explicit_size && parent.text.flags & FAMILY_MASK != 16 {
        style.text.size = (parent.text.size * 13.0 / 16.0).clamp(1.0, 256.0);
    }
    // Reapply line height whose value depends on the final font size.
    for &value in values {
        if let Value::LineHeight(..) = value {
            apply(value, style, viewport);
        }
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

fn parse_sheet<'a>(
    mut sheet: &'a str,
    rules: &mut Vec<Rule<'a>>,
    origin: u8,
    viewport: (f64, f64),
    dark: bool,
    depth: usize,
) {
    while !sheet.trim_start().is_empty() && rules.len() < MAX_RULES {
        sheet = sheet.trim_start();
        let brace = sheet.find('{');
        if sheet.starts_with('@') {
            // Statement at-rules such as @import and @charset: a `;` before the next `{`. Only
            // look that far, or a sheet without semicolons is rescanned for every rule.
            if let Some(semicolon) = sheet[..brace.unwrap_or(sheet.len())].find(';') {
                sheet = &sheet[semicolon + 1..];
                continue;
            }
        }
        let Some(start) = brace else { break };
        let prelude = sheet[..start].trim();
        let body = &sheet[start + 1..];
        let Some(end) = closing_brace(body) else {
            break;
        };
        let contents = &body[..end];
        sheet = &body[end + 1..];
        if let Some(at) = prelude.strip_prefix('@') {
            let (name, query) = at
                .split_once(|c: char| c.is_ascii_whitespace() || c == '(')
                .map_or((at, ""), |(name, rest)| {
                    let split = at.len() - rest.len() - 1;
                    (name, &at[split..])
                });
            let name = name.to_ascii_lowercase();
            if depth < 4 {
                match name.as_str() {
                    "media" => {
                        if values::media_matches(query.trim(), viewport, dark) {
                            parse_sheet(contents, rules, origin, viewport, dark, depth + 1);
                        }
                    }
                    "supports" => {
                        let query = query.trim();
                        if !query.starts_with("not") && !query.contains("selector(") {
                            parse_sheet(contents, rules, origin, viewport, dark, depth + 1);
                        }
                    }
                    "layer" | "container" if !contents.trim().is_empty() => {
                        parse_sheet(contents, rules, origin, viewport, dark, depth + 1);
                    }
                    _ => {}
                }
            }
            continue;
        }
        let selectors = selectors::list(prelude).unwrap_or_default();
        let declarations = declarations(contents);
        if !selectors.is_empty() && !declarations.is_empty() {
            rules.push(Rule {
                selectors,
                declarations,
                origin,
            });
        }
    }
}

fn closing_brace(input: &str) -> Option<usize> {
    let mut depth = 0;
    let mut quote: Option<u8> = None;
    for (index, byte) in input.bytes().enumerate() {
        if let Some(q) = quote {
            if byte == q {
                quote = None;
            }
            continue;
        }
        match byte {
            b'"' | b'\'' => quote = Some(byte),
            b'{' => depth += 1,
            b'}' if depth == 0 => return Some(index),
            b'}' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn split_semicolons(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut start = 0;
    for (index, byte) in input.bytes().enumerate() {
        if let Some(q) = quote {
            if byte == q {
                quote = None;
            }
            continue;
        }
        match byte {
            b'"' | b'\'' => quote = Some(byte),
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b';' if depth == 0 => {
                parts.push(&input[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&input[start..]);
    parts
}

fn declarations(input: &str) -> Vec<(bool, Decl)> {
    let mut result = Vec::new();
    for item in split_semicolons(input) {
        let Some((name, raw_value)) = item.split_once(':') else {
            continue;
        };
        let name = name.trim();
        let value = raw_value.trim();
        let (value, important) = match value.rsplit_once('!') {
            Some((value, suffix)) if suffix.trim().eq_ignore_ascii_case("important") => {
                (value.trim(), true)
            }
            _ => (value, false),
        };
        if name.starts_with("--") {
            result.push((important, Decl::Custom(name.to_owned(), value.to_owned())));
            continue;
        }
        let name = name.to_ascii_lowercase();
        if name == "content" {
            result.push((important, Decl::Content(value.to_owned())));
            continue;
        }
        if value.contains("var(") {
            result.push((important, Decl::Deferred(name, value.to_owned())));
            continue;
        }
        let mut values = Vec::new();
        declaration(&name, &value.to_ascii_lowercase(), &mut values);
        result.extend(values.into_iter().map(|v| (important, Decl::Value(v))));
    }
    result
}

fn sides4<T: Copy>(parts: &[T]) -> Option<[T; 4]> {
    match *parts {
        [a] => Some([a; 4]),
        [a, b] => Some([a, b, a, b]),
        [a, b, c] => Some([a, b, c, b]),
        [a, b, c, d] => Some([a, b, c, d]),
        _ => None,
    }
}

fn side_index(name: &str) -> Option<usize> {
    match name {
        "top" => Some(0),
        "right" => Some(1),
        "bottom" => Some(2),
        "left" => Some(3),
        _ => None,
    }
}

fn border_style(v: &str) -> Option<BorderStyle> {
    match v {
        "none" | "hidden" => Some(BorderStyle::None),
        "solid" => Some(BorderStyle::Solid),
        "dashed" => Some(BorderStyle::Dashed),
        "dotted" => Some(BorderStyle::Dotted),
        "double" => Some(BorderStyle::Double),
        "groove" | "ridge" | "inset" | "outset" => Some(BorderStyle::Inset),
        _ => None,
    }
}

fn border_width(v: &str) -> Option<Length> {
    match v {
        "thin" => Some(Length::Px(1.0)),
        "medium" => Some(Length::Px(3.0)),
        "thick" => Some(Length::Px(5.0)),
        _ => length(v, false),
    }
}

/// Expand `border`, `border-top` and friends into longhands.
fn border_shorthand(sides: &[usize], v: &str, out: &mut Vec<Value>) {
    let mut width = Some(Length::Px(3.0));
    let mut style = BorderStyle::None;
    let mut border_color = Some(None);
    if v != "none" {
        for token in split_top(v) {
            if let Some(s) = border_style(token) {
                style = s;
            } else if let Some(w) = border_width(token) {
                width = Some(w);
            } else if let Some(c) = color_or_current(token) {
                border_color = Some(c);
            } else {
                return;
            }
        }
    }
    for &side in sides {
        if let Some(w) = width {
            out.push(Value::BorderWidth(side, w));
        }
        out.push(Value::BorderStyle(side, style));
        if let Some(c) = border_color {
            out.push(Value::BorderColor(side, c));
        }
    }
}

fn grid_line(v: &str) -> Option<GridLine> {
    let parts: Vec<&str> = v.split('/').map(str::trim).collect();
    let parse_one = |part: &str| -> Option<(i32, u32)> {
        if let Some(n) = part.strip_prefix("span ") {
            return Some((0, n.trim().parse().ok().filter(|n| (1..=64).contains(n))?));
        }
        if part == "auto" {
            return Some((0, 0));
        }
        Some((
            part.parse()
                .ok()
                .filter(|n: &i32| n.abs() <= 1000 && *n != 0)?,
            0,
        ))
    };
    let first = parse_one(parts.first()?)?;
    let second = match parts.get(1) {
        Some(part) => Some(parse_one(part)?),
        None => None,
    };
    let mut line = GridLine {
        start: first.0,
        end: 0,
        span: first.1,
    };
    if let Some((end, span)) = second {
        line.end = end;
        if span > 0 && first.1 == 0 {
            line.span = span;
        } else if span > 0 {
            line.span = first.1;
        }
    }
    Some(line)
}

fn declaration(name: &str, v: &str, result: &mut Vec<Value>) {
    let declaration = match name {
        "display" => display(v),
        "font-size" => size(v).map(Value::Size),
        "font" => {
            font(v, result);
            None
        }
        "line-height" => {
            if v == "normal" {
                Some(Value::LineHeight(None, None))
            } else if let Some(n) = number(v) {
                Some(Value::LineHeight(None, Some(n.max(0.0))))
            } else {
                length(v, false).map(|n| Value::LineHeight(Some(n), None))
            }
        }
        "color" => color(v).map(Value::Color),
        "background-color" => {
            color_or_current(v).and_then(|c| c.map(|c| Value::Background(Some(c))))
        }
        "background" => {
            background(v, result);
            None
        }
        "background-image" => {
            if v == "none" {
                Some(Value::Gradient(None))
            } else {
                linear_gradient(v).map(|g| Value::Gradient(Some(g)))
            }
        }
        "opacity" => opacity(v).map(Value::Opacity),
        "font-family" => Some(Value::Family(family(v), is_generic_monospace(v))),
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
        "text-decoration" | "text-decoration-line" => {
            let mut underline = false;
            let mut strike = false;
            for part in split_top(v) {
                match part {
                    "underline" => underline = true,
                    "line-through" => strike = true,
                    "none" | "overline" | "blink" => {}
                    other => {
                        if name == "text-decoration" {
                            if let Some(c) = color_or_current(other) {
                                result.push(Value::DecoColor(c));
                            }
                        }
                    }
                }
            }
            result.push(Value::Underline(underline));
            Some(Value::Strike(strike))
        }
        "text-decoration-color" => color_or_current(v).map(Value::DecoColor),
        "text-align" => match v {
            "start" | "left" | "justify" => Some(Value::Align(TextAlign::Start)),
            "center" | "-webkit-center" => Some(Value::Align(TextAlign::Center)),
            "end" | "right" => Some(Value::Align(TextAlign::End)),
            _ => None,
        },
        "text-transform" => match v {
            "none" => Some(Value::Transform(TextTransform::None)),
            "uppercase" => Some(Value::Transform(TextTransform::Upper)),
            "lowercase" => Some(Value::Transform(TextTransform::Lower)),
            "capitalize" => Some(Value::Transform(TextTransform::Capitalize)),
            _ => None,
        },
        "letter-spacing" => {
            if v == "normal" {
                Some(Value::LetterSpacing(Length::Px(0.0)))
            } else {
                length(v, false).map(Value::LetterSpacing)
            }
        }
        "white-space" => match v {
            "normal" => Some(Value::WhiteSpace(WhiteSpace::Normal)),
            "nowrap" => Some(Value::WhiteSpace(WhiteSpace::Nowrap)),
            "pre" => Some(Value::WhiteSpace(WhiteSpace::Pre)),
            "pre-wrap" | "break-spaces" => Some(Value::WhiteSpace(WhiteSpace::PreWrap)),
            "pre-line" => Some(Value::WhiteSpace(WhiteSpace::PreLine)),
            _ => None,
        },
        "visibility" => match v {
            "visible" => Some(Value::Visible(true)),
            "hidden" | "collapse" => Some(Value::Visible(false)),
            _ => None,
        },
        "vertical-align" => match v {
            "baseline" => Some(Value::VerticalAlign(VerticalAlign::Baseline)),
            "sub" => Some(Value::VerticalAlign(VerticalAlign::Sub)),
            "super" => Some(Value::VerticalAlign(VerticalAlign::Super)),
            "middle" => Some(Value::VerticalAlign(VerticalAlign::Middle)),
            "top" | "text-top" => Some(Value::VerticalAlign(VerticalAlign::Top)),
            "bottom" | "text-bottom" => Some(Value::VerticalAlign(VerticalAlign::Bottom)),
            _ => None,
        },
        "list-style" | "list-style-type" => v
            .split_ascii_whitespace()
            .find_map(list_style)
            .map(Value::ListStyle),
        "width" => length(v, true).map(Value::Width),
        "min-width" => length(v, true).map(Value::MinWidth),
        "max-width" if v == "none" => Some(Value::MaxWidth(Length::Auto)),
        "max-width" => length(v, false).map(Value::MaxWidth),
        "height" => length(v, true).map(Value::Height),
        "min-height" => length(v, true).map(Value::MinHeight),
        "max-height" if v == "none" => Some(Value::MaxHeight(Length::Auto)),
        "max-height" => length(v, false).map(Value::MaxHeight),
        "aspect-ratio" => {
            let ratio = match v.split_once('/') {
                Some((a, b)) => match (number(a.trim()), number(b.trim())) {
                    (Some(a), Some(b)) if b > 0.0 => Some(a / b),
                    _ => None,
                },
                None => number(v),
            };
            ratio.filter(|r| *r > 0.0).map(|r| Value::Aspect(Some(r)))
        }
        "box-sizing" => match v {
            "border-box" => Some(Value::BoxSizing(true)),
            "content-box" => Some(Value::BoxSizing(false)),
            _ => None,
        },
        "border-collapse" => match v {
            "collapse" => Some(Value::BorderCollapse(true)),
            "separate" => Some(Value::BorderCollapse(false)),
            _ => None,
        },
        "border-spacing" => split_top(v)
            .into_iter()
            .map(|p| length(p, false))
            .collect::<Option<Vec<_>>>()
            .and_then(|parts| match parts[..] {
                [a] => Some(Value::BorderSpacing(a, a)),
                [a, b] => Some(Value::BorderSpacing(a, b)),
                _ => None,
            }),
        "overflow" | "overflow-x" | "overflow-y" => {
            let first = v.split_ascii_whitespace().next().unwrap_or("");
            match first {
                "visible" => Some(Value::Clip(false)),
                "hidden" | "auto" | "scroll" | "clip" => Some(Value::Clip(true)),
                _ => None,
            }
        }
        "position" => match v {
            "static" => Some(Value::Position(Position::Static)),
            "relative" => Some(Value::Position(Position::Relative)),
            "absolute" => Some(Value::Position(Position::Absolute)),
            "fixed" => Some(Value::Position(Position::Fixed)),
            "sticky" | "-webkit-sticky" => Some(Value::Position(Position::Sticky)),
            _ => None,
        },
        "top" | "right" | "bottom" | "left" => {
            let side = side_index(name).unwrap_or(0);
            length(v, true).map(|l| Value::Inset(side, l))
        }
        "inset" => {
            if let Some(edges) = split_top(v)
                .into_iter()
                .map(|p| length(p, true))
                .collect::<Option<Vec<_>>>()
                .and_then(|p| sides4(&p))
            {
                for (i, edge) in edges.into_iter().enumerate() {
                    result.push(Value::Inset(i, edge));
                }
            }
            None
        }
        "z-index" => {
            if v == "auto" {
                Some(Value::ZIndex(None))
            } else {
                v.parse::<i32>().ok().map(|n| Value::ZIndex(Some(n)))
            }
        }
        "border" => {
            border_shorthand(&[0, 1, 2, 3], v, result);
            None
        }
        "border-top" | "border-right" | "border-bottom" | "border-left" => {
            if let Some(side) = name.strip_prefix("border-").and_then(side_index) {
                border_shorthand(&[side], v, result);
            }
            None
        }
        "border-width" => {
            if let Some(edges) = split_top(v)
                .into_iter()
                .map(border_width)
                .collect::<Option<Vec<_>>>()
                .and_then(|p| sides4(&p))
            {
                for (i, edge) in edges.into_iter().enumerate() {
                    result.push(Value::BorderWidth(i, edge));
                }
            }
            None
        }
        "border-style" => {
            if let Some(edges) = split_top(v)
                .into_iter()
                .map(border_style)
                .collect::<Option<Vec<_>>>()
                .and_then(|p| sides4(&p))
            {
                for (i, edge) in edges.into_iter().enumerate() {
                    result.push(Value::BorderStyle(i, edge));
                }
            }
            None
        }
        "border-color" => {
            if let Some(edges) = split_top(v)
                .into_iter()
                .map(color_or_current)
                .collect::<Option<Vec<_>>>()
                .and_then(|p| sides4(&p))
            {
                for (i, edge) in edges.into_iter().enumerate() {
                    result.push(Value::BorderColor(i, edge));
                }
            }
            None
        }
        "border-radius" => {
            let first = v.split('/').next().unwrap_or("");
            if let Some(corners) = split_top(first)
                .into_iter()
                .map(|p| length(p, false))
                .collect::<Option<Vec<_>>>()
                .and_then(|p| sides4(&p))
            {
                for (i, corner) in corners.into_iter().enumerate() {
                    result.push(Value::Radius(i, corner));
                }
            }
            None
        }
        "border-top-left-radius"
        | "border-top-right-radius"
        | "border-bottom-right-radius"
        | "border-bottom-left-radius" => {
            let corner = match name {
                "border-top-left-radius" => 0,
                "border-top-right-radius" => 1,
                "border-bottom-right-radius" => 2,
                _ => 3,
            };
            v.split_ascii_whitespace()
                .next()
                .and_then(|t| length(t, false))
                .map(|l| Value::Radius(corner, l))
        }
        "box-shadow" => shadows(v).map(Value::Shadow),
        "outline" | "outline-width" | "outline-style" | "outline-color" | "outline-offset" => {
            // Focus rings use the outline: approximate with a box shadow ring.
            if name == "outline" {
                let mut ring_color = Some(None);
                let mut ring_width = Some(Length::Px(3.0));
                let mut visible = true;
                for token in split_top(v) {
                    if token == "none" || token == "0" {
                        visible = false;
                    } else if border_style(token).is_some() {
                    } else if let Some(c) = color_or_current(token) {
                        ring_color = Some(c);
                    } else if let Some(w) = border_width(token) {
                        ring_width = Some(w);
                    }
                }
                let width = match ring_width {
                    Some(Length::Px(w)) => w,
                    _ => 3.0,
                };
                result.push(Value::Shadow(if visible && ring_color.is_some() {
                    [
                        Some(Shadow {
                            x: 0.0,
                            y: 0.0,
                            blur: 0.0,
                            spread: width,
                            color: ring_color.unwrap_or(None),
                            inset: false,
                        }),
                        None,
                    ]
                } else {
                    [None; 2]
                }));
            }
            None
        }
        "flex-direction" => flex_direction(v).map(Value::FlexDirection),
        "flex-wrap" => match v {
            "nowrap" => Some(Value::FlexWrap(false)),
            "wrap" | "wrap-reverse" => Some(Value::FlexWrap(true)),
            _ => None,
        },
        "flex-flow" => {
            for part in v.split_ascii_whitespace() {
                if let Some(direction) = flex_direction(part) {
                    result.push(Value::FlexDirection(direction));
                } else if part == "wrap" || part == "wrap-reverse" {
                    result.push(Value::FlexWrap(true));
                } else if part == "nowrap" {
                    result.push(Value::FlexWrap(false));
                }
            }
            None
        }
        "justify-content" => match v {
            "normal" | "start" | "flex-start" | "left" => Some(Value::FlexJustify(Justify::Start)),
            "end" | "flex-end" | "right" => Some(Value::FlexJustify(Justify::End)),
            "center" => Some(Value::FlexJustify(Justify::Center)),
            "space-between" => Some(Value::FlexJustify(Justify::Between)),
            "space-around" => Some(Value::FlexJustify(Justify::Around)),
            "space-evenly" => Some(Value::FlexJustify(Justify::Evenly)),
            _ => None,
        },
        "align-items" => align(v).map(Value::FlexAlignItems),
        "justify-items" => align(v).map(Value::JustifyItems),
        "place-items" => {
            if let Some(a) = v.split_ascii_whitespace().next().and_then(align) {
                result.push(Value::FlexAlignItems(a));
                result.push(Value::JustifyItems(a));
            }
            None
        }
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
        "row-gap" | "grid-row-gap" => gap(v).map(|value| Value::FlexGap(0, value)),
        "column-gap" | "grid-column-gap" => gap(v).map(|value| Value::FlexGap(1, value)),
        "gap" | "grid-gap" => {
            let mut tokens = v.split_ascii_whitespace();
            if let Some(row) = tokens.next().and_then(gap) {
                let column = tokens.next().map_or(Some(row), gap);
                if let Some(column) = column.filter(|_| tokens.next().is_none()) {
                    result.extend([Value::FlexGap(0, row), Value::FlexGap(1, column)]);
                }
            }
            None
        }
        "grid-template-columns" => tracks(v).map(Value::GridColumns),
        "grid-template-rows" => tracks(v).map(Value::GridRows),
        "grid-template" => {
            if let Some((rows, columns)) = v.split_once('/') {
                if let (Some(r), Some(c)) = (tracks(rows.trim()), tracks(columns.trim())) {
                    result.push(Value::GridRows(r));
                    result.push(Value::GridColumns(c));
                }
            }
            None
        }
        "grid-auto-rows" => Some(Value::GridAutoRow(
            split_top(v)
                .first()
                .and_then(|t| tracks(t))
                .map(|t| t.tracks[0]),
        )),
        "grid-column" => grid_line(v).map(Value::GridColumn),
        "grid-row" => grid_line(v).map(Value::GridRow),
        "grid-column-start" | "grid-column-end" | "grid-row-start" | "grid-row-end" => {
            // Treat each longhand as a one-sided line.
            let line = grid_line(v);
            line.map(|l| {
                let target = if name.ends_with("start") {
                    l
                } else {
                    GridLine {
                        start: 0,
                        end: if l.span > 0 { 0 } else { l.start },
                        span: l.span,
                    }
                };
                if name.starts_with("grid-column") {
                    Value::GridColumn(target)
                } else {
                    Value::GridRow(target)
                }
            })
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
            if let Some(side) = name.strip_prefix("margin-").and_then(side_index) {
                length(v, true).map(|length| Value::Margin(side, length))
            } else if let Some(side) = name.strip_prefix("padding-").and_then(side_index) {
                length(v, false).map(|length| Value::Padding(side, length))
            } else if let Some(rest) = name.strip_prefix("border-") {
                let (side, property) = rest.split_once('-').unwrap_or((rest, ""));
                match (side_index(side), property) {
                    (Some(side), "width") => border_width(v).map(|w| Value::BorderWidth(side, w)),
                    (Some(side), "style") => border_style(v).map(|s| Value::BorderStyle(side, s)),
                    (Some(side), "color") => {
                        color_or_current(v).map(|c| Value::BorderColor(side, c))
                    }
                    _ => None,
                }
            } else {
                None
            }
        }
    };
    if let Some(declaration) = declaration {
        result.push(declaration);
    }
}

fn display(v: &str) -> Option<Value> {
    let (d, root) = match v {
        "none" => (Display::None, false),
        "block" => (Display::Block, false),
        "flow-root" => (Display::Block, true),
        "flex" => (Display::Flex, false),
        "inline-flex" => (Display::InlineFlex, false),
        "grid" => (Display::Grid, false),
        "inline-grid" => (Display::InlineGrid, false),
        "inline" | "contents" | "ruby" => (Display::Inline, false),
        "inline-block" => (Display::InlineBlock, false),
        "list-item" => (Display::ListItem, false),
        "table" => (Display::Table, false),
        "inline-table" => (Display::InlineTable, false),
        "table-row-group" | "table-header-group" | "table-footer-group" => {
            (Display::TableRowGroup, false)
        }
        "table-row" => (Display::TableRow, false),
        "table-cell" => (Display::TableCell, false),
        "table-caption" => (Display::Block, false),
        "table-column" | "table-column-group" => (Display::None, false),
        _ => return None,
    };
    Some(Value::Display(d, root))
}

fn list_style(v: &str) -> Option<ListStyle> {
    match v {
        "none" => Some(ListStyle::None),
        "disc" => Some(ListStyle::Disc),
        "circle" => Some(ListStyle::Circle),
        "square" => Some(ListStyle::Square),
        "decimal" => Some(ListStyle::Decimal),
        "decimal-leading-zero" => Some(ListStyle::DecimalZero),
        "lower-alpha" | "lower-latin" => Some(ListStyle::LowerAlpha),
        "upper-alpha" | "upper-latin" => Some(ListStyle::UpperAlpha),
        "lower-roman" => Some(ListStyle::LowerRoman),
        "upper-roman" => Some(ListStyle::UpperRoman),
        _ => None,
    }
}

fn background(v: &str, result: &mut Vec<Value>) {
    let mut color_value = Some(None);
    let mut gradient = None;
    for token in split_top(v) {
        if token.starts_with("linear-gradient(") || token.starts_with("-webkit-linear-gradient(") {
            gradient = Some(linear_gradient(token));
        } else if token.starts_with("url(")
            || token.starts_with("radial-gradient(")
            || token.starts_with("conic-gradient(")
        {
            gradient = Some(None);
        } else if let Some(c) = color_or_current(token) {
            color_value = Some(c);
        }
    }
    result.push(Value::Background(color_value.flatten()));
    result.push(Value::Gradient(gradient.flatten()));
}

fn family(input: &str) -> u32 {
    for name in input
        .split(',')
        .map(|part| part.trim_matches([' ', '"', '\'']))
    {
        match name {
            "system-ui" | "sans-serif" | "-apple-system" | "blinkmacsystemfont" | "arial"
            | "helvetica" | "helvetica neue" | "segoe ui" | "roboto" | "inter"
            | "ui-sans-serif" | "verdana" | "tahoma" | "trebuchet ms" | "sf pro text"
            | "sf pro display" => return 8,
            "serif" | "times" | "times new roman" | "georgia" | "ui-serif" => return 0,
            "monospace" | "menlo" | "courier" | "courier new" | "monaco" | "consolas"
            | "ui-monospace" | "sfmono-regular" | "sf mono" => return 16,
            _ => {}
        }
    }
    0
}

fn is_generic_monospace(input: &str) -> bool {
    input.trim().trim_matches(['"', '\'']) == "monospace"
}

fn font(input: &str, result: &mut Vec<Value>) {
    let tokens = split_top(input);
    let mut style = Vec::new();
    for (position, part) in tokens.iter().enumerate() {
        let (font_size, line_height) = part
            .split_once('/')
            .map_or((*part, None), |(size, height)| (size, Some(height)));
        if let Some(size) = size(font_size) {
            // The font shorthand resets omitted font-style and font-weight.
            result.push(Value::Bold(false));
            result.push(Value::Italic(false));
            result.extend(style);
            result.push(Value::Size(size));
            let (px, factor) = match line_height {
                None | Some("normal") => (None, None),
                Some(height) => match number(height) {
                    Some(n) => (None, Some(n.max(0.0))),
                    None => (length(height, false), None),
                },
            };
            result.push(Value::LineHeight(px, factor));
            let remaining = tokens[position + 1..].join(" ");
            result.push(Value::Family(
                family(&remaining),
                is_generic_monospace(&remaining),
            ));
            return;
        }
        match *part {
            "normal" | "small-caps" | "condensed" | "expanded" => {}
            "bold" | "bolder" => style.push(Value::Bold(true)),
            "lighter" => style.push(Value::Bold(false)),
            "italic" | "oblique" => style.push(Value::Italic(true)),
            other => match number(other) {
                Some(n) if (1.0..=1000.0).contains(&n) => style.push(Value::Bold(n >= 600.0)),
                _ => return,
            },
        }
    }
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
        "start" | "flex-start" | "self-start" | "baseline" | "first baseline" | "left" => {
            Some(Align::Start)
        }
        "end" | "flex-end" | "self-end" | "right" => Some(Align::End),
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
        "xx-small" => Some(Length::Px(9.0)),
        "x-small" => Some(Length::Px(10.0)),
        "small" => Some(Length::Px(13.0)),
        "medium" => Some(Length::Px(16.0)),
        "large" => Some(Length::Px(18.0)),
        "x-large" => Some(Length::Px(24.0)),
        "xx-large" => Some(Length::Px(32.0)),
        "xxx-large" => Some(Length::Px(48.0)),
        "larger" => Some(Length::Em(1.2)),
        "smaller" => Some(Length::Em(0.83333)),
        _ => length(input, false),
    }
}

fn sides(input: &str, auto: bool) -> Option<[Length; 4]> {
    let parts: Vec<_> = split_top(input)
        .into_iter()
        .map(|part| length(part, auto))
        .collect::<Option<_>>()?;
    sides4(&parts)
}

fn apply(value: Value, style: &mut Style, viewport: (f64, f64)) {
    let flag = |flags: &mut u32, mask: u32, enabled: bool| {
        *flags = (*flags & !mask) | if enabled { mask } else { 0 };
    };
    match value {
        Value::Display(display, root) => {
            style.display = display;
            style.flow_root = root;
        }
        Value::LineHeight(length, factor) => {
            style.text.line_height = match (length, factor) {
                (_, Some(n)) => LineHeight::Factor(n.min(1024.0)),
                (Some(l), None) => l
                    .resolve(style.text.size, style.text.size, viewport)
                    .map_or(LineHeight::Normal, |n| LineHeight::Px(n.clamp(0.0, 4096.0))),
                (None, None) => LineHeight::Normal,
            }
        }
        Value::Color(color) => {
            style.text.color = color;
            style.own_color = Some(color);
        }
        Value::Background(color) => style.background = color,
        Value::Gradient(gradient) => style.gradient = gradient,
        Value::Opacity(opacity) => style.opacity = opacity,
        Value::Family(family, _) => style.text.flags = (style.text.flags & !FAMILY_MASK) | family,
        Value::Bold(enabled) => flag(&mut style.text.flags, FLAG_BOLD, enabled),
        Value::Italic(enabled) => flag(&mut style.text.flags, FLAG_ITALIC, enabled),
        Value::Underline(enabled) => flag(&mut style.text.flags, FLAG_UNDERLINE, enabled),
        Value::Strike(enabled) => flag(&mut style.text.flags, FLAG_STRIKE, enabled),
        Value::DecoColor(color) => style.text.deco_color = color,
        Value::Align(align) => style.text.align = align,
        Value::Width(length) => style.width = length,
        Value::MinWidth(length) => style.min_width = length,
        Value::MaxWidth(length) => style.max_width = length,
        Value::Height(length) => style.height = length,
        Value::MinHeight(length) => style.min_height = length,
        Value::MaxHeight(length) => style.max_height = length,
        Value::Margin(side, length) => style.margin[side] = length,
        Value::Padding(side, length) => style.padding[side] = length,
        Value::BorderWidth(side, length) => {
            style.border[side].width = length
                .resolve(0.0, style.text.size, viewport)
                .map_or(3.0, |w| w.clamp(0.0, 1000.0))
        }
        Value::BorderStyle(side, border) => style.border[side].style = border,
        Value::BorderColor(side, color) => style.border[side].color = color,
        Value::Radius(corner, length) => style.radius[corner] = length,
        Value::Shadow(shadow) => style.shadow = shadow,
        Value::Position(position) => style.position = position,
        Value::Inset(side, length) => style.inset[side] = length,
        Value::ZIndex(z) => style.z_index = z,
        Value::BoxSizing(border_box) => style.border_box = border_box,
        Value::Clip(clip) => style.clip = clip,
        Value::BorderCollapse(collapse) => style.border_collapse = collapse,
        Value::BorderSpacing(h, v) => {
            let size = style.text.size;
            style.border_spacing = (
                h.resolve(size, size, viewport)
                    .unwrap_or(0.0)
                    .clamp(0.0, 256.0),
                v.resolve(size, size, viewport)
                    .unwrap_or(0.0)
                    .clamp(0.0, 256.0),
            );
        }
        Value::VerticalAlign(align) => style.vertical_align = align,
        Value::ListStyle(list) => style.list_style = list,
        Value::LetterSpacing(length) => {
            style.text.letter_spacing = length
                .resolve(0.0, style.text.size, viewport)
                .map_or(0.0, |n| n.clamp(-50.0, 50.0))
        }
        Value::WhiteSpace(space) => style.text.white_space = space,
        Value::Transform(transform) => style.text.transform = transform,
        Value::Visible(visible) => style.text.visible = visible,
        Value::Aspect(ratio) => style.aspect = ratio,
        Value::FlexDirection(direction) => style.flex.direction = direction,
        Value::FlexWrap(wrap) => style.flex.wrap = wrap,
        Value::FlexJustify(justify) => style.flex.justify = justify,
        Value::FlexAlignItems(align) => style.flex.align_items = align,
        Value::FlexAlignSelf(align) => style.flex.align_self = align,
        Value::FlexBasis(length) => style.flex.basis = length,
        Value::FlexGrow(grow) => style.flex.grow = grow,
        Value::FlexShrink(shrink) => style.flex.shrink = shrink,
        Value::FlexGap(axis, length) => style.flex.gap[axis] = length,
        Value::GridColumns(tracks) => style.grid.columns = tracks,
        Value::GridRows(tracks) => style.grid.rows = tracks,
        Value::GridAutoRow(track) => style.grid.auto_row = track,
        Value::GridColumn(line) => style.grid.column = line,
        Value::GridRow(line) => style.grid.row = line,
        Value::JustifyItems(align) => style.grid.justify_items = align,
        Value::Size(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::html::parse;

    fn style_of(page: &str, tag: &str) -> Style {
        let nodes = parse(page).unwrap();
        let index = nodes.iter().position(|n| n.name() == tag).unwrap();
        compute(&nodes, (800.0, 600.0))[index]
    }

    #[test]
    fn important_declarations_override_normal_inline_styles() {
        let nodes = parse("<style>#target { color: red !important; margin: 3px !important } div { color: blue }</style><div id='target' style='color: blue; margin-left: 9px'></div>").unwrap();
        let index = nodes.iter().position(|n| n.name() == "div").unwrap();
        let style = compute(&nodes, (800.0, 600.0))[index];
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
        let style = compute(&nodes, (800.0, 600.0))[index];
        assert_eq!(style.text.flags & 3, 0);
    }

    #[test]
    fn parses_rgb_colors_and_alpha() {
        assert_eq!(color("rgb(255, 0, 128)"), Some(0xff0080ff));
        assert_eq!(color("rgb(100% 0% 50% / 50%)"), Some(0xff008080));
        assert_eq!(color("rgba(0, 128, 255, .25)"), Some(0x0080ff40));
        assert_eq!(color("rgb(1, 2)"), None);
    }

    #[test]
    fn custom_properties_inherit_and_var_falls_back() {
        let page = "<style>:root{--c:#00f;--pad:4px} .a{--c:#0f0} p{color:var(--c);padding:var(--pad) var(--missing, 7px);margin-left:calc(var(--pad) * 2)}</style><div class=a><p>x</p></div><p id=o>y</p>";
        let nodes = parse(page).unwrap();
        let styles = compute(&nodes, (800.0, 600.0));
        let paragraphs: Vec<usize> = (0..nodes.len())
            .filter(|&i| nodes[i].name() == "p")
            .collect();
        assert_eq!(styles[paragraphs[0]].text.color, 0x00ff00ff);
        assert_eq!(styles[paragraphs[1]].text.color, 0x0000ffff);
        let p = styles[paragraphs[0]];
        assert_eq!(p.padding[0].resolve(0.0, 16.0, (1.0, 1.0)), Some(4.0));
        assert_eq!(p.padding[1].resolve(0.0, 16.0, (1.0, 1.0)), Some(7.0));
        assert_eq!(p.margin[3].resolve(0.0, 16.0, (1.0, 1.0)), Some(8.0));
    }

    #[test]
    fn circular_and_missing_variables_are_ignored() {
        let page = "<style>div{--a:var(--b);--b:var(--a);color:var(--a);width:var(--nope)}</style><div></div>";
        let s = style_of(page, "div");
        assert_eq!(s.text.color, 0x000000ff);
        assert!(matches!(s.width, Length::Auto));
    }

    #[test]
    fn media_rules_apply_only_when_the_viewport_matches() {
        let page = "<style>@media (max-width: 600px){p{color:red}} @media (min-width: 700px){p{color:blue}} @import url(x.css); p{margin:0}</style><p></p>";
        let nodes = parse(page).unwrap();
        let i = nodes.iter().position(|n| n.name() == "p").unwrap();
        assert_eq!(compute(&nodes, (800.0, 600.0))[i].text.color, 0x0000ffff);
        assert_eq!(compute(&nodes, (500.0, 600.0))[i].text.color, 0xff0000ff);
        // The statement at-rule must not swallow the following rule.
        assert!(matches!(
            compute(&nodes, (500.0, 600.0))[i].margin[0],
            Length::Px(0.0)
        ));
    }

    #[test]
    fn dark_scheme_media_and_light_dark() {
        let page = "<style>@media (prefers-color-scheme: dark){p{background:#111}} p{color:light-dark(#222, #eee)}</style><p></p>";
        let nodes = parse(page).unwrap();
        let i = nodes.iter().position(|n| n.name() == "p").unwrap();
        let light = compute_all(&nodes, (800.0, 600.0), false, |_| None).styles[i];
        let dark = compute_all(&nodes, (800.0, 600.0), true, |_| None).styles[i];
        assert_eq!(light.background, None);
        assert_eq!(light.text.color, 0x222222ff);
        assert_eq!(dark.background, Some(0x111111ff));
        assert_eq!(dark.text.color, 0xeeeeeeff);
    }

    #[test]
    fn border_shorthands_expand_and_use_currentcolor() {
        let s = style_of(
            "<style>div{border:2px dashed red;border-left:4px solid;border-radius:3px 5px;color:blue}</style><div></div>",
            "div",
        );
        assert_eq!(s.border[0].width, 2.0);
        assert_eq!(s.border[0].style, BorderStyle::Dashed);
        assert_eq!(s.border[0].color, Some(0xff0000ff));
        assert_eq!(s.border[3].width, 4.0);
        assert_eq!(s.border[3].style, BorderStyle::Solid);
        assert_eq!(s.border[3].color, None);
        assert!(matches!(s.radius[1], Length::Px(5.0)));
        assert!(matches!(s.radius[2], Length::Px(3.0)));
        let none = style_of(
            "<style>div{border:1px solid red;border:none}</style><div></div>",
            "div",
        );
        assert_eq!(none.border_widths(), [0.0; 4]);
    }

    #[test]
    fn pseudo_elements_generate_boxes_with_content() {
        let nodes = parse("<style>p::before{content:'\\201C'; color:red} p:after{content:attr(data-x)}</style><p data-x=end>mid</p>").unwrap();
        let computed = compute_all(&nodes, (800.0, 600.0), false, |_| None);
        let all = computed.nodes.expect("generated nodes");
        let p = all.iter().position(|n| n.name() == "p").unwrap();
        let kids: Vec<&str> = all[p].children.iter().map(|&c| all[c].name()).collect();
        assert_eq!(kids, ["::before", "", "::after"]);
        let before = all[p].children[0];
        let Kind::Text(text) = &all[all[before].children[0]].kind else {
            panic!("generated text")
        };
        assert_eq!(text, "\u{201c}");
        assert_eq!(computed.styles[before].text.color, 0xff0000ff);
    }

    #[test]
    fn user_agent_defaults_match_the_browser_stylesheet() {
        let ul = style_of("<ul><li></li></ul>", "ul");
        assert_eq!(ul.padding[3].resolve(0.0, 16.0, (1.0, 1.0)), Some(40.0));
        assert_eq!(ul.display, Display::Block);
        let li = style_of("<ul><li></li></ul>", "li");
        assert_eq!(li.display, Display::ListItem);
        let code = style_of("<p><code>x</code></p>", "code");
        assert_eq!(code.text.size, 13.0);
        assert_eq!(code.text.flags & FAMILY_MASK, 16);
        let author = style_of(
            "<style>code{font-family:Menlo, monospace}</style><code>x</code>",
            "code",
        );
        assert_eq!(author.text.size, 16.0);
        let hidden = style_of("<div hidden></div>", "div");
        assert_eq!(hidden.display, Display::None);
    }

    #[test]
    fn selectors_and_line_height_factors_inherit_correctly() {
        let page = "<style>body{line-height:1.5} small{font-size:10px}</style><body><small>x</small></body>";
        let s = style_of(page, "small");
        assert_eq!(s.text.line_height, LineHeight::Factor(1.5));
        assert_eq!(s.text.line_height.resolve(s.text.size), Some(15.0));
    }

    #[test]
    fn grid_and_flex_wrap_declarations_parse() {
        let s = style_of(
            "<style>div{display:grid;grid-template-columns:repeat(2,1fr) 10px;gap:4px 8px;flex-wrap:wrap;grid-column:2 / span 2}</style><div></div>",
            "div",
        );
        assert_eq!(s.display, Display::Grid);
        assert_eq!(s.grid.columns.count, 3);
        assert!(s.flex.wrap);
        assert_eq!(s.grid.column.start, 2);
        assert_eq!(s.grid.column.span, 2);
    }
}
