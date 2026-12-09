//! Object literal evaluation and own-property definition helpers.

use super::*;
use crate::js::parser::{ObjectMember, PropKey};

impl<H: Host + ?Sized> Evaluator<'_, H> {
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
        if matches!(key, Value::Symbol(..)) {
            return self.set_key(target, key, value);
        }
        let Value::Object(id) = target else {
            return Err(Error::type_error("cannot define a property on a primitive"));
        };
        let key = key.to_js_string();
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
        if matches!(key, Value::Symbol(..)) {
            return Err(Error::type_error("symbol accessors are not supported"));
        }
        let Value::Object(id) = target else {
            return Err(Error::type_error("cannot define a property on a primitive"));
        };
        let key = key.to_js_string();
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
        object
            .accessors
            .insert(key.clone(), (getter.unwrap_or(old.0), setter.unwrap_or(old.1)));
        if enumerable {
            object.non_enumerable.remove(&key);
        } else {
            object.non_enumerable.insert(key);
        }
        Ok(())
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
        if let Value::Object(id) = source {
            let object = &self.realm.objects[self.realm.check_object(*id)?];
            let symbols = object
                .symbol_order
                .iter()
                .filter_map(|id| object.symbols.get(id).cloned())
                .collect::<Vec<_>>();
            for (key, value) in symbols {
                if !excluded.contains(&key) {
                    self.set_key(target, &key, value)?;
                }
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
                    let value = self.expression(expr, frame)?;
                    if matches!(expr.kind, ExprKind::Function(_)) {
                        self.name_function(&value, &key)?;
                    }
                    self.define_data(&object, &key, value, true)?;
                }
                ObjectMember::Getter(key, function) => {
                    let key = self.property_key_value(key, frame)?;
                    let getter = self.make_function(function, frame, true)?;
                    self.define_accessor(&object, &key, Some(getter), None, true)?;
                }
                ObjectMember::Setter(key, function) => {
                    let key = self.property_key_value(key, frame)?;
                    let setter = self.make_function(function, frame, true)?;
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
}
