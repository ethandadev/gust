//! Object literal evaluation and own-property definition helpers.

use super::*;
use crate::js::parser::{ObjectMember, Pattern, PatternElement, PropKey};

impl Evaluator<'_> {
    /// Evaluates a property key to a string or symbol value.
    pub(super) fn property_key_value(
        &mut self,
        key: &PropKey,
        frame: &Frame,
    ) -> Result<Value, Error> {
        match key {
            PropKey::Name(name) => Ok(Value::String(name.clone())),
            PropKey::Computed(expr) => {
                let value = self.expression(expr, frame)?;
                Ok(match value {
                    Value::Symbol(..) => value,
                    other => Value::String(other.to_js_string()),
                })
            }
        }
    }

    /// CreateDataProperty: defines an own data property without consulting setters
    /// on the prototype chain.
    pub(super) fn define_data(
        &mut self,
        target: &Value,
        key: &Value,
        value: Value,
        enumerable: bool,
    ) -> Result<(), Error> {
        let Value::Object(id) = target else {
            return Err(Error::type_error("cannot define a property on a primitive"));
        };
        let key = self.realm.property_name(key);
        let index = self.realm.check_object(*id)?;
        let object = &self.realm.objects[index];
        if !object.properties.contains_key(&key) && object.properties.len() >= MAX_PROPERTIES {
            return Err(Error::limit("object properties"));
        }
        self.realm.account_for(&key, &value)?;
        let object = &mut self.realm.objects[index];
        if let (ObjectKind::Array { length }, Some(position)) =
            (&mut object.kind, array_index(&key))
        {
            *length = (*length).max(position + 1);
        }
        if !object.properties.contains_key(&key) {
            object.property_order.push(key.clone());
        }
        object.accessors.remove(&key);
        if enumerable {
            object.non_enumerable.remove(&key);
        } else {
            object.non_enumerable.insert(key.clone());
        }
        object.properties.insert(key, value);
        Ok(())
    }

    /// Installs a getter and/or setter, keeping the other half of an existing pair.
    pub(super) fn define_accessor(
        &mut self,
        target: &Value,
        key: &Value,
        getter: Option<Value>,
        setter: Option<Value>,
        enumerable: bool,
    ) -> Result<(), Error> {
        let Value::Object(id) = target else {
            return Err(Error::type_error("cannot define a property on a primitive"));
        };
        let key = self.realm.property_name(key);
        let index = self.realm.check_object(*id)?;
        let object = &self.realm.objects[index];
        if !object.properties.contains_key(&key) && object.properties.len() >= MAX_PROPERTIES {
            return Err(Error::limit("object properties"));
        }
        let object = &mut self.realm.objects[index];
        if !object.properties.contains_key(&key) {
            object.property_order.push(key.clone());
        }
        let old = object
            .accessors
            .remove(&key)
            .unwrap_or((Value::Undefined, Value::Undefined));
        object.properties.insert(key.clone(), Value::Undefined);
        object.accessors.insert(
            key.clone(),
            (getter.unwrap_or(old.0), setter.unwrap_or(old.1)),
        );
        if enumerable {
            object.non_enumerable.remove(&key);
        } else {
            object.non_enumerable.insert(key);
        }
        Ok(())
    }

    /// Evaluates `expr`, naming it after `key` when it is an anonymous function or class.
    pub(super) fn named_expression(
        &mut self,
        expr: &Expr,
        frame: &Frame,
        key: &Value,
    ) -> Result<Value, Error> {
        let value = self.expression(expr, frame)?;
        if is_anonymous_definition(expr) {
            self.name_function(&value, key)?;
        }
        Ok(value)
    }

    /// Names an accessor function `get key` or `set key`.
    pub(super) fn name_accessor(
        &mut self,
        value: &Value,
        key: &Value,
        prefix: &str,
    ) -> Result<(), Error> {
        let base = match key {
            Value::Symbol(_, Some(description)) => format!("[{description}]"),
            Value::Symbol(_, None) => String::new(),
            other => other.to_js_string(),
        };
        let base = base.strip_prefix('\0').unwrap_or(&base).to_owned();
        self.name_function(value, &Value::String(format!("{prefix} {base}")))
    }

    /// Gives an anonymous function value the name of the property it is stored in.
    pub(super) fn name_function(&mut self, value: &Value, key: &Value) -> Result<(), Error> {
        let Value::Object(id) = value else {
            return Ok(());
        };
        let index = self.realm.check_object(*id)?;
        let object = &mut self.realm.objects[index];
        if !matches!(object.kind, ObjectKind::Function(_)) || object.properties.contains_key("name")
        {
            return Ok(());
        }
        let name = match key {
            Value::Symbol(_, Some(description)) => format!("[{description}]"),
            Value::Symbol(_, None) => String::new(),
            other => other.to_js_string(),
        };
        let name = name.strip_prefix('\0').map_or(name.clone(), str::to_owned);
        object.properties.insert("name".into(), Value::String(name));
        object.property_order.push("name".into());
        object.non_enumerable.insert("name".into());
        object.non_writable.insert("name".into());
        Ok(())
    }

    /// CopyDataProperties: own enumerable string and symbol keys of `source`.
    pub(super) fn copy_data_properties(
        &mut self,
        target: &Value,
        source: &Value,
        excluded: &[Value],
    ) -> Result<(), Error> {
        if matches!(source, Value::Null | Value::Undefined) {
            return Ok(());
        }
        for key in self.own_keys(source)? {
            if excluded
                .iter()
                .any(|skip| matches!(skip, Value::String(text) if *text == key))
            {
                continue;
            }
            let value = self.get_property(source, &key)?;
            self.define_data(target, &Value::String(key), value, true)?;
        }
        for key in self.own_symbol_keys(source, true)? {
            if !excluded.contains(&key) {
                let value = self.get_key(source, &key)?;
                self.define_data(target, &key, value, true)?;
            }
        }
        Ok(())
    }

    pub(super) fn object_literal(
        &mut self,
        members: &[ObjectMember],
        frame: &Frame,
    ) -> Result<Value, Error> {
        let object = self.realm.new_object(ObjectKind::Ordinary)?;
        for member in members {
            match member {
                ObjectMember::Value(key, expr) => {
                    let key = self.property_key_value(key, frame)?;
                    let value = self.named_expression(expr, frame, &key)?;
                    self.define_data(&object, &key, value, true)?;
                }
                ObjectMember::Getter(key, function) => {
                    let key = self.property_key_value(key, frame)?;
                    let getter = self.make_function(function, frame, true)?;
                    self.name_accessor(&getter, &key, "get")?;
                    self.define_accessor(&object, &key, Some(getter), None, true)?;
                }
                ObjectMember::Setter(key, function) => {
                    let key = self.property_key_value(key, frame)?;
                    let setter = self.make_function(function, frame, true)?;
                    self.name_accessor(&setter, &key, "set")?;
                    self.define_accessor(&object, &key, None, Some(setter), true)?;
                }
                ObjectMember::Spread(expr) => {
                    let source = self.expression(expr, frame)?;
                    self.copy_data_properties(&object, &source, &[])?;
                }
                ObjectMember::Proto(expr) => {
                    let value = self.expression(expr, frame)?;
                    if matches!(value, Value::Object(_) | Value::Null) {
                        self.set_prototype(&object, &value)?;
                    }
                }
                ObjectMember::CoverInit(name, _) => {
                    let _ = name;
                    return Err(Error::type_error("invalid shorthand property initializer"));
                }
            }
        }
        Ok(object)
    }

    /// Evaluates call arguments, expanding spread elements.
    pub(super) fn argument_values(
        &mut self,
        args: &[Expr],
        frame: &Frame,
    ) -> Result<Vec<Value>, Error> {
        let mut values = Vec::with_capacity(args.len());
        for arg in args {
            if let ExprKind::Spread(inner) = &arg.kind {
                let iterable = self.expression(inner, frame)?;
                for value in self.spread_values(iterable)? {
                    if values.len() >= MAX_PROPERTIES {
                        return Err(Error::limit("call arguments"));
                    }
                    values.push(value);
                }
            } else {
                values.push(self.expression(arg, frame)?);
            }
        }
        Ok(values)
    }

    /// Binds `value` to `pattern`. With `declare` the names are initialized in that
    /// environment; otherwise targets are assigned through ordinary references.
    pub(super) fn bind_pattern(
        &mut self,
        pattern: &Pattern,
        value: Value,
        frame: &Frame,
        declare: Option<EnvironmentId>,
    ) -> Result<(), Error> {
        self.step()?;
        match pattern {
            Pattern::Name(name) => match declare {
                Some(env) => self.initialize(env, name, value),
                None => {
                    let target = Expr::leaf_variable(name.clone());
                    let reference = self.reference(&target, frame)?;
                    self.write(&reference, value)
                }
            },
            Pattern::Target(target) => {
                let reference = self.reference(target, frame)?;
                self.write(&reference, value)
            }
            Pattern::Array(elements, rest) => {
                if matches!(value, Value::Null | Value::Undefined) {
                    return Err(Error::type_error(format_args!("{value} is not iterable")));
                }
                if self.is_lazy_destructure(&value)? {
                    let record = self.get_iterator(&value)?;
                    let mut done = false;
                    let result = self.bind_array_lazy(
                        elements,
                        rest.as_deref(),
                        &record,
                        &mut done,
                        frame,
                        declare,
                    );
                    return match result {
                        Ok(()) => {
                            if !done {
                                self.iterator_close(&record)?;
                            }
                            Ok(())
                        }
                        Err(error) => {
                            if !done {
                                let _ = self.iterator_close(&record);
                            }
                            Err(error)
                        }
                    };
                }
                let values = self.spread_values(value)?;
                for (index, element) in elements.iter().enumerate() {
                    let Some(element) = element else { continue };
                    let mut item = values.get(index).cloned().unwrap_or(Value::Undefined);
                    if item == Value::Undefined {
                        if let Some(default) = &element.default {
                            item = match &element.target {
                                Pattern::Name(name) => self.named_expression(
                                    default,
                                    frame,
                                    &Value::String(name.clone()),
                                )?,
                                Pattern::Target(target) => match &target.kind {
                                    ExprKind::Variable(name) => self.named_expression(
                                        default,
                                        frame,
                                        &Value::String(name.clone()),
                                    )?,
                                    _ => self.expression(default, frame)?,
                                },
                                _ => self.expression(default, frame)?,
                            };
                        }
                    }
                    self.bind_pattern(&element.target, item, frame, declare)?;
                }
                if let Some(rest) = rest {
                    let array = self.realm.new_object(ObjectKind::Array { length: 0 })?;
                    for (offset, item) in values.iter().skip(elements.len()).enumerate() {
                        self.define_data(
                            &array,
                            &Value::String(offset.to_string()),
                            item.clone(),
                            true,
                        )?;
                    }
                    self.bind_pattern(rest, array, frame, declare)?;
                }
                Ok(())
            }
            Pattern::Object(properties, rest) => {
                if matches!(value, Value::Null | Value::Undefined) {
                    return Err(Error::type_error(format_args!(
                        "cannot destructure {value}"
                    )));
                }
                let mut used = Vec::new();
                for property in properties {
                    let key = self.property_key_value(&property.key, frame)?;
                    let mut item = self.get_key(&value, &key)?;
                    used.push(key);
                    if item == Value::Undefined {
                        if let Some(default) = &property.default {
                            item = match &property.target {
                                Pattern::Name(name) => self.named_expression(
                                    default,
                                    frame,
                                    &Value::String(name.clone()),
                                )?,
                                Pattern::Target(target) => match &target.kind {
                                    ExprKind::Variable(name) => self.named_expression(
                                        default,
                                        frame,
                                        &Value::String(name.clone()),
                                    )?,
                                    _ => self.expression(default, frame)?,
                                },
                                _ => self.expression(default, frame)?,
                            };
                        }
                    }
                    self.bind_pattern(&property.target, item, frame, declare)?;
                }
                if let Some(rest) = rest {
                    let object = self.realm.new_object(ObjectKind::Ordinary)?;
                    self.copy_data_properties(&object, &value, &used)?;
                    self.bind_pattern(rest, object, frame, declare)?;
                }
                Ok(())
            }
        }
    }

    fn is_lazy_destructure(&self, value: &Value) -> Result<bool, Error> {
        let Value::Object(id) = value else {
            return Ok(false);
        };
        Ok(!matches!(
            self.realm.objects[self.realm.check_object(*id)?].kind,
            ObjectKind::Array { .. }
                | ObjectKind::Set { .. }
                | ObjectKind::MapCollection { .. }
                | ObjectKind::Uint8Array(_)
        ))
    }

    fn bind_array_lazy(
        &mut self,
        elements: &[Option<PatternElement>],
        rest: Option<&Pattern>,
        record: &iterators::IteratorRecord,
        done: &mut bool,
        frame: &Frame,
        declare: Option<EnvironmentId>,
    ) -> Result<(), Error> {
        for element in elements {
            let mut item = Value::Undefined;
            if !*done {
                match self.iterator_step(record) {
                    Ok(Some(value)) => item = value,
                    Ok(None) => *done = true,
                    Err(error) => {
                        *done = true;
                        return Err(error);
                    }
                }
            }
            let Some(element) = element else { continue };
            if item == Value::Undefined {
                if let Some(default) = &element.default {
                    item = match &element.target {
                        Pattern::Name(name) => {
                            self.named_expression(default, frame, &Value::String(name.clone()))?
                        }
                        Pattern::Target(target) => match &target.kind {
                            ExprKind::Variable(name) => {
                                self.named_expression(default, frame, &Value::String(name.clone()))?
                            }
                            _ => self.expression(default, frame)?,
                        },
                        _ => self.expression(default, frame)?,
                    };
                }
            }
            self.bind_pattern(&element.target, item, frame, declare)?;
        }
        if let Some(rest) = rest {
            let array = self.realm.new_object(ObjectKind::Array { length: 0 })?;
            let mut offset = 0usize;
            while !*done {
                match self.iterator_step(record) {
                    Ok(Some(item)) => {
                        if offset >= MAX_PROPERTIES {
                            return Err(Error::limit("iterable items"));
                        }
                        self.define_data(&array, &Value::String(offset.to_string()), item, true)?;
                        offset += 1;
                    }
                    Ok(None) => *done = true,
                    Err(error) => {
                        *done = true;
                        return Err(error);
                    }
                }
            }
            self.bind_pattern(rest, array, frame, declare)?;
        }
        Ok(())
    }
}

/// True for function, arrow and class expressions that have no name of their own.
pub(super) fn is_anonymous_definition(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Function(function) => function.name.is_none(),
        ExprKind::Class(class) => class.name.is_none(),
        _ => false,
    }
}
