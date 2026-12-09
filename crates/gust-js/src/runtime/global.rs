//! The global object.
//!
//! Every realm has one global object whose own properties are the global `var` and function
//! declarations, the standard constructors, and anything a script assigns to `globalThis`,
//! `this` (at top level) or an undeclared name. Lexical declarations (`let`, `const`, `class`)
//! live in the global environment record instead, exactly as the specification splits them.
//!
//! A host (the DOM layer) may supply its own global object through [`Host::global_object`], an
//! opaque host object such as a browser `window`. Then `globalThis`, top-level `this`, the
//! receiver of sloppy-mode functions called without one and the receiver of indirect `eval` are
//! that host object, and it behaves as an overlay over this realm's own global properties:
//!
//! * reads find the realm's global properties first, then the host's;
//! * writes of a name the host owns (`Host::has_property` is true) go to the host, any other
//!   write creates an ordinary global property in the realm, which a bare identifier then also
//!   resolves;
//! * `delete`, `in`, `Object.keys` and `for...in` see both.
//!
//! So `window === globalThis`, `window.foo = 1; foo`, `var bar; window.bar` and
//! `window.hasOwnProperty('bar')` all behave as in a browser.

use super::*;

impl Evaluator<'_> {
    /// The realm's own global object, a plain script-visible object.
    pub(super) fn engine_global(&self) -> ObjectId {
        self.realm
            .global_object
            .expect("the realm creates its global object before running code")
    }

    /// The value of `globalThis`: the host's global object when it supplies one.
    pub(super) fn global_this(&self) -> Value {
        match self.host.global_object() {
            Some(value) => value,
            None => Value::Object(self.engine_global()),
        }
    }

    /// Reads an own property of the realm's global object, running a getter if it has one.
    pub(super) fn global_own(&mut self, name: &str) -> Result<Option<Value>, Error> {
        let global = self.engine_global();
        let object = &self.realm.objects[global.index];
        if let Some((getter, _)) = object.accessors.get(name) {
            let getter = getter.clone();
            let receiver = self.global_this();
            return if getter == Value::Undefined {
                Ok(Some(Value::Undefined))
            } else {
                self.invoke(getter, receiver, &[]).map(Some)
            };
        }
        Ok(object.properties.get(name).cloned())
    }

    /// Resolves an identifier that no scope binds: global properties, then the host's names.
    pub(super) fn resolve_global(&mut self, name: &str) -> Result<Option<Value>, Error> {
        if let Some(value) = self.global_own(name)? {
            if name == "globalThis" {
                return Ok(Some(self.global_this()));
            }
            return Ok(Some(value));
        }
        if let Some(value) = self.host.get_global(name).map_err(Error::host)? {
            return check_size(value).map(Some);
        }
        // Inherited properties of the global object (`Object.prototype`): `hasOwnProperty`, ...
        let global = Value::Object(self.engine_global());
        if self.has_property(&global, name)? {
            return self.get_property(&global, name).map(Some);
        }
        Ok(None)
    }

    /// Assigns to an identifier that no scope binds (sloppy mode creates a global property).
    pub(super) fn assign_global(&mut self, name: &str, value: Value) -> Result<(), Error> {
        let global = self.engine_global();
        let exists = self.realm.objects[global.index]
            .properties
            .contains_key(name);
        if !exists {
            if let Some(Value::HostObject(object)) = self.host.global_object() {
                // The host may own the name (an event handler property, say).
                return self.set_property(&Value::HostObject(object), name, value);
            }
        }
        self.set_property(&Value::Object(global), name, value)
    }

    /// Creates the property a global `var` or function declaration declares, if absent.
    pub(super) fn declare_global_var(&mut self, name: &str) -> Result<(), Error> {
        let global = self.engine_global();
        if self.realm.objects[global.index]
            .properties
            .contains_key(name)
        {
            return Ok(());
        }
        self.realm.account_for(name, &Value::Undefined)?;
        let object = &mut self.realm.objects[global.index];
        object.properties.insert(name.into(), Value::Undefined);
        object.property_order.push(name.into());
        // Declared variables and functions cannot be deleted.
        object.non_configurable.insert(name.into());
        Ok(())
    }

    /// Stores the value of a declared global variable or function.
    pub(super) fn initialize_global(&mut self, name: &str, value: Value) -> Result<(), Error> {
        self.realm.account_for("", &value)?;
        let global = self.engine_global();
        let object = &mut self.realm.objects[global.index];
        if let Some((_, setter)) = object.accessors.get(name).cloned() {
            let receiver = self.global_this();
            if setter != Value::Undefined {
                self.invoke(setter, receiver, &[value])?;
            }
            return Ok(());
        }
        if object.non_writable.contains(name) {
            return Ok(());
        }
        if !object.properties.contains_key(name) {
            object.property_order.push(name.into());
        }
        object.properties.insert(name.into(), value);
        Ok(())
    }

    /// A lexical declaration may not shadow a non-configurable global property.
    pub(super) fn check_global_restricted(&self, name: &str) -> Result<(), Error> {
        let object = &self.realm.objects[self.engine_global().index];
        if object.non_configurable.contains(name) && object.properties.contains_key(name) {
            return Err(super::redeclaration(name));
        }
        Ok(())
    }
}

impl Realm {
    /// Moves the bindings the standard library installed in the global environment onto the
    /// global object, as non-enumerable properties (the standard library is not enumerable).
    pub(super) fn migrate_global_bindings(&mut self) {
        let global = self.global_object.expect("global object exists");
        let mut names: Vec<String> = self.environments[0].bindings.keys().cloned().collect();
        names.sort();
        for name in names {
            let Some(binding) = self.environments[0].bindings.remove(&name) else {
                continue;
            };
            let Some(value) = binding.value else { continue };
            let object = &mut self.objects[global.index];
            if !object.properties.contains_key(&name) {
                object.property_order.push(name.clone());
            }
            object.properties.insert(name.clone(), value);
            object.non_enumerable.insert(name.clone());
            if binding.mode == Declaration::Const {
                object.non_writable.insert(name.clone());
                if matches!(name.as_str(), "undefined" | "NaN" | "Infinity") {
                    object.non_configurable.insert(name);
                }
            }
        }
    }

    /// Installs a standard-library global: a writable, configurable, non-enumerable property.
    pub(super) fn global_binding(&mut self, name: &str, value: Value) {
        let Some(global) = self.global_object else {
            self.environments[0].bindings.insert(
                name.into(),
                Binding {
                    value: Some(value),
                    mode: Declaration::Var,
                },
            );
            return;
        };
        let object = &mut self.objects[global.index];
        if !object.properties.contains_key(name) {
            object.property_order.push(name.into());
        }
        object.properties.insert(name.into(), value);
        object.non_enumerable.insert(name.into());
    }
}
