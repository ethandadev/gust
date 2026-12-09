//! Native implementations for Object, Function, Reflect and JSON.

use super::*;

impl Evaluator<'_> {
    pub(super) fn call_native(
        &mut self,
        native: Native,
        this: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        self.step()?;
        let arg = |index: usize| args.get(index).cloned().unwrap_or(Value::Undefined);
        match native {
            Native::BigIntAsIntN
            | Native::BigIntAsUintN
            | Native::BigIntProtoToString
            | Native::BigIntProtoValueOf
            | Native::BigIntProtoToLocaleString => self.call_bigint_native(native, this, args),
            Native::ObjectValues | Native::ObjectEntries => {
                let target = arg(0);
                if matches!(target, Value::Null | Value::Undefined) {
                    return Err(Error::type_error(
                        "cannot convert undefined or null to object",
                    ));
                }
                let mut items = Vec::new();
                for key in self.own_keys(&target)? {
                    let value = self.get_property(&target, &key)?;
                    if native == Native::ObjectValues {
                        items.push(value);
                    } else {
                        items.push(self.new_array(vec![Value::String(key), value])?);
                    }
                }
                self.new_array(items)
            }
            Native::ObjectFromEntries => {
                let object = self.realm.new_object(ObjectKind::Ordinary)?;
                for entry in self.spread_values(arg(0))? {
                    let key = self.get_index(&entry, 0)?;
                    let key = self.coerce_property_key(&key)?;
                    let value = self.get_index(&entry, 1)?;
                    self.define_data(&object, &key, value, true)?;
                }
                Ok(object)
            }
            Native::ObjectFreeze | Native::ObjectSeal | Native::ObjectPreventExtensions => {
                let target = arg(0);
                if let Value::Object(id) = &target {
                    let index = self.realm.check_object(*id)?;
                    let object = &mut self.realm.objects[index];
                    object.extensible = false;
                    if native != Native::ObjectPreventExtensions {
                        for key in object.property_order.clone() {
                            object.non_configurable.insert(key.clone());
                            if native == Native::ObjectFreeze
                                && !object.accessors.contains_key(&key)
                            {
                                object.non_writable.insert(key);
                            }
                        }
                        if matches!(object.kind, ObjectKind::Array { .. }) {
                            object.non_configurable.insert("length".into());
                            if native == Native::ObjectFreeze {
                                object.non_writable.insert("length".into());
                            }
                        }
                    }
                }
                Ok(target)
            }
            Native::ObjectIsFrozen | Native::ObjectIsSealed | Native::ObjectIsExtensible => {
                let Value::Object(id) = arg(0) else {
                    return Ok(Value::Bool(native != Native::ObjectIsExtensible));
                };
                let object = &self.realm.objects[self.realm.check_object(id)?];
                if native == Native::ObjectIsExtensible {
                    return Ok(Value::Bool(object.extensible));
                }
                let frozen = native == Native::ObjectIsFrozen;
                let all = !object.extensible
                    && object.property_order.iter().all(|key| {
                        object.non_configurable.contains(key)
                            && (!frozen
                                || object.accessors.contains_key(key)
                                || object.non_writable.contains(key))
                    });
                Ok(Value::Bool(all))
            }
            Native::ObjectIs => Ok(Value::Bool(same_value(&arg(0), &arg(1)))),
            Native::ObjectDefineProperties => {
                let target = arg(0);
                if !matches!(target, Value::Object(_) | Value::HostObject(_)) {
                    return Err(Error::type_error(
                        "Object.defineProperties called on non-object",
                    ));
                }
                let props = arg(1);
                if matches!(props, Value::Null | Value::Undefined) {
                    return Err(Error::type_error(
                        "cannot convert undefined or null to object",
                    ));
                }
                let mut keys: Vec<Value> = self
                    .own_keys(&props)?
                    .into_iter()
                    .map(Value::String)
                    .collect();
                keys.extend(self.own_symbol_keys(&props, true)?);
                let mut descriptors = Vec::new();
                for key in keys {
                    let descriptor = self.get_key(&props, &key)?;
                    descriptors.push((key, descriptor));
                }
                for (key, descriptor) in descriptors {
                    self.call_builtin(
                        Builtin::ObjectDefineProperty,
                        Value::Undefined,
                        &[target.clone(), key, descriptor],
                    )?;
                }
                Ok(target)
            }
            Native::ObjectHasOwn => {
                let key = self.coerce_property_key(&arg(1))?;
                self.call_builtin(Builtin::ObjectHasOwnProperty, arg(0), &[key])
            }
            Native::ObjectGetOwnPropertyDescriptors => {
                let target = arg(0);
                let result = self.realm.new_object(ObjectKind::Ordinary)?;
                for key in self.own_property_names(&target)? {
                    let descriptor = self.call_builtin(
                        Builtin::ObjectGetOwnPropertyDescriptor,
                        Value::Undefined,
                        &[target.clone(), Value::String(key.clone())],
                    )?;
                    if descriptor != Value::Undefined {
                        self.define_data(&result, &Value::String(key), descriptor, true)?;
                    }
                }
                Ok(result)
            }
            Native::ObjectProtoIsPrototypeOf => {
                let (Value::Object(this), Value::Object(mut current)) = (this, arg(0)) else {
                    return Ok(Value::Bool(false));
                };
                loop {
                    match self.realm.objects[self.realm.check_object(current)?].prototype {
                        Some(next) if next == this => return Ok(Value::Bool(true)),
                        Some(next) => current = next,
                        None => return Ok(Value::Bool(false)),
                    }
                }
            }
            Native::ObjectProtoPropertyIsEnumerable => {
                let key = self.coerce_property_key(&arg(0))?.to_js_string();
                let Value::Object(id) = this else {
                    return Ok(Value::Bool(false));
                };
                let object = &self.realm.objects[self.realm.check_object(id)?];
                Ok(Value::Bool(
                    object.properties.contains_key(&key) && !object.non_enumerable.contains(&key),
                ))
            }
            Native::ObjectProtoToString => self.object_to_string(&this),
            Native::ObjectProtoToLocaleString => {
                let method = self.get_property(&this, "toString")?;
                self.invoke(method, this, &[])
            }
            Native::ObjectProtoValueOf => {
                if matches!(this, Value::Null | Value::Undefined) {
                    return Err(Error::type_error(
                        "cannot convert undefined or null to object",
                    ));
                }
                Ok(this)
            }
            Native::FunctionApply => {
                if !self.is_callable(&this) {
                    return Err(Error::type_error(
                        "Function.prototype.apply needs a function",
                    ));
                }
                let list = self.list_from_array_like(&arg(1))?;
                self.invoke(this, arg(0), &list)
            }
            Native::FunctionToString => {
                if !self.is_callable(&this) {
                    return Err(Error::type_error(
                        "Function.prototype.toString needs a function",
                    ));
                }
                if let Value::Object(id) = &this {
                    let index = self.realm.check_object(*id)?;
                    if let ObjectKind::Function(closure) = &self.realm.objects[index].kind {
                        // Functions of the JavaScript half of the standard library print as
                        // native code, like the built-ins they stand for.
                        if &*closure.function.source.url != PRELUDE_URL {
                            if let Some(text) = closure.function.source_text() {
                                return Ok(Value::String(text.to_owned()));
                            }
                        }
                    }
                }
                let name = match self.get_property(&this, "name")? {
                    Value::String(name) => name,
                    _ => String::new(),
                };
                Ok(Value::String(format!(
                    "function {name}() {{ [native code] }}"
                )))
            }
            Native::ProxyRevocable => self.proxy_revocable(args),
            Native::InternalCaptureStack => {
                // Called from the prelude's `Error.captureStackTrace`: the wrapper's own
                // frame is on top of the trace and is always omitted.
                let skip = match arg(1) {
                    Value::Undefined => SkipFrames::Count(1),
                    callee => SkipFrames::Through(callee),
                };
                self.attach_stack(&arg(0), skip)?;
                Ok(Value::Undefined)
            }
            Native::InternalUtf8Encode => {
                let text = self.coerce_text(&arg(0))?;
                self.realm.buffer_from_bytes(text.into_bytes())
            }
            Native::InternalUtf8Decode => {
                // (bufferSource, fatal, ignoreBOM)
                let bytes = self.realm.buffer_source(&arg(0))?;
                let mut bytes = bytes.as_slice();
                if !arg(2).is_truthy() {
                    bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
                }
                if arg(1).is_truthy() {
                    return match std::str::from_utf8(bytes) {
                        Ok(text) => Ok(Value::String(text.to_owned())),
                        Err(_) => Err(Error::type_error(
                            "The encoded data was not valid for encoding utf-8",
                        )),
                    };
                }
                Ok(Value::String(String::from_utf8_lossy(bytes).into_owned()))
            }
            Native::InternalDynamicFunction => {
                let prefix = self.coerce_text(&arg(0))?;
                let list = self.list_from_array_like(&arg(1))?;
                self.dynamic_function(&prefix, &list)
            }
            Native::InternalTimeZone => Ok(Value::String(date::host_time_zone())),
            Native::InternalZoneAbbr => {
                let time = self.coerce_number(&arg(0))?;
                Ok(Value::String(date::zone_name(time)))
            }
            Native::InternalDefineGlobal => {
                self.realm.global_binding(&arg(0).to_js_string(), arg(1));
                Ok(Value::Undefined)
            }
            Native::JsonStringify => self.json_stringify(&arg(0), &arg(1), &arg(2)),
            Native::ReflectApply => {
                let list = self.list_from_array_like(&arg(2))?;
                if !self.is_callable(&arg(0)) {
                    return Err(Error::type_error("Reflect.apply target is not callable"));
                }
                self.invoke(arg(0), arg(1), &list)
            }
            Native::ReflectConstruct => {
                let list = self.list_from_array_like(&arg(1))?;
                let target = arg(0);
                if !self.is_constructor(&target) {
                    return Err(Error::type_error(
                        "Reflect.construct target is not a constructor",
                    ));
                }
                let new_target = if args.len() > 2 {
                    arg(2)
                } else {
                    target.clone()
                };
                if !self.is_constructor(&new_target) {
                    return Err(Error::type_error(
                        "Reflect.construct newTarget is not a constructor",
                    ));
                }
                self.construct_with(target, &list, new_target)
            }
            Native::ReflectDefineProperty => {
                self.require_object(&arg(0), "Reflect.defineProperty")?;
                match self.call_builtin(
                    Builtin::ObjectDefineProperty,
                    Value::Undefined,
                    &[arg(0), arg(1), arg(2)],
                ) {
                    Ok(_) => Ok(Value::Bool(true)),
                    Err(error) if error.catchable() && !matches!(error.kind, Failure::Limit) => {
                        Ok(Value::Bool(false))
                    }
                    Err(error) => Err(error),
                }
            }
            Native::ReflectDeleteProperty => {
                self.require_object(&arg(0), "Reflect.deleteProperty")?;
                let key = self.coerce_property_key(&arg(1))?;
                Ok(Value::Bool(self.delete_key(&arg(0), &key)?))
            }
            Native::ReflectGet => {
                self.require_object(&arg(0), "Reflect.get")?;
                let key = self.coerce_property_key(&arg(1))?;
                self.get_key(&arg(0), &key)
            }
            Native::ReflectGetOwnPropertyDescriptor => {
                self.require_object(&arg(0), "Reflect.getOwnPropertyDescriptor")?;
                let key = self.coerce_property_key(&arg(1))?;
                self.call_builtin(
                    Builtin::ObjectGetOwnPropertyDescriptor,
                    Value::Undefined,
                    &[arg(0), key],
                )
            }
            Native::ReflectGetPrototypeOf => {
                self.require_object(&arg(0), "Reflect.getPrototypeOf")?;
                self.call_builtin(Builtin::ObjectGetPrototypeOf, Value::Undefined, &[arg(0)])
            }
            Native::ReflectHas => {
                self.require_object(&arg(0), "Reflect.has")?;
                let key = self.coerce_property_key(&arg(1))?;
                Ok(Value::Bool(self.has_key(&arg(0), &key)?))
            }
            Native::ReflectIsExtensible => {
                self.require_object(&arg(0), "Reflect.isExtensible")?;
                self.call_native(Native::ObjectIsExtensible, Value::Undefined, &[arg(0)])
            }
            Native::ReflectOwnKeys => {
                self.require_object(&arg(0), "Reflect.ownKeys")?;
                let keys = self.own_keys_of(&arg(0))?;
                self.new_array(keys)
            }
            Native::ReflectPreventExtensions => {
                self.require_object(&arg(0), "Reflect.preventExtensions")?;
                self.call_native(Native::ObjectPreventExtensions, Value::Undefined, &[arg(0)])?;
                Ok(Value::Bool(true))
            }
            Native::ReflectSet => {
                self.require_object(&arg(0), "Reflect.set")?;
                let key = self.coerce_property_key(&arg(1))?;
                match self.set_key(&arg(0), &key, arg(2)) {
                    Ok(()) => Ok(Value::Bool(true)),
                    Err(Error {
                        kind: Failure::Runtime("TypeErrorSilent"),
                        ..
                    }) => Ok(Value::Bool(false)),
                    Err(error) => Err(error),
                }
            }
            Native::ReflectSetPrototypeOf => {
                self.require_object(&arg(0), "Reflect.setPrototypeOf")?;
                Ok(Value::Bool(self.set_prototype(&arg(0), &arg(1)).is_ok()))
            }
            other => self.call_text_native(other, this, args),
        }
    }

    fn require_object(&self, value: &Value, name: &str) -> Result<(), Error> {
        if matches!(value, Value::Object(_) | Value::HostObject(_)) {
            Ok(())
        } else {
            Err(Error::type_error(format_args!(
                "{name} target must be an object"
            )))
        }
    }

    pub(super) fn object_to_string(&mut self, this: &Value) -> Result<Value, Error> {
        let tag = match this {
            Value::Undefined => "Undefined".to_owned(),
            Value::Null => "Null".to_owned(),
            Value::Bool(_) => "Boolean".to_owned(),
            Value::Number(_) => "Number".to_owned(),
            Value::String(_) => "String".to_owned(),
            Value::Symbol(..) => "Symbol".to_owned(),
            Value::BigInt(_) => "BigInt".to_owned(),
            Value::HostFunction(_) => "Function".to_owned(),
            Value::HostObject(_) | Value::Float32Array(_) => "Object".to_owned(),
            Value::Object(id) => {
                let index = self.realm.check_object(*id)?;
                let mut tag = match &self.realm.objects[index].kind {
                    ObjectKind::Array { .. } => "Array",
                    ObjectKind::Function(_)
                    | ObjectKind::BoundFunction { .. }
                    | ObjectKind::PromiseCallback(_)
                    | ObjectKind::Builtin(_)
                    | ObjectKind::Native(_) => "Function",
                    ObjectKind::Arguments { .. } => "Arguments",
                    ObjectKind::Regex { .. } => "RegExp",
                    ObjectKind::Date(_) => "Date",
                    ObjectKind::Primitive(Value::Number(_)) => "Number",
                    ObjectKind::Primitive(Value::String(_)) => "String",
                    ObjectKind::Primitive(Value::Bool(_)) => "Boolean",
                    _ => "Object",
                }
                .to_owned();
                if tag == "Object" && self.is_error_object(*id)? {
                    tag = "Error".into();
                }
                if let Value::String(custom) = self.get_key(this, &Value::Symbol(11, None))? {
                    tag = custom;
                }
                tag
            }
        };
        Ok(Value::String(format!("[object {tag}]")))
    }

    fn is_error_object(&self, id: ObjectId) -> Result<bool, Error> {
        let error_prototype = match self.realm.objects[Builtin::Error as usize]
            .properties
            .get("prototype")
        {
            Some(Value::Object(prototype)) => *prototype,
            _ => return Ok(false),
        };
        let mut current = self.realm.objects[self.realm.check_object(id)?].prototype;
        while let Some(next) = current {
            if next == error_prototype {
                return Ok(true);
            }
            current = self.realm.objects[self.realm.check_object(next)?].prototype;
        }
        Ok(false)
    }

    fn json_stringify(
        &mut self,
        value: &Value,
        replacer: &Value,
        space: &Value,
    ) -> Result<Value, Error> {
        let mut allowed: Option<Vec<String>> = None;
        let mut replacer_function = None;
        if self.is_callable(replacer) {
            replacer_function = Some(replacer.clone());
        } else if let Value::Object(id) = replacer {
            if matches!(
                self.realm.objects[self.realm.check_object(*id)?].kind,
                ObjectKind::Array { .. }
            ) {
                let mut names = Vec::new();
                for item in self.list_from_array_like(replacer)? {
                    let name = match item {
                        Value::String(text) => Some(text),
                        Value::Number(number) => Some(number_string(number)),
                        _ => None,
                    };
                    if let Some(name) = name {
                        if !names.contains(&name) {
                            names.push(name);
                        }
                    }
                }
                allowed = Some(names);
            }
        }
        let space = match space {
            Value::Object(id) => match &self.realm.objects[self.realm.check_object(*id)?].kind {
                ObjectKind::Primitive(inner) => inner.clone(),
                _ => Value::Undefined,
            },
            other => other.clone(),
        };
        let gap = match space {
            Value::Number(number) => " ".repeat(number.clamp(0.0, 10.0) as usize),
            Value::String(text) => text.chars().take(10).collect(),
            _ => String::new(),
        };
        let wrapper = self.realm.new_object(ObjectKind::Ordinary)?;
        self.define_data(&wrapper, &Value::String(String::new()), value.clone(), true)?;
        let mut stack = Vec::new();
        let mut output = String::new();
        let wrote = self.json_property(
            &wrapper,
            "",
            value.clone(),
            &replacer_function,
            allowed.as_deref(),
            &gap,
            "",
            &mut stack,
            &mut output,
        )?;
        if !wrote {
            return Ok(Value::Undefined);
        }
        if output.len() > MAX_STRING_BYTES {
            return Err(Error::limit("string size"));
        }
        Ok(Value::String(output))
    }

    #[allow(clippy::too_many_arguments)]
    fn json_property(
        &mut self,
        holder: &Value,
        key: &str,
        mut value: Value,
        replacer: &Option<Value>,
        allowed: Option<&[String]>,
        gap: &str,
        indent: &str,
        stack: &mut Vec<ObjectId>,
        output: &mut String,
    ) -> Result<bool, Error> {
        self.step()?;
        if matches!(value, Value::Object(_) | Value::HostObject(_)) {
            let to_json = self.get_property(&value, "toJSON")?;
            if self.is_callable(&to_json) {
                value = self.invoke(to_json, value, &[Value::String(key.to_owned())])?;
            }
        }
        if let Some(replacer) = replacer {
            value = self.invoke(
                replacer.clone(),
                holder.clone(),
                &[Value::String(key.to_owned()), value],
            )?;
        }
        if let Value::Object(id) = &value {
            if let ObjectKind::Primitive(inner) =
                &self.realm.objects[self.realm.check_object(*id)?].kind
            {
                value = inner.clone();
            }
        }
        match &value {
            Value::Null => output.push_str("null"),
            Value::Bool(flag) => output.push_str(if *flag { "true" } else { "false" }),
            Value::Number(number) => {
                if number.is_finite() {
                    output.push_str(&number_string(*number));
                } else {
                    output.push_str("null");
                }
            }
            Value::String(text) => json_quote(text, output),
            Value::Undefined | Value::Symbol(..) | Value::HostFunction(_) => return Ok(false),
            Value::BigInt(_) => {
                return Err(Error::type_error("Do not know how to serialize a BigInt"))
            }
            Value::Float32Array(_) => output.push_str("{}"),
            Value::Object(_) | Value::HostObject(_) => {
                if self.is_callable(&value) {
                    return Ok(false);
                }
                // A host object serializes its own enumerable properties when the host
                // reports them; otherwise (DOM nodes and the like) it is `{}`.
                let id = match &value {
                    Value::Object(id) => *id,
                    Value::HostObject(host) => {
                        if self.host.own_keys(*host).map_err(Error::host)?.is_none() {
                            output.push_str("{}");
                            return Ok(true);
                        }
                        ObjectId {
                            realm: u64::MAX,
                            index: *host as usize,
                        }
                    }
                    _ => unreachable!(),
                };
                let id = &id;
                if stack.contains(id) {
                    return Err(Error::type_error("converting circular structure to JSON"));
                }
                if stack.len() >= 512 {
                    return Err(Error::limit("JSON nesting"));
                }
                stack.push(*id);
                let inner_indent = format!("{indent}{gap}");
                let is_array = match &value {
                    Value::Object(object) => matches!(
                        self.realm.objects[self.realm.check_object(*object)?].kind,
                        ObjectKind::Array { .. }
                    ),
                    _ => false,
                };
                if is_array {
                    let length = self.length_of(&value)?;
                    if length == 0 {
                        output.push_str("[]");
                    } else {
                        output.push('[');
                        for index in 0..length {
                            if index > 0 {
                                output.push(',');
                            }
                            if !gap.is_empty() {
                                output.push('\n');
                                output.push_str(&inner_indent);
                            }
                            let item = self.get_index(&value, index)?;
                            let wrote = self.json_property(
                                &value,
                                &index.to_string(),
                                item,
                                replacer,
                                allowed,
                                gap,
                                &inner_indent,
                                stack,
                                output,
                            )?;
                            if !wrote {
                                output.push_str("null");
                            }
                        }
                        if !gap.is_empty() {
                            output.push('\n');
                            output.push_str(indent);
                        }
                        output.push(']');
                    }
                } else {
                    let keys = match allowed {
                        Some(names) => names.to_vec(),
                        None => self.own_keys(&value)?,
                    };
                    let mut wrote_any = false;
                    output.push('{');
                    for name in keys {
                        let item = self.get_property(&value, &name)?;
                        let mark = output.len();
                        if wrote_any {
                            output.push(',');
                        }
                        if !gap.is_empty() {
                            output.push('\n');
                            output.push_str(&inner_indent);
                        }
                        json_quote(&name, output);
                        output.push(':');
                        if !gap.is_empty() {
                            output.push(' ');
                        }
                        let wrote = self.json_property(
                            &value,
                            &name,
                            item,
                            replacer,
                            allowed,
                            gap,
                            &inner_indent,
                            stack,
                            output,
                        )?;
                        if wrote {
                            wrote_any = true;
                        } else {
                            output.truncate(mark);
                        }
                        if output.len() > MAX_STRING_BYTES {
                            return Err(Error::limit("string size"));
                        }
                    }
                    if wrote_any && !gap.is_empty() {
                        output.push('\n');
                        output.push_str(indent);
                    }
                    output.push('}');
                }
                stack.pop();
            }
        }
        Ok(true)
    }
}

pub(super) fn same_value(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => {
            (a.is_nan() && b.is_nan()) || (a == b && a.is_sign_negative() == b.is_sign_negative())
        }
        _ => strict_equal(left, right),
    }
}

fn json_quote(text: &str, output: &mut String) {
    output.push('"');
    for ch in text.chars() {
        match ch {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\u{8}' => output.push_str("\\b"),
            '\u{c}' => output.push_str("\\f"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            ch if (ch as u32) < 0x20 => output.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => output.push(ch),
        }
    }
    output.push('"');
}

pub(super) fn same_value_zero(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => (a.is_nan() && b.is_nan()) || a == b,
        _ => strict_equal(left, right),
    }
}
