//! CSS value parsing shared by the cascade: numbers, lengths with `calc()`,
//! colors, gradients, shadows, grid tracks and media queries. Every parser is
//! total: malformed input yields `None` and never panics.

use std::cell::Cell;

thread_local! {
    static VIEWPORT: Cell<(f64, f64)> = const { Cell::new((800.0, 600.0)) };
    static DARK: Cell<bool> = const { Cell::new(false) };
}

/// Environment used while parsing a sheet: `vw`-style units inside `min()` and
/// `light-dark()` need to know the viewport and color scheme.
pub(super) fn set_environment(viewport: (f64, f64), dark: bool) {
    VIEWPORT.with(|v| v.set(viewport));
    DARK.with(|d| d.set(dark));
}

pub(super) fn dark() -> bool {
    DARK.with(Cell::get)
}

fn viewport() -> (f64, f64) {
    VIEWPORT.with(Cell::get)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Calc {
    pub px: f32,
    pub em: f32,
    pub pct: f32,
    pub vw: f32,
    pub vh: f32,
}

#[derive(Clone, Copy, Debug)]
pub enum Length {
    Auto,
    Px(f64),
    Em(f64),
    Rem(f64),
    Percent(f64),
    Vw(f64),
    Vh(f64),
    Calc(Calc),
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
            Self::Calc(c) => Some(
                f64::from(c.px)
                    + f64::from(c.em) * font
                    + f64::from(c.pct) * basis / 100.0
                    + f64::from(c.vw) * viewport.0 / 100.0
                    + f64::from(c.vh) * viewport.1 / 100.0,
            ),
        }
    }

    pub fn is_percent(self) -> bool {
        match self {
            Self::Percent(_) => true,
            Self::Calc(c) => c.pct != 0.0,
            _ => false,
        }
    }
}

pub fn number(input: &str) -> Option<f64> {
    input
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .map(|n| n.clamp(-1_000_000.0, 1_000_000.0))
}

/// Split on whitespace outside parentheses and quotes.
pub fn split_top(input: &str) -> Vec<&str> {
    split_on(input, |c| c.is_ascii_whitespace())
}

/// Split on commas outside parentheses and quotes.
pub fn split_commas(input: &str) -> Vec<&str> {
    split_on(input, |c| c == ',')
}

fn split_on(input: &str, separator: impl Fn(char) -> bool) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut start = 0;
    for (index, c) in input.char_indices() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
                continue;
            }
            None => {}
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if depth == 0 && separator(c) => {
                if index > start {
                    parts.push(input[start..index].trim());
                }
                start = index + c.len_utf8();
            }
            _ => {}
        }
    }
    if start < input.len() {
        parts.push(input[start..].trim());
    }
    parts.retain(|part| !part.is_empty());
    parts
}

struct Term {
    calc: Calc,
    /// A plain number: only `calc.px` is meaningful.
    plain: bool,
}

pub fn length(input: &str, auto: bool) -> Option<Length> {
    if auto && input == "auto" {
        return Some(Length::Auto);
    }
    if input == "0" {
        return Some(Length::Px(0.0));
    }
    if let Some(inner) = function_args(input, "calc") {
        let term = calc_sum(&mut Cursor::new(inner))?;
        return (!term.plain)
            .then_some(Length::Calc(term.calc))
            .map(simplify);
    }
    for name in ["min", "max", "clamp"] {
        if let Some(inner) = function_args(input, name) {
            return css_function(name, inner);
        }
    }
    let split = input
        .bytes()
        .position(|b| !(b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-' | b'e')))
        .unwrap_or(input.len());
    // `e` belongs to numbers only when followed by a digit; units such as `em` do not.
    let split = fix_exponent(input, split);
    let n = number(&input[..split])?;
    dimension(n, &input[split..])
}

fn fix_exponent(input: &str, split: usize) -> usize {
    let bytes = input.as_bytes();
    let mut end = split;
    // Back off over an `e` that starts a unit such as `em`.
    while end > 0 && bytes[end - 1] == b'e' {
        end -= 1;
    }
    if end < split && bytes.get(end + 1).is_some_and(u8::is_ascii_digit) {
        return split;
    }
    end
}

fn dimension(n: f64, unit: &str) -> Option<Length> {
    match unit {
        "px" => Some(Length::Px(n)),
        "em" => Some(Length::Em(n)),
        "rem" => Some(Length::Rem(n)),
        "ch" | "ex" => Some(Length::Em(n * 0.5)),
        "%" => Some(Length::Percent(n)),
        "vw" | "dvw" | "svw" | "lvw" => Some(Length::Vw(n)),
        "vh" | "dvh" | "svh" | "lvh" => Some(Length::Vh(n)),
        "vmin" => {
            let (w, h) = viewport();
            Some(if w < h { Length::Vw(n) } else { Length::Vh(n) })
        }
        "vmax" => {
            let (w, h) = viewport();
            Some(if w > h { Length::Vw(n) } else { Length::Vh(n) })
        }
        "pt" => Some(Length::Px(n * 4.0 / 3.0)),
        "pc" => Some(Length::Px(n * 16.0)),
        "in" => Some(Length::Px(n * 96.0)),
        "cm" => Some(Length::Px(n * 96.0 / 2.54)),
        "mm" => Some(Length::Px(n * 96.0 / 25.4)),
        "q" => Some(Length::Px(n * 96.0 / 101.6)),
        _ => None,
    }
}

fn simplify(length: Length) -> Length {
    if let Length::Calc(c) = length {
        if c.em == 0.0 && c.pct == 0.0 && c.vw == 0.0 && c.vh == 0.0 {
            return Length::Px(f64::from(c.px));
        }
    }
    length
}

fn function_args<'a>(input: &'a str, name: &str) -> Option<&'a str> {
    let rest = input.strip_prefix(name)?.trim_start().strip_prefix('(')?;
    rest.strip_suffix(')')
}

fn css_function(name: &str, inner: &str) -> Option<Length> {
    let args = split_commas(inner);
    let mut values = Vec::new();
    for arg in &args {
        let term = calc_sum(&mut Cursor::new(arg))?;
        if term.plain || term.calc.em != 0.0 || term.calc.pct != 0.0 {
            return None;
        }
        values.push(term.calc);
    }
    let px = |c: &Calc| {
        let (w, h) = viewport();
        f64::from(c.px) + f64::from(c.vw) * w / 100.0 + f64::from(c.vh) * h / 100.0
    };
    let evaluated: Vec<f64> = values.iter().map(px).collect();
    let result = match (name, evaluated.as_slice()) {
        ("min", [first, rest @ ..]) => rest.iter().fold(*first, |a, b| a.min(*b)),
        ("max", [first, rest @ ..]) => rest.iter().fold(*first, |a, b| a.max(*b)),
        ("clamp", [low, value, high]) => value.min(*high).max(*low),
        _ => return None,
    };
    Some(Length::Px(result))
}

struct Cursor<'a> {
    input: &'a str,
    depth: usize,
}

impl<'a> Cursor<'a> {
    fn new(input: &'a str) -> Self {
        Self { input, depth: 0 }
    }

    fn skip(&mut self) {
        self.input = self.input.trim_start();
    }
}

fn calc_sum(cursor: &mut Cursor) -> Option<Term> {
    let mut total = calc_product(cursor)?;
    loop {
        cursor.skip();
        let Some(op) = cursor
            .input
            .chars()
            .next()
            .filter(|c| matches!(c, '+' | '-'))
        else {
            return Some(total);
        };
        cursor.input = &cursor.input[1..];
        let next = calc_product(cursor)?;
        if total.plain != next.plain {
            return None;
        }
        let sign = if op == '+' { 1.0 } else { -1.0 };
        total.calc = add(total.calc, scale(next.calc, sign));
    }
}

fn calc_product(cursor: &mut Cursor) -> Option<Term> {
    let mut total = calc_atom(cursor)?;
    loop {
        cursor.skip();
        let Some(op) = cursor
            .input
            .chars()
            .next()
            .filter(|c| matches!(c, '*' | '/'))
        else {
            return Some(total);
        };
        cursor.input = &cursor.input[1..];
        let next = calc_atom(cursor)?;
        if op == '*' {
            total = match (total.plain, next.plain) {
                (true, _) => Term {
                    calc: scale(next.calc, f64::from(total.calc.px)),
                    plain: next.plain,
                },
                (false, true) => Term {
                    calc: scale(total.calc, f64::from(next.calc.px)),
                    plain: false,
                },
                _ => return None,
            };
        } else {
            if !next.plain || next.calc.px == 0.0 {
                return None;
            }
            total.calc = scale(total.calc, 1.0 / f64::from(next.calc.px));
        }
    }
}

fn calc_atom(cursor: &mut Cursor) -> Option<Term> {
    cursor.skip();
    if cursor.input.starts_with('(') {
        cursor.depth += 1;
        if cursor.depth > 16 {
            return None;
        }
        cursor.input = &cursor.input[1..];
        let inner = calc_sum(cursor)?;
        cursor.skip();
        cursor.input = cursor.input.strip_prefix(')')?;
        cursor.depth -= 1;
        return Some(inner);
    }
    if let Some(rest) = cursor.input.strip_prefix("calc(") {
        cursor.depth += 1;
        if cursor.depth > 16 {
            return None;
        }
        cursor.input = rest;
        let inner = calc_sum(cursor)?;
        cursor.skip();
        cursor.input = cursor.input.strip_prefix(')')?;
        cursor.depth -= 1;
        return Some(inner);
    }
    let end = cursor
        .input
        .find(|c: char| c.is_ascii_whitespace() || matches!(c, '+' | '*' | '/' | '(' | ')'))
        .map_or(cursor.input.len(), |i| i.max(1));
    // A sign belongs to the number it precedes; split on `-` only after a number.
    let mut end = end;
    let skip = cursor.input.chars().next().map_or(0, char::len_utf8);
    if let Some(minus) = cursor.input[skip.min(end)..end].find('-') {
        let candidate = minus + skip;
        let prev = cursor.input.as_bytes()[candidate - 1];
        if !prev.eq_ignore_ascii_case(&b'e') {
            end = candidate;
        }
    }
    let token = &cursor.input[..end];
    cursor.input = &cursor.input[end..];
    if token.is_empty() {
        return None;
    }
    if let Some(n) = number(token) {
        return Some(Term {
            calc: Calc {
                px: n as f32,
                ..Calc::default()
            },
            plain: true,
        });
    }
    let split = fix_exponent(
        token,
        token
            .bytes()
            .position(|b| !(b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-' | b'e')))
            .unwrap_or(token.len()),
    );
    let n = number(&token[..split])?;
    let mut calc = Calc::default();
    match dimension(n, &token[split..])? {
        Length::Px(n) => calc.px = n as f32,
        Length::Em(n) => calc.em = n as f32,
        Length::Rem(n) => calc.px = (n * 16.0) as f32,
        Length::Percent(n) => calc.pct = n as f32,
        Length::Vw(n) => calc.vw = n as f32,
        Length::Vh(n) => calc.vh = n as f32,
        _ => return None,
    }
    Some(Term { calc, plain: false })
}

fn scale(c: Calc, factor: f64) -> Calc {
    let f = factor as f32;
    Calc {
        px: c.px * f,
        em: c.em * f,
        pct: c.pct * f,
        vw: c.vw * f,
        vh: c.vh * f,
    }
}

fn add(a: Calc, b: Calc) -> Calc {
    Calc {
        px: a.px + b.px,
        em: a.em + b.em,
        pct: a.pct + b.pct,
        vw: a.vw + b.vw,
        vh: a.vh + b.vh,
    }
}

pub fn opacity(input: &str) -> Option<f64> {
    let value = input.trim();
    let parsed = if let Some(percent) = value.strip_suffix('%') {
        number(percent)? / 100.0
    } else {
        number(value)?
    };
    Some(parsed.clamp(0.0, 1.0))
}

/// Parses a color; `None` means the input was not a color. `currentcolor` is
/// reported by [`color_or_current`].
pub fn color(input: &str) -> Option<u32> {
    let input = input.trim();
    if let Some(values) = function_args(input, "light-dark") {
        let parts = split_commas(values);
        let [light, dark_value] = parts[..] else {
            return None;
        };
        return color(if dark() { dark_value } else { light });
    }
    if let Some(hex) = input.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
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
    for prefix in ["rgb", "rgba"] {
        if let Some(args) = function_args(input, prefix) {
            return rgb_function(args);
        }
    }
    for prefix in ["hsl", "hsla"] {
        if let Some(args) = function_args(input, prefix) {
            return hsl_function(args);
        }
    }
    named_color(input)
}

/// `Some(None)` is `currentcolor`.
pub fn color_or_current(input: &str) -> Option<Option<u32>> {
    if input.eq_ignore_ascii_case("currentcolor") {
        Some(None)
    } else {
        color(input).map(Some)
    }
}

fn color_parts(args: &str) -> Vec<String> {
    args.replace([',', '/'], " ")
        .split_ascii_whitespace()
        .map(str::to_owned)
        .collect()
}

fn alpha_part(parts: &[String]) -> Option<u32> {
    if parts.len() == 4 {
        Some((opacity(&parts[3])? * 255.0).round() as u32)
    } else {
        Some(255)
    }
}

fn rgb_function(args: &str) -> Option<u32> {
    let parts = color_parts(args);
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
    Some(
        channel(&parts[0])? << 24
            | channel(&parts[1])? << 16
            | channel(&parts[2])? << 8
            | alpha_part(&parts)?,
    )
}

fn hsl_function(args: &str) -> Option<u32> {
    let parts = color_parts(args);
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    let hue_text = parts[0].trim_end_matches("deg");
    let mut hue = if let Some(turn) = hue_text.strip_suffix("turn") {
        number(turn)? * 360.0
    } else if let Some(rad) = hue_text.strip_suffix("rad") {
        number(rad)?.to_degrees()
    } else {
        number(hue_text)?
    };
    hue = hue.rem_euclid(360.0);
    let percent =
        |s: &str| number(s.strip_suffix('%').unwrap_or(s)).map(|n| (n / 100.0).clamp(0.0, 1.0));
    let saturation = percent(&parts[1])?;
    let lightness = percent(&parts[2])?;
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let x = chroma * (1.0 - ((hue / 60.0) % 2.0 - 1.0).abs());
    let m = lightness - chroma / 2.0;
    let (r, g, b) = match (hue / 60.0) as u32 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let byte = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    Some(byte(r) << 24 | byte(g) << 16 | byte(b) << 8 | alpha_part(&parts)?)
}

fn named_color(name: &str) -> Option<u32> {
    if name == "transparent" {
        return Some(0);
    }
    let lower = name.to_ascii_lowercase();
    NAMED_COLORS
        .binary_search_by(|(candidate, _)| (*candidate).cmp(lower.as_str()))
        .ok()
        .map(|index| NAMED_COLORS[index].1 << 8 | 255)
}

// Sorted by name for binary search.
const NAMED_COLORS: [(&str, u32); 148] = [
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xa9a9a9),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xadff2f),
    ("grey", 0x808080),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightgrey", 0xd3d3d3),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];

/// Maximum color stops kept for a gradient.
pub const MAX_STOPS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gradient {
    /// CSS angle in degrees: 0 points up, 90 points right.
    pub angle: f64,
    /// `to top right` style corners resolve against the box at paint time.
    pub corner: Option<(i8, i8)>,
    pub count: usize,
    pub stops: [(f32, u32); MAX_STOPS],
}

pub fn linear_gradient(input: &str) -> Option<Gradient> {
    let args = function_args(input, "linear-gradient")
        .or_else(|| function_args(input, "-webkit-linear-gradient"))?;
    let parts = split_commas(args);
    let mut index = 0;
    let mut angle = 180.0;
    let mut corner = None;
    if let Some(first) = parts.first() {
        if let Some(value) = angle_value(first) {
            angle = value;
            index = 1;
        } else if let Some(side) = first.strip_prefix("to ") {
            let mut dx = 0;
            let mut dy = 0;
            for word in side.split_ascii_whitespace() {
                match word {
                    "left" => dx = -1,
                    "right" => dx = 1,
                    "top" => dy = -1,
                    "bottom" => dy = 1,
                    _ => return None,
                }
            }
            angle = match (dx, dy) {
                (0, -1) => 0.0,
                (1, 0) => 90.0,
                (0, 1) => 180.0,
                (-1, 0) => 270.0,
                (_, _) if dx != 0 && dy != 0 => {
                    corner = Some((dx, dy));
                    90.0
                }
                _ => return None,
            };
            index = 1;
        }
    }
    let mut colors: Vec<(Option<f32>, u32)> = Vec::new();
    for part in &parts[index..] {
        let tokens = split_top(part);
        let (color_text, positions) = match tokens.split_first() {
            Some((first, rest)) => (*first, rest),
            None => return None,
        };
        let Some(value) = color(color_text) else {
            // Interpolation hints (a lone percentage) are ignored.
            if opacity_like_percent(color_text).is_some() {
                continue;
            }
            return None;
        };
        let position = positions
            .first()
            .and_then(|p| p.strip_suffix('%'))
            .and_then(number);
        colors.push((position.map(|p| p as f32 / 100.0), value));
        if let Some(second) = positions
            .get(1)
            .and_then(|p| p.strip_suffix('%'))
            .and_then(number)
        {
            colors.push((Some(second as f32 / 100.0), value));
        }
    }
    if colors.len() < 2 || colors.len() > MAX_STOPS {
        return None;
    }
    let last = colors.len() - 1;
    if colors[0].0.is_none() {
        colors[0].0 = Some(0.0);
    }
    if colors[last].0.is_none() {
        colors[last].0 = Some(1.0);
    }
    // Fill unspecified positions evenly between known neighbors; keep monotonic.
    let mut start = 0;
    while start < last {
        let mut end = start + 1;
        while colors[end].0.is_none() {
            end += 1;
        }
        let (from, to) = (colors[start].0.unwrap_or(0.0), colors[end].0.unwrap_or(1.0));
        for (offset, entry) in colors[start + 1..end].iter_mut().enumerate() {
            entry.0 = Some(from + (to - from) * (offset + 1) as f32 / (end - start) as f32);
        }
        start = end;
    }
    let mut stops = [(0.0, 0); MAX_STOPS];
    let mut previous = 0.0f32;
    for (slot, (position, value)) in stops.iter_mut().zip(&colors) {
        previous = position.unwrap_or(previous).max(previous);
        *slot = (previous, *value);
    }
    Some(Gradient {
        angle,
        corner,
        count: colors.len(),
        stops,
    })
}

fn opacity_like_percent(input: &str) -> Option<f64> {
    input.strip_suffix('%').and_then(number)
}

fn angle_value(input: &str) -> Option<f64> {
    if let Some(v) = input.strip_suffix("deg") {
        number(v)
    } else if let Some(v) = input.strip_suffix("grad") {
        number(v).map(|n| n * 0.9)
    } else if let Some(v) = input.strip_suffix("rad") {
        number(v).map(f64::to_degrees)
    } else if let Some(v) = input.strip_suffix("turn") {
        number(v).map(|n| n * 360.0)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub x: f64,
    pub y: f64,
    pub blur: f64,
    pub spread: f64,
    pub color: Option<u32>,
    pub inset: bool,
}

/// Up to two shadows are kept.
pub fn shadows(input: &str) -> Option<[Option<Shadow>; 2]> {
    if input == "none" {
        return Some([None; 2]);
    }
    let mut result = [None; 2];
    let mut count = 0;
    for part in split_commas(input) {
        let mut numbers = Vec::new();
        let mut shadow_color = None;
        let mut inset = false;
        for token in split_top(part) {
            if token == "inset" {
                inset = true;
            } else if let Some(Length::Px(px)) = length(token, false) {
                numbers.push(px);
            } else if let Some(c) = color_or_current(token) {
                shadow_color = Some(c);
            } else {
                return None;
            }
        }
        if numbers.len() < 2 || numbers.len() > 4 {
            return None;
        }
        if count < 2 {
            result[count] = Some(Shadow {
                x: numbers[0],
                y: numbers[1],
                blur: numbers.get(2).copied().unwrap_or(0.0).max(0.0),
                spread: numbers.get(3).copied().unwrap_or(0.0),
                color: shadow_color.unwrap_or(None),
                inset,
            });
            count += 1;
        }
    }
    Some(result)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Track {
    Px(f64),
    Fr(f64),
    Percent(f64),
    Auto,
}

pub const MAX_TRACKS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tracks {
    pub count: usize,
    pub tracks: [Track; MAX_TRACKS],
    /// `repeat(auto-fill | auto-fit, minmax(min, 1fr))`: minimum track size.
    pub auto_repeat: Option<f64>,
}

impl Default for Tracks {
    fn default() -> Self {
        Self {
            count: 0,
            tracks: [Track::Auto; MAX_TRACKS],
            auto_repeat: None,
        }
    }
}

fn track(token: &str) -> Option<Track> {
    if token == "auto" || token == "min-content" || token == "max-content" {
        return Some(Track::Auto);
    }
    if let Some(fr) = token.strip_suffix("fr") {
        return number(fr).filter(|n| *n >= 0.0).map(Track::Fr);
    }
    if let Some(args) = function_args(token, "minmax") {
        let parts = split_commas(args);
        let [low, high] = parts[..] else { return None };
        return match track(high)? {
            Track::Fr(n) => Some(Track::Fr(n)),
            Track::Auto => track(low),
            other => Some(other),
        };
    }
    match length(token, false)? {
        Length::Px(n) => Some(Track::Px(n)),
        Length::Percent(n) => Some(Track::Percent(n)),
        Length::Em(n) => Some(Track::Px(n * 16.0)),
        Length::Rem(n) => Some(Track::Px(n * 16.0)),
        Length::Vw(n) => Some(Track::Px(n * viewport().0 / 100.0)),
        Length::Vh(n) => Some(Track::Px(n * viewport().1 / 100.0)),
        _ => None,
    }
}

pub fn tracks(input: &str) -> Option<Tracks> {
    let mut result = Tracks::default();
    if input == "none" {
        return Some(result);
    }
    for token in split_top(input) {
        if let Some(args) = function_args(token, "repeat") {
            let parts = split_commas(args);
            let [times, body] = parts[..] else {
                return None;
            };
            if times == "auto-fill" || times == "auto-fit" {
                let min = match body.strip_prefix("minmax(") {
                    Some(inner) => {
                        let inner = inner.strip_suffix(')')?;
                        split_commas(inner).first().copied()?
                    }
                    None => body,
                };
                match track(min)? {
                    Track::Px(n) if n > 0.0 => result.auto_repeat = Some(n),
                    _ => return None,
                }
                continue;
            }
            let times: usize = times
                .parse()
                .ok()
                .filter(|n| (1..=MAX_TRACKS).contains(n))?;
            let inner: Vec<Track> = split_top(body)
                .into_iter()
                .map(track)
                .collect::<Option<_>>()?;
            for _ in 0..times {
                for item in &inner {
                    if result.count == MAX_TRACKS {
                        return None;
                    }
                    result.tracks[result.count] = *item;
                    result.count += 1;
                }
            }
        } else if token.starts_with('[') {
            // Line names are not supported; skip them.
        } else {
            if result.count == MAX_TRACKS {
                return None;
            }
            result.tracks[result.count] = track(token)?;
            result.count += 1;
        }
    }
    (result.count > 0 || result.auto_repeat.is_some()).then_some(result)
}

/// Does a `@media` prelude match the viewport?
pub fn media_matches(query: &str, viewport: (f64, f64), dark_scheme: bool) -> bool {
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return true;
    }
    split_commas(&query)
        .into_iter()
        .any(|part| media_one(part, viewport, dark_scheme))
}

fn media_one(query: &str, viewport: (f64, f64), dark_scheme: bool) -> bool {
    let mut negate = false;
    let mut result = true;
    let mut rest = query.trim();
    if let Some(stripped) = rest.strip_prefix("not ") {
        negate = true;
        rest = stripped.trim();
    }
    if let Some(stripped) = rest.strip_prefix("only ") {
        rest = stripped.trim();
    }
    let mut remaining = rest;
    loop {
        remaining = remaining.trim_start();
        if remaining.is_empty() {
            break;
        }
        if let Some(stripped) = remaining.strip_prefix("and ") {
            remaining = stripped;
            continue;
        }
        if let Some(inner) = remaining.strip_prefix('(') {
            let mut depth = 1;
            let mut end = None;
            for (i, c) in inner.char_indices() {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = Some(i);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let Some(end) = end else {
                result = false;
                break;
            };
            result &= media_feature(inner[..end].trim(), viewport, dark_scheme);
            remaining = &inner[end + 1..];
        } else {
            let end = remaining
                .find(|c: char| c.is_ascii_whitespace())
                .unwrap_or(remaining.len());
            let word = &remaining[..end];
            result &= matches!(word, "all" | "screen");
            remaining = &remaining[end..];
        }
    }
    result != negate
}

fn media_length(text: &str) -> Option<f64> {
    let text = text.trim();
    if text == "0" {
        return Some(0.0);
    }
    match length(text, false)? {
        Length::Px(n) => Some(n),
        Length::Em(n) | Length::Rem(n) => Some(n * 16.0),
        _ => None,
    }
}

fn media_feature(feature: &str, viewport: (f64, f64), dark_scheme: bool) -> bool {
    let (width, height) = viewport;
    // Range syntax: (width >= 600px), (400px <= width <= 800px).
    for op in [">=", "<=", ">", "<", "="] {
        let pieces: Vec<&str> = feature.split(op).collect();
        if pieces.len() == 2 && !feature.contains(':') {
            let (name, bound, flipped) = if matches!(pieces[0].trim(), "width" | "height") {
                (pieces[0].trim(), pieces[1], false)
            } else if matches!(pieces[1].trim(), "width" | "height") {
                (pieces[1].trim(), pieces[0], true)
            } else {
                continue;
            };
            let Some(bound) = media_length(bound) else {
                return false;
            };
            let actual = if name == "width" { width } else { height };
            let (l, r) = if flipped {
                (bound, actual)
            } else {
                (actual, bound)
            };
            return match op {
                ">=" => l >= r,
                "<=" => l <= r,
                ">" => l > r,
                "<" => l < r,
                _ => (l - r).abs() < 0.01,
            };
        }
    }
    let Some((name, value)) = feature.split_once(':') else {
        return match feature.trim() {
            "color" | "hover" | "any-hover" => true,
            _ => false,
        };
    };
    let (name, value) = (name.trim(), value.trim());
    let measure = |axis: f64| media_length(value).map(|n| (axis, n));
    match name {
        "min-width" => measure(width).is_some_and(|(a, n)| a >= n),
        "max-width" => measure(width).is_some_and(|(a, n)| a <= n),
        "width" => measure(width).is_some_and(|(a, n)| (a - n).abs() < 0.01),
        "min-height" => measure(height).is_some_and(|(a, n)| a >= n),
        "max-height" => measure(height).is_some_and(|(a, n)| a <= n),
        "height" => measure(height).is_some_and(|(a, n)| (a - n).abs() < 0.01),
        "orientation" => match value {
            "portrait" => height >= width,
            "landscape" => width > height,
            _ => false,
        },
        "prefers-color-scheme" => match value {
            "dark" => dark_scheme,
            "light" => !dark_scheme,
            _ => false,
        },
        "prefers-reduced-motion" => value == "no-preference",
        "hover" | "any-hover" => value == "hover",
        "pointer" | "any-pointer" => value == "fine",
        "min-resolution" | "-webkit-min-device-pixel-ratio" | "min-device-pixel-ratio" => {
            let ratio = value
                .strip_suffix("dppx")
                .or_else(|| value.strip_suffix('x'))
                .unwrap_or(value);
            number(ratio).is_some_and(|n| n <= 1.0)
        }
        "max-resolution" | "-webkit-max-device-pixel-ratio" => {
            let ratio = value
                .strip_suffix("dppx")
                .or_else(|| value.strip_suffix('x'))
                .unwrap_or(value);
            number(ratio).is_some_and(|n| n >= 1.0)
        }
        "color" | "min-color" => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(input: &str) -> Option<f64> {
        length(input, true)?.resolve(200.0, 10.0, (1000.0, 500.0))
    }

    #[test]
    fn calc_combines_units_and_precedence() {
        assert_eq!(px("calc(100% - 20px)"), Some(180.0));
        assert_eq!(px("calc(1em + 2px * 3)"), Some(16.0));
        assert_eq!(px("calc((10px + 10px) * 2)"), Some(40.0));
        assert_eq!(px("calc(50% / 4 + 1vw)"), Some(35.0));
        assert_eq!(px("calc(10px + 5)"), None);
        assert_eq!(px("calc(10px / 0)"), None);
        assert_eq!(px("calc(1px"), None);
    }

    #[test]
    fn calc_terms_starting_with_a_multibyte_character_are_rejected_not_sliced() {
        // Found by fuzzing: a non-ASCII first character put the sign search inside a character.
        assert_eq!(px("calc(\u{663}fr - 1px)"), None);
        assert_eq!(px("calc(\u{663}-1px)"), None);
    }

    #[test]
    fn min_max_clamp_resolve_viewport_units() {
        set_environment((1000.0, 500.0), false);
        assert_eq!(px("min(10vw, 80px)"), Some(80.0));
        assert_eq!(px("max(10vw, 80px)"), Some(100.0));
        assert_eq!(px("clamp(100px, 5vw, 300px)"), Some(100.0));
        assert_eq!(px("min(10%, 80px)"), None);
    }

    #[test]
    fn units_convert_to_pixels() {
        assert_eq!(px("1.5em"), Some(15.0));
        assert_eq!(px("12pt"), Some(16.0));
        assert_eq!(px("1in"), Some(96.0));
        assert_eq!(px("2e1px"), Some(20.0));
        assert_eq!(px("1e"), None);
    }

    #[test]
    fn colors_cover_named_hsl_and_light_dark() {
        assert_eq!(color("rebeccapurple"), Some(0x663399ff));
        assert_eq!(color("RED"), Some(0xff0000ff));
        assert_eq!(color("hsl(120, 100%, 25%)"), Some(0x008000ff));
        assert_eq!(color("hsla(0 100% 50% / 50%)"), Some(0xff000080));
        assert_eq!(color("#abcd"), Some(0xaabbccdd));
        assert_eq!(color("#12"), None);
        assert_eq!(color_or_current("currentColor"), Some(None));
        set_environment((800.0, 600.0), true);
        assert_eq!(color("light-dark(#fff, #000)"), Some(0x000000ff));
        set_environment((800.0, 600.0), false);
        assert_eq!(color("light-dark(#fff, #000)"), Some(0xffffffff));
        for pair in NAMED_COLORS.windows(2) {
            assert!(
                pair[0].0 < pair[1].0,
                "{} must sort before {}",
                pair[0].0,
                pair[1].0
            );
        }
    }

    #[test]
    fn gradients_parse_directions_and_even_stops() {
        let g = linear_gradient("linear-gradient(to right, red, #00f 50%, white)").unwrap();
        assert_eq!(g.angle, 90.0);
        assert_eq!(g.count, 3);
        assert_eq!(g.stops[0], (0.0, 0xff0000ff));
        assert_eq!(g.stops[1].0, 0.5);
        assert_eq!(g.stops[2], (1.0, 0xffffffff));
        let g = linear_gradient("linear-gradient(45deg, red 20%, blue 20% 60%, green)").unwrap();
        assert_eq!(g.count, 4);
        assert!(linear_gradient("linear-gradient(red)").is_none());
        assert!(linear_gradient("linear-gradient(to nowhere, red, blue)").is_none());
    }

    #[test]
    fn shadows_keep_two_layers_and_reject_garbage() {
        let s = shadows("0 1px 3px rgba(0,0,0,.2), inset 0 0 0 1px red, 1px 1px black").unwrap();
        assert_eq!(s[0].unwrap().blur, 3.0);
        assert!(s[1].unwrap().inset);
        assert_eq!(shadows("none"), Some([None; 2]));
        assert!(shadows("nonsense").is_none());
        assert!(shadows("1px").is_none());
    }

    #[test]
    fn grid_tracks_expand_repeat_and_auto_fill() {
        let t = tracks("1fr repeat(2, 100px 50%) minmax(10px, 2fr)").unwrap();
        assert_eq!(t.count, 6);
        assert_eq!(t.tracks[0], Track::Fr(1.0));
        assert_eq!(t.tracks[2], Track::Percent(50.0));
        assert_eq!(t.tracks[5], Track::Fr(2.0));
        let t = tracks("repeat(auto-fill, minmax(120px, 1fr))").unwrap();
        assert_eq!(t.auto_repeat, Some(120.0));
        assert!(tracks("repeat(99, 1fr)").is_none());
    }

    #[test]
    fn media_queries_follow_viewport_and_scheme() {
        let v = (700.0, 500.0);
        assert!(media_matches("screen and (min-width: 600px)", v, false));
        assert!(!media_matches("(max-width: 600px)", v, false));
        assert!(media_matches("print, (width >= 700px)", v, false));
        assert!(media_matches("not print", v, false));
        assert!(media_matches("(prefers-color-scheme: dark)", v, true));
        assert!(!media_matches("(prefers-color-scheme: dark)", v, false));
        assert!(media_matches("(orientation: landscape)", v, false));
        assert!(!media_matches("(min-width: 50em)", v, false));
        assert!(!media_matches("(unknown-feature: 1)", v, false));
    }
}
