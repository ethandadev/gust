//! A backtracking ECMAScript regular expression engine.
//!
//! Patterns compile to a small instruction set that runs on an explicit backtrack
//! stack, so matching never recurses with the input length. Every execution is bounded
//! by a step budget and a backtrack stack limit.

const MAX_CODE_POINT: u32 = 0x10_FFFF;
const MAX_BACKTRACK_ENTRIES: usize = 2_000_000;
const MAX_PROGRAM: usize = 1 << 20;
const MAX_LOOK_DEPTH: usize = 64;

#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Flags {
    pub global: bool,
    pub ignore_case: bool,
    pub multiline: bool,
    pub dot_all: bool,
    pub unicode: bool,
    pub unicode_sets: bool,
    pub sticky: bool,
    pub has_indices: bool,
}

impl Flags {
    pub(super) fn parse(text: &str) -> Option<Flags> {
        let mut flags = Flags::default();
        for ch in text.chars() {
            let slot = match ch {
                'g' => &mut flags.global,
                'i' => &mut flags.ignore_case,
                'm' => &mut flags.multiline,
                's' => &mut flags.dot_all,
                'u' => &mut flags.unicode,
                'v' => &mut flags.unicode_sets,
                'y' => &mut flags.sticky,
                'd' => &mut flags.has_indices,
                _ => return None,
            };
            if *slot {
                return None;
            }
            *slot = true;
        }
        if flags.unicode && flags.unicode_sets {
            return None;
        }
        Some(flags)
    }

    fn unicode_mode(&self) -> bool {
        self.unicode || self.unicode_sets
    }
}

#[derive(Debug)]
pub(super) enum Failure {
    /// The step or memory budget ran out.
    Limit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Property {
    Any,
    Ascii,
    AsciiHexDigit,
    Alphabetic,
    Uppercase,
    Lowercase,
    Number,
    DecimalNumber,
    WhiteSpace,
    Control,
    Punctuation,
    Symbol,
    Letter,
    Mark,
    Separator,
}

impl Property {
    fn lookup(name: &str, value: Option<&str>) -> Option<Property> {
        let key = match value {
            Some(value) => match name {
                "General_Category" | "gc" => value,
                _ => return None,
            },
            None => name,
        };
        Some(match key {
            "Any" => Property::Any,
            "ASCII" => Property::Ascii,
            "ASCII_Hex_Digit" | "AHex" => Property::AsciiHexDigit,
            "Alphabetic" | "Alpha" => Property::Alphabetic,
            "Uppercase" | "Upper" | "Uppercase_Letter" | "Lu" => Property::Uppercase,
            "Lowercase" | "Lower" | "Lowercase_Letter" | "Ll" => Property::Lowercase,
            "Number" | "N" => Property::Number,
            "Decimal_Number" | "Nd" | "digit" => Property::DecimalNumber,
            "White_Space" | "space" | "Space_Separator" | "Zs" => Property::WhiteSpace,
            "Control" | "Cc" | "cntrl" => Property::Control,
            "Punctuation" | "P" | "punct" => Property::Punctuation,
            "Symbol" | "S" => Property::Symbol,
            "Letter" | "L" => Property::Letter,
            "Mark" | "M" | "Combining_Mark" => Property::Mark,
            "Separator" | "Z" => Property::Separator,
            _ => return None,
        })
    }

    fn test(self, code: u32) -> bool {
        let Some(ch) = char::from_u32(code) else {
            return matches!(self, Property::Any);
        };
        match self {
            Property::Any => true,
            Property::Ascii => ch.is_ascii(),
            Property::AsciiHexDigit => ch.is_ascii_hexdigit(),
            Property::Alphabetic | Property::Letter => ch.is_alphabetic(),
            Property::Uppercase => ch.is_uppercase(),
            Property::Lowercase => ch.is_lowercase(),
            Property::Number => ch.is_numeric(),
            Property::DecimalNumber => {
                ch.is_ascii_digit()
                    || (ch.is_numeric()
                        && !ch.is_ascii()
                        && ch.to_string().chars().all(char::is_numeric)
                        && is_decimal_digit(code))
            }
            Property::WhiteSpace | Property::Separator => ch.is_whitespace(),
            Property::Control => ch.is_control(),
            Property::Punctuation => ch.is_ascii_punctuation() && !"$+<=>^`|~".contains(ch),
            Property::Symbol => "$+<=>^`|~".contains(ch),
            Property::Mark => {
                matches!(code, 0x300..=0x36F | 0x483..=0x489 | 0x591..=0x5BD | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
            }
        }
    }
}

fn is_decimal_digit(code: u32) -> bool {
    matches!(code, 0x30..=0x39 | 0x660..=0x669 | 0x6F0..=0x6F9 | 0x966..=0x96F | 0xFF10..=0xFF19)
}

#[derive(Clone, Debug, Default)]
struct ClassSet {
    ranges: Vec<(u32, u32)>,
    props: Vec<(Property, bool)>,
    negated: bool,
}

impl ClassSet {
    fn contains(&self, code: u32) -> bool {
        self.ranges
            .iter()
            .any(|&(low, high)| low <= code && code <= high)
            || self
                .props
                .iter()
                .any(|&(prop, negate)| prop.test(code) != negate)
    }
}

#[derive(Debug)]
enum Node {
    Empty,
    Char(u32),
    Any,
    Class(ClassSet),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Group(Box<Node>, Option<usize>),
    Repeat {
        node: Box<Node>,
        min: u32,
        max: Option<u32>,
        greedy: bool,
        groups: (usize, usize),
    },
    LineStart,
    LineEnd,
    WordBoundary(bool),
    Look {
        node: Box<Node>,
        behind: bool,
        negate: bool,
    },
    BackRef(usize),
    NamedBackRef(String),
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    unicode: bool,
    ignore_case: bool,
    groups: usize,
    total_groups: usize,
    has_named: bool,
    names: Vec<(String, usize)>,
    depth: usize,
}

type ParseResult<T> = Result<T, String>;

fn is_syntax_char(ch: char) -> bool {
    "^$\\.*+?()[]{}|/".contains(ch)
}

fn digit_ranges() -> Vec<(u32, u32)> {
    vec![(0x30, 0x39)]
}

fn word_ranges() -> Vec<(u32, u32)> {
    vec![(0x30, 0x39), (0x41, 0x5A), (0x5F, 0x5F), (0x61, 0x7A)]
}

fn space_ranges() -> Vec<(u32, u32)> {
    vec![
        (0x09, 0x0D),
        (0x20, 0x20),
        (0xA0, 0xA0),
        (0x1680, 0x1680),
        (0x2000, 0x200A),
        (0x2028, 0x2029),
        (0x202F, 0x202F),
        (0x205F, 0x205F),
        (0x3000, 0x3000),
        (0xFEFF, 0xFEFF),
    ]
}

fn complement(ranges: &[(u32, u32)], max: u32) -> Vec<(u32, u32)> {
    let mut sorted = ranges.to_vec();
    sorted.sort_unstable();
    let mut result = Vec::new();
    let mut next = 0u32;
    for (low, high) in sorted {
        if low > next {
            result.push((next, low - 1));
        }
        next = next.max(high.saturating_add(1));
    }
    if next <= max {
        result.push((next, max));
    }
    result
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn eat(&mut self, ch: char) -> bool {
        if self.peek() == Some(ch) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn scan_groups(&mut self) {
        let mut index = 0;
        let mut in_class = false;
        while index < self.chars.len() {
            match self.chars[index] {
                '\\' => index += 1,
                '[' => in_class = true,
                ']' => in_class = false,
                '(' if !in_class => {
                    if self.chars.get(index + 1) != Some(&'?') {
                        self.total_groups += 1;
                    } else if self.chars.get(index + 2) == Some(&'<')
                        && !matches!(self.chars.get(index + 3), Some('=') | Some('!'))
                    {
                        self.total_groups += 1;
                        self.has_named = true;
                    }
                }
                _ => {}
            }
            index += 1;
        }
    }

    fn disjunction(&mut self) -> ParseResult<Node> {
        self.depth += 1;
        if self.depth > 200 {
            return Err("pattern nesting is too deep".into());
        }
        let mut alternatives = vec![self.alternative()?];
        while self.eat('|') {
            alternatives.push(self.alternative()?);
        }
        self.depth -= 1;
        Ok(if alternatives.len() == 1 {
            alternatives.pop().unwrap()
        } else {
            Node::Alt(alternatives)
        })
    }

    fn alternative(&mut self) -> ParseResult<Node> {
        let mut items = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == '|' || ch == ')' {
                break;
            }
            items.push(self.term()?);
        }
        Ok(match items.len() {
            0 => Node::Empty,
            1 => items.pop().unwrap(),
            _ => Node::Seq(items),
        })
    }

    fn try_braces(&mut self) -> Option<(u32, Option<u32>)> {
        let start = self.pos;
        if !self.eat('{') {
            return None;
        }
        let number = |this: &mut Self| -> Option<u32> {
            let begin = this.pos;
            let mut value: u64 = 0;
            while let Some(digit) = this.peek().and_then(|ch| ch.to_digit(10)) {
                value = (value * 10 + u64::from(digit)).min(u64::from(u32::MAX));
                this.pos += 1;
            }
            (this.pos > begin).then_some(value as u32)
        };
        let result = (|| {
            let min = number(self)?;
            let max = if self.eat(',') {
                if self.peek() == Some('}') {
                    None
                } else {
                    Some(number(self)?)
                }
            } else {
                Some(min)
            };
            self.eat('}').then_some((min, max))
        })();
        if result.is_none() {
            self.pos = start;
        }
        result
    }

    fn term(&mut self) -> ParseResult<Node> {
        let group_start = self.groups;
        let ch = self.peek().expect("term");
        let (atom, quantifiable) = match ch {
            '^' => {
                self.pos += 1;
                (Node::LineStart, false)
            }
            '$' => {
                self.pos += 1;
                (Node::LineEnd, false)
            }
            '(' => self.group()?,
            '.' => {
                self.pos += 1;
                (Node::Any, true)
            }
            '[' => (self.class()?, true),
            '\\' => self.atom_escape()?,
            '*' | '+' | '?' => return Err("nothing to repeat".into()),
            '{' => {
                if self.unicode || self.try_braces_peek() {
                    return Err("nothing to repeat".into());
                }
                self.pos += 1;
                (Node::Char('{' as u32), true)
            }
            '}' | ']' => {
                if self.unicode {
                    return Err("lone quantifier brackets".into());
                }
                self.pos += 1;
                (Node::Char(ch as u32), true)
            }
            _ => {
                self.pos += 1;
                (Node::Char(ch as u32), true)
            }
        };
        let min_max = match self.peek() {
            Some('*') => {
                self.pos += 1;
                Some((0, None))
            }
            Some('+') => {
                self.pos += 1;
                Some((1, None))
            }
            Some('?') => {
                self.pos += 1;
                Some((0, Some(1)))
            }
            Some('{') => {
                let braces = self.try_braces();
                if braces.is_none() && self.unicode {
                    return Err("incomplete quantifier".into());
                }
                braces
            }
            _ => None,
        };
        let Some((min, max)) = min_max else {
            return Ok(atom);
        };
        if !quantifiable {
            return Err("nothing to repeat".into());
        }
        if max.is_some_and(|max| max < min) {
            return Err("numbers out of order in quantifier".into());
        }
        let greedy = !self.eat('?');
        Ok(Node::Repeat {
            node: Box::new(atom),
            min,
            max,
            greedy,
            groups: (group_start + 1, self.groups),
        })
    }

    fn try_braces_peek(&mut self) -> bool {
        let start = self.pos;
        let result = self.try_braces().is_some();
        self.pos = start;
        result
    }

    fn group(&mut self) -> ParseResult<(Node, bool)> {
        self.pos += 1;
        if self.eat('?') {
            let node = match self.peek() {
                Some(':') => {
                    self.pos += 1;
                    let inner = self.disjunction()?;
                    Node::Group(Box::new(inner), None)
                }
                Some(kind @ ('=' | '!')) => {
                    self.pos += 1;
                    let inner = self.disjunction()?;
                    let node = Node::Look {
                        node: Box::new(inner),
                        behind: false,
                        negate: kind == '!',
                    };
                    self.expect_close()?;
                    return Ok((node, !self.unicode));
                }
                Some('<') if matches!(self.peek_at(1), Some('=') | Some('!')) => {
                    let negate = self.peek_at(1) == Some('!');
                    self.pos += 2;
                    let inner = self.disjunction()?;
                    let node = Node::Look {
                        node: Box::new(inner),
                        behind: true,
                        negate,
                    };
                    self.expect_close()?;
                    return Ok((node, false));
                }
                Some('<') => {
                    self.pos += 1;
                    let name = self.group_name()?;
                    if self.names.iter().any(|(existing, _)| *existing == name) {
                        return Err("duplicate capture group name".into());
                    }
                    self.groups += 1;
                    let index = self.groups;
                    self.names.push((name, index));
                    let inner = self.disjunction()?;
                    Node::Group(Box::new(inner), Some(index))
                }
                _ => return Err("invalid group".into()),
            };
            self.expect_close()?;
            return Ok((node, true));
        }
        self.groups += 1;
        let index = self.groups;
        let inner = self.disjunction()?;
        self.expect_close()?;
        Ok((Node::Group(Box::new(inner), Some(index)), true))
    }

    fn expect_close(&mut self) -> ParseResult<()> {
        if self.eat(')') {
            Ok(())
        } else {
            Err("unterminated group".into())
        }
    }

    fn group_name(&mut self) -> ParseResult<String> {
        let mut name = String::new();
        loop {
            let Some(mut ch) = self.peek() else {
                return Err("invalid capture group name".into());
            };
            self.pos += 1;
            if ch == '>' {
                break;
            }
            if ch == '\\' {
                if !self.eat('u') {
                    return Err("invalid capture group name".into());
                }
                ch = self
                    .unicode_escape_value(true)?
                    .and_then(char::from_u32)
                    .ok_or("invalid capture group name")?;
            }
            let valid = if name.is_empty() {
                ch == '$' || ch == '_' || ch.is_alphabetic()
            } else {
                ch == '$'
                    || ch == '_'
                    || ch.is_alphanumeric()
                    || ch == '\u{200C}'
                    || ch == '\u{200D}'
            };
            if !valid {
                return Err("invalid capture group name".into());
            }
            name.push(ch);
        }
        if name.is_empty() {
            return Err("invalid capture group name".into());
        }
        Ok(name)
    }

    fn hex(&mut self, count: usize) -> Option<u32> {
        let mut value = 0u32;
        for offset in 0..count {
            value = value * 16 + self.peek_at(offset)?.to_digit(16)?;
        }
        self.pos += count;
        Some(value)
    }

    /// After `\u`: parses the escape body; `force_unicode` allows braces and pairs.
    fn unicode_escape_value(&mut self, force_unicode: bool) -> ParseResult<Option<u32>> {
        let unicode = self.unicode || force_unicode;
        if unicode && self.peek() == Some('{') {
            let start = self.pos;
            self.pos += 1;
            let mut value: u32 = 0;
            let mut digits = 0;
            while let Some(digit) = self.peek().and_then(|ch| ch.to_digit(16)) {
                value = value.saturating_mul(16).saturating_add(digit);
                digits += 1;
                self.pos += 1;
            }
            if digits == 0 || !self.eat('}') || value > MAX_CODE_POINT {
                self.pos = start;
                return Err("invalid unicode escape".into());
            }
            return Ok(Some(value));
        }
        match self.hex(4) {
            Some(high) => {
                if unicode
                    && (0xD800..=0xDBFF).contains(&high)
                    && self.peek() == Some('\\')
                    && self.peek_at(1) == Some('u')
                {
                    let save = self.pos;
                    self.pos += 2;
                    if let Some(low) = self.hex(4) {
                        if (0xDC00..=0xDFFF).contains(&low) {
                            return Ok(Some(0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00)));
                        }
                    }
                    self.pos = save;
                }
                Ok(Some(high))
            }
            None if unicode => Err("invalid unicode escape".into()),
            None => Ok(None),
        }
    }

    fn atom_escape(&mut self) -> ParseResult<(Node, bool)> {
        self.pos += 1;
        let Some(ch) = self.peek() else {
            return Err("\\ at end of pattern".into());
        };
        match ch {
            'b' => {
                self.pos += 1;
                return Ok((Node::WordBoundary(false), false));
            }
            'B' => {
                self.pos += 1;
                return Ok((Node::WordBoundary(true), false));
            }
            '1'..='9' => {
                let start = self.pos;
                let mut value: usize = 0;
                while let Some(digit) = self.peek().and_then(|ch| ch.to_digit(10)) {
                    value = value.saturating_mul(10).saturating_add(digit as usize);
                    self.pos += 1;
                }
                if value <= self.total_groups {
                    return Ok((Node::BackRef(value), true));
                }
                if self.unicode {
                    return Err("invalid backreference".into());
                }
                self.pos = start;
                if ch >= '8' {
                    self.pos += 1;
                    return Ok((Node::Char(ch as u32), true));
                }
                return Ok((Node::Char(self.legacy_octal()), true));
            }
            'k' if self.unicode || self.has_named => {
                self.pos += 1;
                if !self.eat('<') {
                    return Err("invalid named reference".into());
                }
                let name = self.group_name()?;
                return Ok((Node::NamedBackRef(name), true));
            }
            _ => {}
        }
        if let Some(set) = self.class_escape()? {
            return Ok((Node::Class(set), true));
        }
        let code = self.character_escape(false)?;
        Ok((Node::Char(code), true))
    }

    fn legacy_octal(&mut self) -> u32 {
        let mut value = 0;
        let mut digits = 0;
        while let Some(digit) = self.peek().and_then(|ch| ch.to_digit(8)) {
            if digits == 3 || value * 8 + digit > 0o377 {
                break;
            }
            value = value * 8 + digit;
            digits += 1;
            self.pos += 1;
        }
        value
    }

    /// `\d \D \s \S \w \W \p{..} \P{..}` after the backslash; consumes on a match.
    fn class_escape(&mut self) -> ParseResult<Option<ClassSet>> {
        let Some(ch) = self.peek() else {
            return Ok(None);
        };
        let max = if self.unicode { MAX_CODE_POINT } else { 0xFFFF };
        let set = match ch {
            'd' => ClassSet {
                ranges: digit_ranges(),
                ..Default::default()
            },
            'D' => ClassSet {
                ranges: complement(&digit_ranges(), max),
                ..Default::default()
            },
            's' => ClassSet {
                ranges: space_ranges(),
                ..Default::default()
            },
            'S' => ClassSet {
                ranges: complement(&space_ranges(), max),
                ..Default::default()
            },
            'w' => {
                let mut ranges = word_ranges();
                if self.unicode && self.ignore_case {
                    ranges.extend([(0x17F, 0x17F), (0x212A, 0x212A)]);
                }
                ClassSet {
                    ranges,
                    ..Default::default()
                }
            }
            'W' => {
                let mut ranges = word_ranges();
                if self.unicode && self.ignore_case {
                    ranges.extend([(0x17F, 0x17F), (0x212A, 0x212A)]);
                }
                ClassSet {
                    ranges: complement(&ranges, max),
                    ..Default::default()
                }
            }
            'p' | 'P' if self.unicode => {
                self.pos += 1;
                if !self.eat('{') {
                    return Err("invalid property name".into());
                }
                let mut name = String::new();
                while let Some(next) = self.peek() {
                    self.pos += 1;
                    if next == '}' {
                        break;
                    }
                    name.push(next);
                    if self.pos >= self.chars.len() {
                        return Err("invalid property name".into());
                    }
                }
                let (key, value) = match name.split_once('=') {
                    Some((key, value)) => (key, Some(value)),
                    None => (name.as_str(), None),
                };
                let property = Property::lookup(key, value).ok_or("invalid property name")?;
                return Ok(Some(ClassSet {
                    props: vec![(property, ch == 'P')],
                    ..Default::default()
                }));
            }
            _ => return Ok(None),
        };
        self.pos += 1;
        Ok(Some(set))
    }

    /// A single-character escape after the backslash (not a class escape).
    fn character_escape(&mut self, in_class: bool) -> ParseResult<u32> {
        let ch = self.peek().ok_or("\\ at end of pattern")?;
        self.pos += 1;
        Ok(match ch {
            'f' => 0x0C,
            'n' => 0x0A,
            'r' => 0x0D,
            't' => 0x09,
            'v' => 0x0B,
            'c' => match self.peek() {
                Some(letter) if letter.is_ascii_alphabetic() => {
                    self.pos += 1;
                    u32::from(letter) % 32
                }
                Some(digit)
                    if in_class && !self.unicode && (digit.is_ascii_digit() || digit == '_') =>
                {
                    self.pos += 1;
                    u32::from(digit) % 32
                }
                _ if self.unicode => return Err("invalid unicode escape".into()),
                _ => {
                    self.pos -= 1;
                    u32::from('\\')
                }
            },
            '0' if !self.peek().is_some_and(|next| next.is_ascii_digit()) => 0,
            '0'..='7' if !self.unicode => {
                self.pos -= 1;
                self.legacy_octal()
            }
            '0'..='9' => {
                if self.unicode {
                    return Err("invalid escape".into());
                }
                ch as u32
            }
            'x' => match self.hex(2) {
                Some(value) => value,
                None if self.unicode => return Err("invalid escape".into()),
                None => 'x' as u32,
            },
            'u' => match self.unicode_escape_value(false)? {
                Some(value) => value,
                None => 'u' as u32,
            },
            '-' if in_class && self.unicode => '-' as u32,
            _ if self.unicode => {
                if is_syntax_char(ch) {
                    ch as u32
                } else {
                    return Err("invalid escape".into());
                }
            }
            'k' if self.has_named => return Err("invalid named reference".into()),
            _ => ch as u32,
        })
    }

    fn class(&mut self) -> ParseResult<Node> {
        self.pos += 1;
        let negated = self.eat('^');
        let mut set = ClassSet {
            negated,
            ..Default::default()
        };
        loop {
            let Some(ch) = self.peek() else {
                return Err("unterminated character class".into());
            };
            if ch == ']' {
                self.pos += 1;
                break;
            }
            let first = self.class_atom()?;
            if self.peek() == Some('-') && self.peek_at(1).is_some_and(|next| next != ']') {
                self.pos += 1;
                let second = self.class_atom()?;
                match (first, second) {
                    (ClassAtom::Char(low), ClassAtom::Char(high)) => {
                        if low > high {
                            return Err("range out of order in character class".into());
                        }
                        set.ranges.push((low, high));
                    }
                    (low, high) => {
                        if self.unicode {
                            return Err("invalid character class range".into());
                        }
                        for atom in [low, ClassAtom::Char('-' as u32), high] {
                            self.add_atom(&mut set, atom);
                        }
                    }
                }
            } else {
                self.add_atom(&mut set, first);
            }
        }
        Ok(Node::Class(set))
    }

    fn add_atom(&self, set: &mut ClassSet, atom: ClassAtom) {
        match atom {
            ClassAtom::Char(code) => set.ranges.push((code, code)),
            ClassAtom::Set(other) => {
                set.ranges.extend(other.ranges);
                set.props.extend(other.props);
            }
        }
    }

    fn class_atom(&mut self) -> ParseResult<ClassAtom> {
        let ch = self.peek().ok_or("unterminated character class")?;
        self.pos += 1;
        if ch != '\\' {
            return Ok(ClassAtom::Char(ch as u32));
        }
        if self.peek() == Some('b') {
            self.pos += 1;
            return Ok(ClassAtom::Char(8));
        }
        if let Some(set) = self.class_escape()? {
            return Ok(ClassAtom::Set(set));
        }
        if !self.unicode && self.peek() == Some('k') {
            self.pos += 1;
            return Ok(ClassAtom::Char('k' as u32));
        }
        if self.peek().is_some_and(|next| next.is_ascii_digit())
            && self.unicode
            && self.peek() != Some('0')
        {
            return Err("invalid class escape".into());
        }
        Ok(ClassAtom::Char(self.character_escape(true)?))
    }
}

enum ClassAtom {
    Char(u32),
    Set(ClassSet),
}

#[derive(Debug)]
enum Inst {
    Char(u32, bool),
    Any(bool, bool),
    Class(usize, bool),
    Split(usize, usize),
    Jmp(usize),
    Save(usize),
    LineStart,
    LineEnd,
    WordBoundary(bool),
    /// Runs the sub-program that follows (ending at `LookEnd`), continuing at `next`.
    Look {
        negate: bool,
        next: usize,
    },
    LookEnd,
    BackRef(usize, bool),
    SetReg(usize, u32),
    SetPos(usize),
    IncReg(usize),
    /// Decides whether another iteration is allowed; `exit` is the loop exit.
    LoopTest {
        reg: usize,
        min: u32,
        max: Option<u32>,
        greedy: bool,
        exit: usize,
    },
    /// Rejects an empty iteration once the minimum count is met.
    EmptyCheck {
        pos_reg: usize,
        count_reg: usize,
        min: u32,
    },
    ClearCaps(usize, usize),
    Match,
}

pub(super) struct Regex {
    program: Vec<Inst>,
    classes: Vec<ClassSet>,
    pub(super) group_count: usize,
    pub(super) names: Vec<(String, usize)>,
    pub(super) flags: Flags,
    registers: usize,
    first: Option<u32>,
}

struct Compiler<'a> {
    program: Vec<Inst>,
    classes: Vec<ClassSet>,
    registers: usize,
    flags: Flags,
    names: &'a [(String, usize)],
}

impl Compiler<'_> {
    fn emit(&mut self, inst: Inst) -> Result<usize, String> {
        if self.program.len() >= MAX_PROGRAM {
            return Err("regular expression is too large".into());
        }
        self.program.push(inst);
        Ok(self.program.len() - 1)
    }

    fn canonical_char(&self, code: u32) -> u32 {
        if self.flags.ignore_case {
            canonicalize(code, self.flags.unicode_mode())
        } else {
            code
        }
    }

    fn compile(&mut self, node: &Node, back: bool) -> Result<(), String> {
        match node {
            Node::Empty => {}
            Node::Char(code) => {
                let code = self.canonical_char(*code);
                if !self.flags.unicode_mode() && code > 0xFFFF {
                    let value = code - 0x10000;
                    let units = [0xD800 + (value >> 10), 0xDC00 + (value & 0x3FF)];
                    let ordered: [u32; 2] = if back { [units[1], units[0]] } else { units };
                    for unit in ordered {
                        self.emit(Inst::Char(unit, back))?;
                    }
                } else {
                    self.emit(Inst::Char(code, back))?;
                }
            }
            Node::Any => {
                self.emit(Inst::Any(self.flags.dot_all, back))?;
            }
            Node::Class(set) => {
                self.classes.push(set.clone());
                let index = self.classes.len() - 1;
                self.emit(Inst::Class(index, back))?;
            }
            Node::Seq(items) => {
                if back {
                    for item in items.iter().rev() {
                        self.compile(item, back)?;
                    }
                } else {
                    for item in items {
                        self.compile(item, back)?;
                    }
                }
            }
            Node::Alt(branches) => {
                let mut jumps = Vec::new();
                for (index, branch) in branches.iter().enumerate() {
                    if index + 1 < branches.len() {
                        let split = self.emit(Inst::Split(0, 0))?;
                        self.compile(branch, back)?;
                        jumps.push(self.emit(Inst::Jmp(0))?);
                        let next = self.program.len();
                        self.program[split] = Inst::Split(split + 1, next);
                    } else {
                        self.compile(branch, back)?;
                    }
                }
                let end = self.program.len();
                for jump in jumps {
                    self.program[jump] = Inst::Jmp(end);
                }
            }
            Node::Group(inner, capture) => match capture {
                Some(index) => {
                    let (open, close) = if back {
                        (index * 2 + 1, index * 2)
                    } else {
                        (index * 2, index * 2 + 1)
                    };
                    self.emit(Inst::Save(open))?;
                    self.compile(inner, back)?;
                    self.emit(Inst::Save(close))?;
                }
                None => self.compile(inner, back)?,
            },
            Node::Repeat {
                node,
                min,
                max,
                greedy,
                groups,
            } => self.compile_repeat(node, *min, *max, *greedy, *groups, back)?,
            Node::LineStart => {
                self.emit(Inst::LineStart)?;
            }
            Node::LineEnd => {
                self.emit(Inst::LineEnd)?;
            }
            Node::WordBoundary(negate) => {
                self.emit(Inst::WordBoundary(*negate))?;
            }
            Node::Look {
                node,
                behind,
                negate,
            } => {
                let look = self.emit(Inst::Look {
                    negate: *negate,
                    next: 0,
                })?;
                self.compile(node, *behind)?;
                self.emit(Inst::LookEnd)?;
                let next = self.program.len();
                self.program[look] = Inst::Look {
                    negate: *negate,
                    next,
                };
            }
            Node::BackRef(index) => {
                self.emit(Inst::BackRef(*index, back))?;
            }
            Node::NamedBackRef(name) => {
                let index = self
                    .names
                    .iter()
                    .find(|(candidate, _)| candidate == name)
                    .map(|(_, index)| *index)
                    .ok_or("invalid named capture reference")?;
                self.emit(Inst::BackRef(index, back))?;
            }
        }
        Ok(())
    }

    fn compile_repeat(
        &mut self,
        node: &Node,
        min: u32,
        max: Option<u32>,
        greedy: bool,
        groups: (usize, usize),
        back: bool,
    ) -> Result<(), String> {
        if max == Some(0) {
            return Ok(());
        }
        let simple_optional = min == 0 && max == Some(1);
        let count_reg = self.registers;
        let pos_reg = self.registers + 1;
        self.registers += 2;
        self.emit(Inst::SetReg(count_reg, 0))?;
        let test = self.emit(Inst::LoopTest {
            reg: count_reg,
            min,
            max,
            greedy,
            exit: 0,
        })?;
        self.emit(Inst::SetPos(pos_reg))?;
        if groups.0 <= groups.1 {
            self.emit(Inst::ClearCaps(groups.0 * 2, groups.1 * 2 + 1))?;
        }
        self.compile(node, back)?;
        self.emit(Inst::EmptyCheck {
            pos_reg,
            count_reg,
            min,
        })?;
        if simple_optional {
            let exit = self.program.len();
            self.program[test] = Inst::LoopTest {
                reg: count_reg,
                min,
                max,
                greedy,
                exit,
            };
            return Ok(());
        }
        self.emit(Inst::IncReg(count_reg))?;
        self.emit(Inst::Jmp(test))?;
        let exit = self.program.len();
        self.program[test] = Inst::LoopTest {
            reg: count_reg,
            min,
            max,
            greedy,
            exit,
        };
        Ok(())
    }
}

fn canonicalize(code: u32, unicode: bool) -> u32 {
    let Some(ch) = char::from_u32(code) else {
        return code;
    };
    if unicode {
        if code == 0x17F {
            return 's' as u32;
        }
        if code == 0x212A {
            return 'k' as u32;
        }
        let mut lower = ch.to_lowercase();
        return match (lower.next(), lower.next()) {
            (Some(single), None) => single as u32,
            _ => code,
        };
    }
    let mut upper = ch.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(single), None) => {
            // Never map a non-ASCII character to ASCII, nor out of the BMP.
            if (code >= 128 && (single as u32) < 128) || single as u32 > 0xFFFF {
                code
            } else {
                single as u32
            }
        }
        _ => code,
    }
}

fn is_line_terminator(unit: u32) -> bool {
    matches!(unit, 0x0A | 0x0D | 0x2028 | 0x2029)
}

fn is_word(unit: u32, extended: bool) -> bool {
    matches!(unit, 0x30..=0x39 | 0x41..=0x5A | 0x5F | 0x61..=0x7A)
        || (extended && (unit == 0x17F || unit == 0x212A))
}

enum Backtrack {
    Branch { pc: usize, pos: usize },
    Cap { slot: usize, old: usize },
    Reg { reg: usize, old: u32 },
    Caps(Vec<usize>),
}

const UNSET: usize = usize::MAX;

pub(super) struct Match {
    /// Start and end offsets (UTF-16 units) per group; `None` when unmatched.
    pub groups: Vec<Option<(usize, usize)>>,
}

struct Machine<'a> {
    regex: &'a Regex,
    input: &'a [u16],
    caps: Vec<usize>,
    regs: Vec<u32>,
    positions: Vec<usize>,
    steps: &'a mut usize,
}

impl Regex {
    pub(super) fn new(pattern: &str, flags: Flags) -> Result<Regex, String> {
        let mut parser = Parser {
            chars: pattern.chars().collect(),
            pos: 0,
            unicode: flags.unicode_mode(),
            ignore_case: flags.ignore_case,
            groups: 0,
            total_groups: 0,
            has_named: false,
            names: Vec::new(),
            depth: 0,
        };
        parser.scan_groups();
        let node = parser.disjunction()?;
        if parser.pos < parser.chars.len() {
            return Err(if parser.peek() == Some(')') {
                "unmatched ')'".into()
            } else {
                "unexpected character in pattern".into()
            });
        }
        let names = parser.names.clone();
        let mut compiler = Compiler {
            program: Vec::new(),
            classes: Vec::new(),
            registers: 0,
            flags,
            names: &names,
        };
        compiler.emit(Inst::Save(0))?;
        compiler.compile(&node, false)?;
        compiler.emit(Inst::Save(1))?;
        compiler.emit(Inst::Match)?;
        let first = match &node {
            Node::Char(code) if !flags.ignore_case && *code < 0xD800 => Some(*code),
            Node::Seq(items) => match items.first() {
                Some(Node::Char(code)) if !flags.ignore_case && *code < 0xD800 => Some(*code),
                _ => None,
            },
            _ => None,
        };
        let (program, classes, registers) =
            (compiler.program, compiler.classes, compiler.registers);
        Ok(Regex {
            program,
            classes,
            group_count: parser.groups + 1,
            names,
            flags,
            registers,
            first,
        })
    }

    /// Finds the first match starting at or after `start` (only at `start` when sticky).
    pub(super) fn exec(
        &self,
        input: &[u16],
        start: usize,
        sticky: bool,
        steps: &mut usize,
    ) -> Result<Option<Match>, Failure> {
        let unicode = self.flags.unicode_mode();
        let mut position = start;
        loop {
            if position > input.len() {
                return Ok(None);
            }
            let candidate = match self.first {
                Some(code) if !sticky => match input[position..]
                    .iter()
                    .position(|&unit| u32::from(unit) == code)
                {
                    Some(offset) => position + offset,
                    None => return Ok(None),
                },
                _ => position,
            };
            let mut machine = Machine {
                regex: self,
                input,
                caps: vec![UNSET; self.group_count * 2],
                regs: vec![0; self.registers],
                positions: vec![0; self.registers],
                steps,
            };
            if let Some(end) = machine.run(0, candidate, 0)? {
                let _ = end;
                let groups = (0..self.group_count)
                    .map(|index| {
                        let (begin, finish) =
                            (machine.caps[index * 2], machine.caps[index * 2 + 1]);
                        (begin != UNSET && finish != UNSET).then_some((begin, finish))
                    })
                    .collect();
                return Ok(Some(Match { groups }));
            }
            if sticky {
                return Ok(None);
            }
            position = candidate + 1;
            if unicode
                && position < input.len()
                && (0xDC00..=0xDFFF).contains(&input[position])
                && (0xD800..=0xDBFF).contains(&input[position - 1])
            {
                position += 1;
            }
        }
    }
}

impl Machine<'_> {
    fn char_at(&self, pos: usize, back: bool) -> Option<(u32, usize)> {
        let unicode = self.regex.flags.unicode_mode();
        if back {
            if pos == 0 {
                return None;
            }
            let unit = self.input[pos - 1];
            if unicode && (0xDC00..=0xDFFF).contains(&unit) && pos >= 2 {
                let high = self.input[pos - 2];
                if (0xD800..=0xDBFF).contains(&high) {
                    let code =
                        0x10000 + ((u32::from(high) - 0xD800) << 10) + (u32::from(unit) - 0xDC00);
                    return Some((code, pos - 2));
                }
            }
            Some((u32::from(unit), pos - 1))
        } else {
            let unit = *self.input.get(pos)?;
            if unicode && (0xD800..=0xDBFF).contains(&unit) {
                if let Some(&low) = self.input.get(pos + 1) {
                    if (0xDC00..=0xDFFF).contains(&low) {
                        let code = 0x10000
                            + ((u32::from(unit) - 0xD800) << 10)
                            + (u32::from(low) - 0xDC00);
                        return Some((code, pos + 2));
                    }
                }
            }
            Some((u32::from(unit), pos + 1))
        }
    }

    fn class_matches(&self, set: &ClassSet, code: u32) -> bool {
        let mut hit = set.contains(code);
        if !hit && self.regex.flags.ignore_case {
            let unicode = self.regex.flags.unicode_mode();
            let folded = canonicalize(code, unicode);
            hit = set.contains(folded);
            if !hit {
                if let Some(ch) = char::from_u32(code) {
                    let lower: Vec<char> = ch.to_lowercase().collect();
                    let upper: Vec<char> = ch.to_uppercase().collect();
                    hit = [lower, upper]
                        .iter()
                        .filter(|variant| variant.len() == 1)
                        .map(|variant| variant[0] as u32)
                        .any(|variant| {
                            set.contains(variant) && canonicalize(variant, unicode) == folded
                        });
                }
            }
        }
        hit != set.negated
    }

    fn run(
        &mut self,
        start_pc: usize,
        start_pos: usize,
        depth: usize,
    ) -> Result<Option<usize>, Failure> {
        if depth > MAX_LOOK_DEPTH {
            return Err(Failure::Limit);
        }
        let regex = self.regex;
        let mut stack: Vec<Backtrack> = Vec::new();
        let mut pc = start_pc;
        let mut pos = start_pos;
        let unicode = self.regex.flags.unicode_mode();
        let ignore_case = self.regex.flags.ignore_case;
        let multiline = self.regex.flags.multiline;
        loop {
            if *self.steps == 0 {
                return Err(Failure::Limit);
            }
            *self.steps -= 1;
            let ok = match &regex.program[pc] {
                Inst::Match | Inst::LookEnd => return Ok(Some(pos)),
                Inst::Char(code, back) => match self.char_at(pos, *back) {
                    Some((ch, next))
                        if ch == *code || (ignore_case && canonicalize(ch, unicode) == *code) =>
                    {
                        pos = next;
                        pc += 1;
                        true
                    }
                    _ => false,
                },
                Inst::Any(dot_all, back) => match self.char_at(pos, *back) {
                    Some((ch, next)) if *dot_all || !is_line_terminator(ch) => {
                        pos = next;
                        pc += 1;
                        true
                    }
                    _ => false,
                },
                Inst::Class(index, back) => match self.char_at(pos, *back) {
                    Some((ch, next)) if self.class_matches(&regex.classes[*index], ch) => {
                        pos = next;
                        pc += 1;
                        true
                    }
                    _ => false,
                },
                Inst::Split(first, second) => {
                    stack.push(Backtrack::Branch { pc: *second, pos });
                    pc = *first;
                    true
                }
                Inst::Jmp(target) => {
                    pc = *target;
                    true
                }
                Inst::Save(slot) => {
                    stack.push(Backtrack::Cap {
                        slot: *slot,
                        old: self.caps[*slot],
                    });
                    self.caps[*slot] = pos;
                    pc += 1;
                    true
                }
                Inst::LineStart => {
                    let ok = pos == 0
                        || (multiline && is_line_terminator(u32::from(self.input[pos - 1])));
                    pc += 1;
                    ok
                }
                Inst::LineEnd => {
                    let ok = pos == self.input.len()
                        || (multiline && is_line_terminator(u32::from(self.input[pos])));
                    pc += 1;
                    ok
                }
                Inst::WordBoundary(negate) => {
                    let extended = unicode && ignore_case;
                    let before = pos > 0 && is_word(u32::from(self.input[pos - 1]), extended);
                    let after =
                        pos < self.input.len() && is_word(u32::from(self.input[pos]), extended);
                    pc += 1;
                    (before != after) != *negate
                }
                Inst::Look { negate, next } => {
                    let snapshot = self.caps.clone();
                    let result = self.run(pc + 1, pos, depth + 1)?;
                    match (result.is_some(), *negate) {
                        (true, false) => {
                            stack.push(Backtrack::Caps(snapshot));
                            pc = *next;
                            true
                        }
                        (true, true) => {
                            self.caps = snapshot;
                            false
                        }
                        (false, false) => {
                            self.caps = snapshot;
                            false
                        }
                        (false, true) => {
                            self.caps = snapshot;
                            pc = *next;
                            true
                        }
                    }
                }
                Inst::BackRef(group, back) => {
                    let (begin, end) = (self.caps[group * 2], self.caps[group * 2 + 1]);
                    pc += 1;
                    if begin == UNSET || end == UNSET {
                        true
                    } else {
                        let length = end.saturating_sub(begin);
                        let (from, to) = if *back {
                            if pos < length {
                                (0, 0)
                            } else {
                                (pos - length, pos)
                            }
                        } else {
                            (pos, pos + length)
                        };
                        if (*back && pos < length) || to > self.input.len() {
                            false
                        } else {
                            let same = (0..length).all(|offset| {
                                let a = u32::from(self.input[begin + offset]);
                                let b = u32::from(self.input[from + offset]);
                                a == b
                                    || (ignore_case
                                        && canonicalize(a, unicode) == canonicalize(b, unicode))
                            });
                            if same {
                                pos = if *back { from } else { to };
                            }
                            same
                        }
                    }
                }
                Inst::SetReg(reg, value) => {
                    stack.push(Backtrack::Reg {
                        reg: *reg,
                        old: self.regs[*reg],
                    });
                    self.regs[*reg] = *value;
                    pc += 1;
                    true
                }
                Inst::SetPos(reg) => {
                    self.positions[*reg] = pos;
                    pc += 1;
                    true
                }
                Inst::IncReg(reg) => {
                    stack.push(Backtrack::Reg {
                        reg: *reg,
                        old: self.regs[*reg],
                    });
                    self.regs[*reg] = self.regs[*reg].saturating_add(1);
                    pc += 1;
                    true
                }
                Inst::LoopTest {
                    reg,
                    min,
                    max,
                    greedy,
                    exit,
                } => {
                    let count = self.regs[*reg];
                    if count < *min {
                        pc += 1;
                    } else if max.is_some_and(|max| count >= max) {
                        pc = *exit;
                    } else if *greedy {
                        stack.push(Backtrack::Branch { pc: *exit, pos });
                        pc += 1;
                    } else {
                        stack.push(Backtrack::Branch { pc: pc + 1, pos });
                        pc = *exit;
                    }
                    true
                }
                Inst::EmptyCheck {
                    pos_reg,
                    count_reg,
                    min,
                } => {
                    let empty = self.positions[*pos_reg] == pos && self.regs[*count_reg] >= *min;
                    pc += 1;
                    !empty
                }
                Inst::ClearCaps(from, to) => {
                    for slot in *from..=*to {
                        if self.caps[slot] != UNSET {
                            stack.push(Backtrack::Cap {
                                slot,
                                old: self.caps[slot],
                            });
                            self.caps[slot] = UNSET;
                        }
                    }
                    pc += 1;
                    true
                }
            };
            if stack.len() > MAX_BACKTRACK_ENTRIES {
                return Err(Failure::Limit);
            }
            if ok {
                continue;
            }
            loop {
                match stack.pop() {
                    None => return Ok(None),
                    Some(Backtrack::Branch { pc: next, pos: at }) => {
                        pc = next;
                        pos = at;
                        break;
                    }
                    Some(Backtrack::Cap { slot, old }) => self.caps[slot] = old,
                    Some(Backtrack::Reg { reg, old }) => self.regs[reg] = old,
                    Some(Backtrack::Caps(saved)) => self.caps = saved,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(pattern: &str, flags: &str, input: &str) -> Option<Vec<Option<String>>> {
        let regex = Regex::new(pattern, Flags::parse(flags).unwrap()).expect("compile");
        let units: Vec<u16> = input.encode_utf16().collect();
        let mut steps = 10_000_000;
        let found = regex
            .exec(&units, 0, regex.flags.sticky, &mut steps)
            .ok()??;
        Some(
            found
                .groups
                .iter()
                .map(|group| group.map(|(a, b)| String::from_utf16_lossy(&units[a..b])))
                .collect(),
        )
    }

    fn whole(pattern: &str, flags: &str, input: &str) -> Option<String> {
        find(pattern, flags, input).map(|groups| groups[0].clone().unwrap())
    }

    #[test]
    fn matches_literals_classes_and_quantifiers() {
        assert_eq!(whole("b+c", "", "aabbbcc").as_deref(), Some("bbbc"));
        assert_eq!(whole("a{2,3}", "", "aaaa").as_deref(), Some("aaa"));
        assert_eq!(whole("a{2,3}?", "", "aaaa").as_deref(), Some("aa"));
        assert_eq!(whole("[a-c]+", "", "xxabcabx").as_deref(), Some("abcab"));
        assert_eq!(whole("[^a-c]+", "", "abxyzc").as_deref(), Some("xyz"));
        assert_eq!(
            whole("\\d+\\s\\w", "", "ab 123 x").as_deref(),
            Some("123 x")
        );
        assert_eq!(whole("^$", "", ""), Some(String::new()));
        assert_eq!(whole("a|ab|abc", "", "abc").as_deref(), Some("a"));
        assert_eq!(whole("HeLLo", "i", "say hello").as_deref(), Some("hello"));
        assert_eq!(whole("a.c", "", "a\nc"), None);
        assert_eq!(whole("a.c", "s", "a\nc").as_deref(), Some("a\nc"));
        assert_eq!(whole("^b", "m", "a\nb").as_deref(), Some("b"));
    }

    #[test]
    fn captures_backreferences_and_named_groups() {
        assert_eq!(
            find("(a)(b)?(c)", "", "ac"),
            Some(vec![
                Some("ac".into()),
                Some("a".into()),
                None,
                Some("c".into())
            ])
        );
        assert_eq!(whole("(\\w)\\1", "", "abccd").as_deref(), Some("cc"));
        assert_eq!(
            whole("(?<q>['\"]).*?\\k<q>", "", "say 'hi' \"x\"").as_deref(),
            Some("'hi'")
        );
        assert_eq!(find("(a*)*", "", "b"), Some(vec![Some("".into()), None]));
        assert_eq!(
            find("(z)((a+)?(b+)?(c))*", "", "zaacbbbcac"),
            Some(vec![
                Some("zaacbbbcac".into()),
                Some("z".into()),
                Some("ac".into()),
                Some("a".into()),
                None,
                Some("c".into())
            ])
        );
    }

    #[test]
    fn lookaround_and_boundaries() {
        assert_eq!(whole("a(?=b)", "", "acab").as_deref(), Some("a"));
        assert_eq!(whole("a(?!b)", "", "abac").map(|_| ()), Some(()));
        assert_eq!(whole("(?<=\\$)\\d+", "", "cost $42").as_deref(), Some("42"));
        assert_eq!(
            whole("(?<!\\$)\\b\\d+", "", "$42 17").as_deref(),
            Some("17")
        );
        assert_eq!(whole("\\bfoo\\b", "", "a foo b").as_deref(), Some("foo"));
        assert_eq!(whole("(?<=(\\d)(\\d))x", "", "12x").as_deref(), Some("x"));
    }

    #[test]
    fn unicode_mode_and_errors() {
        assert_eq!(whole(".", "u", "\u{1F600}").as_deref(), Some("\u{1F600}"));
        assert_eq!(
            whole("\\u{1F600}", "u", "x\u{1F600}").as_deref(),
            Some("\u{1F600}")
        );
        assert_eq!(whole("\\p{Lu}+", "u", "abCDe").as_deref(), Some("CD"));
        assert!(Regex::new("(", Flags::default()).is_err());
        assert!(Regex::new("a**", Flags::default()).is_err());
        assert!(Regex::new("\\u{110000}", Flags::parse("u").unwrap()).is_err());
        assert!(Regex::new("{1}", Flags::parse("u").unwrap()).is_err());
        assert!(Regex::new("a{2,1}", Flags::default()).is_err());
        assert!(Flags::parse("gg").is_none());
    }

    #[test]
    fn catastrophic_patterns_hit_the_step_budget() {
        let regex = Regex::new("(a*)*b", Flags::default()).unwrap();
        let input: Vec<u16> = "a".repeat(5000).encode_utf16().collect();
        let mut steps = 1_000_000;
        assert!(regex.exec(&input, 0, false, &mut steps).is_err());
    }
}
