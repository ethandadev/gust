use super::{
    Binding, Builtin, Declaration, Environment, Error, Evaluator, Object, ObjectId, ObjectKind,
    Realm, Value,
};
use std::collections::HashSet;

/// The distinct brands of values accepted by Trusted Types injection sinks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrustedType {
    Html,
    Script,
    ScriptUrl,
}

impl TrustedType {
    const ALL: [Self; 3] = [Self::Html, Self::Script, Self::ScriptUrl];

    fn index(self) -> usize {
        self as usize
    }

    fn name(self) -> &'static str {
        match self {
            Self::Html => "TrustedHTML",
            Self::Script => "TrustedScript",
            Self::ScriptUrl => "TrustedScriptURL",
        }
    }

    fn create_method(self) -> &'static str {
        match self {
            Self::Html => "createHTML",
            Self::Script => "createScript",
            Self::ScriptUrl => "createScriptURL",
        }
    }
}

pub(super) struct TrustedTypePolicy {
    callbacks: [Value; 3],
}

pub(super) struct TrustedTypes {
    prototypes: [ObjectId; 3],
    policy_prototype: ObjectId,
    created_names: HashSet<String>,
    factory: ObjectId,
    default_policy: Option<ObjectId>,
}

fn append(realm: u64, objects: &mut Vec<Object>, object: Object) -> ObjectId {
    let id = ObjectId {
        realm,
        index: objects.len(),
    };
    objects.push(object);
    id
}

fn define(object: &mut Object, name: &str, value: Value, readonly: bool) {
    object.properties.insert(name.into(), value);
    object.property_order.push(name.into());
    object.non_enumerable.insert(name.into());
    if readonly {
        object.non_writable.insert(name.into());
        object.non_configurable.insert(name.into());
    }
}

fn builtin(realm: u64, builtin: Builtin) -> Value {
    Value::Object(ObjectId {
        realm,
        index: builtin as usize,
    })
}

impl TrustedTypes {
    pub(super) fn install(
        realm: u64,
        object_prototype: ObjectId,
        global: &mut Environment,
        objects: &mut Vec<Object>,
    ) -> Self {
        let mut factory = Object::new(ObjectKind::TrustedTypeFactory);
        factory.prototype = Some(object_prototype);
        let mut policy = Object::new(ObjectKind::Ordinary);
        policy.prototype = Some(object_prototype);
        for (name, method) in [
            ("createPolicy", Builtin::TrustedCreatePolicy),
            ("isHTML", Builtin::TrustedIsHtml),
            ("isScript", Builtin::TrustedIsScript),
            ("isScriptURL", Builtin::TrustedIsScriptUrl),
            ("getPropertyType", Builtin::TrustedGetPropertyType),
            ("getAttributeType", Builtin::TrustedGetAttributeType),
        ] {
            define(&mut factory, name, builtin(realm, method), false);
        }
        let prototypes = [
            (
                TrustedType::Html,
                Builtin::TrustedHtml,
                Builtin::TrustedHtmlToString,
                Builtin::TrustedCreateHtml,
            ),
            (
                TrustedType::Script,
                Builtin::TrustedScript,
                Builtin::TrustedScriptToString,
                Builtin::TrustedCreateScript,
            ),
            (
                TrustedType::ScriptUrl,
                Builtin::TrustedScriptUrl,
                Builtin::TrustedScriptUrlToString,
                Builtin::TrustedCreateScriptUrl,
            ),
        ]
        .map(|(kind, ctor, stringify, create)| {
            let constructor = builtin(realm, ctor);
            let mut prototype = Object::new(ObjectKind::Ordinary);
            prototype.prototype = Some(object_prototype);
            for (name, method) in [("toString", stringify), ("toJSON", stringify)] {
                define(&mut prototype, name, builtin(realm, method), false);
            }
            define(&mut prototype, "constructor", constructor.clone(), false);
            let prototype = append(realm, objects, prototype);
            define(
                &mut objects[ctor as usize],
                "prototype",
                Value::Object(prototype),
                true,
            );
            global.bindings.insert(
                kind.name().into(),
                Binding {
                    value: Some(constructor),
                    mode: Declaration::Var,
                },
            );
            define(
                &mut policy,
                kind.create_method(),
                builtin(realm, create),
                false,
            );
            prototype
        });
        for (kind, property) in [
            (TrustedType::Html, "emptyHTML"),
            (TrustedType::Script, "emptyScript"),
        ] {
            let mut empty = Object::new(ObjectKind::TrustedValue(kind, String::new()));
            empty.prototype = Some(prototypes[kind.index()]);
            let empty = append(realm, objects, empty);
            define(&mut factory, property, Value::Object(empty), true);
        }
        define(&mut factory, "defaultPolicy", Value::Null, true);
        let policy_prototype = append(realm, objects, policy);
        let factory = append(realm, objects, factory);
        for (name, value, mode) in [
            ("trustedTypes", Value::Object(factory), Declaration::Const),
            ("String", builtin(realm, Builtin::String), Declaration::Var),
        ] {
            global.bindings.insert(
                name.into(),
                Binding {
                    value: Some(value),
                    mode,
                },
            );
        }
        Self {
            prototypes,
            policy_prototype,
            created_names: HashSet::new(),
            factory,
            default_policy: None,
        }
    }
}

impl Realm {
    /// Returns the data in a live, correctly branded object owned by this realm.
    pub fn trusted_type_value(&self, value: &Value, expected: TrustedType) -> Option<&str> {
        let Value::Object(id) = value else {
            return None;
        };
        let index = self.check_object(*id).ok()?;
        match &self.objects[index].kind {
            ObjectKind::TrustedValue(kind, text) if *kind == expected => Some(text),
            _ => None,
        }
    }

    fn new_trusted_value(&mut self, kind: TrustedType, text: String) -> Result<Value, Error> {
        self.account_for("", &Value::String(text.clone()))?;
        let value = self.new_object(ObjectKind::TrustedValue(kind, text))?;
        let Value::Object(id) = value else {
            unreachable!()
        };
        self.objects[id.index].prototype = Some(self.trusted_types.prototypes[kind.index()]);
        Ok(value)
    }
}

impl Evaluator<'_> {
    pub(super) fn string_conversion(&mut self, input: Value) -> Result<String, Error> {
        if matches!(input, Value::Symbol(..)) {
            return Err(Error::type_error("cannot convert a symbol to a string"));
        }
        if !matches!(
            input,
            Value::Object(_)
                | Value::HostObject(_)
                | Value::HostFunction(_)
                | Value::Float32Array(_)
        ) {
            return Ok(input.to_js_string());
        }
        let to_primitive = Value::Symbol(10, None);
        let method = self.get_key(&input, &to_primitive)?;
        if !matches!(method, Value::Undefined | Value::Null) {
            let value = self.invoke(method, input, &[Value::String("string".into())])?;
            if self.is_string_primitive(&value) {
                return self.string_conversion(value);
            }
            return Err(Error::type_error(
                "Symbol.toPrimitive must return a primitive",
            ));
        }
        let to_string = self.get_property(&input, "toString")?;
        if to_string == Value::Undefined && !self.has_property(&input, "toString").unwrap_or(false)
        {
            return Ok(input.to_js_string());
        }
        if self.type_name(&to_string)? == "function" {
            let value = self.invoke(to_string, input.clone(), &[])?;
            if self.is_string_primitive(&value) {
                return self.string_conversion(value);
            }
        }
        let value_of = self.get_property(&input, "valueOf")?;
        if self.type_name(&value_of)? == "function" {
            let value = self.invoke(value_of, input, &[])?;
            if self.is_string_primitive(&value) {
                return self.string_conversion(value);
            }
        }
        Err(Error::type_error("cannot convert object to a string"))
    }

    fn is_string_primitive(&self, value: &Value) -> bool {
        !matches!(
            value,
            Value::Object(_)
                | Value::HostObject(_)
                | Value::HostFunction(_)
                | Value::Float32Array(_)
        )
    }

    pub(super) fn trusted_sink_value(
        &mut self,
        value: Value,
        kind: TrustedType,
        sink: &str,
    ) -> Result<Value, Error> {
        if let Some(text) = self.realm.trusted_type_value(&value, kind) {
            return Ok(Value::String(text.into()));
        }
        if self.host.require_trusted_types() {
            if TrustedType::ALL
                .iter()
                .any(|&kind| self.realm.trusted_type_value(&value, kind).is_some())
            {
                return Err(Error::type_error(format_args!(
                    "sink requires {}",
                    kind.name()
                )));
            }
            if let Some(policy) = self.realm.trusted_types.default_policy {
                let text = self.string_conversion(value)?;
                let args = [
                    Value::String(text),
                    Value::String(kind.name().into()),
                    Value::String(sink.into()),
                ];
                if let Some(text) = self.run_trusted_policy(Value::Object(policy), kind, &args)? {
                    return Ok(Value::String(text));
                }
            }
            return Err(Error::type_error(format_args!(
                "sink requires {}",
                kind.name()
            )));
        }
        Ok(value)
    }

    fn run_trusted_policy(
        &mut self,
        receiver: Value,
        kind: TrustedType,
        args: &[Value],
    ) -> Result<Option<String>, Error> {
        let Value::Object(id) = receiver else {
            return Err(Error::type_error("TrustedTypePolicy receiver required"));
        };
        let index = self.realm.check_object(id)?;
        let ObjectKind::TrustedTypePolicy(policy) = &self.realm.objects[index].kind else {
            return Err(Error::type_error("TrustedTypePolicy receiver required"));
        };
        let callback = policy.callbacks[kind.index()].clone();
        if callback == Value::Undefined {
            return Err(Error::type_error(
                "Trusted Types policy callback is missing",
            ));
        }
        let value = self.invoke(callback, Value::Undefined, args)?;
        if matches!(value, Value::Null | Value::Undefined) {
            return Ok(None);
        }
        self.string_conversion(value).map(Some)
    }

    fn create_trusted_policy(&mut self, args: &[Value]) -> Result<Value, Error> {
        let Some(name) = args.first() else {
            return Err(Error::type_error("policy name required"));
        };
        let name = self.string_conversion(name.clone())?;
        let mut callbacks = [Value::Undefined, Value::Undefined, Value::Undefined];
        if let Some(options) = args
            .get(1)
            .filter(|value| !matches!(value, Value::Null | Value::Undefined))
        {
            if self.is_string_primitive(options) {
                return Err(Error::type_error("policy options must be an object"));
            }
            for kind in TrustedType::ALL {
                let callback = self.get_property(options, kind.create_method())?;
                if callback != Value::Undefined && self.type_name(&callback)? != "function" {
                    return Err(Error::type_error("policy callback must be callable"));
                }
                callbacks[kind.index()] = callback;
            }
        }
        let duplicate = self.realm.trusted_types.created_names.contains(&name);
        if (name == "default" && duplicate)
            || !self.host.allow_trusted_type_policy(&name, duplicate)
        {
            return Err(Error::type_error(
                "Trusted Types policy name is not permitted",
            ));
        }
        if !duplicate {
            self.realm.account_for(&name, &Value::Undefined)?;
        }
        self.realm
            .account_for("name", &Value::String(name.clone()))?;
        let policy = self
            .realm
            .new_object(ObjectKind::TrustedTypePolicy(TrustedTypePolicy {
                callbacks,
            }))?;
        let Value::Object(id) = policy else {
            unreachable!()
        };
        let obj = &mut self.realm.objects[id.index];
        obj.prototype = Some(self.realm.trusted_types.policy_prototype);
        define(obj, "name", Value::String(name.clone()), true);
        if name == "default" {
            self.realm.trusted_types.default_policy = Some(id);
            let factory = self.realm.trusted_types.factory;
            self.realm.objects[factory.index]
                .properties
                .insert("defaultPolicy".into(), policy.clone());
        }
        self.realm.trusted_types.created_names.insert(name);
        Ok(policy)
    }

    pub(super) fn call_trusted_builtin(
        &mut self,
        builtin: Builtin,
        receiver: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        let kind = match builtin {
            Builtin::TrustedHtml | Builtin::TrustedScript | Builtin::TrustedScriptUrl => {
                return Err(Error::type_error(
                    "Trusted Types cannot be directly constructed",
                ))
            }
            Builtin::TrustedCreatePolicy
            | Builtin::TrustedGetPropertyType
            | Builtin::TrustedGetAttributeType => {
                self.require_trusted_factory(&receiver)?;
                return if builtin == Builtin::TrustedCreatePolicy {
                    self.create_trusted_policy(args)
                } else {
                    self.get_trusted_sink_type(builtin, args)
                };
            }
            Builtin::TrustedHtmlToString | Builtin::TrustedCreateHtml | Builtin::TrustedIsHtml => {
                TrustedType::Html
            }
            Builtin::TrustedScriptToString
            | Builtin::TrustedCreateScript
            | Builtin::TrustedIsScript => TrustedType::Script,
            Builtin::TrustedScriptUrlToString
            | Builtin::TrustedCreateScriptUrl
            | Builtin::TrustedIsScriptUrl => TrustedType::ScriptUrl,
            _ => unreachable!(),
        };
        match builtin {
            Builtin::TrustedHtmlToString
            | Builtin::TrustedScriptToString
            | Builtin::TrustedScriptUrlToString => self
                .realm
                .trusted_type_value(&receiver, kind)
                .map(|text| Value::String(text.into()))
                .ok_or_else(|| Error::type_error("incorrect Trusted Type receiver")),
            Builtin::TrustedIsHtml | Builtin::TrustedIsScript | Builtin::TrustedIsScriptUrl => {
                self.require_trusted_factory(&receiver)?;
                Ok(Value::Bool(args.first().is_some_and(|value| {
                    self.realm.trusted_type_value(value, kind).is_some()
                })))
            }
            _ => {
                let Some(input) = args.first() else {
                    return Err(Error::type_error("policy input required"));
                };
                let mut args = args.to_vec();
                args[0] = Value::String(self.string_conversion(input.clone())?);
                let text = self
                    .run_trusted_policy(receiver, kind, &args)?
                    .unwrap_or_default();
                self.realm.new_trusted_value(kind, text)
            }
        }
    }

    fn require_trusted_factory(&self, receiver: &Value) -> Result<(), Error> {
        if *receiver == Value::Object(self.realm.trusted_types.factory) {
            Ok(())
        } else {
            Err(Error::type_error(
                "TrustedTypePolicyFactory receiver required",
            ))
        }
    }

    fn get_trusted_sink_type(&mut self, builtin: Builtin, args: &[Value]) -> Result<Value, Error> {
        let [element, member, ..] = args else {
            return Err(Error::type_error("element and member names are required"));
        };
        let element = self
            .string_conversion(element.clone())?
            .to_ascii_lowercase();
        let member = self.string_conversion(member.clone())?;
        let element_ns = args.get(2).cloned().unwrap_or(Value::Undefined);
        let attribute_ns = args.get(3).cloned().unwrap_or(Value::Undefined);
        let element_ns = match element_ns {
            Value::Null | Value::Undefined => String::new(),
            value => self.string_conversion(value)?,
        };
        let attribute_ns = match attribute_ns {
            Value::Null | Value::Undefined => String::new(),
            value => self.string_conversion(value)?,
        };
        if !matches!(element_ns.as_str(), "" | "http://www.w3.org/1999/xhtml")
            || !attribute_ns.is_empty()
        {
            return Ok(Value::Null);
        }
        let kind = if builtin == Builtin::TrustedGetPropertyType {
            match (element.as_str(), member.as_str()) {
                (_, "innerHTML" | "outerHTML") | ("iframe", "srcdoc") => Some(TrustedType::Html),
                ("script", "text" | "textContent" | "innerText") => Some(TrustedType::Script),
                ("script", "src") => Some(TrustedType::ScriptUrl),
                _ => None,
            }
        } else {
            match (element.as_str(), member.to_ascii_lowercase().as_str()) {
                ("iframe", "srcdoc") => Some(TrustedType::Html),
                ("script", "src") => Some(TrustedType::ScriptUrl),
                _ => None,
            }
        };
        Ok(kind.map_or(Value::Null, |kind| Value::String(kind.name().into())))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Host;
    use super::*;

    #[test]
    fn trusted_types_realm_brands_and_policy_callbacks() {
        let mut realm = Realm::new();
        let html = realm
            .eval(
                r#"
            let invocations = 0;
            let policy = trustedTypes.createPolicy('page', {
                createHTML: (input, suffix) => {
                    invocations++;
                    return { toString: () => input + suffix };
                },
                createScript: input => input,
                createScriptURL: input => input
            });
            let input = {};
            input[Symbol.toPrimitive] = hint => hint;
            let html = policy.createHTML(input, ' value');
            let fake = Object.create(TrustedHTML.prototype);
            let script = policy.createScript('script');
            let url = policy.createScriptURL('/app.js');
            let denied = false;
            try { new TrustedHTML('x'); } catch (error) { denied = error instanceof TypeError; }
            let correct = invocations === 1 && denied && html instanceof TrustedHTML &&
                policy.name === 'page' && trustedTypes.isHTML(html) && !trustedTypes.isHTML(fake) &&
                !trustedTypes.isScript(html) && trustedTypes.isScript(script) &&
                trustedTypes.isScriptURL(url) && trustedTypes.isHTML(trustedTypes.emptyHTML) &&
                String(html) === 'string value' && html.toJSON() === 'string value' &&
                trustedTypes.getPropertyType('div', 'innerHTML') === 'TrustedHTML' &&
                trustedTypes.getAttributeType('SCRIPT', 'SRC') === 'TrustedScriptURL';
            correct ? html : undefined
        "#,
                &mut (),
            )
            .expect("Trusted Types evaluation");
        assert_eq!(
            realm.trusted_type_value(&html, TrustedType::Html),
            Some("string value")
        );
        assert_eq!(realm.trusted_type_value(&html, TrustedType::Script), None);
        assert_eq!(
            Realm::new().trusted_type_value(&html, TrustedType::Html),
            None
        );
    }

    #[derive(Default)]
    struct SinkHost {
        writes: Vec<Value>,
    }

    impl Host for SinkHost {
        fn get_global(&mut self, name: &str) -> Result<Option<Value>, String> {
            Ok(match name {
                "sink" => Some(Value::HostObject(1)),
                "insert" => Some(Value::HostFunction(2)),
                "window" => Some(Value::HostObject(3)),
                _ => None,
            })
        }

        fn is_global_object(&self, object: u64) -> bool {
            object == 3
        }

        fn trusted_property_sink(&self, object: u64, name: &str) -> Option<TrustedType> {
            (object == 1 && name == "innerHTML").then_some(TrustedType::Html)
        }

        fn trusted_call_sink(
            &self,
            function: u64,
            _: &Value,
            _: &[Value],
        ) -> Option<(usize, TrustedType)> {
            (function == 2).then_some((1, TrustedType::Html))
        }

        fn require_trusted_types(&self) -> bool {
            true
        }

        fn allow_trusted_type_policy(&self, name: &str, duplicate: bool) -> bool {
            !duplicate && matches!(name, "page" | "default")
        }

        fn set(&mut self, _: u64, _: &str, value: Value) -> Result<(), String> {
            self.writes.push(value);
            Ok(())
        }

        fn call(&mut self, _: u64, _: Value, args: &[Value]) -> Result<Value, String> {
            self.writes.push(args[1].clone());
            Ok(Value::Undefined)
        }
    }

    #[test]
    fn trusted_types_hosts_receive_only_checked_strings() {
        let mut realm = Realm::new();
        let mut host = SinkHost::default();
        realm.eval(r#"
            let shared = trustedTypes === window.trustedTypes;
            let p = trustedTypes.createPolicy('page', { createHTML: s => 'approved:' + s, createScript: s => s });
            let html = p.createHTML('first');
            html.toString = () => 'forged content';
            if (shared) {
                sink.innerHTML = html;
                insert('beforeend', p.createHTML('second'));
            }
        "#, &mut host).unwrap();
        assert_eq!(
            host.writes,
            vec![
                Value::String("approved:first".into()),
                Value::String("approved:second".into())
            ]
        );

        for source in [
            "sink.innerHTML = '<p>raw</p>'",
            "sink.innerHTML = p.createScript('wrong brand')",
            "insert('beforeend', Object.create(TrustedHTML.prototype))",
            "insert('beforeend')",
            "trustedTypes.createPolicy('denied', {})",
            "trustedTypes.createPolicy('page', {})",
            "p.createScriptURL('/missing-callback')",
        ] {
            let error = realm.eval(source, &mut host).expect_err(source);
            assert!(error.to_string().starts_with("TypeError:"), "{error}");
        }
        assert_eq!(host.writes.len(), 2);
        assert_eq!(
            realm
                .eval(
                    r#"
            let d = trustedTypes.createPolicy('default', {
                createHTML: (s, kind, sink) => s === 'rejected' ? null : kind + ':' + sink + ':' + s
            });
            sink.innerHTML = 'accepted';
            trustedTypes.defaultPolicy === d && String(d.createHTML('rejected')) === ''
        "#,
                    &mut host
                )
                .unwrap(),
            Value::Bool(true)
        );
        assert_eq!(
            host.writes.last(),
            Some(&Value::String("TrustedHTML:innerHTML:accepted".into()))
        );
        assert!(realm
            .eval("sink.innerHTML = 'rejected'", &mut host)
            .is_err());
        assert!(realm
            .eval("sink.innerHTML = p.createScript('accepted')", &mut host)
            .is_err());
        assert_eq!(host.writes.len(), 3);
    }
}
