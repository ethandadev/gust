use super::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tag {
    End,
    Identifier,
    PrivateName,
    Reserved,
    Number,
    BigInt,
    String,
    Regex,
    TemplateHead,
    TemplateTail,
    Let,
    Const,
    Var,
    Function,
    Return,
    Throw,
    Try,
    Catch,
    Finally,
    If,
    Else,
    While,
    Do,
    For,
    Switch,
    Case,
    Default,
    Break,
    Continue,
    True,
    False,
    Null,
    This,
    Typeof,
    Void,
    Delete,
    In,
    Instanceof,
    New,
    LeftParen,
    RightParen,
    LeftBrace,
    RightBrace,
    LeftBracket,
    RightBracket,
    Semicolon,
    Comma,
    Dot,
    Spread,
    Colon,
    Question,
    OptionalChain,
    Nullish,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    BitNot,
    BitAnd,
    BitOr,
    BitXor,
    LeftShift,
    RightShift,
    UnsignedRightShift,
    Assign,
    PlusAssign,
    MinusAssign,
    StarAssign,
    StarStar,
    StarStarAssign,
    SlashAssign,
    PercentAssign,
    BitAndAssign,
    BitOrAssign,
    BitXorAssign,
    LeftShiftAssign,
    RightShiftAssign,
    UnsignedRightShiftAssign,
    AndAssign,
    OrAssign,
    NullishAssign,
    Increment,
    Decrement,
    Equal,
    NotEqual,
    StrictEqual,
    StrictNotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    And,
    Or,
    Arrow,
}

pub(super) struct Token {
    pub tag: Tag,
    pub start: usize,
    pub end: usize,
    pub line_break_before: bool,
    pub cooked: Option<String>,
    /// A template segment containing an escape that is only legal in tagged templates.
    pub bad_escape: bool,
}

// Large minified bundles have a high token-to-byte ratio. Keep token allocation
// bounded independently of the source and execution limits.
const MAX_TOKENS: usize = 4_000_000;

pub(super) fn tokenize(source: &str) -> Result<Vec<Token>, Error> {
    tokenize_limited(source, MAX_TOKENS)
}

pub(super) fn tokenize_limited(source: &str, max_tokens: usize) -> Result<Vec<Token>, Error> {
    let mut lexer = Lexer { source, cursor: 0 };
    let mut tokens = Vec::new();
    let mut regex_allowed = true;
    let mut parens = Vec::new();
    let mut templates: Vec<usize> = Vec::new();
    loop {
        if tokens.len() == max_tokens {
            return Err(Error::limit("token count"));
        }
        let mut token = lexer.token(regex_allowed)?;
        match token.tag {
            Tag::TemplateHead => {
                if templates.len() >= super::MAX_NESTING {
                    return Err(Error::limit("template nesting"));
                }
                templates.push(0);
            }
            Tag::LeftBrace if !templates.is_empty() => *templates.last_mut().unwrap() += 1,
            Tag::RightBrace if !templates.is_empty() => {
                if *templates.last().unwrap() == 0 {
                    token = lexer.template(token.start)?;
                    if token.tag == Tag::TemplateTail {
                        templates.pop();
                    }
                } else {
                    *templates.last_mut().unwrap() -= 1;
                }
            }
            Tag::End if !templates.is_empty() => {
                return Err(Error::syntax(
                    token.start,
                    "unterminated template substitution",
                ))
            }
            _ => {}
        }
        let finished = token.tag == Tag::End;
        let previous = tokens.last().map(|token: &Token| token.tag);
        if token.tag == Tag::LeftParen {
            parens.push(matches!(
                previous,
                Some(Tag::If | Tag::While | Tag::For | Tag::Switch)
            ));
        }
        regex_allowed = match token.tag {
            Tag::RightParen => parens.pop().unwrap_or(false),
            Tag::Identifier
            | Tag::PrivateName
            | Tag::Number
            | Tag::BigInt
            | Tag::String
            | Tag::Regex
            | Tag::TemplateTail
            | Tag::True
            | Tag::False
            | Tag::Null
            | Tag::This
            | Tag::RightBracket
            | Tag::RightBrace
            | Tag::Increment
            | Tag::Decrement => false,
            _ => true,
        };
        tokens.push(token);
        if finished {
            return Ok(tokens);
        }
    }
}

struct Lexer<'a> {
    source: &'a str,
    cursor: usize,
}

impl Lexer<'_> {
    fn token(&mut self, regex_allowed: bool) -> Result<Token, Error> {
        let line_break_before = self.skip_trivia()?;
        let start = self.cursor;
        let mut cooked = None;

        let tag = match self.peek() {
            None => Tag::End,
            Some('`') => {
                self.advance();
                return self.template(start);
            }
            Some('/') if regex_allowed => {
                cooked = Some(self.regex(start)?);
                Tag::Regex
            }
            Some(quote @ ('\'' | '"')) => {
                self.advance();
                cooked = Some(self.string(quote, start)?);
                Tag::String
            }
            Some(ch)
                if identifier_start(ch)
                    || (ch == '\\' && self.source[start + 1..].starts_with('u')) =>
            {
                let (name, escaped) = self.identifier_name(start)?;
                if escaped {
                    cooked = Some(name);
                    Tag::Identifier
                } else {
                    keyword(&self.source[start..self.cursor])
                }
            }
            Some('#')
                if self.source[start + 1..]
                    .chars()
                    .next()
                    .is_some_and(identifier_start) =>
            {
                self.advance();
                self.consume_while(identifier_part);
                Tag::PrivateName
            }
            Some(ch)
                if ch.is_ascii_digit()
                    || (ch == '.'
                        && self
                            .source
                            .as_bytes()
                            .get(start + 1)
                            .is_some_and(u8::is_ascii_digit)) =>
            {
                if self.number(start)? {
                    Tag::BigInt
                } else {
                    Tag::Number
                }
            }
            Some(_) => self.punctuation(start)?,
        };

        Ok(Token {
            tag,
            start,
            end: self.cursor,
            line_break_before,
            cooked,
            bad_escape: false,
        })
    }

    fn template(&mut self, start: usize) -> Result<Token, Error> {
        let mut output = String::new();
        let mut bad_escape = false;
        loop {
            let tag = match self.advance() {
                None => return Err(Error::syntax(start, "unterminated template literal")),
                Some('`') => Some(Tag::TemplateTail),
                Some('$') if self.peek() == Some('{') => {
                    self.advance();
                    Some(Tag::TemplateHead)
                }
                Some('\\') => {
                    let escape_start = self.cursor;
                    match self.advance() {
                        Some('n') => output.push('\n'),
                        Some('r') => output.push('\r'),
                        Some('t') => output.push('\t'),
                        Some('b') => output.push('\u{8}'),
                        Some('f') => output.push('\u{c}'),
                        Some('v') => output.push('\u{b}'),
                        Some('0') if !self.peek().is_some_and(|ch| ch.is_ascii_digit()) => {
                            output.push('\0')
                        }
                        Some('x') => match self.hex_digits(2, escape_start) {
                            Ok(value) => output.push(char::from_u32(value).unwrap()),
                            Err(_) => bad_escape = true,
                        },
                        Some('u') => match self.unicode_escape(escape_start) {
                            Ok(ch) => output.push(ch),
                            Err(_) => bad_escape = true,
                        },
                        Some('\r') => {
                            if self.peek() == Some('\n') {
                                self.advance();
                            }
                        }
                        Some(ch) if line_break(ch) => {}
                        Some(ch) if ch.is_ascii_digit() => bad_escape = true,
                        Some(ch) => output.push(ch),
                        None => return Err(Error::syntax(start, "unterminated template escape")),
                    }
                    None
                }
                Some('\r') => {
                    if self.peek() == Some('\n') {
                        self.advance();
                    }
                    output.push('\n');
                    None
                }
                Some(ch) => {
                    output.push(ch);
                    None
                }
            };
            if let Some(tag) = tag {
                return Ok(Token {
                    tag,
                    start,
                    end: self.cursor,
                    line_break_before: false,
                    cooked: Some(output),
                    bad_escape,
                });
            }
        }
    }

    fn regex(&mut self, start: usize) -> Result<String, Error> {
        self.advance();
        let mut in_class = false;
        loop {
            match self.advance() {
                None => return Err(Error::syntax(start, "unterminated regular expression")),
                Some(ch) if line_break(ch) => {
                    return Err(Error::syntax(start, "line break in regular expression"))
                }
                Some('\\') => match self.advance() {
                    Some(ch) if !line_break(ch) => {}
                    _ => {
                        return Err(Error::syntax(
                            start,
                            "unterminated regular expression escape",
                        ))
                    }
                },
                Some('[') => in_class = true,
                Some(']') => in_class = false,
                Some('/') if !in_class => break,
                _ => {}
            }
        }
        let pattern_end = self.cursor - 1;
        let mut flags = String::new();
        while self.peek().is_some_and(identifier_part) {
            let flag = self.advance().expect("peeked flag");
            if !"dgimsuvy".contains(flag) || flags.contains(flag) {
                return Err(Error::syntax(start, "invalid regular expression flags"));
            }
            flags.push(flag);
        }
        if flags.contains('u') && flags.contains('v') {
            return Err(Error::syntax(
                start,
                "regular expression flags u and v cannot be combined",
            ));
        }
        Ok(format!(
            "{}\0{}",
            &self.source[start + 1..pattern_end],
            flags
        ))
    }

    fn skip_trivia(&mut self) -> Result<bool, Error> {
        let mut new_line = false;
        loop {
            match self.peek() {
                Some(ch) if ch.is_whitespace() || ch == '\u{feff}' => {
                    new_line |= line_break(ch);
                    self.advance();
                }
                Some('/') if self.rest().starts_with("//") => {
                    self.cursor += 2;
                    self.consume_while(|ch| !line_break(ch));
                }
                Some('/') if self.rest().starts_with("/*") => {
                    let start = self.cursor;
                    self.cursor += 2;
                    let Some(end) = self.rest().find("*/") else {
                        return Err(Error::syntax(start, "unterminated comment"));
                    };
                    new_line |= self.rest()[..end].chars().any(line_break);
                    self.cursor += end + 2;
                }
                _ => return Ok(new_line),
            }
        }
    }

    fn string(&mut self, quote: char, start: usize) -> Result<String, Error> {
        let mut output = String::new();
        while let Some(ch) = self.advance() {
            if ch == quote {
                return Ok(output);
            }
            if line_break(ch) {
                return Err(Error::syntax(start, "unterminated string"));
            }
            if ch != '\\' {
                output.push(ch);
                continue;
            }

            let escape_start = self.cursor;
            match self.advance() {
                Some('n') => output.push('\n'),
                Some('r') => output.push('\r'),
                Some('t') => output.push('\t'),
                Some('b') => output.push('\u{8}'),
                Some('f') => output.push('\u{c}'),
                Some('v') => output.push('\u{b}'),
                Some('0') if !self.peek().is_some_and(|ch| ch.is_ascii_digit()) => {
                    output.push('\0')
                }
                Some('x') => {
                    let value = self.hex_digits(2, escape_start)?;
                    output.push(char::from_u32(value).expect("byte is a Unicode scalar"));
                }
                Some('u') => output.push(self.unicode_escape(escape_start)?),
                Some('\r') => {
                    if self.peek() == Some('\n') {
                        self.advance();
                    }
                }
                Some(ch) if line_break(ch) => {}
                Some(ch) if ch.is_ascii_digit() => {
                    return Err(Error::syntax(
                        escape_start,
                        "legacy numeric escape is unsupported",
                    ));
                }
                Some(ch) => output.push(ch),
                None => break,
            }
        }
        Err(Error::syntax(start, "unterminated string"))
    }

    fn unicode_escape(&mut self, start: usize) -> Result<char, Error> {
        if self.peek() == Some('{') {
            self.advance();
            let digits = self.cursor;
            self.consume_while(|ch| ch.is_ascii_hexdigit());
            let value = u32::from_str_radix(&self.source[digits..self.cursor], 16).ok();
            if self.advance() != Some('}') {
                return Err(Error::syntax(start, "unterminated Unicode escape"));
            }
            return value
                .and_then(char::from_u32)
                .ok_or_else(|| Error::syntax(start, "invalid or unsupported Unicode escape"));
        }

        let mut value = self.hex_digits(4, start)?;
        if (0xd800..=0xdbff).contains(&value) && self.rest().starts_with("\\u") {
            self.cursor += 2;
            let tail = self.hex_digits(4, start)?;
            if !(0xdc00..=0xdfff).contains(&tail) {
                return Err(Error::syntax(start, "unsupported unpaired surrogate"));
            }
            value = 0x10000 + ((value - 0xd800) << 10) + (tail - 0xdc00);
        }
        char::from_u32(value).ok_or_else(|| Error::syntax(start, "unsupported unpaired surrogate"))
    }

    fn hex_digits(&mut self, count: usize, start: usize) -> Result<u32, Error> {
        let mut value = 0;
        for _ in 0..count {
            let digit = self
                .advance()
                .and_then(|ch| ch.to_digit(16))
                .ok_or_else(|| Error::syntax(start, "invalid hexadecimal escape"))?;
            value = value * 16 + digit;
        }
        Ok(value)
    }

    /// Scans a numeric literal; returns true for a BigInt literal (`10n`, `0xFFn`).
    fn number(&mut self, start: usize) -> Result<bool, Error> {
        let radix = match self.source.as_bytes().get(start..start + 2) {
            Some(b"0x" | b"0X") => Some(16),
            Some(b"0b" | b"0B") => Some(2),
            Some(b"0o" | b"0O") => Some(8),
            _ => None,
        };
        let mut bigint = false;
        if let Some(radix) = radix {
            self.cursor += 2;
            if self.digits(start, radix)? == 0 {
                return Err(Error::syntax(start, "expected digits after numeric prefix"));
            }
            if self.peek() == Some('n') {
                self.advance();
                bigint = true;
            }
        } else {
            let bytes = self.source.as_bytes();
            let legacy = bytes.get(start) == Some(&b'0')
                && bytes.get(start + 1).is_some_and(u8::is_ascii_digit);
            if legacy {
                // Legacy octal (`017`) and non-octal decimal (`089`) literals: no separators.
                self.consume_while(|ch| ch.is_ascii_digit());
                if self.peek() == Some('_') {
                    return Err(Error::syntax(
                        start,
                        "numeric separator in a legacy literal",
                    ));
                }
                if self.source[start..self.cursor].bytes().all(|b| b < b'8') {
                    if matches!(self.peek(), Some('.' | 'e' | 'E')) {
                        return Err(Error::syntax(start, "invalid legacy octal literal"));
                    }
                    if self.peek().is_some_and(identifier_part) {
                        return Err(Error::syntax(start, "invalid numeric literal"));
                    }
                    return Ok(false);
                }
            } else if bytes.get(start) == Some(&b'0') && bytes.get(start + 1) == Some(&b'_') {
                return Err(Error::syntax(start, "invalid numeric separator"));
            } else {
                self.digits(start, 10)?;
            }
            let integer_end = self.cursor;
            if self.peek() == Some('.') {
                self.advance();
                if self.peek() == Some('_') {
                    return Err(Error::syntax(start, "invalid numeric separator"));
                }
                self.digits(start, 10)?;
            }
            if matches!(self.peek(), Some('e' | 'E')) {
                self.advance();
                if matches!(self.peek(), Some('+' | '-')) {
                    self.advance();
                }
                if self.digits(start, 10)? == 0 {
                    return Err(Error::syntax(start, "expected exponent digits"));
                }
            }
            // `123n`: a plain decimal integer with no leading zero (`0n` itself is fine).
            let plain = self.cursor == integer_end
                && !legacy
                && self.source.as_bytes().get(start) != Some(&b'.');
            if plain && self.peek() == Some('n') {
                self.advance();
                bigint = true;
            }
        }

        if self.peek().is_some_and(identifier_part) {
            return Err(Error::syntax(start, "invalid numeric literal"));
        }
        Ok(bigint)
    }

    /// Consumes digits with `_` separators allowed only between two digits;
    /// returns how many digits were read.
    fn digits(&mut self, start: usize, radix: u32) -> Result<usize, Error> {
        let mut count = 0;
        loop {
            match self.peek() {
                Some(ch) if ch.is_digit(radix) => {
                    self.advance();
                    count += 1;
                }
                Some('_') => {
                    let after = self.source[self.cursor + 1..].chars().next();
                    if count == 0 || !after.is_some_and(|ch| ch.is_digit(radix)) {
                        return Err(Error::syntax(start, "invalid numeric separator"));
                    }
                    self.advance();
                }
                _ => return Ok(count),
            }
        }
    }

    fn punctuation(&mut self, start: usize) -> Result<Tag, Error> {
        const MULTI: &[(&str, Tag)] = &[
            (">>>=", Tag::UnsignedRightShiftAssign),
            ("<<=", Tag::LeftShiftAssign),
            (">>=", Tag::RightShiftAssign),
            ("**=", Tag::StarStarAssign),
            ("&&=", Tag::AndAssign),
            ("||=", Tag::OrAssign),
            ("??=", Tag::NullishAssign),
            (">>>", Tag::UnsignedRightShift),
            ("...", Tag::Spread),
            ("===", Tag::StrictEqual),
            ("!==", Tag::StrictNotEqual),
            ("<<", Tag::LeftShift),
            (">>", Tag::RightShift),
            ("&=", Tag::BitAndAssign),
            ("|=", Tag::BitOrAssign),
            ("^=", Tag::BitXorAssign),
            ("=>", Tag::Arrow),
            ("==", Tag::Equal),
            ("!=", Tag::NotEqual),
            ("<=", Tag::LessEqual),
            (">=", Tag::GreaterEqual),
            ("&&", Tag::And),
            ("||", Tag::Or),
            ("??", Tag::Nullish),
            ("?.", Tag::OptionalChain),
            ("++", Tag::Increment),
            ("--", Tag::Decrement),
            ("+=", Tag::PlusAssign),
            ("-=", Tag::MinusAssign),
            ("**", Tag::StarStar),
            ("*=", Tag::StarAssign),
            ("/=", Tag::SlashAssign),
            ("%=", Tag::PercentAssign),
        ];
        if let Some((text, tag)) = MULTI.iter().find(|(text, _)| self.rest().starts_with(text)) {
            // `a?.5:b` is a conditional with the number `.5`, not optional chaining:
            // `?.` is not an optional-chain token when a decimal digit follows.
            if *tag == Tag::OptionalChain
                && self
                    .rest()
                    .as_bytes()
                    .get(2)
                    .is_some_and(u8::is_ascii_digit)
            {
                self.cursor += 1;
                return Ok(Tag::Question);
            }
            self.cursor += text.len();
            return Ok(*tag);
        }

        let tag = match self.advance() {
            Some('(') => Tag::LeftParen,
            Some(')') => Tag::RightParen,
            Some('{') => Tag::LeftBrace,
            Some('}') => Tag::RightBrace,
            Some('[') => Tag::LeftBracket,
            Some(']') => Tag::RightBracket,
            Some(';') => Tag::Semicolon,
            Some(',') => Tag::Comma,
            Some('.') => Tag::Dot,
            Some(':') => Tag::Colon,
            Some('?') => Tag::Question,
            Some('+') => Tag::Plus,
            Some('-') => Tag::Minus,
            Some('*') => Tag::Star,
            Some('/') => Tag::Slash,
            Some('%') => Tag::Percent,
            Some('!') => Tag::Bang,
            Some('~') => Tag::BitNot,
            Some('&') => Tag::BitAnd,
            Some('|') => Tag::BitOr,
            Some('^') => Tag::BitXor,
            Some('=') => Tag::Assign,
            Some('<') => Tag::Less,
            Some('>') => Tag::Greater,
            _ => return Err(Error::syntax(start, "unsupported or invalid token")),
        };
        Ok(tag)
    }

    /// Scans an identifier name that may contain `\\u` escapes; returns the decoded
    /// name and whether any escape was present.
    fn identifier_name(&mut self, start: usize) -> Result<(String, bool), Error> {
        let mut name = String::new();
        let mut escaped = false;
        loop {
            let Some(ch) = self.peek() else { break };
            if ch == '\\' {
                if !self.source[self.cursor + 1..].starts_with('u') {
                    return Err(Error::syntax(start, "invalid escape in identifier"));
                }
                self.cursor += 2;
                let code = self.identifier_escape(start)?;
                let Some(decoded) = char::from_u32(code) else {
                    return Err(Error::syntax(start, "invalid Unicode escape in identifier"));
                };
                let valid = if name.is_empty() {
                    identifier_start(decoded)
                } else {
                    identifier_part(decoded)
                };
                if !valid {
                    return Err(Error::syntax(start, "invalid identifier escape"));
                }
                name.push(decoded);
                escaped = true;
            } else if (name.is_empty() && identifier_start(ch))
                || (!name.is_empty() && identifier_part(ch))
            {
                self.advance();
                name.push(ch);
            } else {
                break;
            }
        }
        Ok((name, escaped))
    }

    /// After `\\u`: four hex digits or a braced code point.
    fn identifier_escape(&mut self, start: usize) -> Result<u32, Error> {
        if self.peek() == Some('{') {
            self.advance();
            let mut value: u32 = 0;
            let mut digits = 0;
            while let Some(digit) = self.peek().and_then(|ch| ch.to_digit(16)) {
                self.advance();
                value = value.saturating_mul(16).saturating_add(digit);
                digits += 1;
            }
            if digits == 0 || self.peek() != Some('}') || value > 0x10FFFF {
                return Err(Error::syntax(start, "invalid Unicode escape in identifier"));
            }
            self.advance();
            return Ok(value);
        }
        let mut value = 0;
        for _ in 0..4 {
            let Some(digit) = self.peek().and_then(|ch| ch.to_digit(16)) else {
                return Err(Error::syntax(start, "invalid Unicode escape in identifier"));
            };
            self.advance();
            value = value * 16 + digit;
        }
        Ok(value)
    }

    fn consume_while(&mut self, predicate: impl Fn(char) -> bool) {
        while self.peek().is_some_and(&predicate) {
            self.advance();
        }
    }

    fn advance(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.cursor += ch.len_utf8();
        Some(ch)
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn rest(&self) -> &str {
        &self.source[self.cursor..]
    }
}

fn identifier_start(ch: char) -> bool {
    ch == '_' || ch == '$' || ch.is_alphabetic()
}

fn identifier_part(ch: char) -> bool {
    identifier_start(ch) || ch.is_alphanumeric() || matches!(ch, '\u{200c}' | '\u{200d}')
}

fn line_break(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Words that can never be identifiers, even when written with escapes.
pub(super) fn is_reserved_word(word: &str) -> bool {
    matches!(
        word,
        "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "enum"
            | "export"
            | "extends"
            | "false"
            | "finally"
            | "for"
            | "function"
            | "if"
            | "import"
            | "in"
            | "instanceof"
            | "new"
            | "null"
            | "return"
            | "super"
            | "switch"
            | "this"
            | "throw"
            | "true"
            | "try"
            | "typeof"
            | "var"
            | "void"
            | "while"
            | "with"
    )
}

fn keyword(word: &str) -> Tag {
    match word {
        "let" => Tag::Let,
        "const" => Tag::Const,
        "var" => Tag::Var,
        "function" => Tag::Function,
        "return" => Tag::Return,
        "throw" => Tag::Throw,
        "try" => Tag::Try,
        "catch" => Tag::Catch,
        "finally" => Tag::Finally,
        "if" => Tag::If,
        "else" => Tag::Else,
        "while" => Tag::While,
        "do" => Tag::Do,
        "for" => Tag::For,
        "switch" => Tag::Switch,
        "case" => Tag::Case,
        "default" => Tag::Default,
        "break" => Tag::Break,
        "continue" => Tag::Continue,
        "true" => Tag::True,
        "false" => Tag::False,
        "null" => Tag::Null,
        "this" => Tag::This,
        "typeof" => Tag::Typeof,
        "void" => Tag::Void,
        "delete" => Tag::Delete,
        "in" => Tag::In,
        "new" => Tag::New,
        "instanceof" => Tag::Instanceof,
        "class" | "debugger" | "enum" | "export" | "extends" | "import" | "super" | "with" => {
            Tag::Reserved
        }
        _ => Tag::Identifier,
    }
}
