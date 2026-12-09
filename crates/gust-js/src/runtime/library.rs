//! Native implementations for Array, String, Number, Boolean, Symbol, Math and global functions.

use super::*;

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn from_utf16(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn is_js_space(ch: char) -> bool {
    ch.is_whitespace() || ch == '\u{feff}'
}

const URI_RESERVED: &str = ";/?:@&=+$,#";
const URI_UNESCAPED_MARKS: &str = "-_.!~*'()";

impl Evaluator<'_> {
    pub(super) fn call_text_native(
        &mut self,
        native: Native,
        this: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(Value::Undefined);
        let number_arg = |this: &mut Self, index: usize| -> Result<f64, Error> {
            let value = args.get(index).cloned().unwrap_or(Value::Undefined);
            this.coerce_number(&value)
        };
        match native {
            n if (Native::ArrayJoin as u32..=Native::ArrayCopyWithin as u32)
                .contains(&(n as u32)) =>
            {
                self.call_array_native(n, this, args)
            }
            Native::DateUTC
            | Native::DateParse
            | Native::DateGetFullYear
            | Native::DateGetMonth
            | Native::DateGetDate
            | Native::DateGetDay
            | Native::DateGetHours
            | Native::DateGetMinutes
            | Native::DateGetSeconds
            | Native::DateGetMilliseconds
            | Native::DateGetUTCFullYear
            | Native::DateGetUTCMonth
            | Native::DateGetUTCDate
            | Native::DateGetUTCDay
            | Native::DateGetUTCHours
            | Native::DateGetUTCMinutes
            | Native::DateGetUTCSeconds
            | Native::DateGetUTCMilliseconds
            | Native::DateGetTime
            | Native::DateValueOf
            | Native::DateGetYear
            | Native::DateGetTimezoneOffset
            | Native::DateSetTime
            | Native::DateSetYear
            | Native::DateSetMilliseconds
            | Native::DateSetSeconds
            | Native::DateSetMinutes
            | Native::DateSetHours
            | Native::DateSetDate
            | Native::DateSetMonth
            | Native::DateSetFullYear
            | Native::DateSetUTCMilliseconds
            | Native::DateSetUTCSeconds
            | Native::DateSetUTCMinutes
            | Native::DateSetUTCHours
            | Native::DateSetUTCDate
            | Native::DateSetUTCMonth
            | Native::DateSetUTCFullYear
            | Native::DateToISOString
            | Native::DateToJSON
            | Native::DateToString
            | Native::DateToDateString
            | Native::DateToTimeString
            | Native::DateToUTCString
            | Native::DateToLocaleString
            | Native::DateToLocaleDateString
            | Native::DateToLocaleTimeString
            | Native::DateToPrimitive => self.call_date_native(native, this, args),
            Native::IteratorSelf
            | Native::AsyncIteratorSelf
            | Native::GeneratorNext
            | Native::GeneratorReturn
            | Native::GeneratorThrow
            | Native::AsyncGeneratorNext
            | Native::AsyncGeneratorReturn
            | Native::AsyncGeneratorThrow
            | Native::ArrayValues
            | Native::ArrayKeys
            | Native::ArrayEntries
            | Native::ArrayIteratorNext
            | Native::StringIterate
            | Native::StringIteratorNext => self.call_iterator_native(native, this, args),
            // ---- String ----
            Native::StringToString | Native::StringValueOf => match &this {
                Value::String(_) => Ok(this),
                Value::Object(id) => {
                    match &self.realm.objects[self.realm.check_object(*id)?].kind {
                        ObjectKind::Primitive(value @ Value::String(_)) => Ok(value.clone()),
                        _ => Err(Error::type_error(
                            "String.prototype.toString requires a string",
                        )),
                    }
                }
                _ => Err(Error::type_error(
                    "String.prototype.toString requires a string",
                )),
            },
            Native::StringFromCharCode => {
                let mut units = Vec::new();
                for value in args {
                    let number = self.coerce_number(value)?;
                    units.push(to_uint32(number) as u16);
                }
                Ok(Value::String(from_utf16(&units)))
            }
            Native::StringFromCodePoint => {
                let mut text = String::new();
                for value in args {
                    let number = self.coerce_number(value)?;
                    if number.fract() != 0.0 || !(0.0..=1114111.0).contains(&number) {
                        return Err(Error::range("invalid code point"));
                    }
                    text.push(char::from_u32(number as u32).unwrap_or('\u{fffd}'));
                }
                Ok(Value::String(text))
            }
            Native::StringCharAt
            | Native::StringCharCodeAt
            | Native::StringCodePointAt
            | Native::StringAt => {
                let text = self.this_text(&this)?;
                let units = utf16(&text);
                let position = self.coerce_integer(&arg(0))?;
                let position = if native == Native::StringAt && position < 0.0 {
                    position + units.len() as f64
                } else {
                    position
                };
                if position < 0.0 || position >= units.len() as f64 {
                    return Ok(match native {
                        Native::StringCharAt => Value::String(String::new()),
                        Native::StringAt | Native::StringCodePointAt => Value::Undefined,
                        _ => Value::Number(f64::NAN),
                    });
                }
                let position = position as usize;
                Ok(match native {
                    Native::StringCharCodeAt => Value::Number(f64::from(units[position])),
                    Native::StringCodePointAt => {
                        let unit = units[position];
                        if (0xd800..0xdc00).contains(&unit) && position + 1 < units.len() {
                            let low = units[position + 1];
                            if (0xdc00..0xe000).contains(&low) {
                                let code = 0x10000
                                    + ((u32::from(unit) - 0xd800) << 10)
                                    + (u32::from(low) - 0xdc00);
                                return Ok(Value::Number(f64::from(code)));
                            }
                        }
                        Value::Number(f64::from(unit))
                    }
                    _ => Value::String(from_utf16(&units[position..=position])),
                })
            }
            Native::StringLastIndexOf => {
                let text = utf16(&self.this_text(&this)?);
                let needle = utf16(&self.coerce_text(&arg(0))?);
                let position = self.coerce_number(&arg(1))?;
                let start = if position.is_nan() {
                    text.len()
                } else {
                    position.clamp(0.0, text.len() as f64) as usize
                };
                if needle.len() > text.len() {
                    return Ok(Value::Number(-1.0));
                }
                let mut index = start.min(text.len() - needle.len());
                loop {
                    if text[index..index + needle.len()] == needle[..] {
                        return Ok(Value::Number(index as f64));
                    }
                    if index == 0 {
                        return Ok(Value::Number(-1.0));
                    }
                    index -= 1;
                }
            }
            Native::StringSubstring | Native::StringSubstr => {
                let text = utf16(&self.this_text(&this)?);
                let length = text.len() as f64;
                let (start, end) = if native == Native::StringSubstring {
                    let start = self.coerce_integer(&arg(0))?.clamp(0.0, length);
                    let end = if arg(1) == Value::Undefined {
                        length
                    } else {
                        self.coerce_integer(&arg(1))?.clamp(0.0, length)
                    };
                    (start.min(end), start.max(end))
                } else {
                    let start = self.relative_index(args.first(), length, 0.0)?;
                    let count = if arg(1) == Value::Undefined {
                        length - start
                    } else {
                        self.coerce_integer(&arg(1))?.clamp(0.0, length - start)
                    };
                    (start, start + count)
                };
                Ok(Value::String(from_utf16(
                    &text[start as usize..end as usize],
                )))
            }
            Native::StringTrimStart | Native::StringTrimEnd => {
                let text = self.this_text(&this)?;
                Ok(Value::String(
                    if native == Native::StringTrimStart {
                        text.trim_start_matches(is_js_space)
                    } else {
                        text.trim_end_matches(is_js_space)
                    }
                    .to_owned(),
                ))
            }
            Native::StringStartsWith | Native::StringEndsWith | Native::StringIncludes => {
                let text = utf16(&self.this_text(&this)?);
                if self.is_regex(&arg(0))? {
                    return Err(Error::type_error(
                        "first argument must not be a regular expression",
                    ));
                }
                let needle = utf16(&self.coerce_text(&arg(0))?);
                let length = text.len() as f64;
                let result = match native {
                    Native::StringStartsWith => {
                        let start = self.coerce_integer(&arg(1))?.clamp(0.0, length) as usize;
                        text[start..].starts_with(&needle)
                    }
                    Native::StringEndsWith => {
                        let end = if arg(1) == Value::Undefined {
                            length
                        } else {
                            self.coerce_integer(&arg(1))?.clamp(0.0, length)
                        } as usize;
                        text[..end].ends_with(&needle)
                    }
                    _ => {
                        let start = self.coerce_integer(&arg(1))?.clamp(0.0, length) as usize;
                        needle.is_empty()
                            || text[start..]
                                .windows(needle.len())
                                .any(|window| window == &needle[..])
                    }
                };
                Ok(Value::Bool(result))
            }
            Native::StringRepeat => {
                let text = self.this_text(&this)?;
                let count = self.coerce_integer(&arg(0))?;
                if count < 0.0 || count.is_infinite() {
                    return Err(Error::range("invalid repeat count"));
                }
                if text.len() as f64 * count > MAX_STRING_BYTES as f64 {
                    return Err(Error::limit("string size"));
                }
                Ok(Value::String(text.repeat(count as usize)))
            }
            Native::StringPadStart | Native::StringPadEnd => {
                let text = utf16(&self.this_text(&this)?);
                let target = self.coerce_integer(&arg(0))?;
                let filler = if arg(1) == Value::Undefined {
                    vec![32u16]
                } else {
                    utf16(&self.coerce_text(&arg(1))?)
                };
                if target <= text.len() as f64 || filler.is_empty() {
                    return Ok(Value::String(from_utf16(&text)));
                }
                if target > MAX_STRING_BYTES as f64 {
                    return Err(Error::limit("string size"));
                }
                let missing = target as usize - text.len();
                let padding: Vec<u16> = filler.iter().copied().cycle().take(missing).collect();
                let combined = if native == Native::StringPadStart {
                    [padding, text].concat()
                } else {
                    [text, padding].concat()
                };
                Ok(Value::String(from_utf16(&combined)))
            }
            Native::StringConcat => {
                let mut text = self.this_text(&this)?;
                for value in args {
                    text.push_str(&self.coerce_text(value)?);
                    if text.len() > MAX_STRING_BYTES {
                        return Err(Error::limit("string size"));
                    }
                }
                Ok(Value::String(text))
            }
            Native::StringLocaleCompare => {
                let left = self.this_text(&this)?;
                let right = self.coerce_text(&arg(0))?;
                Ok(Value::Number(match left.cmp(&right) {
                    std::cmp::Ordering::Less => -1.0,
                    std::cmp::Ordering::Equal => 0.0,
                    std::cmp::Ordering::Greater => 1.0,
                }))
            }
            Native::StringNormalize => {
                let text = self.this_text(&this)?;
                if arg(0) != Value::Undefined {
                    let form = self.coerce_text(&arg(0))?;
                    if !matches!(form.as_str(), "NFC" | "NFD" | "NFKC" | "NFKD") {
                        return Err(Error::range("invalid normalization form"));
                    }
                }
                Ok(Value::String(text))
            }
            Native::StringToLocaleUpperCase => {
                Ok(Value::String(self.this_text(&this)?.to_uppercase()))
            }
            Native::StringToLocaleLowerCase => {
                Ok(Value::String(self.this_text(&this)?.to_lowercase()))
            }
            Native::RegExpExec
            | Native::RegExpTest
            | Native::RegExpToString
            | Native::RegExpMatch
            | Native::RegExpMatchAll
            | Native::RegExpReplace
            | Native::RegExpSearch
            | Native::RegExpSplit
            | Native::StringMatch
            | Native::StringMatchAll
            | Native::StringSearch => self.call_regexp_native(native, this, args),
            Native::StringReplace | Native::StringReplaceAll => {
                self.string_replace(this, arg(0), arg(1), native == Native::StringReplaceAll)
            }
            // ---- Number, Boolean, Symbol ----
            Native::NumberIsInteger => Ok(Value::Bool(
                matches!(arg(0), Value::Number(n) if n.is_finite() && n.fract() == 0.0),
            )),
            Native::NumberIsSafeInteger => Ok(Value::Bool(
                matches!(arg(0), Value::Number(n) if n.is_finite() && n.fract() == 0.0 && n.abs() <= 9007199254740991.0),
            )),
            Native::NumberIsFinite => Ok(Value::Bool(
                matches!(arg(0), Value::Number(n) if n.is_finite()),
            )),
            Native::NumberIsNaN => Ok(Value::Bool(
                matches!(arg(0), Value::Number(n) if n.is_nan()),
            )),
            Native::NumberProtoValueOf | Native::NumberProtoToLocaleString => {
                let number = self.this_number(&this)?;
                Ok(if native == Native::NumberProtoValueOf {
                    Value::Number(number)
                } else {
                    Value::String(number_string(number))
                })
            }
            Native::NumberProtoToFixed => {
                let number = self.this_number(&this)?;
                let digits = self.coerce_integer(&arg(0))?;
                if !(0.0..=100.0).contains(&digits) {
                    return Err(Error::range("toFixed digits out of range"));
                }
                if !number.is_finite() || number.abs() >= 1e21 {
                    return Ok(Value::String(number_string(number)));
                }
                let text = format!("{:.*}", digits as usize, number);
                Ok(Value::String(
                    if text.starts_with('-') && text[1..].chars().all(|c| c == '0' || c == '.') {
                        text[1..].to_owned()
                    } else {
                        text
                    },
                ))
            }
            Native::NumberProtoToExponential => {
                let number = self.this_number(&this)?;
                let digits = self.coerce_integer(&arg(0))?;
                if !number.is_finite() {
                    return Ok(Value::String(number_string(number)));
                }
                if !(0.0..=100.0).contains(&digits) {
                    return Err(Error::range("toExponential digits out of range"));
                }
                let text = if arg(0) == Value::Undefined {
                    format!("{number:e}")
                } else {
                    format!("{:.*e}", digits as usize, number)
                };
                Ok(Value::String(js_exponent(&text)))
            }
            Native::NumberProtoToPrecision => {
                let number = self.this_number(&this)?;
                if arg(0) == Value::Undefined || !number.is_finite() {
                    return Ok(Value::String(number_string(number)));
                }
                let precision = self.coerce_integer(&arg(0))?;
                if !(1.0..=100.0).contains(&precision) {
                    return Err(Error::range("toPrecision digits out of range"));
                }
                let precision = precision as usize;
                let scientific = format!("{:.*e}", precision - 1, number);
                let exponent: i32 = scientific
                    .split('e')
                    .nth(1)
                    .and_then(|part| part.parse().ok())
                    .unwrap_or(0);
                if number == 0.0 {
                    return Ok(Value::String(format!("{:.*}", precision - 1, 0.0)));
                }
                if exponent < -6 || exponent >= precision as i32 {
                    return Ok(Value::String(js_exponent(&scientific)));
                }
                let decimals = (precision as i32 - 1 - exponent).max(0) as usize;
                Ok(Value::String(format!("{number:.decimals$}")))
            }
            Native::BooleanProtoToString | Native::BooleanProtoValueOf => {
                let flag = match &this {
                    Value::Bool(flag) => *flag,
                    Value::Object(id) => match &self.realm.objects[self.realm.check_object(*id)?]
                        .kind
                    {
                        ObjectKind::Primitive(Value::Bool(flag)) => *flag,
                        _ => return Err(Error::type_error("Boolean method requires a boolean")),
                    },
                    _ => return Err(Error::type_error("Boolean method requires a boolean")),
                };
                Ok(if native == Native::BooleanProtoToString {
                    Value::String(flag.to_string())
                } else {
                    Value::Bool(flag)
                })
            }
            Native::SymbolProtoToString | Native::SymbolProtoValueOf => match &this {
                Value::Symbol(..) => Ok(if native == Native::SymbolProtoToString {
                    Value::String(this.to_js_string())
                } else {
                    this
                }),
                _ => Err(Error::type_error("Symbol method requires a symbol")),
            },
            // ---- Globals ----
            Native::Eval => {
                let input = arg(0);
                let is_trusted_script = self
                    .realm
                    .trusted_type_value(&input, TrustedType::Script)
                    .is_some();
                if is_trusted_script || matches!(input, Value::String(_)) {
                    // A TrustedScript is accepted as is. A string needs the default policy when
                    // the document requires Trusted Types.
                    let checked = self.trusted_sink_value(input, TrustedType::Script, "eval")?;
                    match checked {
                        Value::String(source) => self.eval_global(&source),
                        other => Ok(other),
                    }
                } else {
                    Ok(input)
                }
            }
            Native::ParseInt => {
                let text = self.coerce_text(&arg(0))?;
                let radix = to_int32(self.coerce_number(&arg(1))?);
                Ok(Value::Number(parse_int(&text, radix)))
            }
            Native::ParseFloat => {
                let text = self.coerce_text(&arg(0))?;
                Ok(Value::Number(parse_float(&text)))
            }
            Native::IsNaN => Ok(Value::Bool(number_arg(self, 0)?.is_nan())),
            Native::IsFinite => Ok(Value::Bool(number_arg(self, 0)?.is_finite())),
            Native::EncodeUriComponent | Native::EncodeUri => {
                let text = self.coerce_text(&arg(0))?;
                let keep = if native == Native::EncodeUri {
                    format!("{URI_RESERVED}{URI_UNESCAPED_MARKS}")
                } else {
                    URI_UNESCAPED_MARKS.to_owned()
                };
                let mut output = String::new();
                for ch in text.chars() {
                    if ch.is_ascii_alphanumeric() || keep.contains(ch) {
                        output.push(ch);
                    } else {
                        let mut buffer = [0u8; 4];
                        for byte in ch.encode_utf8(&mut buffer).bytes() {
                            output.push_str(&format!("%{byte:02X}"));
                        }
                    }
                }
                Ok(Value::String(output))
            }
            Native::DecodeUriComponent | Native::DecodeUri => {
                let text = self.coerce_text(&arg(0))?;
                let keep = if native == Native::DecodeUri {
                    URI_RESERVED
                } else {
                    ""
                };
                let bytes = text.as_bytes();
                let mut output = Vec::new();
                let mut index = 0;
                while index < bytes.len() {
                    if bytes[index] != b'%' {
                        output.push(bytes[index]);
                        index += 1;
                        continue;
                    }
                    let mut collected = Vec::new();
                    let first = hex_pair(bytes, index).ok_or_else(uri_error)?;
                    let expected = match first {
                        0x00..=0x7f => 1,
                        0xc0..=0xdf => 2,
                        0xe0..=0xef => 3,
                        0xf0..=0xf7 => 4,
                        _ => return Err(uri_error()),
                    };
                    collected.push(first);
                    let start = index;
                    index += 3;
                    for _ in 1..expected {
                        if bytes.get(index) != Some(&b'%') {
                            return Err(uri_error());
                        }
                        let next = hex_pair(bytes, index).ok_or_else(uri_error)?;
                        if next & 0xc0 != 0x80 {
                            return Err(uri_error());
                        }
                        collected.push(next);
                        index += 3;
                    }
                    let decoded = std::str::from_utf8(&collected).map_err(|_| uri_error())?;
                    if expected == 1 && keep.contains(decoded) {
                        output.extend_from_slice(&bytes[start..index]);
                    } else {
                        output.extend_from_slice(decoded.as_bytes());
                    }
                }
                String::from_utf8(output)
                    .map(Value::String)
                    .map_err(|_| uri_error())
            }
            Native::Escape => {
                let text = self.coerce_text(&arg(0))?;
                let mut output = String::new();
                for unit in text.encode_utf16() {
                    let ch = char::from_u32(u32::from(unit)).unwrap_or('\u{fffd}');
                    if ch.is_ascii_alphanumeric() || "@*_+-./".contains(ch) {
                        output.push(ch);
                    } else if unit < 256 {
                        output.push_str(&format!("%{unit:02X}"));
                    } else {
                        output.push_str(&format!("%u{unit:04X}"));
                    }
                }
                Ok(Value::String(output))
            }
            Native::Unescape => {
                let text = utf16(&self.coerce_text(&arg(0))?);
                let mut output = Vec::new();
                let mut index = 0;
                while index < text.len() {
                    if text[index] == u16::from(b'%') {
                        let hex = |from: usize, count: usize| -> Option<u16> {
                            let slice = text.get(from..from + count)?;
                            let digits: String = slice
                                .iter()
                                .map(|u| char::from_u32(u32::from(*u)).unwrap_or('g'))
                                .collect();
                            u16::from_str_radix(&digits, 16)
                                .ok()
                                .filter(|_| digits.chars().all(|c| c.is_ascii_hexdigit()))
                        };
                        if text.get(index + 1) == Some(&u16::from(b'u')) {
                            if let Some(value) = hex(index + 2, 4) {
                                output.push(value);
                                index += 6;
                                continue;
                            }
                        } else if let Some(value) = hex(index + 1, 2) {
                            output.push(value);
                            index += 3;
                            continue;
                        }
                    }
                    output.push(text[index]);
                    index += 1;
                }
                Ok(Value::String(from_utf16(&output)))
            }
            // ---- Math ----
            Native::MathMax | Native::MathHypot => {
                let mut numbers = Vec::with_capacity(args.len());
                for value in args {
                    numbers.push(self.coerce_number(value)?);
                }
                Ok(Value::Number(if native == Native::MathMax {
                    let mut best = f64::NEG_INFINITY;
                    for number in numbers {
                        if number.is_nan() {
                            best = f64::NAN;
                            break;
                        }
                        if number > best
                            || (number == 0.0 && best == 0.0 && !number.is_sign_negative())
                        {
                            best = number;
                        }
                    }
                    best
                } else if numbers.iter().any(|n| n.is_infinite()) {
                    f64::INFINITY
                } else if numbers.iter().any(|n| n.is_nan()) {
                    f64::NAN
                } else {
                    numbers.iter().map(|n| n * n).sum::<f64>().sqrt()
                }))
            }
            Native::MathPow => {
                let base = number_arg(self, 0)?;
                let exponent = number_arg(self, 1)?;
                Ok(Value::Number(js_pow(base, exponent)))
            }
            Native::MathAtan2 => {
                let y = number_arg(self, 0)?;
                let x = number_arg(self, 1)?;
                Ok(Value::Number(y.atan2(x)))
            }
            Native::MathImul => {
                let a = to_int32(number_arg(self, 0)?);
                let b = to_int32(number_arg(self, 1)?);
                Ok(Value::Number(f64::from(a.wrapping_mul(b))))
            }
            Native::MathFround => Ok(Value::Number(f64::from(number_arg(self, 0)? as f32))),
            Native::MathAbs
            | Native::MathCeil
            | Native::MathRound
            | Native::MathTrunc
            | Native::MathSign
            | Native::MathSqrt
            | Native::MathCbrt
            | Native::MathExp
            | Native::MathExpm1
            | Native::MathLog2
            | Native::MathLog10
            | Native::MathLog1p
            | Native::MathSin
            | Native::MathCos
            | Native::MathTan
            | Native::MathAsin
            | Native::MathAcos
            | Native::MathAtan
            | Native::MathSinh
            | Native::MathCosh
            | Native::MathTanh
            | Native::MathAsinh
            | Native::MathAcosh
            | Native::MathAtanh => {
                let x = number_arg(self, 0)?;
                Ok(Value::Number(match native {
                    Native::MathAbs => x.abs(),
                    Native::MathCeil => x.ceil(),
                    Native::MathRound => {
                        if !x.is_finite() || x.fract() == 0.0 {
                            x
                        } else if (-0.5..0.0).contains(&x) {
                            -0.0
                        } else {
                            (x + 0.5).floor()
                        }
                    }
                    Native::MathTrunc => x.trunc(),
                    Native::MathSign => {
                        if x.is_nan() || x == 0.0 {
                            x
                        } else {
                            x.signum()
                        }
                    }
                    Native::MathSqrt => x.sqrt(),
                    Native::MathCbrt => x.cbrt(),
                    Native::MathExp => x.exp(),
                    Native::MathExpm1 => x.exp_m1(),
                    Native::MathLog2 => x.log2(),
                    Native::MathLog10 => x.log10(),
                    Native::MathLog1p => x.ln_1p(),
                    Native::MathSin => x.sin(),
                    Native::MathCos => x.cos(),
                    Native::MathTan => x.tan(),
                    Native::MathAsin => x.asin(),
                    Native::MathAcos => x.acos(),
                    Native::MathAtan => x.atan(),
                    Native::MathSinh => x.sinh(),
                    Native::MathCosh => x.cosh(),
                    Native::MathTanh => x.tanh(),
                    Native::MathAsinh => x.asinh(),
                    Native::MathAcosh => x.acosh(),
                    _ => x.atanh(),
                }))
            }
            other => Err(Error::type_error(format_args!(
                "{other:?} is not implemented"
            ))),
        }
    }

    fn this_text(&mut self, this: &Value) -> Result<String, Error> {
        match this {
            Value::Null | Value::Undefined => Err(Error::type_error(
                "String.prototype method called on null or undefined",
            )),
            other => self.coerce_text(other),
        }
    }

    fn this_number(&mut self, this: &Value) -> Result<f64, Error> {
        match this {
            Value::Number(number) => Ok(*number),
            Value::Object(id) => match &self.realm.objects[self.realm.check_object(*id)?].kind {
                ObjectKind::Primitive(Value::Number(number)) => Ok(*number),
                _ => Err(Error::type_error("Number method requires a number")),
            },
            _ => Err(Error::type_error("Number method requires a number")),
        }
    }

    fn is_regex(&self, value: &Value) -> Result<bool, Error> {
        Ok(match value {
            Value::Object(id) => matches!(
                self.realm.objects[self.realm.check_object(*id)?].kind,
                ObjectKind::Regex { .. }
            ),
            _ => false,
        })
    }

    fn string_replace(
        &mut self,
        this: Value,
        pattern: Value,
        replacement: Value,
        all: bool,
    ) -> Result<Value, Error> {
        if matches!(this, Value::Undefined | Value::Null) {
            return Err(Error::type_error(
                "String.prototype method called on null or undefined",
            ));
        }
        if !matches!(pattern, Value::Undefined | Value::Null) {
            if all && self.is_regexp(&pattern)? {
                let flags = self.get_property(&pattern, "flags")?;
                if matches!(flags, Value::Undefined | Value::Null) {
                    return Err(Error::type_error("flags is null or undefined"));
                }
                if !self.coerce_text(&flags)?.contains('g') {
                    return Err(Error::type_error(
                        "replaceAll must be called with a global RegExp",
                    ));
                }
            }
            let key = Value::Symbol(6, Some("Symbol.replace".into()));
            let replacer = self.get_key(&pattern, &key)?;
            if !matches!(replacer, Value::Undefined | Value::Null) {
                if !self.is_callable(&replacer) {
                    return Err(Error::type_error("Symbol.replace is not a function"));
                }
                return self.invoke(replacer, pattern, &[this, replacement]);
            }
        }
        let text = self.this_text(&this)?;
        let needle = self.coerce_text(&pattern)?;
        let callable = self.is_callable(&replacement);
        let template = if callable {
            String::new()
        } else {
            self.coerce_text(&replacement)?
        };
        let mut output = String::new();
        let mut last = 0;
        let mut search_from = 0;
        let mut found_any = false;
        loop {
            let position = if search_from > text.len() {
                None
            } else {
                text[search_from..].find(&needle).map(|p| p + search_from)
            };
            let Some(position) = position else { break };
            found_any = true;
            output.push_str(&text[last..position]);
            let matched = &text[position..position + needle.len()];
            if callable {
                let utf16_position = text[..position].encode_utf16().count();
                let result = self.invoke(
                    replacement.clone(),
                    Value::Undefined,
                    &[
                        Value::String(matched.to_owned()),
                        Value::Number(utf16_position as f64),
                        Value::String(text.clone()),
                    ],
                )?;
                output.push_str(&self.coerce_text(&result)?);
            } else {
                output.push_str(&expand_template(&template, matched, &text, position, &[]));
            }
            if output.len() > MAX_STRING_BYTES {
                return Err(Error::limit("string size"));
            }
            last = position + needle.len();
            search_from = if needle.is_empty() {
                match text[position..].chars().next() {
                    Some(ch) => {
                        output.push_str(&text[position..position + ch.len_utf8()]);
                        last = position + ch.len_utf8();
                        position + ch.len_utf8()
                    }
                    None => text.len() + 1,
                }
            } else {
                last
            };
            if !all {
                break;
            }
        }
        if !found_any {
            return Ok(Value::String(text));
        }
        if last <= text.len() {
            output.push_str(&text[last..]);
        }
        Ok(Value::String(output))
    }

    // ---- Array ----

    fn array_elements(&mut self, this: &Value) -> Result<Vec<Option<Value>>, Error> {
        let length = self.length_of(this)?;
        if length as usize > MAX_PROPERTIES {
            return Err(Error::limit("array length"));
        }
        let mut items = Vec::with_capacity(length as usize);
        for index in 0..length {
            self.step()?;
            items.push(if self.has_index(this, index)? {
                Some(self.get_index(this, index)?)
            } else {
                None
            });
        }
        Ok(items)
    }

    fn write_elements(
        &mut self,
        this: &Value,
        items: Vec<Option<Value>>,
        old_length: u64,
    ) -> Result<(), Error> {
        let new_length = items.len() as u64;
        for (index, item) in items.into_iter().enumerate() {
            match item {
                Some(value) => self.set_index(this, index as u64, value)?,
                None => {
                    self.delete_property(this, &index.to_string())?;
                }
            }
        }
        for index in new_length..old_length {
            self.delete_property(this, &index.to_string())?;
        }
        self.set_property(this, "length", Value::Number(new_length as f64))
    }

    fn require_coercible(&self, this: &Value) -> Result<(), Error> {
        if matches!(this, Value::Null | Value::Undefined) {
            Err(Error::type_error(
                "Array.prototype method called on null or undefined",
            ))
        } else {
            Ok(())
        }
    }

    fn is_array_value(&self, value: &Value) -> bool {
        matches!(value, Value::Object(id) if matches!(
            self.realm.objects.get(id.index).map(|object| &object.kind),
            Some(ObjectKind::Array { .. })
        ))
    }

    /// The constructor `ArraySpeciesCreate` would use for the result of an Array method called
    /// on `original`, or `None` when the result is a plain Array.
    fn array_species_constructor(&mut self, original: &Value) -> Result<Option<Value>, Error> {
        if !self.is_array_value(original) {
            return Ok(None);
        }
        let mut constructor = self.get_property(original, "constructor")?;
        if matches!(constructor, Value::Object(_)) {
            let species = Value::Symbol(8, Some("Symbol.species".into()));
            constructor = self.get_key(&constructor, &species)?;
            if constructor == Value::Null {
                constructor = Value::Undefined;
            }
        }
        if constructor == Value::Undefined || constructor == self.realm.builtin(Builtin::Array) {
            return Ok(None);
        }
        if !self.is_constructor(&constructor) {
            return Err(Error::type_error(
                "object.constructor[Symbol.species] is not a constructor",
            ));
        }
        Ok(Some(constructor))
    }

    /// Builds an Array method's result: a plain Array, or an instance of the species
    /// constructor created with `length` whose elements are defined one by one.
    fn species_result(
        &mut self,
        species: Option<Value>,
        length: usize,
        items: Vec<Option<Value>>,
    ) -> Result<Value, Error> {
        let result = match species {
            Some(constructor) => self.construct(constructor, &[Value::Number(length as f64)])?,
            None => self.new_array(Vec::new())?,
        };
        if !matches!(result, Value::Object(_)) {
            return Err(Error::type_error(
                "species constructor did not return an object",
            ));
        }
        let count = items.len();
        for (index, item) in items.into_iter().enumerate() {
            if let Some(value) = item {
                self.step()?;
                self.define_data(&result, &Value::String(index.to_string()), value, true)?;
            }
        }
        self.set_property(&result, "length", Value::Number(count as f64))?;
        Ok(result)
    }

    fn array_native_callback(&mut self, args: &[Value]) -> Result<Value, Error> {
        let callback = args.first().cloned().unwrap_or(Value::Undefined);
        if !self.is_callable(&callback) {
            return Err(Error::type_error("array callback is not callable"));
        }
        Ok(callback)
    }

    fn call_array_native(
        &mut self,
        native: Native,
        this: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(Value::Undefined);
        if native != Native::ArrayOf && native != Native::ArrayFrom {
            self.require_coercible(&this)?;
        }
        match native {
            Native::ArrayOf => self.new_array(args.to_vec()),
            Native::ArrayFrom => {
                let source = arg(0);
                let mapper = arg(1);
                if mapper != Value::Undefined && !self.is_callable(&mapper) {
                    return Err(Error::type_error("Array.from mapper is not callable"));
                }
                let items = match &source {
                    Value::Undefined | Value::Null => {
                        return Err(Error::type_error(
                            "Array.from requires an array-like or iterable",
                        ))
                    }
                    Value::String(_) | Value::Float32Array(_) => {
                        self.spread_values(source.clone())?
                    }
                    Value::Object(_) | Value::HostObject(_) => {
                        match self.spread_values(source.clone()) {
                            Ok(values) => values,
                            Err(_) => self.list_from_array_like(&source)?,
                        }
                    }
                    _ => Vec::new(),
                };
                let mut mapped = Vec::with_capacity(items.len());
                for (index, item) in items.into_iter().enumerate() {
                    mapped.push(if mapper == Value::Undefined {
                        item
                    } else {
                        self.invoke(mapper.clone(), arg(2), &[item, Value::Number(index as f64)])?
                    });
                }
                self.new_array(mapped)
            }
            Native::ArrayPush => {
                let length = self.length_of(&this)?;
                if length as usize + args.len() > MAX_PROPERTIES * 4 {
                    return Err(Error::limit("array length"));
                }
                for (offset, value) in args.iter().enumerate() {
                    self.set_index(&this, length + offset as u64, value.clone())?;
                }
                let new_length = Value::Number((length + args.len() as u64) as f64);
                self.set_property(&this, "length", new_length.clone())?;
                Ok(new_length)
            }
            Native::ArrayPop => {
                let length = self.length_of(&this)?;
                if length == 0 {
                    self.set_property(&this, "length", Value::Number(0.0))?;
                    return Ok(Value::Undefined);
                }
                let last = self.get_index(&this, length - 1)?;
                self.delete_property(&this, &(length - 1).to_string())?;
                self.set_property(&this, "length", Value::Number((length - 1) as f64))?;
                Ok(last)
            }
            Native::ArrayJoin | Native::ArrayToString => {
                if native == Native::ArrayToString && !matches!(this, Value::Object(_)) {
                    return Ok(Value::String("[object Object]".into()));
                }
                let separator = if native == Native::ArrayJoin && arg(0) != Value::Undefined {
                    self.coerce_text(&arg(0))?
                } else {
                    ",".to_owned()
                };
                let length = self.length_of(&this)?;
                if length as usize > MAX_PROPERTIES * 4 {
                    return Err(Error::limit("array length"));
                }
                let mut output = String::new();
                for index in 0..length {
                    self.step()?;
                    if index > 0 {
                        output.push_str(&separator);
                    }
                    let item = self.get_index(&this, index)?;
                    if !matches!(item, Value::Undefined | Value::Null) {
                        output.push_str(&self.coerce_text(&item)?);
                    }
                    if output.len() > MAX_STRING_BYTES {
                        return Err(Error::limit("string size"));
                    }
                }
                Ok(Value::String(output))
            }
            Native::ArraySlice => {
                let length = self.length_of(&this)? as f64;
                let start = self.relative_index(args.first(), length, 0.0)?;
                let end = self.relative_index(args.get(1), length, length)?;
                let species = self.array_species_constructor(&this)?;
                let mut items = Vec::new();
                let mut index = start;
                while index < end {
                    self.step()?;
                    items.push(if self.has_index(&this, index as u64)? {
                        Some(self.get_index(&this, index as u64)?)
                    } else {
                        None
                    });
                    index += 1.0;
                }
                let count = items.len();
                self.species_result(species, count, items)
            }
            Native::ArraySplice => {
                let species = self.array_species_constructor(&this)?;
                let old_length = self.length_of(&this)?;
                let mut items = self.array_elements(&this)?;
                let length = items.len() as f64;
                let start = self.relative_index(args.first(), length, 0.0)? as usize;
                let delete = match args.len() {
                    0 => 0,
                    1 => items.len() - start,
                    _ => self
                        .coerce_integer(&args[1])?
                        .clamp(0.0, length - start as f64) as usize,
                };
                let inserted: Vec<Option<Value>> = args.iter().skip(2).cloned().map(Some).collect();
                let removed: Vec<Value> = items
                    .splice(start..start + delete, inserted)
                    .map(|item| item.unwrap_or(Value::Undefined))
                    .collect();
                self.write_elements(&this, items, old_length)?;
                if species.is_none() {
                    return self.new_array(removed);
                }
                let count = removed.len();
                self.species_result(species, count, removed.into_iter().map(Some).collect())
            }
            Native::ArrayShift => {
                let old_length = self.length_of(&this)?;
                let mut items = self.array_elements(&this)?;
                if items.is_empty() {
                    self.set_property(&this, "length", Value::Number(0.0))?;
                    return Ok(Value::Undefined);
                }
                let first = items.remove(0).unwrap_or(Value::Undefined);
                self.write_elements(&this, items, old_length)?;
                Ok(first)
            }
            Native::ArrayUnshift => {
                let old_length = self.length_of(&this)?;
                let mut items = self.array_elements(&this)?;
                for (offset, value) in args.iter().enumerate() {
                    items.insert(offset, Some(value.clone()));
                }
                let new_length = items.len();
                self.write_elements(&this, items, old_length)?;
                Ok(Value::Number(new_length as f64))
            }
            Native::ArrayReverse => {
                let old_length = self.length_of(&this)?;
                let mut items = self.array_elements(&this)?;
                items.reverse();
                self.write_elements(&this, items, old_length)?;
                Ok(this)
            }
            Native::ArrayFill => {
                let length = self.length_of(&this)? as f64;
                let start = self.relative_index(args.get(1), length, 0.0)?;
                let end = self.relative_index(args.get(2), length, length)?;
                let mut index = start;
                while index < end {
                    self.step()?;
                    self.set_index(&this, index as u64, arg(0))?;
                    index += 1.0;
                }
                Ok(this)
            }
            Native::ArrayCopyWithin => {
                let old_length = self.length_of(&this)?;
                let mut items = self.array_elements(&this)?;
                let length = items.len() as f64;
                let target = self.relative_index(args.first(), length, 0.0)? as usize;
                let start = self.relative_index(args.get(1), length, 0.0)? as usize;
                let end = self.relative_index(args.get(2), length, length)? as usize;
                let snapshot: Vec<_> = items[start.min(end)..end].to_vec();
                for (offset, item) in snapshot.into_iter().enumerate() {
                    if target + offset < items.len() {
                        items[target + offset] = item;
                    }
                }
                self.write_elements(&this, items, old_length)?;
                Ok(this)
            }
            Native::ArrayIndexOf | Native::ArrayLastIndexOf | Native::ArrayIncludes => {
                let length = self.length_of(&this)?;
                let target = arg(0);
                if native == Native::ArrayLastIndexOf {
                    let from = if args.len() > 1 {
                        let relative = self.coerce_integer(&args[1])?;
                        if relative < 0.0 {
                            length as f64 + relative
                        } else {
                            relative.min(length as f64 - 1.0)
                        }
                    } else {
                        length as f64 - 1.0
                    };
                    let mut index = from;
                    while index >= 0.0 {
                        self.step()?;
                        if self.has_index(&this, index as u64)?
                            && strict_equal(&self.get_index(&this, index as u64)?, &target)
                        {
                            return Ok(Value::Number(index));
                        }
                        index -= 1.0;
                    }
                    return Ok(Value::Number(-1.0));
                }
                let start = self.relative_index(args.get(1), length as f64, 0.0)?;
                let mut index = start;
                while index < length as f64 {
                    self.step()?;
                    let present = self.has_index(&this, index as u64)?;
                    if native == Native::ArrayIncludes {
                        let item = self.get_index(&this, index as u64)?;
                        if super::stdlib::same_value_zero(&item, &target) {
                            return Ok(Value::Bool(true));
                        }
                    } else if present
                        && strict_equal(&self.get_index(&this, index as u64)?, &target)
                    {
                        return Ok(Value::Number(index));
                    }
                    index += 1.0;
                }
                Ok(if native == Native::ArrayIncludes {
                    Value::Bool(false)
                } else {
                    Value::Number(-1.0)
                })
            }
            Native::ArrayAt => {
                let length = self.length_of(&this)? as f64;
                let relative = self.coerce_integer(&arg(0))?;
                let index = if relative < 0.0 {
                    length + relative
                } else {
                    relative
                };
                if index < 0.0 || index >= length {
                    Ok(Value::Undefined)
                } else {
                    self.get_index(&this, index as u64)
                }
            }
            Native::ArrayConcat => {
                let species = self.array_species_constructor(&this)?;
                let mut items = Vec::new();
                let mut sources = vec![this.clone()];
                sources.extend(args.iter().cloned());
                for source in sources {
                    if self.is_array_value(&source) {
                        let length = self.length_of(&source)?;
                        if items.len() + length as usize > MAX_PROPERTIES {
                            return Err(Error::limit("array length"));
                        }
                        for index in 0..length {
                            self.step()?;
                            items.push(if self.has_index(&source, index)? {
                                Some(self.get_index(&source, index)?)
                            } else {
                                None
                            });
                        }
                    } else {
                        items.push(Some(source));
                    }
                }
                self.species_result(species, 0, items)
            }
            Native::ArrayFlat | Native::ArrayFlatMap => {
                let (depth, mapper) = if native == Native::ArrayFlatMap {
                    (1.0, Some(self.array_native_callback(args)?))
                } else if arg(0) == Value::Undefined {
                    (1.0, None)
                } else {
                    (self.coerce_integer(&arg(0))?, None)
                };
                let species = self.array_species_constructor(&this)?;
                let mut output = Vec::new();
                self.flatten_into(&this, depth, &mapper, arg(1), &mut output)?;
                if species.is_none() {
                    return self.new_array(output);
                }
                self.species_result(species, 0, output.into_iter().map(Some).collect())
            }
            Native::ArraySort => {
                let comparator = arg(0);
                if comparator != Value::Undefined && !self.is_callable(&comparator) {
                    return Err(Error::type_error("comparator must be a function"));
                }
                let old_length = self.length_of(&this)?;
                let items = self.array_elements(&this)?;
                let holes = items.iter().filter(|item| item.is_none()).count();
                let mut values: Vec<Value> = items.into_iter().flatten().collect();
                let undefined = values.iter().filter(|v| **v == Value::Undefined).count();
                values.retain(|v| *v != Value::Undefined);
                let sorted = self.merge_sort(values, &comparator)?;
                let mut result: Vec<Option<Value>> = sorted.into_iter().map(Some).collect();
                result.extend(std::iter::repeat_n(Some(Value::Undefined), undefined));
                result.extend(std::iter::repeat_n(None, holes));
                self.write_elements(&this, result, old_length)?;
                Ok(this)
            }
            Native::ArrayReduce | Native::ArrayReduceRight => {
                let callback = self.array_native_callback(args)?;
                let length = self.length_of(&this)?;
                let right = native == Native::ArrayReduceRight;
                let indices: Vec<u64> = if right {
                    (0..length).rev().collect()
                } else {
                    (0..length).collect()
                };
                let mut iterator = indices.into_iter();
                let mut accumulator = if args.len() > 1 {
                    args[1].clone()
                } else {
                    loop {
                        match iterator.next() {
                            Some(index) if self.has_index(&this, index)? => {
                                break self.get_index(&this, index)?
                            }
                            Some(_) => {}
                            None => {
                                return Err(Error::type_error(
                                    "reduce of empty array with no initial value",
                                ))
                            }
                        }
                    }
                };
                for index in iterator {
                    self.step()?;
                    if self.has_index(&this, index)? {
                        let item = self.get_index(&this, index)?;
                        accumulator = self.invoke(
                            callback.clone(),
                            Value::Undefined,
                            &[accumulator, item, Value::Number(index as f64), this.clone()],
                        )?;
                    }
                }
                Ok(accumulator)
            }
            Native::ArrayForEach
            | Native::ArrayMap
            | Native::ArrayFilter
            | Native::ArraySome
            | Native::ArrayEvery
            | Native::ArrayFind
            | Native::ArrayFindIndex
            | Native::ArrayFindLast
            | Native::ArrayFindLastIndex => {
                let callback = self.array_native_callback(args)?;
                let this_arg = arg(1);
                let length = self.length_of(&this)?;
                if length as usize > MAX_PROPERTIES * 4 {
                    return Err(Error::limit("array length"));
                }
                let species = if matches!(native, Native::ArrayMap | Native::ArrayFilter) {
                    self.array_species_constructor(&this)?
                } else {
                    None
                };
                let find = matches!(
                    native,
                    Native::ArrayFind
                        | Native::ArrayFindIndex
                        | Native::ArrayFindLast
                        | Native::ArrayFindLastIndex
                );
                let backwards =
                    matches!(native, Native::ArrayFindLast | Native::ArrayFindLastIndex);
                let mut mapped = vec![
                    None;
                    if native == Native::ArrayMap {
                        length as usize
                    } else {
                        0
                    }
                ];
                let mut filtered = Vec::new();
                for step in 0..length {
                    self.step()?;
                    let index = if backwards { length - 1 - step } else { step };
                    if !find && !self.has_index(&this, index)? {
                        continue;
                    }
                    let item = self.get_index(&this, index)?;
                    let result = self.invoke(
                        callback.clone(),
                        this_arg.clone(),
                        &[item.clone(), Value::Number(index as f64), this.clone()],
                    )?;
                    match native {
                        Native::ArrayMap => mapped[index as usize] = Some(result),
                        Native::ArrayFilter if result.is_truthy() => filtered.push(item),
                        Native::ArraySome if result.is_truthy() => return Ok(Value::Bool(true)),
                        Native::ArrayEvery if !result.is_truthy() => return Ok(Value::Bool(false)),
                        Native::ArrayFind | Native::ArrayFindLast if result.is_truthy() => {
                            return Ok(item)
                        }
                        Native::ArrayFindIndex | Native::ArrayFindLastIndex
                            if result.is_truthy() =>
                        {
                            return Ok(Value::Number(index as f64))
                        }
                        _ => {}
                    }
                }
                Ok(match native {
                    Native::ArrayMap => self.species_result(species, length as usize, mapped)?,
                    Native::ArrayFilter if species.is_some() => {
                        self.species_result(species, 0, filtered.into_iter().map(Some).collect())?
                    }
                    Native::ArrayFilter => self.new_array(filtered)?,
                    Native::ArraySome => Value::Bool(false),
                    Native::ArrayEvery => Value::Bool(true),
                    Native::ArrayFindIndex | Native::ArrayFindLastIndex => Value::Number(-1.0),
                    _ => Value::Undefined,
                })
            }
            other => Err(Error::type_error(format_args!(
                "{other:?} is not implemented"
            ))),
        }
    }

    fn flatten_into(
        &mut self,
        source: &Value,
        depth: f64,
        mapper: &Option<Value>,
        this_arg: Value,
        output: &mut Vec<Value>,
    ) -> Result<(), Error> {
        let length = self.length_of(source)?;
        for index in 0..length {
            self.step()?;
            if !self.has_index(source, index)? {
                continue;
            }
            let mut item = self.get_index(source, index)?;
            if let Some(mapper) = mapper {
                item = self.invoke(
                    mapper.clone(),
                    this_arg.clone(),
                    &[item, Value::Number(index as f64), source.clone()],
                )?;
            }
            if depth > 0.0 && self.is_array_value(&item) {
                self.flatten_into(&item, depth - 1.0, &None, Value::Undefined, output)?;
            } else {
                if output.len() >= MAX_PROPERTIES {
                    return Err(Error::limit("array length"));
                }
                output.push(item);
            }
        }
        Ok(())
    }

    fn merge_sort(
        &mut self,
        mut values: Vec<Value>,
        comparator: &Value,
    ) -> Result<Vec<Value>, Error> {
        if values.len() <= 1 {
            return Ok(values);
        }
        let right = values.split_off(values.len() / 2);
        let left = self.merge_sort(values, comparator)?;
        let right = self.merge_sort(right, comparator)?;
        let mut merged = Vec::with_capacity(left.len() + right.len());
        let mut left = left.into_iter().peekable();
        let mut right = right.into_iter().peekable();
        while let (Some(a), Some(b)) = (left.peek(), right.peek()) {
            self.step()?;
            let order = if *comparator == Value::Undefined {
                let a = self.coerce_text(a)?;
                let b = self.coerce_text(b)?;
                utf16_compare(&a, &b) as i32 as f64
            } else {
                let result = self.invoke(
                    comparator.clone(),
                    Value::Undefined,
                    &[a.clone(), b.clone()],
                )?;
                self.coerce_number(&result)?
            };
            if order > 0.0 {
                merged.extend(right.next());
            } else {
                merged.extend(left.next());
            }
        }
        merged.extend(left);
        merged.extend(right);
        Ok(merged)
    }
}

fn utf16_compare(left: &str, right: &str) -> std::cmp::Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

fn uri_error() -> Error {
    Error::runtime("URIError", "malformed URI sequence")
}

fn hex_pair(bytes: &[u8], index: usize) -> Option<u8> {
    let digits = bytes.get(index + 1..index + 3)?;
    let text = std::str::from_utf8(digits).ok()?;
    if !digits.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    u8::from_str_radix(text, 16).ok()
}

/// Rewrites Rust's `1.5e3` exponent form as JavaScript's `1.5e+3`.
fn js_exponent(text: &str) -> String {
    match text.split_once('e') {
        Some((mantissa, exponent)) if !exponent.starts_with('-') => {
            format!("{mantissa}e+{exponent}")
        }
        _ => text.to_owned(),
    }
}

fn to_int32(number: f64) -> i32 {
    to_uint32(number) as i32
}

fn parse_int(text: &str, radix: i32) -> f64 {
    let text = text.trim_start_matches(is_js_space);
    let (negative, mut rest) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let mut radix = radix;
    let mut strip_prefix = true;
    if radix != 0 {
        if !(2..=36).contains(&radix) {
            return f64::NAN;
        }
        if radix != 16 {
            strip_prefix = false;
        }
    } else {
        radix = 10;
    }
    if strip_prefix {
        if let Some(stripped) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
            rest = stripped;
            radix = 16;
        }
    }
    let digits: Vec<u32> = rest
        .chars()
        .map_while(|ch| ch.to_digit(36).filter(|digit| *digit < radix as u32))
        .collect();
    if digits.is_empty() {
        return f64::NAN;
    }
    let value = digits
        .iter()
        .fold(0.0, |acc, digit| acc * f64::from(radix) + f64::from(*digit));
    if negative {
        -value
    } else {
        value
    }
}

fn parse_float(text: &str) -> f64 {
    let text = text.trim_start_matches(is_js_space);
    let bytes = text.as_bytes();
    let mut index = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        index += 1;
    }
    if text[index..].starts_with("Infinity") {
        return if bytes.first() == Some(&b'-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    let digits_start = index;
    while bytes.get(index).is_some_and(u8::is_ascii_digit) {
        index += 1;
    }
    let mut seen_digits = index > digits_start;
    if bytes.get(index) == Some(&b'.') {
        let mut fraction = index + 1;
        while bytes.get(fraction).is_some_and(u8::is_ascii_digit) {
            fraction += 1;
        }
        if fraction > index + 1 || seen_digits {
            seen_digits |= fraction > index + 1;
            index = fraction;
        }
    }
    if !seen_digits {
        return f64::NAN;
    }
    if matches!(bytes.get(index), Some(b'e' | b'E')) {
        let mut exponent = index + 1;
        if matches!(bytes.get(exponent), Some(b'+' | b'-')) {
            exponent += 1;
        }
        let exponent_digits = exponent;
        while bytes.get(exponent).is_some_and(u8::is_ascii_digit) {
            exponent += 1;
        }
        if exponent > exponent_digits {
            index = exponent;
        }
    }
    text[..index].parse().unwrap_or(f64::NAN)
}

/// Expands `$&`, `$1`, `` $` ``, `$'` and `$$` in a replacement template.
fn expand_template(
    template: &str,
    matched: &str,
    subject: &str,
    position: usize,
    captures: &[Option<String>],
) -> String {
    if !template.contains('$') {
        return template.to_owned();
    }
    let mut output = String::new();
    let chars: Vec<char> = template.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] != '$' || index + 1 >= chars.len() {
            output.push(chars[index]);
            index += 1;
            continue;
        }
        match chars[index + 1] {
            '$' => {
                output.push('$');
                index += 2;
            }
            '&' => {
                output.push_str(matched);
                index += 2;
            }
            '`' => {
                output.push_str(&subject[..position]);
                index += 2;
            }
            '\'' => {
                output.push_str(&subject[(position + matched.len()).min(subject.len())..]);
                index += 2;
            }
            digit if digit.is_ascii_digit() => {
                let first = digit.to_digit(10).unwrap_or(0) as usize;
                let two = chars
                    .get(index + 2)
                    .and_then(|c| c.to_digit(10))
                    .map(|second| first * 10 + second as usize);
                match two {
                    Some(number) if (1..=captures.len()).contains(&number) => {
                        output.push_str(captures[number - 1].as_deref().unwrap_or(""));
                        index += 3;
                    }
                    _ if (1..=captures.len()).contains(&first) => {
                        output.push_str(captures[first - 1].as_deref().unwrap_or(""));
                        index += 2;
                    }
                    _ => {
                        output.push('$');
                        index += 1;
                    }
                }
            }
            _ => {
                output.push('$');
                index += 1;
            }
        }
    }
    output
}
