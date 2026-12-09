//! Small, strictly bounded JSON reader/writer used for manifests, locale files,
//! storage values and persisted permission state.
//!
//! The project has no third-party dependencies, so this is the only JSON
//! implementation outside the JS engine. All limits are enforced while parsing,
//! so hostile input cannot exhaust memory or the stack.

use std::collections::BTreeMap;
use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(BTreeMap<String, Json>),
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_bytes: usize,
    pub max_depth: usize,
    pub max_string: usize,
    /// Maximum entries in any one array or object.
    pub max_items: usize,
    /// Accept `//` and `/* */` comments (Chrome and Firefox both tolerate them in manifest.json).
    pub allow_comments: bool,
}

impl Limits {
    pub const DEFAULT: Limits = Limits {
        max_bytes: 8 * 1024 * 1024,
        max_depth: 64,
        max_string: 4 * 1024 * 1024,
        max_items: 1_000_000,
        allow_comments: false,
    };
    pub const MANIFEST: Limits = Limits {
        max_bytes: 1024 * 1024,
        max_depth: 32,
        max_string: 64 * 1024,
        max_items: 10_000,
        allow_comments: true,
    };
    pub const LOCALE: Limits = Limits {
        max_bytes: 4 * 1024 * 1024,
        max_depth: 16,
        max_string: 256 * 1024,
        max_items: 50_000,
        allow_comments: true,
    };
}

#[derive(Clone, Debug, PartialEq)]
pub struct JsonError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} (line {}, column {})",
            self.message, self.line, self.column
        )
    }
}

impl std::error::Error for JsonError {}

pub fn parse(input: &str, limits: Limits) -> Result<Json, JsonError> {
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);
    if text.len() > limits.max_bytes {
        return Err(JsonError {
            message: format!(
                "document is {} bytes, limit is {}",
                text.len(),
                limits.max_bytes
            ),
            line: 1,
            column: 1,
        });
    }
    let mut parser = Parser {
        text,
        bytes: text.as_bytes(),
        pos: 0,
        limits,
    };
    parser.skip_ws()?;
    let value = parser.value(0)?;
    parser.skip_ws()?;
    if parser.pos != parser.bytes.len() {
        return Err(parser.error("unexpected trailing content"));
    }
    Ok(value)
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    limits: Limits,
}

impl<'a> Parser<'a> {
    fn error(&self, message: &str) -> JsonError {
        let pos = self.pos.min(self.bytes.len());
        let upto = &self.bytes[..pos];
        let line = upto.iter().filter(|b| **b == b'\n').count() + 1;
        let line_start = upto.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        let column = String::from_utf8_lossy(&self.bytes[line_start..pos])
            .chars()
            .count()
            + 1;
        JsonError {
            message: message.to_string(),
            line,
            column,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) -> Result<(), JsonError> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\n' | b'\r') => self.pos += 1,
                Some(b'/') if self.limits.allow_comments => match self.bytes.get(self.pos + 1) {
                    Some(b'/') => {
                        while let Some(b) = self.peek() {
                            if b == b'\n' {
                                break;
                            }
                            self.pos += 1;
                        }
                    }
                    Some(b'*') => {
                        let start = self.pos;
                        self.pos += 2;
                        loop {
                            match self.peek() {
                                None => {
                                    self.pos = start;
                                    return Err(self.error("unterminated comment"));
                                }
                                Some(b'*') if self.bytes.get(self.pos + 1) == Some(&b'/') => {
                                    self.pos += 2;
                                    break;
                                }
                                _ => self.pos += 1,
                            }
                        }
                    }
                    _ => return Err(self.error("unexpected '/'")),
                },
                _ => return Ok(()),
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, JsonError> {
        if depth > self.limits.max_depth {
            return Err(self.error("nesting too deep"));
        }
        match self.peek() {
            None => Err(self.error("unexpected end of input")),
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b't') => self.literal("true", Json::Bool(true)),
            Some(b'f') => self.literal("false", Json::Bool(false)),
            Some(b'n') => self.literal("null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => Err(self.error("unexpected character")),
        }
    }

    fn literal(&mut self, word: &str, value: Json) -> Result<Json, JsonError> {
        if self.bytes[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(value)
        } else {
            Err(self.error("invalid literal"))
        }
    }

    fn number(&mut self) -> Result<Json, JsonError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.error("invalid number")),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            let digits = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == digits {
                return Err(self.error("digits expected after decimal point"));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let digits = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == digits {
                return Err(self.error("digits expected in exponent"));
            }
        }
        let parsed: f64 = self.text[start..self.pos]
            .parse()
            .map_err(|_| self.error("invalid number"))?;
        if !parsed.is_finite() {
            return Err(self.error("number out of range"));
        }
        Ok(Json::Num(parsed))
    }

    fn hex4(&mut self) -> Result<u32, JsonError> {
        let mut value = 0u32;
        for _ in 0..4 {
            let digit = match self.peek() {
                Some(b @ b'0'..=b'9') => b - b'0',
                Some(b @ b'a'..=b'f') => b - b'a' + 10,
                Some(b @ b'A'..=b'F') => b - b'A' + 10,
                _ => return Err(self.error("invalid \\u escape")),
            };
            value = value * 16 + u32::from(digit);
            self.pos += 1;
        }
        Ok(value)
    }

    fn string(&mut self) -> Result<String, JsonError> {
        self.pos += 1; // opening quote
        let mut out = String::new();
        loop {
            let Some(ch) = self.text[self.pos..].chars().next() else {
                return Err(self.error("unterminated string"));
            };
            match ch {
                '"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                '\\' => {
                    self.pos += 1;
                    let esc = self
                        .peek()
                        .ok_or_else(|| self.error("unterminated string"))?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let first = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&first) {
                                if self.bytes[self.pos..].starts_with(b"\\u") {
                                    self.pos += 2;
                                    let second = self.hex4()?;
                                    if (0xDC00..0xE000).contains(&second) {
                                        0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)
                                    } else {
                                        0xFFFD
                                    }
                                } else {
                                    0xFFFD
                                }
                            } else if (0xDC00..0xE000).contains(&first) {
                                0xFFFD
                            } else {
                                first
                            };
                            out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                        }
                        _ => return Err(self.error("invalid escape")),
                    }
                }
                c if (c as u32) < 0x20 => return Err(self.error("control character in string")),
                c => {
                    out.push(c);
                    self.pos += c.len_utf8();
                }
            }
            if out.len() > self.limits.max_string {
                return Err(self.error("string too long"));
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Json, JsonError> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_ws()?;
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            self.skip_ws()?;
            items.push(self.value(depth + 1)?);
            if items.len() > self.limits.max_items {
                return Err(self.error("too many array items"));
            }
            self.skip_ws()?;
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(self.error("expected ',' or ']'")),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, JsonError> {
        self.pos += 1;
        let mut map = BTreeMap::new();
        self.skip_ws()?;
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Obj(map));
        }
        loop {
            self.skip_ws()?;
            if self.peek() != Some(b'"') {
                return Err(self.error("expected a string key"));
            }
            let key = self.string()?;
            self.skip_ws()?;
            if self.peek() != Some(b':') {
                return Err(self.error("expected ':'"));
            }
            self.pos += 1;
            self.skip_ws()?;
            let value = self.value(depth + 1)?;
            map.insert(key, value); // duplicate keys: last wins, like JSON.parse
            if map.len() > self.limits.max_items {
                return Err(self.error("too many object members"));
            }
            self.skip_ws()?;
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Json::Obj(map));
                }
                _ => return Err(self.error("expected ',' or '}'")),
            }
        }
    }
}

impl Json {
    pub fn obj<I: IntoIterator<Item = (&'static str, Json)>>(pairs: I) -> Json {
        Json::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }

    pub fn str(value: &str) -> Json {
        Json::Str(value.to_string())
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Json::Null => "null",
            Json::Bool(_) => "boolean",
            Json::Num(_) => "number",
            Json::Str(_) => "string",
            Json::Arr(_) => "array",
            Json::Obj(_) => "object",
        }
    }

    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(map) => map.get(key),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&Vec<Json>> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&BTreeMap<String, Json>> {
        match self {
            Json::Obj(m) => Some(m),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Json::Null)
    }

    /// Serialised size in bytes, the figure used for storage quotas.
    pub fn serialized_len(&self) -> usize {
        self.to_json_string().len()
    }

    /// Compact serialisation matching `JSON.stringify` for the supported value space.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(true) => out.push_str("true"),
            Json::Bool(false) => out.push_str("false"),
            Json::Num(n) => write_number(*n, out),
            Json::Str(s) => write_string(s, out),
            Json::Arr(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Json::Obj(map) => {
                out.push('{');
                for (i, (key, value)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_string(key, out);
                    out.push(':');
                    value.write(out);
                }
                out.push('}');
            }
        }
    }
}

fn write_number(n: f64, out: &mut String) {
    if !n.is_finite() {
        out.push_str("null"); // JSON.stringify(NaN) === "null"
    } else if n == 0.0 {
        out.push('0'); // also covers -0
    } else if n.fract() == 0.0 && n.abs() < 1e15 {
        out.push_str(&format!("{}", n as i64));
    } else {
        out.push_str(&format!("{n}"));
    }
}

fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Json, JsonError> {
        parse(s, Limits::DEFAULT)
    }

    #[test]
    fn parses_scalars_and_containers() {
        assert_eq!(p("null").unwrap(), Json::Null);
        assert_eq!(p(" true ").unwrap(), Json::Bool(true));
        assert_eq!(p("-12.5e1").unwrap(), Json::Num(-125.0));
        assert_eq!(p("\"a\\n\\u0041\"").unwrap(), Json::str("a\nA"));
        let v = p(r#"{"a":[1,2,{"b":null}],"c":"d"}"#).unwrap();
        assert_eq!(v.get("c").and_then(Json::as_str), Some("d"));
        assert_eq!(v.get("a").and_then(Json::as_array).map(Vec::len), Some(3));
    }

    #[test]
    fn surrogate_pairs_and_lone_surrogates() {
        assert_eq!(p(r#""\ud83d\ude00""#).unwrap(), Json::str("\u{1F600}"));
        assert_eq!(p(r#""\ud83d""#).unwrap(), Json::str("\u{fffd}"));
        assert_eq!(p(r#""\ude00""#).unwrap(), Json::str("\u{fffd}"));
    }

    #[test]
    fn rejects_malformed_documents() {
        for bad in [
            "",
            "{",
            "[1,]",
            "{\"a\":1,}",
            "01",
            "1.",
            "-",
            "1e",
            "tru",
            "\"abc",
            "\"\\x\"",
            "{a:1}",
            "[1 2]",
            "1 2",
            "\"\u{1}\"",
            "NaN",
            "+1",
            "'a'",
            "{\"a\" 1}",
            "\"\\u12\"",
        ] {
            assert!(p(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn error_positions_are_one_based() {
        let err = p("{\n  \"a\": ?\n}").unwrap_err();
        assert_eq!((err.line, err.column), (2, 8));
    }

    #[test]
    fn comments_only_when_enabled() {
        let text = "// hi\n{/* x */\"a\":1}";
        assert!(p(text).is_err());
        let v = parse(text, Limits::MANIFEST).unwrap();
        assert_eq!(v.get("a").and_then(Json::as_f64), Some(1.0));
        assert!(parse("/* open", Limits::MANIFEST).is_err());
        assert!(parse("/ x", Limits::MANIFEST).is_err());
    }

    #[test]
    fn bom_is_ignored() {
        assert_eq!(p("\u{feff}[]").unwrap(), Json::Arr(vec![]));
    }

    #[test]
    fn limits_are_enforced() {
        let deep = "[".repeat(100) + &"]".repeat(100);
        assert!(p(&deep).unwrap_err().message.contains("deep"));
        let limits = Limits {
            max_bytes: 4,
            ..Limits::DEFAULT
        };
        assert!(parse("[1,2,3]", limits)
            .unwrap_err()
            .message
            .contains("limit"));
        let limits = Limits {
            max_string: 3,
            ..Limits::DEFAULT
        };
        assert!(parse("\"abcdef\"", limits).is_err());
        let limits = Limits {
            max_items: 2,
            ..Limits::DEFAULT
        };
        assert!(parse("[1,2,3]", limits).is_err());
        assert!(parse("{\"a\":1,\"b\":2,\"c\":3}", limits).is_err());
    }

    #[test]
    fn duplicate_keys_last_wins() {
        let v = p(r#"{"a":1,"a":2}"#).unwrap();
        assert_eq!(v.get("a").and_then(Json::as_f64), Some(2.0));
    }

    #[test]
    fn serialises_like_json_stringify() {
        let v = p(r#"{"b":[1,2.5,-0,"q\"\u0001"],"a":null}"#).unwrap();
        assert_eq!(
            v.to_json_string(),
            r#"{"a":null,"b":[1,2.5,0,"q\"\u0001"]}"#
        );
        assert_eq!(Json::Num(f64::NAN).to_json_string(), "null");
        assert!(Json::Num(1e300).serialized_len() > 10);
        assert_eq!(p(&v.to_json_string()).unwrap(), v);
    }

    #[test]
    fn unicode_roundtrip() {
        let v = Json::str("héllo \u{1F600}");
        assert_eq!(p(&v.to_json_string()).unwrap(), v);
    }
}
