//! RegExp objects and the string methods that use them.

use super::*;
use crate::js::regex::{Failure as RegexFailure, Flags, Match, Regex};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const STEP_BUDGET: usize = 30_000_000;
const CACHE_LIMIT: usize = 256;
const MAX_LENGTH: f64 = 9007199254740991.0;

thread_local! {
    static CACHE: RefCell<HashMap<String, Rc<Regex>>> = RefCell::new(HashMap::new());
}

pub(super) fn compile(source: &str, flags: &str) -> Result<(Rc<Regex>, Flags), Error> {
    let Some(parsed) = Flags::parse(flags) else {
        return Err(Error::runtime(
            "SyntaxError",
            "invalid regular expression flags",
        ));
    };
    let key = format!("{flags}/{source}");
    if let Some(found) = CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        return Ok((found, parsed));
    }
    let regex = Regex::new(source, parsed).map_err(|detail| {
        Error::runtime(
            "SyntaxError",
            format_args!("invalid regular expression: {detail}"),
        )
    })?;
    let regex = Rc::new(regex);
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(key, regex.clone());
    });
    Ok((regex, parsed))
}

fn units_of(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn slice(units: &[u16], from: usize, to: usize) -> String {
    String::from_utf16_lossy(
        &units[from.min(units.len())..to.min(units.len()).max(from.min(units.len()))],
    )
}

fn advance(units: &[u16], index: usize, unicode: bool) -> usize {
    if unicode
        && index + 1 < units.len()
        && (0xD800..=0xDBFF).contains(&units[index])
        && (0xDC00..=0xDFFF).contains(&units[index + 1])
    {
        index + 2
    } else {
        index + 1
    }
}

fn escape_source(source: &str) -> String {
    if source.is_empty() {
        return "(?:)".into();
    }
    let mut output = String::new();
    let (mut escaped, mut in_class) = (false, false);
    for ch in source.chars() {
        if escaped {
            escaped = false;
            match ch {
                '\n' => output.push('n'),
                '\r' => output.push('r'),
                '\u{2028}' => output.push_str("u2028"),
                '\u{2029}' => output.push_str("u2029"),
                other => output.push(other),
            }
            continue;
        }
        match ch {
            '\\' => {
                escaped = true;
                output.push(ch);
            }
            '[' => {
                in_class = true;
                output.push(ch);
            }
            ']' => {
                in_class = false;
                output.push(ch);
            }
            '/' if !in_class => output.push_str("\\/"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\u{2028}' => output.push_str("\\u2028"),
            '\u{2029}' => output.push_str("\\u2029"),
            other => output.push(other),
        }
    }
    output
}

/// One match of a replace or split, in the shape both the fast and generic paths share.
struct Hit {
    matched: String,
    position: usize,
    length: usize,
    captures: Vec<Option<String>>,
    named: Value,
}

impl Evaluator<'_> {
    pub(super) fn regexp_source(&self, source: &str) -> String {
        escape_source(source)
    }

    fn regex_id(&self, value: &Value) -> Result<Option<ObjectId>, Error> {
        Ok(match value {
            Value::Object(id) => matches!(
                self.realm.objects[self.realm.check_object(*id)?].kind,
                ObjectKind::Regex { .. }
            )
            .then_some(*id),
            _ => None,
        })
    }

    fn require_receiver(&self, value: &Value, what: &str) -> Result<(), Error> {
        if matches!(value, Value::Object(_)) {
            Ok(())
        } else {
            Err(Error::type_error(format_args!(
                "{what} requires an object receiver"
            )))
        }
    }

    fn coerce_length(&mut self, value: &Value) -> Result<usize, Error> {
        let number = self.coerce_integer(value)?;
        Ok(number.clamp(0.0, MAX_LENGTH) as usize)
    }

    fn symbol_method(
        &mut self,
        target: &Value,
        id: u64,
        name: &str,
    ) -> Result<Option<Value>, Error> {
        if matches!(target, Value::Undefined | Value::Null) {
            return Ok(None);
        }
        let method = self.get_key(target, &Value::Symbol(id, Some(format!("Symbol.{name}"))))?;
        match method {
            Value::Undefined | Value::Null => Ok(None),
            method if self.is_callable(&method) => Ok(Some(method)),
            _ => Err(Error::type_error(format_args!(
                "Symbol.{name} is not a function"
            ))),
        }
    }

    pub(super) fn is_regexp(&mut self, value: &Value) -> Result<bool, Error> {
        if !matches!(value, Value::Object(_)) {
            return Ok(false);
        }
        let matcher = self.get_key(value, &Value::Symbol(4, Some("Symbol.match".into())))?;
        if matcher != Value::Undefined {
            return Ok(matcher.is_truthy());
        }
        Ok(self.regex_id(value)?.is_some())
    }

    fn is_builtin_exec(&self, function: &Value) -> bool {
        match function {
            Value::Object(id) => self.realm.check_object(*id).is_ok_and(|index| {
                matches!(
                    self.realm.objects[index].kind,
                    ObjectKind::Native(Native::RegExpExec)
                )
            }),
            _ => false,
        }
    }

    /// True when `rx` is an ordinary RegExp whose `exec` is the built-in one.
    fn has_builtin_exec(&mut self, rx: &Value) -> Result<Option<ObjectId>, Error> {
        let Some(id) = self.regex_id(rx)? else {
            return Ok(None);
        };
        let exec = self.get_property(rx, "exec")?;
        Ok(self.is_builtin_exec(&exec).then_some(id))
    }

    pub(super) fn create_regexp(
        &mut self,
        pattern: &Value,
        flags: Option<&str>,
    ) -> Result<Value, Error> {
        let source = match pattern {
            Value::Undefined => String::new(),
            other => self.coerce_text(other)?,
        };
        self.new_regex(source, flags.unwrap_or("").to_owned())
    }

    fn regexp_parts(&mut self, id: ObjectId) -> Result<(Rc<Regex>, Flags), Error> {
        let (source, flags) = match &self.realm.objects[self.realm.check_object(id)?].kind {
            ObjectKind::Regex { source, flags } => (source.clone(), flags.clone()),
            _ => return Err(Error::type_error("receiver is not a RegExp")),
        };
        compile(&source, &flags)
    }

    /// Runs the matcher honouring and updating `lastIndex`.
    fn match_at_last_index(&mut self, id: ObjectId, units: &[u16]) -> Result<Option<Match>, Error> {
        let (regex, flags) = self.regexp_parts(id)?;
        let target = Value::Object(id);
        let stored = self.get_property(&target, "lastIndex")?;
        let last = self.coerce_length(&stored)?;
        let stateful = flags.global || flags.sticky;
        let start = if stateful { last } else { 0 };
        if start > units.len() {
            if stateful {
                self.set_property(&target, "lastIndex", Value::Number(0.0))?;
            }
            return Ok(None);
        }
        let mut budget = STEP_BUDGET;
        let found = regex
            .exec(units, start, flags.sticky, &mut budget)
            .map_err(|RegexFailure::Limit| Error::limit("regular expression"))?;
        match found {
            None => {
                if stateful {
                    self.set_property(&target, "lastIndex", Value::Number(0.0))?;
                }
                Ok(None)
            }
            Some(found) => {
                if stateful {
                    let end = found.groups[0].map_or(0, |(_, end)| end);
                    self.set_property(&target, "lastIndex", Value::Number(end as f64))?;
                }
                Ok(Some(found))
            }
        }
    }

    fn groups_object(
        &mut self,
        regex: &Regex,
        found: &Match,
        units: &[u16],
    ) -> Result<Value, Error> {
        if regex.names.is_empty() {
            return Ok(Value::Undefined);
        }
        let object = self.realm.new_object(ObjectKind::Ordinary)?;
        if let Value::Object(id) = &object {
            self.realm.objects[id.index].prototype = None;
        }
        for (name, index) in &regex.names {
            let value = match found.groups.get(*index).copied().flatten() {
                Some((from, to)) => Value::String(slice(units, from, to)),
                None => Value::Undefined,
            };
            self.set_property(&object, name, value)?;
        }
        Ok(object)
    }

    fn match_array(
        &mut self,
        id: ObjectId,
        text: &str,
        units: &[u16],
        found: &Match,
    ) -> Result<Value, Error> {
        let (regex, flags) = self.regexp_parts(id)?;
        let items = found
            .groups
            .iter()
            .map(|group| match group {
                Some((from, to)) => Value::String(slice(units, *from, *to)),
                None => Value::Undefined,
            })
            .collect();
        let array = self.new_array(items)?;
        let start = found.groups[0].map_or(0, |(from, _)| from);
        self.set_property(&array, "index", Value::Number(start as f64))?;
        self.set_property(&array, "input", Value::String(text.to_owned()))?;
        let groups = self.groups_object(&regex, found, units)?;
        self.set_property(&array, "groups", groups)?;
        if flags.has_indices {
            let pairs = found
                .groups
                .iter()
                .map(|group| match group {
                    Some((from, to)) => {
                        self.new_array(vec![Value::Number(*from as f64), Value::Number(*to as f64)])
                    }
                    None => Ok(Value::Undefined),
                })
                .collect::<Result<Vec<_>, _>>()?;
            let indices = self.new_array(pairs)?;
            let index_groups = if regex.names.is_empty() {
                Value::Undefined
            } else {
                let object = self.realm.new_object(ObjectKind::Ordinary)?;
                if let Value::Object(object_id) = &object {
                    self.realm.objects[object_id.index].prototype = None;
                }
                for (name, index) in &regex.names {
                    let value = match found.groups.get(*index).copied().flatten() {
                        Some((from, to)) => self.new_array(vec![
                            Value::Number(from as f64),
                            Value::Number(to as f64),
                        ])?,
                        None => Value::Undefined,
                    };
                    self.set_property(&object, name, value)?;
                }
                object
            };
            self.set_property(&indices, "groups", index_groups)?;
            self.set_property(&array, "indices", indices)?;
        }
        Ok(array)
    }

    fn builtin_exec(&mut self, target: &Value, text: &str, units: &[u16]) -> Result<Value, Error> {
        let Some(id) = self.regex_id(target)? else {
            return Err(Error::type_error(
                "RegExp.prototype.exec requires a RegExp receiver",
            ));
        };
        match self.match_at_last_index(id, units)? {
            None => Ok(Value::Null),
            Some(found) => self.match_array(id, text, units, &found),
        }
    }

    /// RegExpExec: honours a user-defined `exec`.
    fn regexp_exec(&mut self, rx: &Value, text: &str, units: &[u16]) -> Result<Value, Error> {
        let exec = self.get_property(rx, "exec")?;
        if self.is_callable(&exec) && !self.is_builtin_exec(&exec) {
            let result = self.invoke(exec, rx.clone(), &[Value::String(text.to_owned())])?;
            if !matches!(result, Value::Object(_) | Value::Null) {
                return Err(Error::type_error("exec result must be an object or null"));
            }
            return Ok(result);
        }
        self.builtin_exec(rx, text, units)
    }

    fn flags_of(&mut self, rx: &Value) -> Result<String, Error> {
        let flags = self.get_property(rx, "flags")?;
        self.coerce_text(&flags)
    }

    fn advance_last_index(
        &mut self,
        rx: &Value,
        units: &[u16],
        unicode: bool,
    ) -> Result<(), Error> {
        let stored = self.get_property(rx, "lastIndex")?;
        let index = self.coerce_length(&stored)?;
        self.set_property(
            rx,
            "lastIndex",
            Value::Number(advance(units, index, unicode) as f64),
        )
    }

    pub(super) fn call_regexp_native(
        &mut self,
        native: Native,
        this: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(Value::Undefined);
        match native {
            Native::RegExpExec => {
                let text = self.coerce_text(&arg(0))?;
                let units = units_of(&text);
                self.builtin_exec(&this, &text, &units)
            }
            Native::RegExpTest => {
                self.require_receiver(&this, "RegExp.prototype.test")?;
                let text = self.coerce_text(&arg(0))?;
                let units = units_of(&text);
                if let Some(id) = self.has_builtin_exec(&this)? {
                    return Ok(Value::Bool(self.match_at_last_index(id, &units)?.is_some()));
                }
                Ok(Value::Bool(
                    self.regexp_exec(&this, &text, &units)? != Value::Null,
                ))
            }
            Native::RegExpToString => {
                self.require_receiver(&this, "RegExp.prototype.toString")?;
                let source = self.get_property(&this, "source")?;
                let source = self.coerce_text(&source)?;
                let flags = self.flags_of(&this)?;
                Ok(Value::String(format!("/{source}/{flags}")))
            }
            Native::RegExpMatch => self.regexp_match(this, arg(0)),
            Native::RegExpMatchAll => self.regexp_match_all(this, arg(0)),
            Native::RegExpReplace => self.regexp_replace(this, arg(0), arg(1)),
            Native::RegExpSearch => self.regexp_search(this, arg(0)),
            Native::RegExpSplit => self.regexp_split(this, arg(0), arg(1)),
            Native::StringMatch | Native::StringMatchAll | Native::StringSearch => {
                if matches!(this, Value::Undefined | Value::Null) {
                    return Err(Error::type_error(
                        "String.prototype method called on null or undefined",
                    ));
                }
                let pattern = arg(0);
                let (id, name, flags): (u64, &str, Option<&str>) = match native {
                    Native::StringMatch => (4, "match", None),
                    Native::StringMatchAll => (5, "matchAll", Some("g")),
                    _ => (7, "search", None),
                };
                if !matches!(pattern, Value::Undefined | Value::Null) {
                    if native == Native::StringMatchAll && self.is_regexp(&pattern)? {
                        let flag_text = self.get_property(&pattern, "flags")?;
                        if matches!(flag_text, Value::Undefined | Value::Null) {
                            return Err(Error::type_error("flags is null or undefined"));
                        }
                        if !self.coerce_text(&flag_text)?.contains('g') {
                            return Err(Error::type_error("matchAll requires a global RegExp"));
                        }
                    }
                    if let Some(method) = self.symbol_method(&pattern, id, name)? {
                        return self.invoke(method, pattern, &[this]);
                    }
                }
                let text = self.coerce_text(&this)?;
                let regexp = self.create_regexp(&pattern, flags)?;
                let method =
                    self.get_key(&regexp, &Value::Symbol(id, Some(format!("Symbol.{name}"))))?;
                self.invoke(method, regexp, &[Value::String(text)])
            }
            _ => Err(Error::type_error("not a RegExp function")),
        }
    }

    fn regexp_match(&mut self, rx: Value, string: Value) -> Result<Value, Error> {
        self.require_receiver(&rx, "RegExp.prototype[Symbol.match]")?;
        let text = self.coerce_text(&string)?;
        let units = units_of(&text);
        let flags = self.flags_of(&rx)?;
        if !flags.contains('g') {
            return self.regexp_exec(&rx, &text, &units);
        }
        let unicode = flags.contains('u') || flags.contains('v');
        self.set_property(&rx, "lastIndex", Value::Number(0.0))?;
        let mut matches = Vec::new();
        if let Some(id) = self.has_builtin_exec(&rx)? {
            while let Some(found) = self.match_at_last_index(id, &units)? {
                self.step()?;
                let (from, to) = found.groups[0].unwrap_or((0, 0));
                if to == from {
                    self.advance_last_index(&rx, &units, unicode)?;
                }
                matches.push(Value::String(slice(&units, from, to)));
                if matches.len() > MAX_PROPERTIES {
                    return Err(Error::limit("array length"));
                }
            }
        } else {
            loop {
                self.step()?;
                let result = self.regexp_exec(&rx, &text, &units)?;
                if result == Value::Null {
                    break;
                }
                let first = self.get_property(&result, "0")?;
                let first = self.coerce_text(&first)?;
                if first.is_empty() {
                    self.advance_last_index(&rx, &units, unicode)?;
                }
                matches.push(Value::String(first));
                if matches.len() > MAX_PROPERTIES {
                    return Err(Error::limit("array length"));
                }
            }
        }
        if matches.is_empty() {
            return Ok(Value::Null);
        }
        self.new_array(matches)
    }

    fn regexp_match_all(&mut self, rx: Value, string: Value) -> Result<Value, Error> {
        self.require_receiver(&rx, "RegExp.prototype[Symbol.matchAll]")?;
        let text = self.coerce_text(&string)?;
        let units = units_of(&text);
        let flags = self.flags_of(&rx)?;
        let constructor = Value::Object(ObjectId {
            realm: self.realm.id,
            index: Builtin::RegExp as usize,
        });
        let matcher = self.construct(constructor, &[rx.clone(), Value::String(flags.clone())])?;
        let stored = self.get_property(&rx, "lastIndex")?;
        let last = self.coerce_length(&stored)?;
        self.set_property(&matcher, "lastIndex", Value::Number(last as f64))?;
        let global = flags.contains('g');
        let unicode = flags.contains('u') || flags.contains('v');
        let mut results = Vec::new();
        loop {
            self.step()?;
            let result = self.regexp_exec(&matcher, &text, &units)?;
            if result == Value::Null {
                break;
            }
            results.push(result.clone());
            if results.len() > MAX_PROPERTIES {
                return Err(Error::limit("array length"));
            }
            if !global {
                break;
            }
            let first = self.get_property(&result, "0")?;
            if self.coerce_text(&first)?.is_empty() {
                self.advance_last_index(&matcher, &units, unicode)?;
            }
        }
        let array = self.new_array(results)?;
        let values = self.get_property(&array, "values")?;
        self.invoke(values, array, &[])
    }

    fn regexp_search(&mut self, rx: Value, string: Value) -> Result<Value, Error> {
        self.require_receiver(&rx, "RegExp.prototype[Symbol.search]")?;
        let text = self.coerce_text(&string)?;
        let units = units_of(&text);
        let previous = self.get_property(&rx, "lastIndex")?;
        if !stdlib::same_value(&previous, &Value::Number(0.0)) {
            self.set_property(&rx, "lastIndex", Value::Number(0.0))?;
        }
        let result = self.regexp_exec(&rx, &text, &units)?;
        let current = self.get_property(&rx, "lastIndex")?;
        if !stdlib::same_value(&current, &previous) {
            self.set_property(&rx, "lastIndex", previous)?;
        }
        if result == Value::Null {
            return Ok(Value::Number(-1.0));
        }
        self.get_property(&result, "index")
    }

    fn collect_hits(
        &mut self,
        rx: &Value,
        text: &str,
        units: &[u16],
        global: bool,
        unicode: bool,
    ) -> Result<Vec<Hit>, Error> {
        let mut hits = Vec::new();
        if let Some(id) = self.has_builtin_exec(rx)? {
            let (regex, _) = self.regexp_parts(id)?;
            while let Some(found) = self.match_at_last_index(id, units)? {
                self.step()?;
                let (from, to) = found.groups[0].unwrap_or((0, 0));
                let captures = found.groups[1..]
                    .iter()
                    .map(|group| group.map(|(a, b)| slice(units, a, b)))
                    .collect();
                let named = self.groups_object(&regex, &found, units)?;
                hits.push(Hit {
                    matched: slice(units, from, to),
                    position: from,
                    length: to - from,
                    captures,
                    named,
                });
                if hits.len() > MAX_PROPERTIES {
                    return Err(Error::limit("array length"));
                }
                if !global {
                    break;
                }
                if to == from {
                    self.advance_last_index(rx, units, unicode)?;
                }
            }
            return Ok(hits);
        }
        loop {
            self.step()?;
            let result = self.regexp_exec(rx, text, units)?;
            if result == Value::Null {
                break;
            }
            let length = self.get_property(&result, "length")?;
            let length = self.coerce_length(&length)?;
            let first = self.get_property(&result, "0")?;
            let matched = self.coerce_text(&first)?;
            let index = self.get_property(&result, "index")?;
            let position = (self.coerce_integer(&index)?.max(0.0) as usize).min(units.len());
            let mut captures = Vec::new();
            for number in 1..length.min(MAX_PROPERTIES) {
                let capture = self.get_property(&result, &number.to_string())?;
                captures.push(match capture {
                    Value::Undefined => None,
                    other => Some(self.coerce_text(&other)?),
                });
            }
            let named = self.get_property(&result, "groups")?;
            hits.push(Hit {
                length: matched.encode_utf16().count(),
                matched: matched.clone(),
                position,
                captures,
                named,
            });
            if hits.len() > MAX_PROPERTIES {
                return Err(Error::limit("array length"));
            }
            if !global {
                break;
            }
            if matched.is_empty() {
                self.advance_last_index(rx, units, unicode)?;
            }
        }
        Ok(hits)
    }

    fn regexp_replace(
        &mut self,
        rx: Value,
        string: Value,
        replacement: Value,
    ) -> Result<Value, Error> {
        self.require_receiver(&rx, "RegExp.prototype[Symbol.replace]")?;
        let text = self.coerce_text(&string)?;
        let units = units_of(&text);
        let callable = self.is_callable(&replacement);
        let template = if callable {
            String::new()
        } else {
            self.coerce_text(&replacement)?
        };
        let flags = self.flags_of(&rx)?;
        let global = flags.contains('g');
        let unicode = flags.contains('u') || flags.contains('v');
        if global {
            self.set_property(&rx, "lastIndex", Value::Number(0.0))?;
        }
        let hits = self.collect_hits(&rx, &text, &units, global, unicode)?;
        let mut output = String::new();
        let mut next = 0usize;
        for hit in hits {
            self.step()?;
            let replaced = if callable {
                let mut call_args = vec![Value::String(hit.matched.clone())];
                call_args.extend(hit.captures.iter().map(|capture| match capture {
                    Some(text) => Value::String(text.clone()),
                    None => Value::Undefined,
                }));
                call_args.push(Value::Number(hit.position as f64));
                call_args.push(Value::String(text.clone()));
                if hit.named != Value::Undefined {
                    call_args.push(hit.named.clone());
                }
                let result = self.invoke(replacement.clone(), Value::Undefined, &call_args)?;
                self.coerce_text(&result)?
            } else {
                self.substitute(&template, &hit, &units)?
            };
            if hit.position >= next {
                output.push_str(&slice(&units, next, hit.position));
                output.push_str(&replaced);
                next = hit.position + hit.length;
                if output.len() > MAX_STRING_BYTES {
                    return Err(Error::limit("string size"));
                }
            }
        }
        if next < units.len() {
            output.push_str(&slice(&units, next, units.len()));
        }
        Ok(Value::String(output))
    }

    fn substitute(&mut self, template: &str, hit: &Hit, units: &[u16]) -> Result<String, Error> {
        if !template.contains('$') {
            return Ok(template.to_owned());
        }
        let named = if hit.named == Value::Undefined {
            None
        } else {
            Some(hit.named.clone())
        };
        let chars: Vec<char> = template.chars().collect();
        let mut output = String::new();
        let mut index = 0;
        let captures = &hit.captures;
        while index < chars.len() {
            let ch = chars[index];
            if ch != '$' || index + 1 >= chars.len() {
                output.push(ch);
                index += 1;
                continue;
            }
            match chars[index + 1] {
                '$' => {
                    output.push('$');
                    index += 2;
                }
                '&' => {
                    output.push_str(&hit.matched);
                    index += 2;
                }
                '`' => {
                    output.push_str(&slice(units, 0, hit.position));
                    index += 2;
                }
                '\'' => {
                    output.push_str(&slice(units, hit.position + hit.length, units.len()));
                    index += 2;
                }
                digit if digit.is_ascii_digit() => {
                    let first = digit.to_digit(10).unwrap_or(0) as usize;
                    let two = chars
                        .get(index + 2)
                        .and_then(|next| next.to_digit(10))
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
                '<' => match &named {
                    None => {
                        output.push('$');
                        index += 1;
                    }
                    Some(groups) => match chars[index + 2..].iter().position(|c| *c == '>') {
                        None => {
                            output.push('$');
                            index += 1;
                        }
                        Some(length) => {
                            let name: String =
                                chars[index + 2..index + 2 + length].iter().collect();
                            let value = self.get_property(groups, &name)?;
                            if value != Value::Undefined {
                                output.push_str(&self.coerce_text(&value)?);
                            }
                            index += 3 + length;
                        }
                    },
                },
                _ => {
                    output.push('$');
                    index += 1;
                }
            }
        }
        Ok(output)
    }

    fn regexp_split(&mut self, rx: Value, string: Value, limit: Value) -> Result<Value, Error> {
        self.require_receiver(&rx, "RegExp.prototype[Symbol.split]")?;
        let text = self.coerce_text(&string)?;
        let units = units_of(&text);
        let flags = self.flags_of(&rx)?;
        let unicode = flags.contains('u') || flags.contains('v');
        let limit = match limit {
            Value::Undefined => u32::MAX as usize,
            other => to_uint32(self.coerce_number(&other)?) as usize,
        };
        let mut pieces: Vec<Value> = Vec::new();
        if limit == 0 {
            return self.new_array(pieces);
        }
        let size = units.len();
        let builtin = self.has_builtin_exec(&rx)?;
        if let Some(id) = builtin {
            let (regex, parsed) = self.regexp_parts(id)?;
            let mut budget = STEP_BUDGET;
            let run = |start: usize, budget: &mut usize| -> Result<Option<Match>, Error> {
                regex
                    .exec(&units, start, false, budget)
                    .map_err(|RegexFailure::Limit| Error::limit("regular expression"))
            };
            let _ = parsed;
            if size == 0 {
                let whole = regex
                    .exec(&units, 0, true, &mut budget)
                    .map_err(|RegexFailure::Limit| Error::limit("regular expression"))?;
                if whole.is_some() {
                    return self.new_array(pieces);
                }
                return self.new_array(vec![Value::String(text)]);
            }
            let (mut p, mut q) = (0usize, 0usize);
            while q < size {
                self.step()?;
                let Some(found) = run(q, &mut budget)? else {
                    break;
                };
                let (start, end) = found.groups[0].unwrap_or((0, 0));
                if start >= size {
                    break;
                }
                let end = end.min(size);
                if end == p {
                    q = advance(&units, start.max(q), unicode);
                    continue;
                }
                pieces.push(Value::String(slice(&units, p, start)));
                if pieces.len() == limit {
                    return self.new_array(pieces);
                }
                p = end;
                for group in &found.groups[1..] {
                    pieces.push(match group {
                        Some((a, b)) => Value::String(slice(&units, *a, *b)),
                        None => Value::Undefined,
                    });
                    if pieces.len() == limit {
                        return self.new_array(pieces);
                    }
                }
                q = p;
            }
            pieces.push(Value::String(slice(&units, p, size)));
            return self.new_array(pieces);
        }
        let constructor = Value::Object(ObjectId {
            realm: self.realm.id,
            index: Builtin::RegExp as usize,
        });
        let new_flags = if flags.contains('y') {
            flags
        } else {
            format!("{flags}y")
        };
        let splitter = self.construct(constructor, &[rx.clone(), Value::String(new_flags)])?;
        if size == 0 {
            let result = self.regexp_exec(&splitter, &text, &units)?;
            if result != Value::Null {
                return self.new_array(pieces);
            }
            return self.new_array(vec![Value::String(text)]);
        }
        let (mut p, mut q) = (0usize, 0usize);
        while q < size {
            self.step()?;
            self.set_property(&splitter, "lastIndex", Value::Number(q as f64))?;
            let result = self.regexp_exec(&splitter, &text, &units)?;
            if result == Value::Null {
                q = advance(&units, q, unicode);
                continue;
            }
            let stored = self.get_property(&splitter, "lastIndex")?;
            let end = self.coerce_length(&stored)?.min(size);
            if end == p {
                q = advance(&units, q, unicode);
                continue;
            }
            pieces.push(Value::String(slice(&units, p, q)));
            if pieces.len() == limit {
                return self.new_array(pieces);
            }
            p = end;
            let length = self.get_property(&result, "length")?;
            let length = self.coerce_length(&length)?;
            for number in 1..length.min(MAX_PROPERTIES) {
                pieces.push(self.get_property(&result, &number.to_string())?);
                if pieces.len() == limit {
                    return self.new_array(pieces);
                }
            }
            q = p;
        }
        pieces.push(Value::String(slice(&units, p, size)));
        self.new_array(pieces)
    }
}
