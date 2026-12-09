use super::*;

const MAX_JSON_BYTES: usize = MAX_STRING_BYTES;
const MAX_JSON_DEPTH: usize = super::super::MAX_NESTING;

impl Realm {
    pub(super) fn parse_json(&mut self, input: Value) -> Result<Value, Error> {
        let input = match input {
            Value::String(text) => text,
            Value::Symbol(..) => {
                return Err(Error::type_error("cannot convert a Symbol to a string"))
            }
            value => value.to_js_string(),
        };
        if input.len() > MAX_JSON_BYTES {
            return Err(Error::limit("JSON input size"));
        }

        let object_count = self.objects.len();
        let stored_bytes = self.stored_bytes;
        let result = JsonParser {
            cursor: 0,
            input: &input,
            realm: self,
        }
        .parse();
        if result.is_err() {
            self.objects.truncate(object_count);
            self.stored_bytes = stored_bytes;
        }
        result
    }
}

struct JsonParser<'a> {
    cursor: usize,
    input: &'a str,
    realm: &'a mut Realm,
}

impl JsonParser<'_> {
    fn parse(&mut self) -> Result<Value, Error> {
        let result = self.value(0)?;
        self.skip_whitespace();
        if self.peek().is_some() {
            return Err(self.syntax("unexpected content after JSON value"));
        }
        Ok(result)
    }

    fn value(&mut self, depth: usize) -> Result<Value, Error> {
        if depth >= MAX_JSON_DEPTH {
            return Err(Error::limit("JSON nesting depth"));
        }
        self.skip_whitespace();
        match self.peek() {
            Some(b'n') => self.literal("null", Value::Null),
            Some(b't') => self.literal("true", Value::Bool(true)),
            Some(b'f') => self.literal("false", Value::Bool(false)),
            Some(b'"') => self.string().map(Value::String),
            Some(b'-' | b'0'..=b'9') => self.number().map(Value::Number),
            Some(b'{') => self.container(depth, false),
            Some(b'[') => self.container(depth, true),
            _ => Err(self.syntax("expected a JSON value")),
        }
    }

    fn literal(&mut self, literal: &str, value: Value) -> Result<Value, Error> {
        if self.input[self.cursor..].starts_with(literal) {
            self.cursor += literal.len();
            Ok(value)
        } else {
            Err(self.syntax("invalid JSON literal"))
        }
    }

    fn container(&mut self, depth: usize, array: bool) -> Result<Value, Error> {
        let (end, kind) = if array {
            (b']', ObjectKind::Array { length: 0 })
        } else {
            (b'}', ObjectKind::Ordinary)
        };
        self.cursor += 1;
        let result = self.realm.new_object(kind)?;
        let Value::Object(id) = result else {
            unreachable!();
        };
        self.skip_whitespace();
        if self.consume(end) {
            return Ok(result);
        }
        let mut count = 0;
        loop {
            self.skip_whitespace();
            let key = if array {
                count.to_string()
            } else {
                let key = self.string()?;
                self.skip_whitespace();
                if !self.consume(b':') {
                    return Err(self.syntax("expected ':' after JSON property name"));
                }
                key
            };
            let value = self.value(depth + 1)?;
            let object = &self.realm.objects[id.index];
            let new_property = !object.properties.contains_key(&key);
            if new_property && object.properties.len() >= MAX_PROPERTIES {
                return Err(Error::limit("JSON object properties"));
            }
            self.realm.account_for(&key, &value)?;
            let object = &mut self.realm.objects[id.index];
            if new_property {
                object.property_order.push(key.clone());
            }
            object.properties.insert(key, value);
            count += 1;
            self.skip_whitespace();
            if self.consume(end) {
                if let ObjectKind::Array { length } = &mut self.realm.objects[id.index].kind {
                    *length = count;
                }
                return Ok(result);
            }
            if !self.consume(b',') {
                return Err(self.syntax("expected ',' or end of JSON container"));
            }
        }
    }

    fn number(&mut self) -> Result<f64, Error> {
        let start = self.cursor;
        self.consume(b'-');
        if !self.consume(b'0') {
            self.digits()?;
        }
        if self.consume(b'.') {
            self.digits()?;
        }
        if self.consume(b'e') || self.consume(b'E') {
            if !self.consume(b'+') {
                self.consume(b'-');
            }
            self.digits()?;
        }
        self.input[start..self.cursor]
            .parse()
            .map_err(|_| self.syntax("invalid JSON number"))
    }

    fn digits(&mut self) -> Result<(), Error> {
        let start = self.cursor;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.cursor += 1;
        }
        if self.cursor == start {
            return Err(self.syntax("expected a digit in JSON number"));
        }
        Ok(())
    }

    fn string(&mut self) -> Result<String, Error> {
        if !self.consume(b'"') {
            return Err(self.syntax("expected a quoted JSON property name"));
        }
        let mut text = String::new();
        loop {
            match self.peek() {
                None => return Err(self.syntax("unterminated JSON string")),
                Some(b'"') => {
                    self.cursor += 1;
                    return Ok(text);
                }
                Some(0..=31) => {
                    return Err(self.syntax("unescaped control character in JSON string"))
                }
                Some(b'\\') => {
                    self.cursor += 1;
                    let escaped = self.escape()?;
                    text.push(escaped);
                }
                Some(_) => {
                    let ch = self.input[self.cursor..].chars().next().unwrap();
                    self.cursor += ch.len_utf8();
                    text.push(ch);
                }
            }
        }
    }

    fn escape(&mut self) -> Result<char, Error> {
        let escaped = self
            .peek()
            .ok_or_else(|| self.syntax("unterminated JSON escape"))?;
        if !escaped.is_ascii() {
            return Err(self.syntax("invalid JSON string escape"));
        }
        self.cursor += 1;
        Ok(match escaped {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\x08',
            b'f' => '\x0c',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => return self.unicode_escape(),
            _ => return Err(self.syntax("invalid JSON string escape")),
        })
    }

    fn unicode_escape(&mut self) -> Result<char, Error> {
        let first = self.hex_quad()?;
        if (0xd800..=0xdbff).contains(&first) && self.input[self.cursor..].starts_with("\\u") {
            self.cursor += 2;
            let second = self.hex_quad()?;
            if (0xdc00..=0xdfff).contains(&second) {
                let code = 0x10000 + ((first - 0xd800) << 10) + second - 0xdc00;
                return Ok(char::from_u32(code).unwrap());
            }
        }
        // Gust's strings use UTF-8 and cannot store lone UTF-16 surrogates.
        char::from_u32(first).ok_or_else(|| self.syntax("unsupported unpaired surrogate"))
    }

    fn hex_quad(&mut self) -> Result<u32, Error> {
        let mut result = 0;
        for _ in 0..4 {
            let digit = self
                .peek()
                .and_then(|byte| char::from(byte).to_digit(16))
                .ok_or_else(|| self.syntax("invalid JSON Unicode escape"))?;
            self.cursor += 1;
            result = (result << 4) | digit;
        }
        Ok(result)
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.cursor += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.input.as_bytes().get(self.cursor).copied()
    }

    fn consume(&mut self, byte: u8) -> bool {
        if self.peek() != Some(byte) {
            return false;
        }
        self.cursor += 1;
        true
    }

    fn syntax(&self, detail: &str) -> Error {
        Error::runtime(
            "SyntaxError",
            format_args!("at byte {}: {detail}", self.cursor),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_json_values_into_native_arrays_and_objects() {
        let mut realm = Realm::new();
        assert_eq!(
            realm
                .eval(
                    r#"
                    const parsed = JSON.parse('{"items":[true,null,-1.5e+2,"\\uD83D\\uDE00"],"a":1,"a":2,"__proto__":{"safe":true}}');
                    Array.isArray(parsed.items) &&
                    parsed.items.length === 4 &&
                    parsed.items[0] === true &&
                    parsed.items[1] === null &&
                    parsed.items[2] === -150 &&
                    parsed.items[3] === '😀' &&
                    parsed.a === 2 &&
                    Object.getPrototypeOf(parsed) === Object.prototype &&
                    parsed.hasOwnProperty('__proto__') &&
                    parsed.__proto__.safe === true &&
                    Object.keys(JSON).length === 0 &&
                    typeof JSON === 'object' &&
                    JSON.parse(17) === 17
                    "#,
                    &mut (),
                )
                .unwrap(),
            Value::Bool(true)
        );
    }

    #[test]
    fn malformed_json_throws_catchable_syntax_errors() {
        let mut realm = Realm::new();
        for text in [
            "",
            "NaN",
            "01",
            "-01",
            "1.",
            "1e+",
            "[1,]",
            "[,1]",
            "{\"a\":1,}",
            "{a:1}",
            "{\"a\" 1}",
            "true false",
            "null/*comment*/",
            "\u{a0}false",
            "\"\\x00\"",
            "\"\t\"",
        ] {
            let error = realm.parse_json(Value::String(text.into())).unwrap_err();
            assert!(error.to_string().starts_with("SyntaxError:"), "{text:?}");
        }
        assert_eq!(
            realm
                .eval(
                    "let handled = false; try { JSON.parse('[1,]'); } catch (error) { handled = error instanceof SyntaxError; } handled",
                    &mut (),
                )
                .unwrap(),
            Value::Bool(true)
        );
    }

    #[test]
    fn failed_parse_rolls_back_allocations_and_honors_limits() {
        let mut realm = Realm::new();
        let object_count = realm.objects.len();
        let stored_bytes = realm.stored_bytes;
        assert!(realm
            .parse_json(Value::String(r#"{"a":[{"b":"value"}]} trailing"#.into()))
            .is_err());
        assert_eq!(realm.objects.len(), object_count);
        assert_eq!(realm.stored_bytes, stored_bytes);

        let depth = MAX_JSON_DEPTH + 1;
        let nested = "[".repeat(depth) + &"]".repeat(depth);
        assert!(matches!(
            realm.parse_json(Value::String(nested)).unwrap_err().kind,
            Failure::Limit
        ));
        assert!(matches!(
            realm
                .parse_json(Value::String(" ".repeat(MAX_JSON_BYTES + 1)))
                .unwrap_err()
                .kind,
            Failure::Limit
        ));
        assert_eq!(realm.objects.len(), object_count);
        assert_eq!(realm.stored_bytes, stored_bytes);
    }
}
