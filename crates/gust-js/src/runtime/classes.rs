//! Class definitions, `super`, `new.target` and derived-constructor `this`.

use super::*;
use crate::parser::{Class, MemberKind};

/// Instance elements installed on each new object of a class.
pub(super) struct ClassInfo {
    elements: Vec<InstanceElement>,
}

enum InstanceElement {
    Method(String, Value),
    Accessor(String, Option<Value>, Option<Value>),
    Field(Value, Option<Value>),
}

enum StaticElement {
    Field(Value, Option<Value>),
    Block(Value),
}

fn is_private(key: &str) -> bool {
    key.starts_with('\0')
}

impl Evaluator<'_> {
    pub(super) fn make_function_in(
        &mut self,
        function: &Rc<Function>,
        frame: &Frame,
        expression: bool,
        home: Option<ObjectId>,
    ) -> Result<Value, Error> {
        let value = self.make_function(function, frame, expression)?;
        if let (Some(home), Value::Object(id)) = (home, &value) {
            if let ObjectKind::Function(closure) = &mut self.realm.objects[id.index].kind {
                closure.home = Some(home);
            }
        }
        Ok(value)
    }

    pub(super) fn eval_class(&mut self, class: &Rc<Class>, frame: &Frame) -> Result<Value, Error> {
        let env = self.realm.environment(frame.env, false)?;
        if let Some(name) = &class.name {
            self.define(env, name, Declaration::Const, None)?;
        }
        let class_frame = Frame {
            env,
            receiver: frame.receiver.clone(),
        };
        // The heritage is evaluated before the constructor exists.
        let mut parent_constructor = None;
        let mut parent_prototype = None;
        let mut has_parent_prototype = false;
        if let Some(expr) = &class.superclass {
            let heritage = self.expression(expr, &class_frame)?;
            match &heritage {
                Value::Null => has_parent_prototype = true,
                Value::Object(id) if self.is_constructor(&heritage) => {
                    let prototype = self.get_property(&heritage, "prototype")?;
                    parent_prototype = match prototype {
                        Value::Object(proto) => Some(proto),
                        Value::Null => None,
                        // Built-in constructors without a prototype object keep the default.
                        Value::Undefined
                            if matches!(
                                self.realm.objects[id.index].kind,
                                ObjectKind::Builtin(_)
                            ) =>
                        {
                            None
                        }
                        _ => {
                            return Err(Error::type_error(
                                "class extends value does not have a valid prototype",
                            ));
                        }
                    };
                    has_parent_prototype =
                        !matches!(self.realm.objects[id.index].kind, ObjectKind::Builtin(_))
                            || parent_prototype.is_some();
                    parent_constructor = Some(*id);
                }
                _ => {
                    return Err(Error::type_error(
                        "class extends value is not a constructor or null",
                    ));
                }
            }
        }

        let prototype = self.realm.new_object(ObjectKind::Ordinary)?;
        let Value::Object(prototype_id) = prototype else {
            unreachable!()
        };
        if has_parent_prototype {
            self.realm.objects[prototype_id.index].prototype = parent_prototype;
        }

        let closure = Closure {
            function: Rc::clone(&class.constructor),
            environment: env,
            bound_receiver: None,
            home: Some(prototype_id),
            class: None,
        };
        self.realm.capture(env);
        let constructor = self.realm.new_object(ObjectKind::Function(closure))?;
        let Value::Object(constructor_id) = constructor else {
            unreachable!()
        };
        if let Some(parent) = parent_constructor {
            self.realm.objects[constructor_id.index].prototype = Some(parent);
        }
        self.define_data(
            &constructor,
            &Value::String("prototype".into()),
            prototype.clone(),
            false,
        )?;
        {
            let object = &mut self.realm.objects[constructor_id.index];
            object.non_writable.insert("prototype".into());
            object.non_configurable.insert("prototype".into());
        }
        self.define_data(
            &prototype,
            &Value::String("constructor".into()),
            constructor.clone(),
            false,
        )?;

        let mut elements = Vec::new();
        let mut statics = Vec::new();
        for member in &class.members {
            let static_target = if member.is_static {
                &constructor
            } else {
                &prototype
            };
            let home = if member.is_static {
                constructor_id
            } else {
                prototype_id
            };
            let key = self.property_key_value(&member.key, &class_frame)?;
            let private_key = match &key {
                Value::String(text) if is_private(text) => Some(text.clone()),
                _ => None,
            };
            match &member.kind {
                MemberKind::Method(function) => {
                    let value = self.make_function_in(function, &class_frame, true, Some(home))?;
                    self.name_function(&value, &key)?;
                    match (&private_key, member.is_static) {
                        (Some(private), false) => {
                            elements.push(InstanceElement::Method(private.clone(), value));
                        }
                        _ => self.define_data(static_target, &key, value, false)?,
                    }
                }
                MemberKind::Getter(function) | MemberKind::Setter(function) => {
                    let is_getter = matches!(member.kind, MemberKind::Getter(_));
                    let value = self.make_function_in(function, &class_frame, true, Some(home))?;
                    self.name_accessor(&value, &key, if is_getter { "get" } else { "set" })?;
                    let (getter, setter) = if is_getter {
                        (Some(value), None)
                    } else {
                        (None, Some(value))
                    };
                    match (&private_key, member.is_static) {
                        (Some(private), false) => {
                            elements.push(InstanceElement::Accessor(
                                private.clone(),
                                getter,
                                setter,
                            ));
                        }
                        _ => self.define_accessor(static_target, &key, getter, setter, false)?,
                    }
                }
                MemberKind::Field(init) => {
                    let init = match init {
                        Some(function) => {
                            Some(self.make_function_in(function, &class_frame, true, Some(home))?)
                        }
                        None => None,
                    };
                    if member.is_static {
                        statics.push(StaticElement::Field(key, init));
                    } else {
                        elements.push(InstanceElement::Field(key, init));
                    }
                }
                MemberKind::StaticBlock(function) => {
                    let value = self.make_function_in(function, &class_frame, true, Some(home))?;
                    statics.push(StaticElement::Block(value));
                }
            }
        }
        if let ObjectKind::Function(closure) = &mut self.realm.objects[constructor_id.index].kind {
            closure.class = Some(Rc::new(ClassInfo { elements }));
        }
        if let Some(name) = &class.name {
            self.initialize(env, name, constructor.clone())?;
        }
        for element in statics {
            match element {
                StaticElement::Field(key, init) => {
                    let value = match init {
                        Some(init) => {
                            let value = self.invoke(init.clone(), constructor.clone(), &[])?;
                            self.name_field_value(&init, &value, &key)?;
                            value
                        }
                        None => Value::Undefined,
                    };
                    let enumerable = !matches!(&key, Value::String(text) if is_private(text));
                    self.define_data(&constructor, &key, value, enumerable)?;
                }
                StaticElement::Block(block) => {
                    self.invoke(block, constructor.clone(), &[])?;
                }
            }
        }
        Ok(constructor)
    }

    /// Names a class field's value when its initializer is an anonymous function or class.
    fn name_field_value(&mut self, init: &Value, value: &Value, key: &Value) -> Result<(), Error> {
        let Value::Object(id) = init else {
            return Ok(());
        };
        let anonymous = match &self.realm.objects[self.realm.check_object(*id)?].kind {
            ObjectKind::Function(closure) => match closure.function.body.as_slice() {
                [Stmt::Return(Some(expr))] => super::objects::is_anonymous_definition(expr),
                _ => false,
            },
            _ => false,
        };
        if anonymous {
            self.name_function(value, key)?;
        }
        Ok(())
    }

    pub(super) fn is_constructor(&self, value: &Value) -> bool {
        match value {
            Value::HostFunction(_) => true,
            Value::Object(id) => {
                match self.realm.objects.get(id.index).map(|object| &object.kind) {
                    Some(ObjectKind::Function(closure)) => {
                        matches!(
                            closure.function.kind,
                            FunctionKind::Ordinary
                                | FunctionKind::Constructor
                                | FunctionKind::DerivedConstructor
                        ) && !closure.function.asynchronous
                            && !closure.function.generator
                    }
                    Some(ObjectKind::BoundFunction { .. }) => true,
                    Some(ObjectKind::Proxy { constructor, .. }) => *constructor,
                    Some(ObjectKind::Builtin(builtin)) => matches!(
                        builtin,
                        Builtin::Object
                            | Builtin::Proxy
                            | Builtin::Array
                            | Builtin::Set
                            | Builtin::RegExp
                            | Builtin::MapConstructor
                            | Builtin::WeakMap
                            | Builtin::WeakSet
                            | Builtin::Error
                            | Builtin::TypeError
                            | Builtin::ReferenceError
                            | Builtin::RangeError
                            | Builtin::SyntaxError
                            | Builtin::URIError
                            | Builtin::EvalError
                            | Builtin::Promise
                            | Builtin::ArrayBuffer
                            | Builtin::Uint8Array
                            | Builtin::Float32Array
                            | Builtin::Int8Array
                            | Builtin::Uint8ClampedArray
                            | Builtin::Int16Array
                            | Builtin::Uint16Array
                            | Builtin::Int32Array
                            | Builtin::Uint32Array
                            | Builtin::Float64Array
                            | Builtin::BigInt64Array
                            | Builtin::BigUint64Array
                            | Builtin::Date
                            | Builtin::Number
                            | Builtin::Boolean
                            | Builtin::String
                            | Builtin::FunctionConstructor
                    ),
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// Installs private methods, accessors and fields of `constructor` on `instance`.
    pub(super) fn run_field_initializers(
        &mut self,
        constructor: &Value,
        instance: &Value,
    ) -> Result<(), Error> {
        let Value::Object(id) = constructor else {
            return Ok(());
        };
        let info = match &self.realm.objects[self.realm.check_object(*id)?].kind {
            ObjectKind::Function(closure) => closure.class.clone(),
            _ => None,
        };
        let Some(info) = info else {
            return Ok(());
        };
        for element in &info.elements {
            match element {
                InstanceElement::Method(key, value) => {
                    self.define_data(instance, &Value::String(key.clone()), value.clone(), false)?;
                }
                InstanceElement::Accessor(key, getter, setter) => {
                    self.define_accessor(
                        instance,
                        &Value::String(key.clone()),
                        getter.clone(),
                        setter.clone(),
                        false,
                    )?;
                }
                InstanceElement::Field(..) => {}
            }
        }
        for element in &info.elements {
            if let InstanceElement::Field(key, init) = element {
                let value = match init {
                    Some(init) => {
                        let value = self.invoke(init.clone(), instance.clone(), &[])?;
                        self.name_field_value(init, &value, key)?;
                        value
                    }
                    None => Value::Undefined,
                };
                let enumerable = !matches!(key, Value::String(text) if is_private(text));
                self.define_data(instance, key, value, enumerable)?;
            }
        }
        Ok(())
    }

    fn special_binding(&self, frame: &Frame, name: &str) -> Option<EnvironmentId> {
        self.binding_scope(frame.env, name)
    }

    pub(super) fn derived_this(&mut self, frame: &Frame) -> Result<Value, Error> {
        let Some(env) = self.special_binding(frame, "%this") else {
            return Ok(frame.receiver.clone());
        };
        match self.realm.environments[env].bindings["%this"].value.clone() {
            Some(value) => Ok(value),
            None => Err(Error::reference(
                "must call super constructor before accessing 'this'",
            )),
        }
    }

    pub(super) fn new_target(&mut self, frame: &Frame) -> Value {
        self.special_binding(frame, "%nt")
            .and_then(|env| self.realm.environments[env].bindings["%nt"].value.clone())
            .unwrap_or(Value::Undefined)
    }

    pub(super) fn super_call(&mut self, args: &[Expr], frame: &Frame) -> Result<Value, Error> {
        let (Some(this_env), Some(fn_env)) = (
            self.special_binding(frame, "%this"),
            self.special_binding(frame, "%fn"),
        ) else {
            return Err(Error::syntax_detail(
                "super() is only valid in a derived constructor",
            ));
        };
        let callee = self.realm.environments[fn_env].bindings["%fn"]
            .value
            .clone()
            .unwrap_or(Value::Undefined);
        let new_target = self.realm.environments[fn_env].bindings["%nt"]
            .value
            .clone()
            .unwrap_or(Value::Undefined);
        let parent = match &callee {
            Value::Object(id) => {
                let index = self.realm.check_object(*id)?;
                self.realm.objects[index].prototype.map(Value::Object)
            }
            _ => None,
        };
        let values = self.argument_values(args, frame)?;
        let Some(parent) = parent.filter(|parent| self.is_constructor(parent)) else {
            return Err(Error::type_error("super constructor is not a constructor"));
        };
        let result = self.construct_with(parent, &values, new_target)?;
        if self.realm.environments[this_env].bindings["%this"]
            .value
            .is_some()
        {
            return Err(Error::reference(
                "super constructor may only be called once",
            ));
        }
        self.initialize(this_env, "%this", result.clone())?;
        self.run_field_initializers(&callee, &result)?;
        Ok(result)
    }

    /// Reads `super[key]` with `this` as the receiver for getters.
    pub(super) fn super_get(
        &mut self,
        key: &Expr,
        frame: &Frame,
        this: &Value,
    ) -> Result<Value, Error> {
        let key = self.expression(key, frame)?;
        let Some(env) = self.special_binding(frame, "%home") else {
            return Err(Error::syntax_detail("'super' keyword unexpected here"));
        };
        let Some(Value::Object(home)) =
            self.realm.environments[env].bindings["%home"].value.clone()
        else {
            return Ok(Value::Undefined);
        };
        let mut current = self.realm.objects[self.realm.check_object(home)?].prototype;
        let name = self.realm.property_name(&key);
        while let Some(id) = current {
            let object = &self.realm.objects[self.realm.check_object(id)?];
            if let Some((getter, _)) = object.accessors.get(&name) {
                let getter = getter.clone();
                return if getter == Value::Undefined {
                    Ok(Value::Undefined)
                } else {
                    self.invoke(getter, this.clone(), &[])
                };
            }
            if let Some(value) = object.properties.get(&name) {
                return Ok(value.clone());
            }
            current = object.prototype;
        }
        Ok(Value::Undefined)
    }

    /// Gives a constructed object the prototype of `new.target` when it differs from
    /// the constructor that actually built it.
    pub(super) fn adopt_new_target(
        &mut self,
        result: Value,
        function: &Value,
        new_target: &Value,
    ) -> Result<Value, Error> {
        if new_target != function && matches!(result, Value::Object(_)) {
            let prototype = self.get_property(new_target, "prototype")?;
            if matches!(prototype, Value::Object(_)) {
                self.set_prototype(&result, &prototype)?;
            }
        }
        Ok(result)
    }
}
