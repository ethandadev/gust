use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use super::parser::{
    self, collect_variables, declarator_names, has_use_strict_directive, ArrayItem, Binary,
    Bindings, Declaration, Declarator, Expr, ExprKind, ForInitializer, ForLoop, ForOfLoop,
    ForOfTarget, Function, FunctionKind, Pattern, Stmt, SwitchCase, Unary,
};
use super::{
    number_string, Error, Failure, Host, ObjectId, Value, MAX_SOURCE_BYTES, MAX_STEPS,
    MAX_STRING_BYTES,
};

// The engine has no garbage collector, so these caps bound a realm's lifetime allocation.
// Loading the real YouTube mobile bundle creates roughly 100,000 objects, so the caps leave
// an order of magnitude of headroom for a running page while keeping a hostile script's worst
// case (a few hundred megabytes) finite.
const MAX_ENVIRONMENTS: usize = 1_048_576;
const MAX_OBJECTS: usize = 1_048_576;
const MAX_PROPERTIES: usize = 262_144;
const MAX_STORAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_CALL_DEPTH: usize = 400;
const MAX_EXECUTION_NESTING: usize = 6_000;

static SYMBOL_REGISTRY: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();

static NEXT_SYMBOL: AtomicU64 = AtomicU64::new(100);

static NEXT_REALM: AtomicU64 = AtomicU64::new(1);

type EnvironmentId = usize;

#[path = "modules.rs"]
mod modules;
pub use modules::DynamicImportRequest;
use modules::{DynamicImports, ModuleBinding, ModuleRecord};
use native::Native;

#[path = "promise.rs"]
mod promise;
mod proxy;
use promise::{PromiseCallback, PromiseJob, PromiseState};

mod async_function;

mod bigint_ops;
mod binary;
mod classes;
pub(crate) mod coroutine;
mod date;
mod direct_eval;
mod global;
mod iterators;
mod stack_trace;
use stack_trace::SkipFrames;
mod json;
mod library;
mod native;
mod objects;
mod regexp;
mod stdlib;
mod task;
mod trusted_types;
pub use trusted_types::TrustedType;
use trusted_types::{TrustedTypePolicy, TrustedTypes};

pub struct Realm {
    id: u64,
    environments: Vec<Environment>,
    objects: Vec<Object>,
    stored_bytes: usize,
    /// Counts environments that became reachable from closures or continuations.
    capture_epoch: u64,
    function_prototype: Option<ObjectId>,
    string_prototype: Option<ObjectId>,
    number_prototype: Option<ObjectId>,
    boolean_prototype: Option<ObjectId>,
    symbol_prototype: Option<ObjectId>,
    bigint_prototype: Option<ObjectId>,
    /// Symbols that have been used as property keys, by id.
    symbol_keys: HashMap<u64, Value>,
    intrinsics: HashMap<&'static str, ObjectId>,
    global_object: Option<ObjectId>,
    tasks: Vec<Option<Box<task::Task>>>,
    free_tasks: Vec<usize>,
    live_tasks: usize,
    modules: HashMap<String, ModuleRecord>,
    dynamic_imports: DynamicImports,
    promise_prototype: ObjectId,
    jobs: VecDeque<PromiseJob>,
    /// Frozen template objects, one per tagged-template site.
    template_objects: HashMap<u64, Value>,
    pending_promise_reactions: usize,
    trusted_types: TrustedTypes,
}

impl Default for Realm {
    fn default() -> Self {
        Self::new()
    }
}

impl Realm {
    /// `Object.prototype`, which the builtin table places right after the constructors.
    fn object_prototype_id(&self) -> ObjectId {
        ObjectId {
            realm: self.id,
            index: Builtin::ALL.len(),
        }
    }

    pub fn new() -> Self {
        let mut global = Environment::new(None, 0);
        for (name, value) in [
            ("undefined", Value::Undefined),
            ("NaN", Value::Number(f64::NAN)),
            ("Infinity", Value::Number(f64::INFINITY)),
        ] {
            global.bindings.insert(
                name.into(),
                Binding {
                    value: Some(value),
                    mode: Declaration::Const,
                },
            );
        }
        let id = NEXT_REALM.fetch_add(1, AtomicOrdering::Relaxed);
        global.bindings.insert(
            "Object".into(),
            Binding {
                value: Some(Value::Object(ObjectId {
                    realm: id,
                    index: Builtin::Object as usize,
                })),
                mode: Declaration::Var,
            },
        );
        global.bindings.insert(
            "Symbol".into(),
            Binding {
                value: Some(Value::Object(ObjectId {
                    realm: id,
                    index: Builtin::Symbol as usize,
                })),
                mode: Declaration::Var,
            },
        );
        global.bindings.insert(
            "Array".into(),
            Binding {
                value: Some(Value::Object(ObjectId {
                    realm: id,
                    index: Builtin::Array as usize,
                })),
                mode: Declaration::Var,
            },
        );
        global.bindings.insert(
            "Date".into(),
            Binding {
                value: Some(Value::Object(ObjectId {
                    realm: id,
                    index: Builtin::Date as usize,
                })),
                mode: Declaration::Var,
            },
        );
        global.bindings.insert(
            "Math".into(),
            Binding {
                value: Some(Value::Object(ObjectId {
                    realm: id,
                    index: Builtin::Math as usize,
                })),
                mode: Declaration::Var,
            },
        );
        global.bindings.insert(
            "Set".into(),
            Binding {
                value: Some(Value::Object(ObjectId {
                    realm: id,
                    index: Builtin::Set as usize,
                })),
                mode: Declaration::Var,
            },
        );
        global.bindings.insert(
            "RegExp".into(),
            Binding {
                value: Some(Value::Object(ObjectId {
                    realm: id,
                    index: Builtin::RegExp as usize,
                })),
                mode: Declaration::Var,
            },
        );
        global.bindings.insert(
            "Map".into(),
            Binding {
                value: Some(Value::Object(ObjectId {
                    realm: id,
                    index: Builtin::MapConstructor as usize,
                })),
                mode: Declaration::Var,
            },
        );
        for (name, builtin) in [("WeakMap", Builtin::WeakMap), ("WeakSet", Builtin::WeakSet)] {
            global.bindings.insert(
                name.into(),
                Binding {
                    value: Some(Value::Object(ObjectId {
                        realm: id,
                        index: builtin as usize,
                    })),
                    mode: Declaration::Var,
                },
            );
        }
        for (name, builtin) in [
            ("Promise", Builtin::Promise),
            ("JSON", Builtin::Json),
            ("queueMicrotask", Builtin::QueueMicrotask),
            ("Error", Builtin::Error),
            ("TypeError", Builtin::TypeError),
            ("ReferenceError", Builtin::ReferenceError),
            ("RangeError", Builtin::RangeError),
            ("SyntaxError", Builtin::SyntaxError),
            ("URIError", Builtin::URIError),
            ("EvalError", Builtin::EvalError),
        ] {
            global.bindings.insert(
                name.into(),
                Binding {
                    value: Some(Value::Object(ObjectId {
                        realm: id,
                        index: builtin as usize,
                    })),
                    mode: Declaration::Var,
                },
            );
        }
        let mut objects: Vec<Object> = Builtin::ALL
            .iter()
            .copied()
            .map(|builtin| Object::new(ObjectKind::Builtin(builtin)))
            .collect();
        objects[Builtin::Math as usize].kind = ObjectKind::Math;
        let prototype = ObjectId {
            realm: id,
            index: objects.len(),
        };
        objects.push(Object::new(ObjectKind::Ordinary));
        let mut json = Object::new(ObjectKind::Ordinary);
        json.prototype = Some(prototype);
        json.properties.insert(
            "parse".into(),
            Value::Object(ObjectId {
                realm: id,
                index: Builtin::JsonParse as usize,
            }),
        );
        json.property_order.push("parse".into());
        json.non_enumerable.insert("parse".into());
        objects[Builtin::Json as usize] = json;
        objects[prototype.index].properties.insert(
            "hasOwnProperty".into(),
            Value::Object(ObjectId {
                realm: id,
                index: Builtin::ObjectHasOwnProperty as usize,
            }),
        );
        objects[prototype.index]
            .property_order
            .push("hasOwnProperty".into());
        objects[prototype.index]
            .non_enumerable
            .insert("hasOwnProperty".into());
        objects[Builtin::Object as usize]
            .properties
            .insert("prototype".into(), Value::Object(prototype));
        let array_prototype = ObjectId {
            realm: id,
            index: objects.len(),
        };
        let mut array_proto = Object::new(ObjectKind::Array { length: 0 });
        array_proto.prototype = Some(prototype);
        array_proto.properties.insert(
            "constructor".into(),
            Value::Object(ObjectId {
                realm: id,
                index: Builtin::Array as usize,
            }),
        );
        objects.push(array_proto);
        objects[Builtin::Array as usize]
            .properties
            .insert("prototype".into(), Value::Object(array_prototype));
        binary::initialize(id, &mut global, &mut objects, prototype);
        let mut error_prototype = prototype;
        for (name, builtin) in [
            ("Error", Builtin::Error),
            ("TypeError", Builtin::TypeError),
            ("ReferenceError", Builtin::ReferenceError),
            ("RangeError", Builtin::RangeError),
            ("SyntaxError", Builtin::SyntaxError),
            ("URIError", Builtin::URIError),
            ("EvalError", Builtin::EvalError),
        ] {
            let id = ObjectId {
                realm: id,
                index: objects.len(),
            };
            let mut error_proto = Object::new(ObjectKind::Ordinary);
            error_proto.prototype = Some(error_prototype);
            for (key, value) in [
                ("name", Value::String(name.into())),
                ("message", Value::String(String::new())),
                (
                    "constructor",
                    Value::Object(ObjectId {
                        realm: id.realm,
                        index: builtin as usize,
                    }),
                ),
            ] {
                error_proto.properties.insert(key.into(), value);
                error_proto.property_order.push(key.into());
                error_proto.non_enumerable.insert(key.into());
            }
            if builtin == Builtin::Error {
                error_proto.properties.insert(
                    "toString".into(),
                    Value::Object(ObjectId {
                        realm: id.realm,
                        index: Builtin::ErrorToString as usize,
                    }),
                );
                error_proto.property_order.push("toString".into());
                error_proto.non_enumerable.insert("toString".into());
                error_prototype = id;
            }
            objects.push(error_proto);
            objects[builtin as usize]
                .properties
                .insert("prototype".into(), Value::Object(id));
        }
        for (index, name) in [
            "asyncIterator",
            "hasInstance",
            "isConcatSpreadable",
            "iterator",
            "match",
            "matchAll",
            "replace",
            "search",
            "species",
            "split",
            "toPrimitive",
            "toStringTag",
            "unscopables",
        ]
        .iter()
        .enumerate()
        {
            objects[Builtin::Symbol as usize].properties.insert(
                (*name).into(),
                Value::Symbol(index as u64, Some(format!("Symbol.{name}"))),
            );
        }
        let promise_prototype = promise::install(id, prototype, &mut objects);
        let trusted_types = TrustedTypes::install(id, prototype, &mut global, &mut objects);
        let mut realm = Self {
            id,
            environments: vec![global],
            objects,
            stored_bytes: 0,
            capture_epoch: 0,
            function_prototype: None,
            string_prototype: None,
            number_prototype: None,
            boolean_prototype: None,
            symbol_prototype: None,
            bigint_prototype: None,
            symbol_keys: HashMap::new(),
            intrinsics: HashMap::new(),
            global_object: None,
            tasks: Vec::new(),
            free_tasks: Vec::new(),
            live_tasks: 0,
            modules: HashMap::new(),
            dynamic_imports: DynamicImports::default(),
            promise_prototype,
            jobs: VecDeque::new(),
            template_objects: HashMap::new(),
            pending_promise_reactions: 0,
            trusted_types,
        };
        realm.install_natives();
        realm.migrate_global_bindings();
        realm.run_prelude();
        realm
    }

    /// Evaluates the JavaScript half of the standard library, then drops its hook.
    fn run_prelude(&mut self) {
        const PRELUDES: [&str; 3] = [
            include_str!("prelude.js"),
            include_str!("prelude_iterator.js"),
            include_str!("prelude_intl.js"),
        ];
        for prelude in PRELUDES {
            if let Err(error) = self.eval_with_url(prelude, PRELUDE_URL, &mut ()) {
                panic!("standard library prelude failed: {error:?}");
            }
        }
        if let Some(global) = self.global_object {
            let object = &mut self.objects[global.index];
            for hook in [
                "__gustDefineGlobal",
                "__gustCaptureStack",
                "__gustUtf8Encode",
                "__gustUtf8Decode",
                "__gustTimeZone",
                "__gustZoneAbbr",
                "__gustDynamicFunction",
            ] {
                object.properties.remove(hook);
                object.property_order.retain(|name| name != hook);
                object.non_enumerable.remove(hook);
            }
        }
    }

    /// Evaluates one classic script in this persistent realm.
    pub fn eval(&mut self, source: &str, host: &mut impl Host) -> Result<Value, Error> {
        self.eval_with_url(source, "", host)
    }

    /// Evaluates a classic script with a source URL for resolving dynamic imports.
    pub fn eval_with_url(
        &mut self,
        source: &str,
        url: &str,
        host: &mut impl Host,
    ) -> Result<Value, Error> {
        crate::stack::with_large_stack(|| self.eval_on_engine_stack(source, url, host))
    }

    fn eval_on_engine_stack(
        &mut self,
        source: &str,
        url: &str,
        host: &mut impl Host,
    ) -> Result<Value, Error> {
        if source.len() > MAX_SOURCE_BYTES {
            return Err(Error::limit("source size"));
        }
        let (statements, script) = parser::parse_with_source(source, url)?;
        let mut evaluator = Evaluator::new(self, host);
        evaluator.trace.push(TraceFrame {
            callee: Value::Undefined,
            function: None,
            source: script,
            pos: 0,
        });
        evaluator.strict = has_use_strict_directive(&statements);
        let frame = Frame {
            env: 0,
            receiver: evaluator.global_this(),
        };
        evaluator.prepare_scope(&statements, &frame, true)?;
        Ok(evaluator.statements(&statements, &frame)?.value())
    }

    /// Calls a live callback retained by the host within this realm.
    pub fn call(
        &mut self,
        function: Value,
        receiver: Value,
        arguments: &[Value],
        host: &mut impl Host,
    ) -> Result<Value, Error> {
        if arguments.len() > MAX_PROPERTIES {
            return Err(Error::limit("call arguments"));
        }
        crate::stack::with_large_stack(|| {
            Evaluator::new(self, host).invoke(function, receiver, arguments)
        })
    }

    /// Allocates a plain JavaScript object with the supplied own data properties.
    pub fn host_record(&mut self, properties: &[(&str, Value)]) -> Result<Value, Error> {
        let Value::Object(id) = self.new_object(ObjectKind::Ordinary)? else {
            unreachable!();
        };
        for (key, value) in properties {
            self.account_for(key, value)?;
            let object = &mut self.objects[id.index];
            if !object.properties.contains_key(*key) {
                object.property_order.push((*key).into());
            }
            object.properties.insert((*key).into(), value.clone());
        }
        Ok(Value::Object(id))
    }

    fn environment(
        &mut self,
        parent: EnvironmentId,
        variable_scope: bool,
    ) -> Result<EnvironmentId, Error> {
        if self.environments.len() >= MAX_ENVIRONMENTS {
            return Err(Error::limit("scope count"));
        }
        let id = self.environments.len();
        let variables = if variable_scope {
            id
        } else {
            self.environments[parent].variables
        };
        let mut environment = Environment::new(Some(parent), variables);
        environment.module_code = self.environments[parent].module_code;
        environment.import_meta = self.environments[parent].import_meta;
        self.environments.push(environment);
        Ok(id)
    }

    fn capture(&mut self, mut id: EnvironmentId) {
        loop {
            let environment = &mut self.environments[id];
            if environment.captured {
                return;
            }
            environment.captured = true;
            self.capture_epoch += 1;
            let Some(parent) = environment.parent else {
                return;
            };
            id = parent;
        }
    }

    fn new_object(&mut self, kind: ObjectKind) -> Result<Value, Error> {
        if self.objects.len() >= MAX_OBJECTS {
            return Err(Error::limit("object count"));
        }
        let id = ObjectId {
            realm: self.id,
            index: self.objects.len(),
        };
        let is_array = matches!(kind, ObjectKind::Array { .. });
        let callable = matches!(
            kind,
            ObjectKind::Function(_)
                | ObjectKind::BoundFunction { .. }
                | ObjectKind::PromiseCallback(_)
                | ObjectKind::Native(_)
        );
        let named = match &kind {
            ObjectKind::MapCollection { .. } => Some("Map.prototype"),
            ObjectKind::Set { .. } => Some("Set.prototype"),
            ObjectKind::Regex { .. } => Some("RegExp.prototype"),
            ObjectKind::WeakCollection { is_map: true, .. } => Some("WeakMap.prototype"),
            ObjectKind::WeakCollection { .. } => Some("WeakSet.prototype"),
            ObjectKind::MapIterator { .. } | ObjectKind::SetIterator { .. } => {
                Some("%IteratorPrototype%")
            }
            ObjectKind::ArrayIterator { .. } => Some("%ArrayIteratorPrototype%"),
            ObjectKind::StringIterator { .. } => Some("%StringIteratorPrototype%"),
            ObjectKind::Primitive(Value::Number(_)) => Some("Number.prototype"),
            ObjectKind::Primitive(Value::Bool(_)) => Some("Boolean.prototype"),
            ObjectKind::Primitive(Value::String(_)) => Some("String.prototype"),
            ObjectKind::Primitive(Value::BigInt(_)) => Some("BigInt.prototype"),
            _ => None,
        };
        let mut object = Object::new(kind);
        object.prototype = if let Some(prototype) = named.and_then(|name| self.intrinsics.get(name))
        {
            Some(*prototype)
        } else if callable && self.function_prototype.is_some() {
            self.function_prototype
        } else {
            Some(ObjectId {
                realm: self.id,
                index: Builtin::ALL.len() + usize::from(is_array),
            })
        };
        self.objects.push(object);
        Ok(Value::Object(id))
    }

    fn check_object(&self, id: ObjectId) -> Result<usize, Error> {
        if id.realm != self.id || id.index >= self.objects.len() {
            return Err(Error::type_error("object belongs to a different realm"));
        }
        Ok(id.index)
    }

    fn builtin(&self, builtin: Builtin) -> Value {
        Value::Object(ObjectId {
            realm: self.id,
            index: builtin as usize,
        })
    }

    fn account_for(&mut self, key: &str, value: &Value) -> Result<(), Error> {
        let bytes = match value {
            Value::String(text) if text.len() > MAX_STRING_BYTES => {
                return Err(Error::limit("string size"));
            }
            Value::String(text) => text.len(),
            _ => 0,
        };
        let total = self
            .stored_bytes
            .saturating_add(key.len())
            .saturating_add(bytes);
        if total > MAX_STORAGE_BYTES {
            return Err(Error::limit("stored values"));
        }
        self.stored_bytes = total;
        Ok(())
    }
}

struct Environment {
    parent: Option<EnvironmentId>,
    variables: EnvironmentId,
    bindings: HashMap<String, Binding>,
    captured: bool,
    module_code: bool,
    module_scope: bool,
    import_meta: Option<ObjectId>,
    imports: HashMap<String, ModuleBinding>,
}

impl Environment {
    fn new(parent: Option<EnvironmentId>, variables: EnvironmentId) -> Self {
        Self {
            parent,
            variables,
            bindings: HashMap::new(),
            captured: false,
            module_code: false,
            module_scope: false,
            import_meta: None,
            imports: HashMap::new(),
        }
    }
}

#[derive(Clone)]
struct Binding {
    value: Option<Value>,
    mode: Declaration,
}

struct Object {
    kind: ObjectKind,
    properties: HashMap<String, Value>,
    property_order: Vec<String>,
    non_enumerable: HashSet<String>,
    non_configurable: HashSet<String>,
    non_writable: HashSet<String>,
    accessors: HashMap<String, (Value, Value)>,
    prototype: Option<ObjectId>,
    module_exports: Option<HashMap<String, ModuleBinding>>,
    extensible: bool,
    /// For closures: `length` and `name` start out virtual (computed from the function) and
    /// become ordinary own properties the first time a script observes or changes them
    /// through reflection, so that they can be deleted and redefined.
    function_props_realized: bool,
    /// For Map and Set once they grow past a few entries: key to position in the entry list,
    /// so that lookups are constant time. Always kept in step with the entries when present.
    lookup: Option<HashMap<CollectionKey, usize>>,
}

/// A hashable stand-in for a Map or Set key, equal exactly when SameValueZero is.
#[derive(PartialEq, Eq, Hash)]
enum CollectionKey {
    Undefined,
    Null,
    Bool(bool),
    Number(u64),
    String(String),
    Symbol(u64),
    BigInt(String),
    Object(u64, usize),
    Host(u64),
    HostFunction(u64),
    Float32(usize),
}

impl CollectionKey {
    fn of(value: &Value) -> Self {
        match value {
            Value::Undefined => Self::Undefined,
            Value::Null => Self::Null,
            Value::Bool(flag) => Self::Bool(*flag),
            Value::Number(number) if number.is_nan() => Self::Number(f64::NAN.to_bits()),
            Value::Number(number) if *number == 0.0 => Self::Number(0),
            Value::Number(number) => Self::Number(number.to_bits()),
            Value::String(text) => Self::String(text.clone()),
            Value::Symbol(id, _) => Self::Symbol(*id),
            Value::BigInt(_) => Self::BigInt(value.to_js_string()),
            Value::Object(id) => Self::Object(id.realm, id.index),
            Value::HostObject(id) => Self::Host(*id),
            Value::HostFunction(id) => Self::HostFunction(*id),
            Value::Float32Array(data) => Self::Float32(Rc::as_ptr(data) as *const () as usize),
        }
    }
}

/// Entries beyond which a Map or Set builds its hash index.
const LOOKUP_THRESHOLD: usize = 16;

impl Object {
    fn collection_len(&self) -> usize {
        match &self.kind {
            ObjectKind::MapCollection { entries } => entries.len(),
            ObjectKind::Set { values } => values.len(),
            _ => 0,
        }
    }

    fn collection_key_at(&self, position: usize) -> Option<&Value> {
        match &self.kind {
            ObjectKind::MapCollection { entries } => entries
                .get(position)
                .and_then(|entry| entry.as_ref())
                .map(|(key, _)| key),
            ObjectKind::Set { values } => values.get(position).and_then(|value| value.as_ref()),
            _ => None,
        }
    }

    /// The position of `key` among the entries of a Map or Set (SameValueZero).
    fn collection_find(&mut self, key: &Value) -> Option<usize> {
        let length = self.collection_len();
        if length <= LOOKUP_THRESHOLD {
            return (0..length).find(|&position| {
                self.collection_key_at(position)
                    .is_some_and(|stored| same_value_zero(stored, key))
            });
        }
        if self.lookup.is_none() {
            let mut table = HashMap::with_capacity(length);
            for position in 0..length {
                if let Some(stored) = self.collection_key_at(position) {
                    table.insert(CollectionKey::of(stored), position);
                }
            }
            self.lookup = Some(table);
        }
        self.lookup
            .as_ref()
            .and_then(|table| table.get(&CollectionKey::of(key)).copied())
    }

    fn collection_added(&mut self, key: &Value, position: usize) {
        if let Some(table) = self.lookup.as_mut() {
            table.insert(CollectionKey::of(key), position);
        }
    }

    fn collection_removed(&mut self, key: &Value) {
        if let Some(table) = self.lookup.as_mut() {
            table.remove(&CollectionKey::of(key));
        }
    }
}

impl Object {
    fn new(kind: ObjectKind) -> Self {
        Self {
            kind,
            properties: HashMap::new(),
            property_order: Vec::new(),
            non_enumerable: HashSet::new(),
            non_configurable: HashSet::new(),
            non_writable: HashSet::new(),
            accessors: HashMap::new(),
            prototype: None,
            module_exports: None,
            extensible: true,
            function_props_realized: false,
            lookup: None,
        }
    }
}

enum ObjectKind {
    Ordinary,
    Date(f64),
    Generator {
        task: Option<usize>,
        status: task::GeneratorStatus,
    },
    AsyncGenerator {
        task: Option<usize>,
        status: task::GeneratorStatus,
        queue: VecDeque<(task::Resume, ObjectId)>,
    },
    Arguments {
        env: EnvironmentId,
        mapped: HashMap<String, String>,
    },
    Set {
        values: Vec<Option<Value>>,
    },
    SetIterator {
        set: ObjectId,
        index: usize,
    },
    MapCollection {
        entries: Vec<Option<(Value, Value)>>,
    },
    WeakCollection {
        is_map: bool,
        entries: Vec<(Value, Value)>,
    },
    MapIterator {
        map: ObjectId,
        index: usize,
        mode: u8,
    },
    Math,
    /// A Proxy exotic object; a revoked proxy has no target or handler.
    Proxy {
        target: Option<ObjectId>,
        handler: Option<ObjectId>,
        callable: bool,
        constructor: bool,
    },
    /// The `revoke` function returned by `Proxy.revocable`.
    ProxyRevoker(Option<ObjectId>),
    Regex {
        source: String,
        flags: String,
    },
    Array {
        length: u32,
    },
    ArrayBuffer(Vec<u8>),
    TypedArray(binary::ByteView),
    Function(Closure),
    BoundFunction {
        target: Value,
        receiver: Value,
        args: Vec<Value>,
    },
    TrustedTypeFactory,
    TrustedTypePolicy(TrustedTypePolicy),
    TrustedValue(TrustedType, String),
    Promise(PromiseState),
    PromiseCallback(PromiseCallback),
    Builtin(Builtin),
    Native(Native),
    /// The object `globalThis` evaluates to; it reflects the global bindings.
    GlobalObject,
    /// A Number, String, Boolean or Symbol wrapper object.
    Primitive(Value),
    ArrayIterator {
        target: Value,
        index: u64,
        /// 0 keys, 1 values, 2 entries.
        mode: u8,
        done: bool,
    },
    StringIterator {
        text: String,
        position: usize,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Builtin {
    Error,
    TypeError,
    ReferenceError,
    RangeError,
    SyntaxError,
    URIError,
    EvalError,
    ErrorToString,
    Proxy,
    WeakMap,
    WeakSet,
    WeakGet,
    WeakSetEntry,
    WeakAdd,
    WeakHas,
    WeakDelete,
    MapConstructor,
    MapSet,
    MapGet,
    MapHas,
    MapDelete,
    MapClear,
    MapEntries,
    MapKeys,
    MapValues,
    MapForEach,
    MapIteratorNext,
    RegExp,
    RegExpTest,
    Set,
    SetAdd,
    SetHas,
    SetDelete,
    SetClear,
    SetValues,
    SetForEach,
    SetIteratorNext,
    Push,
    Pop,
    Concat,
    Some,
    Every,
    Filter,
    Reduce,
    Includes,
    Find,
    ForEach,
    Map,
    Split,
    Object,
    ObjectKeys,
    ObjectAssign,
    ObjectCreate,
    ObjectGetPrototypeOf,
    ObjectSetPrototypeOf,
    ArrayBuffer,
    ArrayBufferIsView,
    Uint8Array,
    Float32Array,
    Int8Array,
    Uint8ClampedArray,
    Int16Array,
    Uint16Array,
    Int32Array,
    Uint32Array,
    Float64Array,
    BigInt64Array,
    BigUint64Array,
    BigInt,
    Symbol,
    SymbolFor,
    SymbolKeyFor,
    ObjectGetOwnPropertySymbols,
    Array,
    ArrayIsArray,
    ObjectDefineProperty,
    ObjectGetOwnPropertyNames,
    ObjectGetOwnPropertyDescriptor,
    ObjectHasOwnProperty,
    FunctionCall,
    FunctionBind,
    Date,
    DateNow,
    StringSlice,
    StringTrim,
    StringIndexOf,
    StringToLowerCase,
    StringToUpperCase,
    NumberToString,
    Math,
    MathFloor,
    MathClz32,
    MathLog,
    MathMin,
    MathRandom,
    Promise,
    PromiseResolve,
    PromiseReject,
    PromiseThen,
    PromiseCatch,
    PromiseFinally,
    PromiseAll,
    PromiseRace,
    QueueMicrotask,
    Json,
    JsonParse,
    TrustedHtml,
    TrustedScript,
    TrustedScriptUrl,
    TrustedCreatePolicy,
    TrustedCreateHtml,
    TrustedCreateScript,
    TrustedCreateScriptUrl,
    TrustedIsHtml,
    TrustedIsScript,
    TrustedIsScriptUrl,
    TrustedHtmlToString,
    TrustedScriptToString,
    TrustedScriptUrlToString,
    TrustedGetPropertyType,
    TrustedGetAttributeType,
    String,
    Number,
    Boolean,
    FunctionConstructor,
}

impl Builtin {
    const ALL: &'static [Self] = &[
        Self::Error,
        Self::TypeError,
        Self::ReferenceError,
        Self::RangeError,
        Self::SyntaxError,
        Self::URIError,
        Self::EvalError,
        Self::ErrorToString,
        Self::Proxy,
        Self::WeakMap,
        Self::WeakSet,
        Self::WeakGet,
        Self::WeakSetEntry,
        Self::WeakAdd,
        Self::WeakHas,
        Self::WeakDelete,
        Self::MapConstructor,
        Self::MapSet,
        Self::MapGet,
        Self::MapHas,
        Self::MapDelete,
        Self::MapClear,
        Self::MapEntries,
        Self::MapKeys,
        Self::MapValues,
        Self::MapForEach,
        Self::MapIteratorNext,
        Self::RegExp,
        Self::RegExpTest,
        Self::Set,
        Self::SetAdd,
        Self::SetHas,
        Self::SetDelete,
        Self::SetClear,
        Self::SetValues,
        Self::SetForEach,
        Self::SetIteratorNext,
        Self::Push,
        Self::Pop,
        Self::Concat,
        Self::Some,
        Self::Every,
        Self::Filter,
        Self::Reduce,
        Self::Includes,
        Self::Find,
        Self::ForEach,
        Self::Map,
        Self::Split,
        Self::Object,
        Self::ObjectKeys,
        Self::ObjectAssign,
        Self::ObjectCreate,
        Self::ObjectGetPrototypeOf,
        Self::ObjectSetPrototypeOf,
        Self::ArrayBuffer,
        Self::ArrayBufferIsView,
        Self::Uint8Array,
        Self::Float32Array,
        Self::Int8Array,
        Self::Uint8ClampedArray,
        Self::Int16Array,
        Self::Uint16Array,
        Self::Int32Array,
        Self::Uint32Array,
        Self::Float64Array,
        Self::BigInt64Array,
        Self::BigUint64Array,
        Self::BigInt,
        Self::Symbol,
        Self::SymbolFor,
        Self::SymbolKeyFor,
        Self::ObjectGetOwnPropertySymbols,
        Self::Array,
        Self::ArrayIsArray,
        Self::ObjectDefineProperty,
        Self::ObjectGetOwnPropertyNames,
        Self::ObjectGetOwnPropertyDescriptor,
        Self::ObjectHasOwnProperty,
        Self::FunctionCall,
        Self::FunctionBind,
        Self::Date,
        Self::DateNow,
        Self::StringSlice,
        Self::StringTrim,
        Self::StringIndexOf,
        Self::StringToLowerCase,
        Self::StringToUpperCase,
        Self::NumberToString,
        Self::Math,
        Self::MathFloor,
        Self::MathClz32,
        Self::MathLog,
        Self::MathMin,
        Self::MathRandom,
        Self::Promise,
        Self::PromiseResolve,
        Self::PromiseReject,
        Self::PromiseThen,
        Self::PromiseCatch,
        Self::PromiseFinally,
        Self::PromiseAll,
        Self::PromiseRace,
        Self::QueueMicrotask,
        Self::Json,
        Self::JsonParse,
        Self::TrustedHtml,
        Self::TrustedScript,
        Self::TrustedScriptUrl,
        Self::TrustedCreatePolicy,
        Self::TrustedCreateHtml,
        Self::TrustedCreateScript,
        Self::TrustedCreateScriptUrl,
        Self::TrustedIsHtml,
        Self::TrustedIsScript,
        Self::TrustedIsScriptUrl,
        Self::TrustedHtmlToString,
        Self::TrustedScriptToString,
        Self::TrustedScriptUrlToString,
        Self::TrustedGetPropertyType,
        Self::TrustedGetAttributeType,
        Self::String,
        Self::Number,
        Self::Boolean,
        Self::FunctionConstructor,
    ];

    fn for_array(key: &str) -> Option<Self> {
        Some(match key {
            "push" => Self::Push,
            "pop" => Self::Pop,
            "concat" => Self::Concat,
            "some" => Self::Some,
            "every" => Self::Every,
            "filter" => Self::Filter,
            "reduce" => Self::Reduce,
            "includes" => Self::Includes,
            "find" => Self::Find,
            "forEach" => Self::ForEach,
            "map" => Self::Map,
            _ => return None,
        })
    }
}

#[derive(Clone)]
struct Closure {
    function: Rc<Function>,
    environment: EnvironmentId,
    bound_receiver: Option<Value>,
    /// The object whose prototype `super` property lookups start from.
    home: Option<ObjectId>,
    class: Option<Rc<classes::ClassInfo>>,
}

struct Frame {
    env: EnvironmentId,
    receiver: Value,
}

enum Completion {
    Normal(Option<Value>),
    Return(Value),
    Break(Option<String>, Option<Value>),
    Continue(Option<String>, Option<Value>),
}

impl Completion {
    fn value(self) -> Value {
        match self {
            Self::Normal(value) => value.unwrap_or(Value::Undefined),
            Self::Return(value) => value,
            Self::Break(..) | Self::Continue(..) => Value::Undefined,
        }
    }

    fn with_default(self, default: Option<Value>) -> Self {
        match self {
            Self::Normal(value) => Self::Normal(value.or(default)),
            Self::Break(label, value) => Self::Break(label, value.or(default)),
            Self::Continue(label, value) => Self::Continue(label, value.or(default)),
            Self::Return(_) => self,
        }
    }
}

enum Reference<'a> {
    Binding(EnvironmentId, &'a str),
    Unbound(&'a str),
    Property(Value, Value),
}

#[derive(Clone, Copy)]
enum ArrayReceiver {
    Script(usize),
    Host(u64),
}

/// One active function (or the running script) as seen by `Error.stack`.
struct TraceFrame {
    callee: Value,
    function: Option<Rc<Function>>,
    source: Rc<parser::Source>,
    /// Byte offset of the call or construction currently executing in this frame.
    pos: u32,
}

/// The URL the standard library's JavaScript half is parsed under; its frames are hidden.
const PRELUDE_URL: &str = "gust:prelude";

struct Evaluator<'a> {
    realm: &'a mut Realm,
    host: &'a mut (dyn Host + 'a),
    steps: usize,
    calls: usize,
    nesting: usize,
    /// Callee and `new.target` of the construction about to start a function frame.
    construct_info: Option<(Value, Value)>,
    /// Whether the running code is strict mode code.
    strict: bool,
    /// The suspendable task whose body this evaluator runs on a coroutine stack.
    task: Option<*mut task::Task>,
    async_generator: bool,
    /// Active frames, outermost first, for `Error.stack`.
    trace: Vec<TraceFrame>,
    /// Message and trace lines of the engine error most recently raised, until it is caught.
    pending_trace: Option<(String, Vec<String>)>,
}

impl<'a> Evaluator<'a> {
    fn new(realm: &'a mut Realm, host: &'a mut (dyn Host + 'a)) -> Self {
        Self {
            realm,
            host,
            steps: MAX_STEPS,
            calls: 0,
            nesting: 0,
            construct_info: None,
            strict: false,
            task: None,
            async_generator: false,
            trace: Vec::new(),
            pending_trace: None,
        }
    }

    fn step(&mut self) -> Result<(), Error> {
        if self.steps == 0 {
            return Err(Error::limit("execution steps"));
        }
        self.steps -= 1;
        Ok(())
    }

    fn nested<T>(&mut self, run: impl FnOnce(&mut Self) -> Result<T, Error>) -> Result<T, Error> {
        if self.nesting >= MAX_EXECUTION_NESTING || !crate::stack::remaining() {
            return Err(Error::range("Maximum call stack size exceeded"));
        }
        self.nesting += 1;
        let result = run(self);
        self.nesting -= 1;
        result
    }

    fn binding_scope(&self, mut env: EnvironmentId, name: &str) -> Option<EnvironmentId> {
        loop {
            let scope = &self.realm.environments[env];
            if scope.bindings.contains_key(name) {
                return Some(env);
            }
            env = scope.parent?;
        }
    }

    fn prepare_scope(
        &mut self,
        body: &[Stmt],
        frame: &Frame,
        variable_scope: bool,
    ) -> Result<(), Error> {
        let mut variables = HashSet::new();
        collect_variables(body, &mut variables);
        let mut lexical = HashMap::new();
        let module_scope = self.realm.environments[frame.env].module_scope;
        for statement in body {
            match statement {
                Stmt::Declare(mode, names) if *mode != Declaration::Var => {
                    for (name, _) in names {
                        if lexical.insert(name.as_str(), *mode).is_some() {
                            return Err(redeclaration(name));
                        }
                    }
                }
                Stmt::Destructure(mode, declarators) if *mode != Declaration::Var => {
                    for name in declarator_names(declarators) {
                        if lexical.insert(name, *mode).is_some() {
                            return Err(redeclaration(name));
                        }
                    }
                }
                Stmt::Class(class) => {
                    let name = class.name.as_deref().expect("class declaration has a name");
                    if lexical.insert(name, Declaration::Let).is_some() {
                        return Err(redeclaration(name));
                    }
                }
                Stmt::Function(function) => {
                    let name = function
                        .name
                        .as_deref()
                        .expect("function declaration has a name");
                    if variable_scope && !module_scope {
                        variables.insert(name);
                    } else if lexical.insert(name, Declaration::Let).is_some() {
                        return Err(redeclaration(name));
                    }
                }
                _ => {}
            }
        }

        let scope = &self.realm.environments[frame.env];
        for name in lexical.keys() {
            if variables.contains(name) || scope.bindings.contains_key(*name) {
                return Err(redeclaration(name));
            }
            if frame.env == 0 && variable_scope {
                self.check_global_restricted(name)?;
            }
        }
        if variable_scope {
            for name in &variables {
                if scope
                    .bindings
                    .get(*name)
                    .is_some_and(|binding| binding.mode != Declaration::Var)
                {
                    return Err(redeclaration(name));
                }
            }
            for name in variables {
                if !self.realm.environments[frame.env]
                    .bindings
                    .contains_key(name)
                {
                    self.define(frame.env, name, Declaration::Var, Some(Value::Undefined))?;
                }
            }
        }
        for (name, mode) in lexical {
            self.define(frame.env, name, mode, None)?;
        }
        for statement in body {
            if let Stmt::Function(function) = statement {
                let name = function
                    .name
                    .as_deref()
                    .expect("function declaration has a name");
                let value = self.make_function(function, frame, false)?;
                self.initialize(frame.env, name, value)?;
            }
        }
        Ok(())
    }

    fn define(
        &mut self,
        env: EnvironmentId,
        name: &str,
        mode: Declaration,
        value: Option<Value>,
    ) -> Result<(), Error> {
        if env == 0 && mode == Declaration::Var {
            // Global variables are properties of the global object.
            return self.declare_global_var(name);
        }
        self.realm
            .account_for(name, value.as_ref().unwrap_or(&Value::Undefined))?;
        self.realm.environments[env]
            .bindings
            .insert(name.into(), Binding { value, mode });
        Ok(())
    }

    fn initialize(&mut self, env: EnvironmentId, name: &str, value: Value) -> Result<(), Error> {
        if env == 0 && !self.realm.environments[0].bindings.contains_key(name) {
            return self.initialize_global(name, value);
        }
        self.realm.account_for("", &value)?;
        let binding = self.realm.environments[env]
            .bindings
            .get_mut(name)
            .ok_or_else(|| Error::reference(format_args!("{name} is not defined")))?;
        binding.value = Some(value);
        Ok(())
    }

    fn statements(&mut self, statements: &[Stmt], frame: &Frame) -> Result<Completion, Error> {
        let mut value = None;
        for statement in statements {
            match self.statement(statement, frame)? {
                Completion::Normal(Some(next)) => value = Some(next),
                Completion::Normal(None) => {}
                exit => return Ok(exit.with_default(value)),
            }
        }
        Ok(Completion::Normal(value))
    }

    fn statement(&mut self, statement: &Stmt, frame: &Frame) -> Result<Completion, Error> {
        self.step()?;
        self.nested(|evaluator| evaluator.statement_inner(statement, frame))
    }

    fn statement_inner(&mut self, statement: &Stmt, frame: &Frame) -> Result<Completion, Error> {
        Ok(match statement {
            Stmt::Empty | Stmt::Function(_) => Completion::Normal(None),
            Stmt::Class(class) => {
                let value = self.eval_class(class, frame)?;
                let name = class.name.as_deref().expect("class declaration has a name");
                self.initialize(frame.env, name, value)?;
                Completion::Normal(None)
            }
            Stmt::Expr(expr) => Completion::Normal(Some(self.expression(expr, frame)?)),
            Stmt::Declare(mode, declarations) => {
                self.declare(*mode, declarations, frame)?;
                Completion::Normal(None)
            }
            Stmt::Destructure(mode, declarators) => {
                self.destructure_declarations(*mode, declarators, frame)?;
                Completion::Normal(None)
            }
            Stmt::Block(statements) => return self.execute_block(statements, frame),
            Stmt::Throw(expr) => {
                let value = self.expression(expr, frame)?;
                return Err(self.thrown_error(value)?);
            }
            Stmt::Try(body, handler, finalizer) => {
                let mut result = self.execute_block(body, frame);
                if let Err(error) = result {
                    if !error.catchable() {
                        if !matches!(error.kind, Failure::Return(_)) {
                            return Err(error);
                        }
                        result = Err(error);
                    } else {
                        result = if let Some((binding, body)) = handler {
                            let value = self.exception_value(error)?;
                            let env = self.realm.environment(frame.env, false)?;
                            let nested = Frame {
                                env,
                                receiver: frame.receiver.clone(),
                            };
                            if let Some(name) = binding {
                                self.define(env, name, Declaration::Let, Some(value))?;
                            }
                            self.execute_block(body, &nested)
                        } else {
                            Err(error)
                        };
                    }
                }
                if let Some(finalizer) = finalizer {
                    if result.as_ref().err().is_some_and(|error| {
                        !error.catchable() && !matches!(error.kind, Failure::Return(_))
                    }) {
                        return result;
                    }
                    match self.execute_block(finalizer, frame) {
                        Ok(Completion::Normal(_)) => {}
                        other => return other,
                    }
                }
                return result;
            }
            Stmt::If(condition, yes, no) => {
                let branch = if self.expression(condition, frame)?.is_truthy() {
                    Some(yes)
                } else {
                    no.as_ref()
                };
                branch
                    .map(|branch| self.statement(branch, frame))
                    .transpose()?
                    .unwrap_or(Completion::Normal(None))
                    .with_default(Some(Value::Undefined))
            }
            Stmt::While(condition, statement) => {
                return self.while_loop(condition, statement, frame, true, &[]);
            }
            Stmt::DoWhile(statement, condition) => {
                return self.while_loop(condition, statement, frame, false, &[]);
            }
            Stmt::For(spec) => return self.for_loop(spec, frame, &[]),
            Stmt::ForOf(spec) => return self.for_of(spec, frame, &[]),
            Stmt::Switch(discriminant, cases) => {
                return self.switch_statement(discriminant, cases, frame);
            }
            Stmt::Return(expr) => {
                let value = match expr {
                    Some(expr) => {
                        let value = self.expression(expr, frame)?;
                        if self.async_generator {
                            self.await_value(value)?
                        } else {
                            value
                        }
                    }
                    None => Value::Undefined,
                };
                Completion::Return(value)
            }
            Stmt::Break(label) => Completion::Break(label.clone(), None),
            Stmt::Continue(label) => Completion::Continue(label.clone(), None),
            Stmt::Label(_, _) => return self.labelled_statement(statement, frame),
        })
    }

    fn destructure_declarations(
        &mut self,
        mode: Declaration,
        declarators: &[Declarator],
        frame: &Frame,
    ) -> Result<(), Error> {
        let target = if mode == Declaration::Var {
            self.realm.environments[frame.env].variables
        } else {
            frame.env
        };
        for declarator in declarators {
            let value = match &declarator.init {
                Some(init) => match &declarator.target {
                    Pattern::Name(name) => {
                        self.named_expression(init, frame, &Value::String(name.clone()))?
                    }
                    _ => self.expression(init, frame)?,
                },
                None => Value::Undefined,
            };
            self.bind_pattern(&declarator.target, value, frame, Some(target))?;
        }
        Ok(())
    }

    fn execute_block(&mut self, statements: &[Stmt], frame: &Frame) -> Result<Completion, Error> {
        if !statements.iter().any(has_block_binding) {
            return self.statements(statements, frame);
        }
        let env = self.realm.environment(frame.env, false)?;
        let nested = Frame {
            env,
            receiver: frame.receiver.clone(),
        };
        self.prepare_scope(statements, &nested, false)?;
        self.statements(statements, &nested)
    }

    fn labelled_statement(
        &mut self,
        mut statement: &Stmt,
        frame: &Frame,
    ) -> Result<Completion, Error> {
        let mut labels = Vec::new();
        while let Stmt::Label(name, body) = statement {
            self.step()?;
            labels.push(name.as_str());
            statement = body;
        }
        let completion = match statement {
            Stmt::While(condition, body) => {
                self.while_loop(condition, body, frame, true, &labels)?
            }
            Stmt::DoWhile(body, condition) => {
                self.while_loop(condition, body, frame, false, &labels)?
            }
            Stmt::For(spec) => self.for_loop(spec, frame, &labels)?,
            Stmt::ForOf(spec) => self.for_of(spec, frame, &labels)?,
            _ => self.statement(statement, frame)?,
        };
        Ok(match completion {
            Completion::Break(Some(label), value) if labels.contains(&label.as_str()) => {
                Completion::Normal(value)
            }
            other => other,
        })
    }

    fn switch_statement(
        &mut self,
        discriminant: &Expr,
        cases: &[SwitchCase],
        outer: &Frame,
    ) -> Result<Completion, Error> {
        let value = self.expression(discriminant, outer)?;
        let env = self.realm.environment(outer.env, false)?;
        let frame = Frame {
            env,
            receiver: outer.receiver.clone(),
        };
        let mut variables = HashSet::new();
        let mut lexical = HashMap::new();
        for case in cases {
            collect_variables(&case.body, &mut variables);
            for stmt in &case.body {
                match stmt {
                    Stmt::Declare(mode, names) if *mode != Declaration::Var => {
                        for (name, _) in names {
                            if lexical.insert(name.as_str(), *mode).is_some() {
                                return Err(redeclaration(name));
                            }
                        }
                    }
                    Stmt::Destructure(mode, declarators) if *mode != Declaration::Var => {
                        for name in declarator_names(declarators) {
                            if lexical.insert(name, *mode).is_some() {
                                return Err(redeclaration(name));
                            }
                        }
                    }
                    Stmt::Class(class) => {
                        let name = class.name.as_deref().expect("class declaration has a name");
                        if lexical.insert(name, Declaration::Let).is_some() {
                            return Err(redeclaration(name));
                        }
                    }
                    Stmt::Function(function) => {
                        let name = function.name.as_deref().expect("function name");
                        if lexical.insert(name, Declaration::Let).is_some() {
                            return Err(redeclaration(name));
                        }
                    }
                    _ => {}
                }
            }
        }
        for (name, mode) in lexical {
            if variables.contains(name) {
                return Err(redeclaration(name));
            }
            self.define(env, name, mode, None)?;
        }
        for case in cases {
            for stmt in &case.body {
                if let Stmt::Function(function) = stmt {
                    let value = self.make_function(function, &frame, false)?;
                    self.initialize(env, function.name.as_deref().expect("function name"), value)?;
                }
            }
        }
        let mut start = None;
        let mut default = None;
        for (index, case) in cases.iter().enumerate() {
            if let Some(test) = &case.test {
                if strict_equal(&value, &self.expression(test, &frame)?) {
                    start = Some(index);
                    break;
                }
            } else {
                default = Some(index);
            }
        }
        let mut result = None;
        if let Some(start) = start.or(default) {
            for case in &cases[start..] {
                match self.statements(&case.body, &frame)? {
                    Completion::Normal(value) => {
                        if value.is_some() {
                            result = value;
                        }
                    }
                    Completion::Break(None, value) => {
                        return Ok(Completion::Normal(value.or(result)));
                    }
                    other => return Ok(other.with_default(result)),
                }
            }
        }
        Ok(Completion::Normal(result.or(Some(Value::Undefined))))
    }

    fn declare(
        &mut self,
        mode: Declaration,
        bindings: &Bindings,
        frame: &Frame,
    ) -> Result<(), Error> {
        let target = if mode == Declaration::Var {
            self.realm.environments[frame.env].variables
        } else {
            frame.env
        };
        for (name, initializer) in bindings {
            let value = match initializer {
                Some(initializer) => {
                    self.named_expression(initializer, frame, &Value::String(name.clone()))?
                }
                None if mode == Declaration::Var => continue,
                None => Value::Undefined,
            };
            self.initialize(target, name, value)?;
        }
        Ok(())
    }

    fn while_loop(
        &mut self,
        condition: &Expr,
        body: &Stmt,
        frame: &Frame,
        mut test_first: bool,
        labels: &[&str],
    ) -> Result<Completion, Error> {
        let mut value = Value::Undefined;
        loop {
            if test_first && !self.expression(condition, frame)?.is_truthy() {
                return Ok(Completion::Normal(Some(value)));
            }
            if let Some(completion) = self.loop_iteration(body, frame, &mut value, labels)? {
                return Ok(completion);
            }
            test_first = true;
        }
    }

    fn for_loop(
        &mut self,
        spec: &ForLoop,
        outer: &Frame,
        labels: &[&str],
    ) -> Result<Completion, Error> {
        let mut frame = Frame {
            env: outer.env,
            receiver: outer.receiver.clone(),
        };
        let iteration_bindings = match &spec.initializer {
            Some(ForInitializer::Declare(mode, bindings)) => {
                if *mode != Declaration::Var {
                    frame.env = self.realm.environment(outer.env, false)?;
                    for (name, _) in bindings {
                        self.define(frame.env, name, *mode, None)?;
                    }
                }
                self.declare(*mode, bindings, &frame)?;
                if *mode == Declaration::Let {
                    Some(bindings)
                } else {
                    None
                }
            }
            Some(ForInitializer::Destructure(mode, declarators, names)) => {
                if *mode != Declaration::Var {
                    frame.env = self.realm.environment(outer.env, false)?;
                    for name in declarator_names(declarators) {
                        self.define(frame.env, name, *mode, None)?;
                    }
                }
                self.destructure_declarations(*mode, declarators, &frame)?;
                (*mode == Declaration::Let).then_some(names)
            }
            Some(ForInitializer::Expression(initializer)) => {
                self.expression(initializer, &frame)?;
                None
            }
            None => None,
        };

        if let Some(bindings) = iteration_bindings {
            frame.env = self.copy_iteration_bindings(outer.env, frame.env, bindings)?;
        }

        let mut value = Value::Undefined;
        loop {
            if let Some(condition) = &spec.condition {
                if !self.expression(condition, &frame)?.is_truthy() {
                    return Ok(Completion::Normal(Some(value)));
                }
            }
            if let Some(completion) = self.loop_iteration(&spec.body, &frame, &mut value, labels)? {
                return Ok(completion);
            }
            if let Some(bindings) = iteration_bindings {
                frame.env = self.copy_iteration_bindings(outer.env, frame.env, bindings)?;
            }
            if let Some(update) = &spec.update {
                self.expression(update, &frame)?;
            }
        }
    }

    fn for_of(
        &mut self,
        spec: &ForOfLoop,
        outer: &Frame,
        labels: &[&str],
    ) -> Result<Completion, Error> {
        let pattern_names: Vec<&str> = match &spec.target {
            ForOfTarget::Pattern(Declaration::Let | Declaration::Const, pattern) => {
                let mut names = Vec::new();
                pattern.names(&mut names);
                names
            }
            _ => Vec::new(),
        };
        let lexical = match &spec.target {
            ForOfTarget::Declare(mode @ (Declaration::Let | Declaration::Const), name) => {
                Some((*mode, name))
            }
            _ => None,
        };
        let mut frame = Frame {
            env: outer.env,
            receiver: outer.receiver.clone(),
        };
        if let Some((mode, name)) = lexical {
            frame.env = self.realm.environment(outer.env, false)?;
            self.define(frame.env, name, mode, None)?;
        }
        if let ForOfTarget::Pattern(mode @ (Declaration::Let | Declaration::Const), _) =
            &spec.target
        {
            frame.env = self.realm.environment(outer.env, false)?;
            for name in &pattern_names {
                self.define(frame.env, name, *mode, None)?;
            }
        }
        let iterable = self.expression(&spec.iterable, &frame)?;
        let array = if !spec.enumerate && !spec.is_await {
            if let Value::Object(id) = &iterable {
                let index = self.realm.check_object(*id)?;
                matches!(self.realm.objects[index].kind, ObjectKind::Array { .. }).then_some(index)
            } else {
                None
            }
        } else {
            None
        };
        let set = if !spec.enumerate && !spec.is_await {
            if let Value::Object(id) = &iterable {
                let index = self.realm.check_object(*id)?;
                matches!(self.realm.objects[index].kind, ObjectKind::Set { .. }).then_some(index)
            } else {
                None
            }
        } else {
            None
        };
        let map = if !spec.enumerate && !spec.is_await {
            if let Value::Object(id) = &iterable {
                let index = self.realm.check_object(*id)?;
                matches!(
                    self.realm.objects[index].kind,
                    ObjectKind::MapCollection { .. }
                )
                .then_some(index)
            } else {
                None
            }
        } else {
            None
        };
        let mut record: Option<iterators::IteratorRecord> = None;
        let values = if spec.enumerate {
            if matches!(iterable, Value::Null | Value::Undefined) {
                Vec::new()
            } else {
                self.own_keys(&iterable)?
                    .into_iter()
                    .map(Value::String)
                    .collect()
            }
        } else if array.is_some() || set.is_some() || map.is_some() {
            Vec::new()
        } else if spec.is_await {
            record = Some(self.get_async_iterator(&iterable)?);
            Vec::new()
        } else if self.is_generic_iterable(&iterable)? {
            record = Some(self.get_iterator(&iterable)?);
            Vec::new()
        } else {
            self.spread_values(iterable)?
        };
        let mut index = 0usize;
        let mut completion_value = Value::Undefined;
        loop {
            self.step()?;
            let item = if let Some(array) = array {
                let ObjectKind::Array { length } = self.realm.objects[array].kind else {
                    unreachable!()
                };
                if index >= length as usize {
                    break;
                }
                self.realm.objects[array]
                    .properties
                    .get(&index.to_string())
                    .cloned()
                    .unwrap_or(Value::Undefined)
            } else if let Some(set) = set {
                let ObjectKind::Set { values } = &self.realm.objects[set].kind else {
                    unreachable!()
                };
                let Some((position, item)) = values
                    .iter()
                    .enumerate()
                    .skip(index)
                    .find_map(|(i, v)| v.clone().map(|v| (i, v)))
                else {
                    break;
                };
                index = position;
                item
            } else if let Some(map) = map {
                let ObjectKind::MapCollection { entries } = &self.realm.objects[map].kind else {
                    unreachable!()
                };
                let Some((position, (key, value))) = entries
                    .iter()
                    .enumerate()
                    .skip(index)
                    .find_map(|(i, entry)| entry.clone().map(|entry| (i, entry)))
                else {
                    break;
                };
                index = position;
                self.map_pair(key, value)?
            } else if let Some(record) = &record {
                match self.iterator_step(record)? {
                    Some(item) => item,
                    None => break,
                }
            } else if let Some(item) = values.get(index) {
                item.clone()
            } else {
                break;
            };
            index += 1;
            let outcome = self.for_of_iteration(
                spec,
                outer,
                &mut frame,
                &pattern_names,
                item,
                labels,
                &mut completion_value,
            );
            match outcome {
                Ok(None) => {}
                Ok(Some(completion)) => {
                    if let Some(record) = &record {
                        self.iterator_close(record)?;
                    }
                    return Ok(completion);
                }
                Err(error) => {
                    if let Some(record) = &record {
                        let _ = self.iterator_close(record);
                    }
                    return Err(error);
                }
            }
        }
        Ok(Completion::Normal(Some(completion_value)))
    }

    #[allow(clippy::too_many_arguments)]
    fn for_of_iteration(
        &mut self,
        spec: &ForOfLoop,
        outer: &Frame,
        frame: &mut Frame,
        pattern_names: &[&str],
        item: Value,
        labels: &[&str],
        completion_value: &mut Value,
    ) -> Result<Option<Completion>, Error> {
        match &spec.target {
            ForOfTarget::Declare(mode, name) if *mode != Declaration::Var => {
                if self.realm.environments[frame.env].captured {
                    frame.env = self.realm.environment(outer.env, false)?;
                    self.define(frame.env, name, *mode, None)?;
                }
                self.initialize(frame.env, name, item)?;
            }
            ForOfTarget::Declare(_, name) => {
                let env = self.realm.environments[frame.env].variables;
                self.initialize(env, name, item)?;
            }
            ForOfTarget::Pattern(mode, pattern) => {
                let target = if *mode == Declaration::Var {
                    self.realm.environments[frame.env].variables
                } else {
                    if self.realm.environments[frame.env].captured {
                        frame.env = self.realm.environment(outer.env, false)?;
                        for name in pattern_names {
                            self.define(frame.env, name, *mode, None)?;
                        }
                    }
                    frame.env
                };
                self.bind_pattern(pattern, item, &*frame, Some(target))?;
            }
            ForOfTarget::AssignPattern(pattern) => {
                self.bind_pattern(pattern, item, &*frame, None)?;
            }
            ForOfTarget::Expression(target) => {
                let reference = self.reference(target, &*frame)?;
                self.write(&reference, item)?;
            }
        }
        self.loop_iteration(&spec.body, frame, completion_value, labels)
    }

    fn copy_iteration_bindings(
        &mut self,
        outer: EnvironmentId,
        previous: EnvironmentId,
        bindings: &Bindings,
    ) -> Result<EnvironmentId, Error> {
        // Reuse a scope when no closure can observe its earlier bindings.
        if !self.realm.environments[previous].captured {
            return Ok(previous);
        }
        let next = self.realm.environment(outer, false)?;
        for (name, _) in bindings {
            let value = self.realm.environments[previous].bindings[name]
                .value
                .clone();
            self.define(next, name, Declaration::Let, value)?;
        }
        Ok(next)
    }

    fn loop_iteration(
        &mut self,
        body: &Stmt,
        frame: &Frame,
        value: &mut Value,
        labels: &[&str],
    ) -> Result<Option<Completion>, Error> {
        Ok(match self.statement(body, frame)? {
            Completion::Normal(Some(next)) | Completion::Continue(None, Some(next)) => {
                *value = next;
                None
            }
            Completion::Normal(None) | Completion::Continue(None, None) => None,
            Completion::Continue(Some(label), next) if labels.contains(&label.as_str()) => {
                if let Some(next) = next {
                    *value = next;
                }
                None
            }
            Completion::Break(label, broken)
                if label.as_deref().is_none_or(|label| labels.contains(&label)) =>
            {
                Some(Completion::Normal(broken.or_else(|| Some(value.clone()))))
            }
            other => Some(other),
        })
    }

    fn expression(&mut self, expr: &Expr, frame: &Frame) -> Result<Value, Error> {
        self.step()?;
        self.nested(|evaluator| evaluator.expression_inner(expr, frame))
    }

    fn expression_inner(&mut self, expr: &Expr, frame: &Frame) -> Result<Value, Error> {
        match &expr.kind {
            ExprKind::Literal(value) => Ok(value.clone()),
            ExprKind::Regex(source, flags) => self.new_regex(source.clone(), flags.clone()),
            ExprKind::Template(parts, tail) => {
                let mut output = String::new();
                for (text, expr) in parts {
                    let value = self.expression(expr, frame)?;
                    let value = self.coerce_text(&value)?;
                    if output
                        .len()
                        .saturating_add(text.len())
                        .saturating_add(value.len())
                        > MAX_STRING_BYTES
                    {
                        return Err(Error::limit("string size"));
                    }
                    output.push_str(text);
                    output.push_str(&value);
                }
                if output.len().saturating_add(tail.len()) > MAX_STRING_BYTES {
                    return Err(Error::limit("string size"));
                }
                output.push_str(tail);
                Ok(Value::String(output))
            }
            ExprKind::TaggedTemplate(tag, site, substitutions) => {
                let (function, receiver) = if matches!(tag.kind, ExprKind::Member(..)) {
                    let reference = self.reference(tag, frame)?;
                    let function = self.read(&reference)?;
                    let Reference::Property(receiver, _) = reference else {
                        unreachable!()
                    };
                    (function, receiver)
                } else {
                    (self.expression(tag, frame)?, Value::Undefined)
                };
                let strings = self.template_object(site)?;
                let mut values = vec![strings];
                for expr in substitutions {
                    values.push(self.expression(expr, frame)?);
                }
                self.invoke(function, receiver, &values)
            }
            ExprKind::Variable(_) | ExprKind::Member(..) => {
                let reference = self.reference(expr, frame)?;
                self.read(&reference)
            }
            ExprKind::This => Ok(frame.receiver.clone()),
            ExprKind::DerivedThis => self.derived_this(frame),
            ExprKind::SuperCall(args) => self.super_call(args, frame),
            ExprKind::SuperMember(key, derived) => {
                let this = if *derived {
                    self.derived_this(frame)?
                } else {
                    frame.receiver.clone()
                };
                self.super_get(key, frame, &this)
            }
            ExprKind::NewTarget => Ok(self.new_target(frame)),
            ExprKind::Class(class) => {
                let value = self.eval_class(class, frame)?;
                if class.name.is_none() {
                    // Anonymous classes are named by the binding that receives them.
                }
                Ok(value)
            }
            ExprKind::ImportMeta => Ok(Value::Object(
                self.realm.environments[frame.env]
                    .import_meta
                    .expect("module metadata is initialized during linking"),
            )),
            ExprKind::DynamicImport(specifier, referrer) => {
                let specifier = self.expression(specifier, frame);
                self.dynamic_import(specifier, referrer)
            }
            ExprKind::Array(items) => self.array_literal(items, frame),
            ExprKind::Object(members) => self.object_literal(members, frame),
            ExprKind::Function(function) => self.make_function(function, frame, true),
            ExprKind::Unary(op, operand) => self.unary(*op, operand, frame),
            ExprKind::Await(operand) => {
                let value = self.expression(operand, frame)?;
                self.await_value(value)
            }
            ExprKind::Yield(argument, delegate) => {
                let value = match argument {
                    Some(argument) => self.expression(argument, frame)?,
                    None => Value::Undefined,
                };
                if *delegate {
                    self.yield_delegate(value)
                } else {
                    self.yield_value(value)
                }
            }
            ExprKind::Binary(op, left, right) => {
                let left = self.expression(left, frame)?;
                if short_circuits(*op, &left) {
                    return Ok(left);
                }
                let right = self.expression(right, frame)?;
                if matches!(op, Binary::In) {
                    return Ok(Value::Bool(self.has_key(&right, &left)?));
                }
                if matches!(op, Binary::Instanceof) {
                    return self.instanceof(left, right);
                }
                let (left, right) = self.coerce_operands(*op, left, right)?;
                binary(*op, left, right)
            }
            ExprKind::Assign(operator, left, right) => {
                let reference = self.reference(left, frame)?;
                let value = if let Some(operator) = operator {
                    let old = self.read(&reference)?;
                    if short_circuits(*operator, &old) {
                        return Ok(old);
                    }
                    let right = match (&left.kind, operator) {
                        (ExprKind::Variable(name), Binary::And | Binary::Or | Binary::Nullish) => {
                            self.named_expression(right, frame, &Value::String(name.clone()))?
                        }
                        _ => self.expression(right, frame)?,
                    };
                    let (old, right) = self.coerce_operands(*operator, old, right)?;
                    binary(*operator, old, right)?
                } else if let ExprKind::Variable(name) = &left.kind {
                    self.named_expression(right, frame, &Value::String(name.clone()))?
                } else {
                    self.expression(right, frame)?
                };
                self.write(&reference, value.clone())?;
                Ok(value)
            }
            ExprKind::AssignPattern(pattern, right) => {
                let value = self.expression(right, frame)?;
                self.bind_pattern(pattern, value.clone(), frame, None)?;
                Ok(value)
            }
            ExprKind::Spread(_) => Err(Error::syntax_detail("unexpected spread element")),
            ExprKind::Update(step, prefix, operand) => {
                let reference = self.reference(operand, frame)?;
                let before = self.read(&reference)?;
                let (before, after) = match self.coerce_numeric(&before)? {
                    Value::BigInt(big) => {
                        let one = crate::BigInt::from_u64(1);
                        let after = if *step > 0 {
                            big.add(&one)
                        } else {
                            big.subtract(&one)
                        }
                        .ok_or_else(|| Error::range("Maximum BigInt size exceeded"))?;
                        (Value::BigInt(big), Value::BigInt(Rc::new(after)))
                    }
                    numeric => {
                        let before = numeric.number();
                        (
                            Value::Number(before),
                            Value::Number(before + f64::from(*step)),
                        )
                    }
                };
                self.write(&reference, after.clone())?;
                Ok(if *prefix { after } else { before })
            }
            ExprKind::Conditional(condition, yes, no) => {
                let choice = if self.expression(condition, frame)?.is_truthy() {
                    yes
                } else {
                    no
                };
                self.expression(choice, frame)
            }
            ExprKind::Sequence(expressions) => {
                let mut value = Value::Undefined;
                for expression in expressions {
                    value = self.expression(expression, frame)?;
                }
                Ok(value)
            }
            ExprKind::Chain(inner) => Ok(self
                .chain(inner, frame)?
                .map_or(Value::Undefined, |(value, _)| value)),
            ExprKind::OptionalMember(..) | ExprKind::OptionalCall(..) => {
                unreachable!("optional expression outside chain")
            }
            ExprKind::New(callee, arguments) => {
                let function = self.expression(callee, frame)?;
                let values = self.argument_values(arguments, frame)?;
                self.mark_position(expr.pos);
                self.construct(function, &values)
            }
            ExprKind::Call(callee, arguments) => {
                let (function, receiver) = if let ExprKind::SuperMember(key, derived) = &callee.kind
                {
                    let this = if *derived {
                        self.derived_this(frame)?
                    } else {
                        frame.receiver.clone()
                    };
                    (self.super_get(key, frame, &this)?, this)
                } else if matches!(callee.kind, ExprKind::Member(..)) {
                    let reference = self.reference(callee, frame)?;
                    let function = self.read(&reference)?;
                    let Reference::Property(receiver, _) = reference else {
                        unreachable!()
                    };
                    (function, receiver)
                } else {
                    (self.expression(callee, frame)?, Value::Undefined)
                };
                let values = self.argument_values(arguments, frame)?;
                self.mark_position(expr.pos);
                if matches!(&callee.kind, ExprKind::Variable(name) if name == "eval")
                    && self.is_intrinsic_eval(&function)
                {
                    return self.direct_eval(&values, frame);
                }
                self.invoke(function, receiver, &values)
            }
        }
    }

    /// The frozen strings array (with its `raw` twin) for a tagged-template site.
    fn template_object(&mut self, site: &parser::TemplateSite) -> Result<Value, Error> {
        if let Some(existing) = self.realm.template_objects.get(&site.id) {
            return Ok(existing.clone());
        }
        let cooked = site
            .cooked
            .iter()
            .map(|text| text.clone().map_or(Value::Undefined, Value::String))
            .collect();
        let raw = site.raw.iter().cloned().map(Value::String).collect();
        let strings = self.new_array(cooked)?;
        let raw = self.new_array(raw)?;
        self.call_native(
            Native::ObjectFreeze,
            Value::Undefined,
            std::slice::from_ref(&raw),
        )?;
        if let Value::Object(id) = &strings {
            let object = &mut self.realm.objects[id.index];
            object.properties.insert("raw".into(), raw);
            object.property_order.push("raw".into());
            object.non_enumerable.insert("raw".into());
        }
        self.call_native(
            Native::ObjectFreeze,
            Value::Undefined,
            std::slice::from_ref(&strings),
        )?;
        self.realm.template_objects.insert(site.id, strings.clone());
        Ok(strings)
    }

    fn chain(&mut self, expr: &Expr, frame: &Frame) -> Result<Option<(Value, Value)>, Error> {
        match &expr.kind {
            ExprKind::Member(base, key) | ExprKind::OptionalMember(base, key) => {
                let Some((base, _)) = self.chain(base, frame)? else {
                    return Ok(None);
                };
                if matches!(expr.kind, ExprKind::OptionalMember(..))
                    && matches!(base, Value::Null | Value::Undefined)
                {
                    return Ok(None);
                }
                let key = self.expression(key, frame)?;
                let value = self.get_key(&base, &key)?;
                Ok(Some((value, base)))
            }
            ExprKind::Call(callee, args) | ExprKind::OptionalCall(callee, args) => {
                let Some((function, receiver)) = self.chain(callee, frame)? else {
                    return Ok(None);
                };
                if matches!(expr.kind, ExprKind::OptionalCall(..))
                    && matches!(function, Value::Null | Value::Undefined)
                {
                    return Ok(None);
                }
                let values = self.argument_values(args, frame)?;
                self.mark_position(expr.pos);
                Ok(Some((
                    self.invoke(function, receiver, &values)?,
                    Value::Undefined,
                )))
            }
            _ => Ok(Some((self.expression(expr, frame)?, Value::Undefined))),
        }
    }

    fn unary(&mut self, op: Unary, operand: &Expr, frame: &Frame) -> Result<Value, Error> {
        if matches!(op, Unary::Delete) {
            return match &operand.kind {
                ExprKind::Variable(_) | ExprKind::Member(..) => {
                    let reference = self.reference(operand, frame)?;
                    let deleted = match reference {
                        Reference::Binding(..) => false,
                        Reference::Unbound(name) => {
                            let global = Value::Object(self.engine_global());
                            self.delete_property(&global, name)?
                        }
                        Reference::Property(base, key) => self.delete_key(&base, &key)?,
                    };
                    if !deleted && self.strict {
                        return Err(Error::type_error(
                            "cannot delete a non-configurable property",
                        ));
                    }
                    Ok(Value::Bool(deleted))
                }
                _ => {
                    self.expression(operand, frame)?;
                    Ok(Value::Bool(true))
                }
            };
        }
        let value = if let (Unary::Typeof, ExprKind::Variable(name)) = (op, &operand.kind) {
            if self.binding_scope(frame.env, name).is_none() {
                self.resolve_global(name)?.unwrap_or(Value::Undefined)
            } else {
                self.expression(operand, frame)?
            }
        } else {
            self.expression(operand, frame)?
        };
        Ok(match op {
            Unary::Not => Value::Bool(!value.is_truthy()),
            Unary::Plus => Value::Number(self.coerce_number(&value)?),
            Unary::Minus => match self.coerce_numeric(&value)? {
                Value::BigInt(big) => Value::BigInt(Rc::new(big.negate())),
                numeric => Value::Number(-numeric.number()),
            },
            Unary::BitNot => match self.coerce_numeric(&value)? {
                Value::BigInt(big) => Value::BigInt(Rc::new(big.bit_not())),
                numeric => Value::Number(f64::from(!(to_uint32(numeric.number()) as i32))),
            },
            Unary::Typeof => Value::String(self.type_name(&value)?.into()),
            Unary::Void => Value::Undefined,
            Unary::Delete => unreachable!(),
        })
    }

    fn type_name(&self, value: &Value) -> Result<&'static str, Error> {
        Ok(match value {
            Value::Undefined => "undefined",
            Value::Null | Value::HostObject(_) | Value::Float32Array(_) => "object",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Symbol(..) => "symbol",
            Value::BigInt(_) => "bigint",
            Value::HostFunction(_) => "function",
            Value::Object(id) => {
                let object = &self.realm.objects[self.realm.check_object(*id)?];
                if matches!(
                    object.kind,
                    ObjectKind::Function(_)
                        | ObjectKind::BoundFunction { .. }
                        | ObjectKind::PromiseCallback(_)
                        | ObjectKind::Builtin(_)
                        | ObjectKind::Native(_)
                        | ObjectKind::Proxy { callable: true, .. }
                        | ObjectKind::ProxyRevoker(_)
                ) {
                    "function"
                } else {
                    "object"
                }
            }
        })
    }

    fn reference<'expr>(
        &mut self,
        expr: &'expr Expr,
        frame: &Frame,
    ) -> Result<Reference<'expr>, Error> {
        match &expr.kind {
            ExprKind::Variable(name) => Ok(match self.binding_scope(frame.env, name) {
                Some(env) => Reference::Binding(env, name),
                None => Reference::Unbound(name),
            }),
            ExprKind::Member(base, key) => {
                let base = self.expression(base, frame)?;
                let key = self.expression(key, frame)?;
                Ok(Reference::Property(base, key))
            }
            _ => Err(Error::reference("invalid assignment target")),
        }
    }

    fn read(&mut self, reference: &Reference<'_>) -> Result<Value, Error> {
        match reference {
            Reference::Binding(env, name) => {
                let scope = &self.realm.environments[*env];
                if let Some((target_env, target_name)) = scope.imports.get(*name) {
                    self.read_local_binding(*target_env, target_name)
                } else {
                    self.read_local_binding(*env, name)
                }
            }
            Reference::Unbound(name) => self
                .resolve_global(name)?
                .ok_or_else(|| Error::reference(format_args!("{name} is not defined"))),
            Reference::Property(base, key) => self.get_key(base, key),
        }
    }

    fn read_local_binding(&self, env: EnvironmentId, name: &str) -> Result<Value, Error> {
        self.realm.environments[env].bindings[name]
            .value
            .clone()
            .ok_or_else(|| Error::reference(format_args!("{name} used before initialization")))
    }

    fn write(&mut self, reference: &Reference<'_>, value: Value) -> Result<(), Error> {
        match reference {
            Reference::Binding(env, name) => {
                let scope = &self.realm.environments[*env];
                if scope.imports.contains_key(*name) {
                    return Err(Error::type_error(format_args!(
                        "cannot assign to import {name}"
                    )));
                }
                let binding = &scope.bindings[*name];
                if binding.value.is_none() {
                    return Err(Error::reference(format_args!(
                        "{name} used before initialization"
                    )));
                }
                if binding.mode == Declaration::Const {
                    return Err(Error::type_error(format_args!("cannot assign to {name}")));
                }
                self.initialize(*env, name, value)
            }
            Reference::Unbound(name) => {
                if self.strict && self.resolve_global(name)?.is_none() {
                    return Err(Error::reference(format_args!("{name} is not defined")));
                }
                self.assign_global(name, value)
            }
            Reference::Property(base, key) => match self.set_key(base, key, value) {
                Err(Error {
                    kind: Failure::Runtime("TypeErrorSilent"),
                    ..
                }) if !self.strict => Ok(()),
                other => other,
            },
        }
    }

    fn set_prototype(&mut self, target: &Value, prototype: &Value) -> Result<(), Error> {
        let Value::Object(id) = target else {
            return Err(Error::type_error("expected object"));
        };
        if let Some((_, proxy_target, handler)) = self.proxy_of(target)? {
            return self.proxy_set_prototype_of(proxy_target, handler, prototype);
        }
        let index = self.realm.check_object(*id)?;
        let proto = match prototype {
            Value::Null => None,
            Value::Object(id) => {
                self.realm.check_object(*id)?;
                Some(*id)
            }
            _ => return Err(Error::type_error("prototype must be an object or null")),
        };
        if self.realm.objects[index].module_exports.is_some() && proto.is_some() {
            return Err(Error::type_error(
                "cannot change the prototype of a module namespace",
            ));
        }
        let mut cursor = proto;
        while let Some(current) = cursor {
            if current == *id {
                return Err(Error::type_error("cyclic prototype"));
            }
            cursor = self.realm.objects[self.realm.check_object(current)?].prototype;
        }
        self.realm.objects[index].prototype = proto;
        Ok(())
    }

    fn map_pair(&mut self, key: Value, value: Value) -> Result<Value, Error> {
        let pair = self.realm.new_object(ObjectKind::Array { length: 0 })?;
        self.set_property(&pair, "0", key)?;
        self.set_property(&pair, "1", value)?;
        Ok(pair)
    }

    fn new_regex(&mut self, source: String, flags: String) -> Result<Value, Error> {
        regexp::compile(&source, &flags)?;
        let object = self.realm.new_object(ObjectKind::Regex { source, flags })?;
        self.set_property(&object, "lastIndex", Value::Number(0.0))?;
        if let Value::Object(id) = &object {
            let target = &mut self.realm.objects[id.index];
            target.non_enumerable.insert("lastIndex".into());
            target.non_configurable.insert("lastIndex".into());
        }
        Ok(object)
    }

    fn construct(&mut self, function: Value, args: &[Value]) -> Result<Value, Error> {
        let new_target = function.clone();
        self.construct_with(function, args, new_target)
    }

    fn construct_with(
        &mut self,
        function: Value,
        args: &[Value],
        new_target: Value,
    ) -> Result<Value, Error> {
        if let Value::HostFunction(id) = function {
            return check_size(
                self.host
                    .construct(id, args)
                    .map_err(Error::host)?
                    .ok_or_else(|| Error::type_error("value is not a constructor"))?,
            );
        }
        let Value::Object(id) = function else {
            return Err(Error::type_error("value is not a constructor"));
        };
        let index = self.realm.check_object(id)?;
        if matches!(
            self.realm.objects[index].kind,
            ObjectKind::Builtin(Builtin::Proxy)
        ) {
            return self.proxy_create(args);
        }
        if let ObjectKind::Proxy { constructor, .. } = self.realm.objects[index].kind {
            if !constructor {
                return Err(Error::type_error("value is not a constructor"));
            }
            return self.proxy_construct(id, args, new_target);
        }
        if let ObjectKind::BoundFunction {
            target,
            args: bound_args,
            ..
        } = &self.realm.objects[index].kind
        {
            let target = target.clone();
            let mut combined = bound_args.clone();
            if combined.len().saturating_add(args.len()) > MAX_PROPERTIES {
                return Err(Error::limit("call arguments"));
            }
            combined.extend_from_slice(args);
            let new_target = if new_target == function {
                target.clone()
            } else {
                new_target
            };
            return self.construct_with(target, &combined, new_target);
        }
        let kind = match &self.realm.objects[index].kind {
            ObjectKind::Builtin(builtin)
                if matches!(builtin, Builtin::ArrayBuffer)
                    || binary::ElemKind::of_builtin(*builtin).is_some() =>
            {
                let result = self.construct_buffer(*builtin, args)?;
                return self.adopt_new_target(result, &function, &new_target);
            }
            ObjectKind::Builtin(Builtin::Promise) => {
                let result = self.construct_promise(args)?;
                return self.adopt_new_target(result, &function, &new_target);
            }
            ObjectKind::Builtin(Builtin::Date) => {
                let date = self.construct_date(args)?;
                let prototype = self.get_property(&new_target, "prototype")?;
                if matches!(prototype, Value::Object(_)) {
                    self.set_prototype(&date, &prototype)?;
                }
                return Ok(date);
            }
            ObjectKind::Builtin(
                builtin @ (Builtin::Number | Builtin::Boolean | Builtin::String),
            ) => {
                let primitive = self.call_builtin(*builtin, Value::Undefined, args)?;
                let wrapper = self.realm.new_object(ObjectKind::Primitive(primitive))?;
                let prototype = self.get_property(&new_target, "prototype")?;
                if matches!(prototype, Value::Object(_)) {
                    self.set_prototype(&wrapper, &prototype)?;
                }
                return Ok(wrapper);
            }
            ObjectKind::Builtin(
                Builtin::Object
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
                | Builtin::FunctionConstructor,
            ) => {
                let result = self.invoke(Value::Object(id), Value::Undefined, args)?;
                return self.adopt_new_target(result, &function, &new_target);
            }
            ObjectKind::Function(closure)
                if matches!(
                    closure.function.kind,
                    FunctionKind::Ordinary
                        | FunctionKind::Constructor
                        | FunctionKind::DerivedConstructor
                ) && !closure.function.asynchronous
                    && !closure.function.generator =>
            {
                closure.function.kind
            }
            _ => return Err(Error::type_error("value is not a constructor")),
        };
        if kind == FunctionKind::DerivedConstructor {
            self.construct_info = Some((function.clone(), new_target));
            let result = self.invoke(function, Value::Undefined, args);
            self.construct_info = None;
            return result;
        }
        let prototype = self.get_property(&new_target, "prototype")?;
        let instance = self.realm.new_object(ObjectKind::Ordinary)?;
        if matches!(prototype, Value::Object(_)) {
            self.set_prototype(&instance, &prototype)?;
        }
        if kind == FunctionKind::Constructor {
            self.run_field_initializers(&function, &instance)?;
        }
        self.construct_info = Some((function.clone(), new_target));
        let result = self.invoke(function, instance.clone(), args);
        self.construct_info = None;
        let result = result?;
        Ok(
            if matches!(
                result,
                Value::Object(_) | Value::HostObject(_) | Value::Float32Array(_)
            ) {
                result
            } else {
                instance
            },
        )
    }

    /// CreateDynamicFunction: builds a function from parameter and body text. `prefix` is
    /// the function form: "function", "async function", "function*" or "async function*".
    fn dynamic_function(&mut self, prefix: &str, args: &[Value]) -> Result<Value, Error> {
        let mut parameters = Vec::new();
        for value in args.iter().take(args.len().saturating_sub(1)) {
            parameters.push(self.coerce_text(value)?);
        }
        let body = match args.last() {
            // With Trusted Types required, the body must be a TrustedScript or be accepted
            // by the default policy.
            Some(value) => {
                let checked =
                    self.trusted_sink_value(value.clone(), TrustedType::Script, "Function")?;
                self.coerce_text(&checked)?
            }
            None => String::new(),
        };
        let parameters = parameters.join(",");
        if !parser::brackets_balanced(&parameters) || !parser::brackets_balanced(&body) {
            return Err(Error::runtime(
                "SyntaxError",
                "Function constructor arguments have unbalanced brackets",
            ));
        }
        let source = format!("({prefix} anonymous({parameters}\n) {{\n{body}\n}})");
        self.eval_global(&source)
    }

    fn instanceof(&mut self, value: Value, constructor: Value) -> Result<Value, Error> {
        if let Value::HostFunction(id) = constructor {
            return self
                .host
                .has_instance(id, &value)
                .map_err(Error::host)?
                .map(Value::Bool)
                .ok_or_else(|| {
                    Error::type_error("right operand of instanceof is not a constructor")
                });
        }
        let Value::Object(id) = constructor else {
            return Err(Error::type_error(
                "right operand of instanceof is not callable",
            ));
        };
        self.realm.check_object(id)?;
        if !self.is_callable(&constructor) {
            return Err(Error::type_error(
                "right operand of instanceof is not callable",
            ));
        }
        let host_start = match &value {
            Value::HostFunction(_) => self.realm.function_prototype,
            Value::HostObject(_) => Some(self.realm.object_prototype_id()),
            _ => None,
        };
        let Value::Object(prototype) = self.get_property(&Value::Object(id), "prototype")? else {
            return Err(Error::type_error("constructor prototype is not an object"));
        };
        if let Some(start) = host_start {
            // A host value inherits from Function.prototype / Object.prototype.
            if start == prototype {
                return Ok(Value::Bool(true));
            }
            return self.instanceof(Value::Object(start), constructor);
        }
        let Value::Object(mut current) = value else {
            return Ok(Value::Bool(false));
        };
        loop {
            let next = if let Some((target, handler)) = self.proxy_ref(current)? {
                match self.proxy_get_prototype_of(target, handler)? {
                    Value::Object(next) => Some(next),
                    _ => None,
                }
            } else {
                let index = self.realm.check_object(current)?;
                self.realm.objects[index].prototype
            };
            match next {
                Some(next) if next == prototype => return Ok(Value::Bool(true)),
                Some(next) => current = next,
                None => return Ok(Value::Bool(false)),
            }
        }
    }

    fn get_key(&mut self, base: &Value, key: &Value) -> Result<Value, Error> {
        let Value::Symbol(id, _) = key else {
            return self.get_property(base, &key.to_js_string());
        };
        match base {
            Value::Object(object) => {
                let index = self.realm.check_object(*object)?;
                if *id == 3
                    && matches!(
                        self.realm.objects[index].kind,
                        ObjectKind::MapCollection { .. }
                    )
                {
                    return Ok(self.realm.builtin(Builtin::MapEntries));
                }
                if *id == 3 && matches!(self.realm.objects[index].kind, ObjectKind::Set { .. }) {
                    return Ok(self.realm.builtin(Builtin::SetValues));
                }
                let name = self.realm.property_name(key);
                self.get_property(base, &name)
            }
            Value::Null | Value::Undefined => Err(Error::type_error(
                "cannot read property of null or undefined",
            )),
            Value::String(_) | Value::Number(_) | Value::Bool(_) | Value::Symbol(..) => {
                let name = self.realm.property_name(key);
                self.get_property(base, &name)
            }
            _ => Ok(Value::Undefined),
        }
    }
    fn set_key(&mut self, base: &Value, key: &Value, value: Value) -> Result<(), Error> {
        let Value::Symbol(..) = key else {
            return self.set_property(base, &key.to_js_string(), value);
        };
        let Value::Object(_) = base else {
            return Err(Error::type_error("cannot assign symbol property"));
        };
        let name = self.realm.property_name(key);
        self.set_property(base, &name, value)
    }
    fn delete_key(&mut self, base: &Value, key: &Value) -> Result<bool, Error> {
        let Value::Symbol(..) = key else {
            return self.delete_property(base, &key.to_js_string());
        };
        match base {
            Value::Object(_) => {
                let name = self.realm.property_name(key);
                self.delete_property(base, &name)
            }
            Value::Null | Value::Undefined => Err(Error::type_error(
                "cannot delete property of null or undefined",
            )),
            _ => Ok(true),
        }
    }
    fn has_key(&mut self, base: &Value, key: &Value) -> Result<bool, Error> {
        let Value::Symbol(..) = key else {
            return self.has_property(base, &key.to_js_string());
        };
        let Value::Object(_) = base else {
            return Err(Error::type_error("right operand of in must be an object"));
        };
        let name = self.realm.property_name(key);
        self.has_property(base, &name)
    }
    /// Symbol keys of an object's own properties, in definition order.
    fn own_symbol_keys(&self, value: &Value, enumerable_only: bool) -> Result<Vec<Value>, Error> {
        let Value::Object(id) = value else {
            return Ok(Vec::new());
        };
        if let Ok(Some((target, _))) = self.proxy_ref(*id) {
            return self.own_symbol_keys(&Value::Object(target), enumerable_only);
        }
        let object = &self.realm.objects[self.realm.check_object(*id)?];
        Ok(object
            .property_order
            .iter()
            .filter(|key| !enumerable_only || !object.non_enumerable.contains(*key))
            .filter_map(|key| symbol_from_name(key))
            .filter_map(|symbol| self.realm.symbol_keys.get(&symbol).cloned())
            .collect())
    }
    fn get_property(&mut self, base: &Value, key: &str) -> Result<Value, Error> {
        match base {
            Value::Float32Array(data) => {
                let data = data.borrow();
                Ok(match key {
                    "length" => Value::Number(data.len() as f64),
                    "byteLength" => Value::Number((data.len() * 4) as f64),
                    "byteOffset" => Value::Number(0.0),
                    _ => array_index(key)
                        .and_then(|i| data.get(i as usize))
                        .map_or(Value::Undefined, |v| Value::Number(*v as f64)),
                })
            }
            Value::HostObject(id) => {
                if self.host.is_global_object(*id) {
                    if let Some(value) = self.global_own(key)? {
                        return Ok(value);
                    }
                }
                let value = self
                    .host
                    .get(*id, key)
                    .map_err(Error::host)
                    .and_then(check_size)?;
                if value == Value::Undefined && self.host.is_global_object(*id) {
                    // Inherited properties of the global object (`Object.prototype`).
                    let global = Value::Object(self.engine_global());
                    if self.has_property(&global, key)? {
                        return self.get_property(&global, key);
                    }
                }
                if value == Value::Undefined && self.host.uses_array_methods(*id) {
                    if let Some(builtin) = Builtin::for_array(key) {
                        return Ok(self.realm.builtin(builtin));
                    }
                }
                if value == Value::Undefined {
                    // `hasOwnProperty`, `toString`, `valueOf`, ... come from Object.prototype.
                    return self.primitive_property(
                        Some(self.realm.object_prototype_id()),
                        base,
                        key,
                    );
                }
                Ok(value)
            }
            Value::HostFunction(id) => {
                let value = self
                    .host
                    .get_function(*id, key)
                    .map_err(Error::host)
                    .and_then(check_size)?;
                if value == Value::Undefined {
                    // `call`, `apply`, `bind`, `toString`, ...: a host function is a Function.
                    return self.primitive_property(self.realm.function_prototype, base, key);
                }
                Ok(value)
            }
            Value::Null | Value::Undefined => Err(Error::type_error(format_args!(
                "cannot read {key} from {base}"
            ))),
            Value::String(text) => {
                if key == "length" {
                    return Ok(Value::Number(text.encode_utf16().count() as f64));
                }
                if let Some(index) = array_index(key) {
                    if let Some(unit) = text.encode_utf16().nth(index as usize) {
                        return Ok(Value::String(
                            char::from_u32(u32::from(unit))
                                .map_or_else(|| String::from('\u{fffd}'), |ch| ch.to_string()),
                        ));
                    }
                }
                self.primitive_property(self.realm.string_prototype, base, key)
            }
            Value::Number(_) => self.primitive_property(self.realm.number_prototype, base, key),
            Value::Bool(_) => self.primitive_property(self.realm.boolean_prototype, base, key),
            Value::Symbol(..) => self.primitive_property(self.realm.symbol_prototype, base, key),
            Value::BigInt(_) => self.primitive_property(self.realm.bigint_prototype, base, key),
            Value::Object(id) => {
                let mut index = self.realm.check_object(*id)?;
                if matches!(self.realm.objects[index].kind, ObjectKind::Proxy { .. }) {
                    if let Some((target, handler)) = self.proxy_ref(*id)? {
                        return self.proxy_get(*id, target, handler, key);
                    }
                }
                loop {
                    let object = &self.realm.objects[index];
                    if let ObjectKind::TypedArray(view) = object.kind {
                        if binary::is_numeric_key(key) {
                            return Ok(binary::view_index(view, key)
                                .map_or(Value::Undefined, |i| self.realm.view_value(view, i)));
                        }
                    }
                    if let Some(exports) = &object.module_exports {
                        return match exports.get(key) {
                            Some((env, name)) => self.read_local_binding(*env, name),
                            None => Ok(Value::Undefined),
                        };
                    }
                    if let Some((getter, _)) = object.accessors.get(key) {
                        let getter = getter.clone();
                        return if getter == Value::Undefined {
                            Ok(Value::Undefined)
                        } else {
                            self.invoke(getter, base.clone(), &[])
                        };
                    }
                    if let ObjectKind::Arguments { env, mapped } = &object.kind {
                        if let Some(name) = mapped.get(key) {
                            return Ok(self.realm.environments[*env].bindings[name]
                                .value
                                .clone()
                                .unwrap_or(Value::Undefined));
                        }
                    }
                    if let Some(value) = object.properties.get(key) {
                        return Ok(value.clone());
                    }
                    let special = match (&object.kind, key) {
                        (ObjectKind::Primitive(Value::String(text)), "length") => {
                            Value::Number(text.encode_utf16().count() as f64)
                        }
                        (ObjectKind::Regex { source, .. }, "source") => {
                            Value::String(self.regexp_source(source))
                        }
                        (ObjectKind::Regex { flags, .. }, flag_key)
                            if regexp_flag_name(flag_key).is_some_and(|_| true) =>
                        {
                            let flag = regexp_flag_name(flag_key).unwrap_or('g');
                            Value::Bool(flags.contains(flag))
                        }
                        (ObjectKind::Regex { flags, .. }, "flags") => Value::String(
                            "dgimsuvy"
                                .chars()
                                .filter(|ch| flags.contains(*ch))
                                .collect(),
                        ),
                        (ObjectKind::Builtin(Builtin::Object), "getOwnPropertyNames") => {
                            self.realm.builtin(Builtin::ObjectGetOwnPropertyNames)
                        }
                        (ObjectKind::Builtin(Builtin::Object), "getOwnPropertyDescriptor") => {
                            self.realm.builtin(Builtin::ObjectGetOwnPropertyDescriptor)
                        }
                        (ObjectKind::Builtin(Builtin::Object), "defineProperty") => {
                            self.realm.builtin(Builtin::ObjectDefineProperty)
                        }
                        (ObjectKind::Builtin(Builtin::Object), "create") => {
                            self.realm.builtin(Builtin::ObjectCreate)
                        }
                        (ObjectKind::Builtin(Builtin::Object), "getPrototypeOf") => {
                            self.realm.builtin(Builtin::ObjectGetPrototypeOf)
                        }
                        (ObjectKind::Builtin(Builtin::Object), "setPrototypeOf") => {
                            self.realm.builtin(Builtin::ObjectSetPrototypeOf)
                        }
                        (ObjectKind::Builtin(Builtin::Object), "keys") => {
                            self.realm.builtin(Builtin::ObjectKeys)
                        }
                        (ObjectKind::Builtin(Builtin::Object), "getOwnPropertySymbols") => {
                            self.realm.builtin(Builtin::ObjectGetOwnPropertySymbols)
                        }
                        (ObjectKind::Math, "floor") => self.realm.builtin(Builtin::MathFloor),
                        (ObjectKind::Math, "clz32") => self.realm.builtin(Builtin::MathClz32),
                        (ObjectKind::Math, "log") => self.realm.builtin(Builtin::MathLog),
                        (ObjectKind::Math, "min") => self.realm.builtin(Builtin::MathMin),
                        (ObjectKind::Math, "random") => self.realm.builtin(Builtin::MathRandom),
                        (ObjectKind::Math, "LN2") => Value::Number(std::f64::consts::LN_2),
                        (ObjectKind::Builtin(Builtin::Date), "now") => {
                            self.realm.builtin(Builtin::DateNow)
                        }
                        (ObjectKind::Builtin(Builtin::ArrayBuffer), "isView") => {
                            self.realm.builtin(Builtin::ArrayBufferIsView)
                        }
                        (ObjectKind::ArrayBuffer(bytes), "byteLength") => {
                            Value::Number(bytes.len() as f64)
                        }
                        (ObjectKind::TypedArray(view), "length") => {
                            Value::Number(view.length as f64)
                        }
                        (ObjectKind::TypedArray(view), "byteLength") => {
                            Value::Number(view.byte_length() as f64)
                        }
                        (ObjectKind::TypedArray(view), "byteOffset") => {
                            Value::Number(view.offset as f64)
                        }
                        (ObjectKind::TypedArray(view), "buffer") => Value::Object(view.buffer),
                        (ObjectKind::Builtin(Builtin::Array), "isArray") => {
                            self.realm.builtin(Builtin::ArrayIsArray)
                        }
                        (ObjectKind::Builtin(Builtin::Symbol), "for") => {
                            self.realm.builtin(Builtin::SymbolFor)
                        }
                        (ObjectKind::Builtin(Builtin::Symbol), "keyFor") => {
                            self.realm.builtin(Builtin::SymbolKeyFor)
                        }
                        (ObjectKind::Builtin(Builtin::Object), "assign") => {
                            self.realm.builtin(Builtin::ObjectAssign)
                        }
                        (ObjectKind::WeakCollection { is_map: true, .. }, "get") => {
                            self.realm.builtin(Builtin::WeakGet)
                        }
                        (ObjectKind::WeakCollection { is_map: true, .. }, "set") => {
                            self.realm.builtin(Builtin::WeakSetEntry)
                        }
                        (ObjectKind::WeakCollection { is_map: false, .. }, "add") => {
                            self.realm.builtin(Builtin::WeakAdd)
                        }
                        (ObjectKind::WeakCollection { .. }, "has") => {
                            self.realm.builtin(Builtin::WeakHas)
                        }
                        (ObjectKind::WeakCollection { .. }, "delete") => {
                            self.realm.builtin(Builtin::WeakDelete)
                        }
                        (ObjectKind::MapIterator { .. }, "next") => {
                            self.realm.builtin(Builtin::MapIteratorNext)
                        }
                        (ObjectKind::MapCollection { entries }, "size") => {
                            Value::Number(entries.iter().flatten().count() as f64)
                        }
                        (ObjectKind::MapCollection { .. }, "set") => {
                            self.realm.builtin(Builtin::MapSet)
                        }
                        (ObjectKind::MapCollection { .. }, "get") => {
                            self.realm.builtin(Builtin::MapGet)
                        }
                        (ObjectKind::MapCollection { .. }, "has") => {
                            self.realm.builtin(Builtin::MapHas)
                        }
                        (ObjectKind::MapCollection { .. }, "delete") => {
                            self.realm.builtin(Builtin::MapDelete)
                        }
                        (ObjectKind::MapCollection { .. }, "clear") => {
                            self.realm.builtin(Builtin::MapClear)
                        }
                        (ObjectKind::MapCollection { .. }, "entries") => {
                            self.realm.builtin(Builtin::MapEntries)
                        }
                        (ObjectKind::MapCollection { .. }, "keys") => {
                            self.realm.builtin(Builtin::MapKeys)
                        }
                        (ObjectKind::MapCollection { .. }, "values") => {
                            self.realm.builtin(Builtin::MapValues)
                        }
                        (ObjectKind::MapCollection { .. }, "forEach") => {
                            self.realm.builtin(Builtin::MapForEach)
                        }
                        (ObjectKind::SetIterator { .. }, "next") => {
                            self.realm.builtin(Builtin::SetIteratorNext)
                        }
                        (ObjectKind::Set { values }, "size") => {
                            Value::Number(values.iter().flatten().count() as f64)
                        }
                        (ObjectKind::Set { .. }, "forEach") => {
                            self.realm.builtin(Builtin::SetForEach)
                        }
                        (ObjectKind::Set { .. }, "add") => self.realm.builtin(Builtin::SetAdd),
                        (ObjectKind::Set { .. }, "has") => self.realm.builtin(Builtin::SetHas),
                        (ObjectKind::Set { .. }, "delete") => {
                            self.realm.builtin(Builtin::SetDelete)
                        }
                        (ObjectKind::Set { .. }, "clear") => self.realm.builtin(Builtin::SetClear),
                        (ObjectKind::Set { .. }, "values" | "keys") => {
                            self.realm.builtin(Builtin::SetValues)
                        }
                        (ObjectKind::Array { length }, "length") => {
                            Value::Number(f64::from(*length))
                        }
                        (
                            ObjectKind::Function(_)
                            | ObjectKind::BoundFunction { .. }
                            | ObjectKind::PromiseCallback(_)
                            | ObjectKind::Builtin(_)
                            | ObjectKind::Native(_),
                            "bind",
                        ) => self.realm.builtin(Builtin::FunctionBind),
                        (
                            ObjectKind::Function(_)
                            | ObjectKind::BoundFunction { .. }
                            | ObjectKind::PromiseCallback(_)
                            | ObjectKind::Builtin(_)
                            | ObjectKind::Native(_),
                            "call",
                        ) => self.realm.builtin(Builtin::FunctionCall),
                        (ObjectKind::Function(closure), "length")
                            if !object.function_props_realized =>
                        {
                            Value::Number(closure.function.length() as f64)
                        }
                        (ObjectKind::Function(closure), "name")
                            if !object.function_props_realized =>
                        {
                            Value::String(closure.function.name.clone().unwrap_or_default())
                        }
                        _ => Value::Undefined,
                    };
                    if special != Value::Undefined {
                        return Ok(special);
                    }
                    match object.prototype {
                        Some(id) => index = self.realm.check_object(id)?,
                        None => return Ok(Value::Undefined),
                    }
                }
            }
        }
    }

    /// Applies ToPrimitive/ToNumeric to operands of the binary operators.
    fn coerce_operands(
        &mut self,
        op: Binary,
        left: Value,
        right: Value,
    ) -> Result<(Value, Value), Error> {
        let is_object = |value: &Value| matches!(value, Value::Object(_));
        match op {
            Binary::And
            | Binary::Or
            | Binary::Nullish
            | Binary::StrictEqual
            | Binary::StrictNotEqual
            | Binary::In
            | Binary::Instanceof => Ok((left, right)),
            Binary::Equal | Binary::NotEqual => {
                let object_vs_primitive = |a: &Value, b: &Value| {
                    is_object(a) && !is_object(b) && !matches!(b, Value::Null | Value::Undefined)
                };
                if object_vs_primitive(&left, &right) {
                    let left = self.coerce_primitive(&left, native::Hint::Default)?;
                    Ok((left, right))
                } else if object_vs_primitive(&right, &left) {
                    let right = self.coerce_primitive(&right, native::Hint::Default)?;
                    Ok((left, right))
                } else {
                    Ok((left, right))
                }
            }
            Binary::Add => {
                let left = self.coerce_primitive(&left, native::Hint::Default)?;
                let right = self.coerce_primitive(&right, native::Hint::Default)?;
                if matches!(left, Value::Symbol(..)) || matches!(right, Value::Symbol(..)) {
                    return Err(Error::type_error(
                        "cannot convert a symbol to a string or number",
                    ));
                }
                Ok((left, right))
            }
            Binary::Less | Binary::LessEqual | Binary::Greater | Binary::GreaterEqual => {
                let left = self.coerce_primitive(&left, native::Hint::Number)?;
                let right = self.coerce_primitive(&right, native::Hint::Number)?;
                if matches!(left, Value::Symbol(..)) || matches!(right, Value::Symbol(..)) {
                    return Err(Error::type_error("cannot convert a symbol to a number"));
                }
                Ok((left, right))
            }
            _ => {
                let left = self.coerce_numeric(&left)?;
                let right = self.coerce_numeric(&right)?;
                Ok((left, right))
            }
        }
    }

    /// The wrapper object (`Object(1)`, `Object(1n)`) of a primitive.
    fn primitive_wrapper(&mut self, primitive: Value) -> Result<Value, Error> {
        let wrapper = self
            .realm
            .new_object(ObjectKind::Primitive(primitive.clone()))?;
        let prototype = match primitive {
            Value::Symbol(..) => self.realm.symbol_prototype,
            _ => None,
        };
        if let (Value::Object(id), Some(prototype)) = (&wrapper, prototype) {
            self.realm.objects[id.index].prototype = Some(prototype);
        }
        Ok(wrapper)
    }

    /// Evaluates source text as a global script, reporting syntax errors as exceptions.
    pub(super) fn eval_global(&mut self, source: &str) -> Result<Value, Error> {
        self.host
            .allow_string_compilation()
            .map_err(|message| Error::runtime("EvalError", message))?;
        if source.len() > MAX_SOURCE_BYTES {
            return Err(Error::limit("source size"));
        }
        let statements = parser::parse(source, "").map_err(|error| match error.kind {
            Failure::Syntax => Error::runtime(
                "SyntaxError",
                error.message.trim_start_matches([':', ' ']).to_owned(),
            ),
            _ => error,
        })?;
        let frame = Frame {
            env: 0,
            receiver: self.global_this(),
        };
        self.prepare_scope(&statements, &frame, true)?;
        Ok(self.statements(&statements, &frame)?.value())
    }

    /// Coerces the receiver of a sloppy-mode function call.
    fn sloppy_this(&mut self, receiver: Value) -> Result<Value, Error> {
        match receiver {
            Value::Undefined | Value::Null => Ok(self.global_this()),
            Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Symbol(..)
            | Value::BigInt(_) => {
                let wrapper = self
                    .realm
                    .new_object(ObjectKind::Primitive(receiver.clone()))?;
                if matches!(receiver, Value::Symbol(..)) {
                    if let (Value::Object(id), Some(prototype)) =
                        (&wrapper, self.realm.symbol_prototype)
                    {
                        self.realm.objects[id.index].prototype = Some(prototype);
                    }
                }
                Ok(wrapper)
            }
            other => Ok(other),
        }
    }

    fn primitive_property(
        &mut self,
        prototype: Option<ObjectId>,
        receiver: &Value,
        key: &str,
    ) -> Result<Value, Error> {
        let Some(prototype) = prototype else {
            return Ok(Value::Undefined);
        };
        let mut current = self.realm.check_object(prototype)?;
        loop {
            let object = &self.realm.objects[current];
            if let Some((getter, _)) = object.accessors.get(key) {
                let getter = getter.clone();
                return if getter == Value::Undefined {
                    Ok(Value::Undefined)
                } else {
                    self.invoke(getter, receiver.clone(), &[])
                };
            }
            if let Some(value) = object.properties.get(key) {
                return Ok(value.clone());
            }
            match object.prototype {
                Some(next) => current = self.realm.check_object(next)?,
                None => return Ok(Value::Undefined),
            }
        }
    }

    /// Turns a closure's virtual `length` and `name` into ordinary own properties.
    fn realize_function_properties(&mut self, value: &Value) {
        let Value::Object(id) = value else {
            return;
        };
        let Some(object) = self.realm.objects.get_mut(id.index) else {
            return;
        };
        let ObjectKind::Function(closure) = &object.kind else {
            return;
        };
        if object.function_props_realized {
            return;
        }
        let length = Value::Number(closure.function.length() as f64);
        let name = Value::String(closure.function.name.clone().unwrap_or_default());
        object.function_props_realized = true;
        for (position, (key, value)) in [("length", length), ("name", name)].into_iter().enumerate()
        {
            if object.properties.contains_key(key) {
                continue;
            }
            object.properties.insert(key.into(), value);
            let at = position.min(object.property_order.len());
            object.property_order.insert(at, key.into());
            object.non_enumerable.insert(key.into());
            object.non_writable.insert(key.into());
        }
    }

    fn delete_property(&mut self, base: &Value, key: &str) -> Result<bool, Error> {
        if matches!(key, "length" | "name") {
            self.realize_function_properties(base);
        }
        match base {
            Value::Null | Value::Undefined => Err(Error::type_error(
                "cannot delete a property of null or undefined",
            )),
            Value::HostObject(id) => {
                if self.host.is_global_object(*id) {
                    let global = self.engine_global();
                    if self.realm.objects[global.index]
                        .properties
                        .contains_key(key)
                    {
                        return self.delete_property(&Value::Object(global), key);
                    }
                }
                self.host.delete(*id, key).map_err(Error::host)
            }
            Value::Float32Array(data) => {
                Ok(array_index(key).is_none_or(|index| (index as usize) >= data.borrow().len()))
            }
            Value::String(text) => Ok(key != "length"
                && array_index(key)
                    .is_none_or(|index| (index as usize) >= text.encode_utf16().count())),
            Value::Object(id) => {
                let index = self.realm.check_object(*id)?;
                if matches!(self.realm.objects[index].kind, ObjectKind::Proxy { .. }) {
                    if let Some((target, handler)) = self.proxy_ref(*id)? {
                        return self.proxy_delete(target, handler, key);
                    }
                }
                let object = &mut self.realm.objects[index];
                if let ObjectKind::TypedArray(view) = object.kind {
                    if binary::view_index(view, key).is_some() {
                        return Ok(false);
                    }
                }
                if object.non_configurable.contains(key) {
                    return Ok(false);
                }
                if matches!(object.kind, ObjectKind::Array { .. }) && key == "length" {
                    return Ok(false);
                }
                if object.properties.remove(key).is_some() {
                    if let ObjectKind::Arguments { mapped, .. } = &mut object.kind {
                        mapped.remove(key);
                    }
                    object.property_order.retain(|name| name != key);
                    object.non_enumerable.remove(key);
                    object.non_writable.remove(key);
                    object.accessors.remove(key);
                }
                Ok(true)
            }
            _ => Ok(true),
        }
    }

    fn has_property(&mut self, base: &Value, key: &str) -> Result<bool, Error> {
        match base {
            Value::HostObject(id) => {
                if self.host.is_global_object(*id) {
                    let global = Value::Object(self.engine_global());
                    if self.has_property(&global, key)? {
                        return Ok(true);
                    }
                }
                self.host.has_property(*id, key).map_err(Error::host)
            }
            Value::Float32Array(data) => Ok(matches!(key, "length" | "byteLength" | "byteOffset")
                || array_index(key).is_some_and(|i| (i as usize) < data.borrow().len())),
            Value::Object(id) => {
                let mut index = self.realm.check_object(*id)?;
                if matches!(self.realm.objects[index].kind, ObjectKind::Proxy { .. }) {
                    if let Some((target, handler)) = self.proxy_ref(*id)? {
                        return self.proxy_has(target, handler, key);
                    }
                }
                loop {
                    let object = &self.realm.objects[index];
                    let found = object.properties.contains_key(key)
                        || match &object.kind {
                            ObjectKind::Array { .. } => {
                                key == "length" || Builtin::for_array(key).is_some()
                            }
                            ObjectKind::ArrayBuffer(_) => key == "byteLength",
                            ObjectKind::Builtin(Builtin::ArrayBuffer) => key == "isView",
                            ObjectKind::TypedArray(view) => {
                                matches!(key, "buffer" | "byteLength" | "byteOffset" | "length")
                                    || binary::view_index(*view, key).is_some()
                            }
                            ObjectKind::Function(_) => {
                                !object.function_props_realized && matches!(key, "length" | "name")
                            }
                            ObjectKind::Regex { .. } => matches!(key, "source" | "flags"),
                            ObjectKind::Builtin(Builtin::Object) => {
                                matches!(key, "keys" | "assign")
                            }
                            _ => false,
                        };
                    if found {
                        return Ok(true);
                    }
                    match object.prototype {
                        Some(id) => index = self.realm.check_object(id)?,
                        None => return Ok(false),
                    }
                }
            }
            _ => Err(Error::type_error("right operand of in must be an object")),
        }
    }

    fn set_property(&mut self, base: &Value, key: &str, value: Value) -> Result<(), Error> {
        match base {
            Value::Float32Array(data) => {
                if let Some(index) = array_index(key) {
                    if let Some(slot) = data.borrow_mut().get_mut(index as usize) {
                        *slot = value.number() as f32;
                    }
                }
                Ok(())
            }
            Value::HostObject(id) => {
                if self.host.is_global_object(*id) {
                    let global = self.engine_global();
                    let owned = self.realm.objects[global.index]
                        .properties
                        .contains_key(key);
                    let created = !owned
                        && self.host.global_object().is_some()
                        && matches!(self.host.has_property(*id, key), Ok(false));
                    if owned || created {
                        // A script-created (or builtin) global: the realm owns it.
                        return self.set_property(&Value::Object(global), key, value);
                    }
                }
                let value = match self.host.trusted_property_sink(*id, key) {
                    Some(kind) => self.trusted_sink_value(value, kind, key)?,
                    None => value,
                };
                self.host.set(*id, key, value).map_err(Error::host)
            }
            Value::Object(id) => {
                let index = self.realm.check_object(*id)?;
                if matches!(self.realm.objects[index].kind, ObjectKind::Proxy { .. }) {
                    if let Some((target, handler)) = self.proxy_ref(*id)? {
                        return self.proxy_set(*id, target, handler, key, value);
                    }
                }
                if self.realm.objects[index].module_exports.is_some() {
                    return Err(Error::type_error("cannot assign to a module namespace"));
                }
                match self.realm.objects[index].kind {
                    ObjectKind::ArrayBuffer(_) if key == "byteLength" => return Ok(()),
                    ObjectKind::TypedArray(view) => {
                        if self.set_byte_view_property(view, key, &value)? {
                            return Ok(());
                        }
                    }
                    _ => {}
                }
                let mut current = Some(*id);
                while let Some(proto) = current {
                    let obj = &self.realm.objects[self.realm.check_object(proto)?];
                    if let Some((_, setter)) = obj.accessors.get(key) {
                        let setter = setter.clone();
                        if setter != Value::Undefined {
                            self.invoke(setter, base.clone(), &[value])?;
                            return Ok(());
                        }
                        return Err(Error::readonly(format_args!("{key} has no setter")));
                    }
                    if obj.non_writable.contains(key) {
                        return Err(Error::readonly(format_args!("{key} is read-only")));
                    }
                    if obj.properties.contains_key(key) {
                        break;
                    }
                    current = obj.prototype;
                }
                let mapping = match &self.realm.objects[index].kind {
                    ObjectKind::Arguments { env, mapped } => {
                        mapped.get(key).map(|name| (*env, name.clone()))
                    }
                    _ => None,
                };
                if let Some((env, name)) = mapping {
                    self.initialize(env, &name, value.clone())?;
                }
                if !self.realm.objects[index].extensible
                    && !self.realm.objects[index].properties.contains_key(key)
                {
                    return Err(Error::readonly(format_args!(
                        "cannot add property {key}, object is not extensible"
                    )));
                }
                let object = &mut self.realm.objects[index];
                if key == "length" {
                    if let ObjectKind::Array { length } = &mut object.kind {
                        let new_length = value.number();
                        if !(0.0..=f64::from(u32::MAX)).contains(&new_length)
                            || new_length.fract() != 0.0
                        {
                            return Err(Error::range("invalid array length"));
                        }
                        let new_length = new_length as u32;
                        if new_length < *length {
                            object.properties.retain(|key, _| {
                                array_index(key).is_none_or(|entry| entry < new_length)
                            });
                            object
                                .property_order
                                .retain(|key| object.properties.contains_key(key));
                        }
                        *length = new_length;
                        return Ok(());
                    }
                }
                if object.properties.len() >= MAX_PROPERTIES && !object.properties.contains_key(key)
                {
                    return Err(Error::limit("object properties"));
                }
                self.realm.account_for(key, &value)?;
                let object = &mut self.realm.objects[index];
                if let (ObjectKind::Array { length }, Some(index)) =
                    (&mut object.kind, array_index(key))
                {
                    *length = (*length).max(index + 1);
                }
                if !object.properties.contains_key(key) {
                    object.property_order.push(key.into());
                }
                object.properties.insert(key.into(), value);
                Ok(())
            }
            _ => Err(Error::type_error(format_args!(
                "cannot assign {key} on {base}"
            ))),
        }
    }

    fn make_function(
        &mut self,
        function: &Rc<Function>,
        frame: &Frame,
        expression: bool,
    ) -> Result<Value, Error> {
        let mut environment = frame.env;
        let binds_name = expression && function.kind == FunctionKind::Ordinary;
        if binds_name && function.name.is_some() {
            environment = self.realm.environment(frame.env, false)?;
        }
        self.realm.capture(environment);
        let closure = Closure {
            function: Rc::clone(function),
            environment,
            bound_receiver: (function.kind == FunctionKind::Arrow).then(|| frame.receiver.clone()),
            home: None,
            class: None,
        };
        let value = self.realm.new_object(ObjectKind::Function(closure))?;
        if function.generator {
            let parent = self.realm.intrinsics[if function.asynchronous {
                "%AsyncGeneratorPrototype%"
            } else {
                "%GeneratorPrototype%"
            }];
            let prototype = self.realm.new_object(ObjectKind::Ordinary)?;
            let Value::Object(proto_id) = prototype else {
                unreachable!()
            };
            self.realm.objects[proto_id.index].prototype = Some(parent);
            let Value::Object(function_id) = value else {
                unreachable!()
            };
            let function_prototype = self.realm.intrinsics[if function.asynchronous {
                "%AsyncGeneratorFunction.prototype%"
            } else {
                "%GeneratorFunction.prototype%"
            }];
            let object = &mut self.realm.objects[function_id.index];
            object.prototype = Some(function_prototype);
            object
                .properties
                .insert("prototype".into(), Value::Object(proto_id));
            object.property_order.push("prototype".into());
            object.non_enumerable.insert("prototype".into());
            object.non_configurable.insert("prototype".into());
        } else if function.asynchronous {
            let Value::Object(function_id) = value else {
                unreachable!()
            };
            self.realm.objects[function_id.index].prototype =
                Some(self.realm.intrinsics["%AsyncFunction.prototype%"]);
        } else if function.kind == FunctionKind::Ordinary {
            let prototype = self.realm.new_object(ObjectKind::Ordinary)?;
            self.set_property(&prototype, "constructor", value.clone())?;
            let Value::Object(proto_id) = prototype else {
                unreachable!()
            };
            self.realm.objects[proto_id.index]
                .non_enumerable
                .insert("constructor".into());
            self.set_property(&value, "prototype", Value::Object(proto_id))?;
            let Value::Object(function_id) = value else {
                unreachable!()
            };
            self.realm.objects[function_id.index]
                .non_enumerable
                .insert("prototype".into());
        }
        if binds_name {
            if let Some(name) = &function.name {
                self.define(environment, name, Declaration::Const, Some(value.clone()))?;
            }
        }
        Ok(value)
    }

    fn invoke(&mut self, function: Value, receiver: Value, args: &[Value]) -> Result<Value, Error> {
        self.step()?;
        if let Value::HostFunction(id) = function {
            if let Some((index, kind)) = self.host.trusted_call_sink(id, &receiver, args) {
                if let Some(value) = args.get(index) {
                    let mut checked = args.to_vec();
                    checked[index] = self.trusted_sink_value(value.clone(), kind, "method")?;
                    return self
                        .host
                        .call(id, receiver, &checked)
                        .map_err(Error::host)
                        .and_then(check_size);
                }
                if self.host.require_trusted_types() {
                    return Err(Error::type_error("Trusted Types sink argument required"));
                }
            }
            if let Some(index) = self.host.buffer_source_argument(id) {
                let value = args.get(index).unwrap_or(&Value::Undefined);
                let bytes = self.realm.buffer_source(value)?;
                return self
                    .host
                    .call_with_buffer_source(id, receiver, args, bytes)
                    .map_err(Error::host)
                    .and_then(check_size);
            }
            if args
                .iter()
                .any(|arg| self.realm.float32_for_host(arg).is_some())
            {
                let converted: Vec<Value> = args
                    .iter()
                    .map(|arg| {
                        self.realm
                            .float32_for_host(arg)
                            .unwrap_or_else(|| arg.clone())
                    })
                    .collect();
                return self
                    .host
                    .call(id, receiver, &converted)
                    .map_err(Error::host)
                    .and_then(check_size);
            }
            return self
                .host
                .call(id, receiver, args)
                .map_err(Error::host)
                .and_then(check_size);
        }
        let Value::Object(id) = function else {
            return Err(Error::type_error("value is not callable"));
        };
        let index = self.realm.check_object(id)?;
        if let ObjectKind::BoundFunction {
            target,
            receiver: bound_receiver,
            args: bound_args,
        } = &self.realm.objects[index].kind
        {
            let target = target.clone();
            let bound_receiver = bound_receiver.clone();
            let mut combined = bound_args.clone();
            if combined.len().saturating_add(args.len()) > MAX_PROPERTIES {
                return Err(Error::limit("call arguments"));
            }
            combined.extend_from_slice(args);
            return self.invoke(target, bound_receiver, &combined);
        }
        let closure = match &self.realm.objects[index].kind {
            ObjectKind::Proxy { callable: true, .. } => {
                return self.nested(|this| this.proxy_call(id, receiver, args));
            }
            ObjectKind::ProxyRevoker(_) => return self.proxy_revoke(id),
            ObjectKind::Builtin(builtin) => return self.call_builtin(*builtin, receiver, args),
            ObjectKind::Native(native) => return self.call_native(*native, receiver, args),
            ObjectKind::PromiseCallback(callback) => {
                let callback = callback.clone();
                return self.nested(|this| this.call_promise_callback(&callback, args));
            }
            ObjectKind::Function(closure) => closure.clone(),
            _ => return Err(Error::type_error("value is not callable")),
        };
        if self.calls >= MAX_CALL_DEPTH {
            return Err(Error::range("Maximum call stack size exceeded"));
        }
        self.calls += 1;
        self.trace.push(TraceFrame {
            callee: function.clone(),
            source: closure.function.source.clone(),
            function: Some(closure.function.clone()),
            pos: 0,
        });
        // Environments created by a call that leaves no closure, arguments object, or
        // continuation behind cannot be observed again and are released.
        let environments = self.realm.environments.len();
        let epoch = self.realm.capture_epoch;
        let result = if closure.function.generator {
            self.call_generator(&function, closure, receiver, args)
        } else if closure.function.asynchronous {
            self.call_async(closure, receiver, args)
        } else {
            self.call_function(closure, receiver, args)
        };
        self.calls -= 1;
        if let Err(error) = &result {
            self.note_failure(error);
        }
        self.trace.pop();
        if self.realm.capture_epoch == epoch {
            self.realm.environments.truncate(environments);
        }
        result
    }

    fn call_function(
        &mut self,
        closure: Closure,
        receiver: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        let previous = std::mem::replace(&mut self.strict, closure.function.strict);
        let result = self.call_function_inner(closure, receiver, args);
        self.strict = previous;
        result
    }

    fn call_function_inner(
        &mut self,
        closure: Closure,
        receiver: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        let frame = self.function_frame(&closure, receiver, args)?;
        let value = match self.statements(&closure.function.body, &frame)? {
            Completion::Return(value) => value,
            _ => Value::Undefined,
        };
        if closure.function.kind == FunctionKind::DerivedConstructor {
            if matches!(value, Value::Object(_) | Value::HostObject(_)) {
                return Ok(value);
            }
            if value != Value::Undefined {
                return Err(Error::type_error(
                    "derived constructors may only return an object or undefined",
                ));
            }
            return self.derived_this(&frame);
        }
        Ok(value)
    }

    fn function_frame(
        &mut self,
        closure: &Closure,
        receiver: Value,
        args: &[Value],
    ) -> Result<Frame, Error> {
        let construct_info = self.construct_info.take();
        if matches!(
            closure.function.kind,
            FunctionKind::Constructor | FunctionKind::DerivedConstructor
        ) && construct_info.is_none()
        {
            return Err(Error::type_error(
                "class constructor cannot be invoked without 'new'",
            ));
        }
        let env = self.realm.environment(closure.environment, true)?;
        if closure.function.uses_super && closure.function.kind != FunctionKind::Arrow {
            if let Some(home) = closure.home {
                self.define(env, "%home", Declaration::Var, Some(Value::Object(home)))?;
            }
            let (callee, new_target) = construct_info
                .clone()
                .unwrap_or((Value::Undefined, Value::Undefined));
            self.define(env, "%fn", Declaration::Var, Some(callee))?;
            self.define(env, "%nt", Declaration::Var, Some(new_target))?;
        }
        if closure.function.kind == FunctionKind::DerivedConstructor {
            self.define(env, "%this", Declaration::Let, None)?;
        }
        let simple = closure.function.length() == closure.function.params.len()
            && closure.function.rest.is_none();
        for (index, (name, _)) in closure.function.params.iter().enumerate() {
            let value = simple.then(|| args.get(index).cloned().unwrap_or(Value::Undefined));
            self.define(env, name, Declaration::Var, value)?;
        }
        if closure.function.kind != FunctionKind::Arrow
            && !closure
                .function
                .params
                .iter()
                .any(|(name, _)| name == "arguments")
        {
            let arguments = self.realm.new_object(ObjectKind::Ordinary)?;
            for (index, value) in args.iter().enumerate() {
                self.set_property(&arguments, &index.to_string(), value.clone())?;
            }
            self.set_property(&arguments, "length", Value::Number(args.len() as f64))?;
            let Value::Object(id) = arguments else {
                unreachable!()
            };
            let object_index = self.realm.check_object(id)?;
            self.realm.objects[object_index]
                .non_enumerable
                .insert("length".into());
            let strict = self.realm.environments[env].module_code
                || has_use_strict_directive(&closure.function.body);
            let mut mapped = HashMap::new();
            if simple && !strict {
                let mut seen = HashSet::new();
                for (index, (name, _)) in closure.function.params.iter().enumerate().rev() {
                    if seen.insert(name) && index < args.len() {
                        mapped.insert(index.to_string(), name.clone());
                    }
                }
            }
            self.realm.objects[object_index].kind = ObjectKind::Arguments { env, mapped };
            self.realm.capture(env);
            self.define(env, "arguments", Declaration::Var, Some(Value::Object(id)))?;
        }
        let receiver = match &closure.bound_receiver {
            Some(bound) => bound.clone(),
            None if closure.function.strict || closure.function.kind == FunctionKind::Arrow => {
                receiver
            }
            None => self.sloppy_this(receiver)?,
        };
        let mut frame = Frame { env, receiver };
        if !simple {
            for (index, (name, initializer)) in closure.function.params.iter().enumerate() {
                let mut value = args.get(index).cloned().unwrap_or(Value::Undefined);
                if matches!(value, Value::Undefined) {
                    if let Some(initializer) = initializer {
                        value = self.named_expression(
                            initializer,
                            &frame,
                            &Value::String(name.clone()),
                        )?;
                    }
                }
                self.initialize(env, name, value)?;
            }

            // Functions created by defaults retain the parameter scope and cannot see
            // body declarations. Copies initialize body var bindings that shadow it.
            frame.env = self.realm.environment(env, true)?;
            let mut variables = HashSet::new();
            collect_variables(&closure.function.body, &mut variables);
            for name in variables {
                if self.realm.environments[env].bindings.contains_key(name) {
                    let value = self.read_local_binding(env, name)?;
                    self.define(frame.env, name, Declaration::Var, Some(value))?;
                }
            }
        }
        if let Some(rest) = &closure.function.rest {
            let skip = closure.function.params.len();
            let array = self.realm.new_object(ObjectKind::Array { length: 0 })?;
            for (offset, value) in args.iter().skip(skip).enumerate() {
                self.define_data(
                    &array,
                    &Value::String(offset.to_string()),
                    value.clone(),
                    true,
                )?;
            }
            let env = self.realm.environments[frame.env].variables;
            self.define(env, rest, Declaration::Var, Some(array))?;
        }
        self.prepare_scope(&closure.function.body, &frame, true)?;
        Ok(frame)
    }

    fn push_array(&mut self, receiver: Value, args: &[Value]) -> Result<Value, Error> {
        let (array, length) = self.array_receiver(&receiver)?;
        if matches!(array, ArrayReceiver::Host(_)) {
            return Err(Error::type_error("host arrays cannot be changed with push"));
        }
        let new_length = length
            .checked_add(args.len() as u32)
            .ok_or_else(|| Error::range("invalid array length"))?;
        for (offset, value) in args.iter().enumerate() {
            self.step()?;
            self.set_property(
                &receiver,
                &(length + offset as u32).to_string(),
                value.clone(),
            )?;
        }
        Ok(Value::Number(f64::from(new_length)))
    }

    fn array_literal(&mut self, items: &[ArrayItem], frame: &Frame) -> Result<Value, Error> {
        let array = self.realm.new_object(ObjectKind::Array { length: 0 })?;
        let mut index = 0;
        for item in items {
            match item {
                ArrayItem::Hole => index += 1,
                ArrayItem::Value(expr) => {
                    let value = self.expression(expr, frame)?;
                    self.set_property(&array, &index.to_string(), value)?;
                    index += 1;
                }
                ArrayItem::Spread(expr) => {
                    let iterable = self.expression(expr, frame)?;
                    for value in self.spread_values(iterable)? {
                        self.step()?;
                        self.set_property(&array, &index.to_string(), value)?;
                        index += 1;
                    }
                }
            }
        }
        self.set_property(&array, "length", Value::Number(f64::from(index)))?;
        Ok(array)
    }

    fn spread_values(&mut self, iterable: Value) -> Result<Vec<Value>, Error> {
        match iterable {
            Value::Float32Array(data) => Ok(data
                .borrow()
                .iter()
                .map(|v| Value::Number(*v as f64))
                .collect()),
            Value::String(text) => {
                let mut values = Vec::new();
                for ch in text.chars() {
                    if values.len() == MAX_PROPERTIES {
                        return Err(Error::limit("iterable items"));
                    }
                    values.push(Value::String(ch.to_string()));
                }
                Ok(values)
            }
            Value::HostObject(id) => {
                let values = self
                    .host
                    .iterable(id)
                    .map_err(Error::host)?
                    .ok_or_else(|| Error::type_error("value is not iterable"))?;
                if values.len() > MAX_PROPERTIES {
                    return Err(Error::limit("iterable items"));
                }
                Ok(values)
            }
            Value::Object(id) => {
                let object = &self.realm.objects[self.realm.check_object(id)?];
                if let ObjectKind::TypedArray(view) = object.kind {
                    if view.length > MAX_PROPERTIES {
                        return Err(Error::limit("iterable items"));
                    }
                    return Ok((0..view.length)
                        .map(|index| self.realm.view_value(view, index))
                        .collect());
                }
                if let ObjectKind::Set { values } = &object.kind {
                    return Ok(values.iter().flatten().cloned().collect());
                }
                if let ObjectKind::MapCollection { entries } = &object.kind {
                    let entries: Vec<_> = entries.iter().flatten().cloned().collect();
                    return entries
                        .into_iter()
                        .map(|(key, value)| self.map_pair(key, value))
                        .collect();
                }
                let ObjectKind::Array { length } = object.kind else {
                    return self.iterate_to_vec(Value::Object(id));
                };
                if length as usize > MAX_PROPERTIES {
                    return Err(Error::limit("iterable items"));
                }
                Ok((0..length)
                    .map(|index| {
                        object
                            .properties
                            .get(&index.to_string())
                            .cloned()
                            .unwrap_or(Value::Undefined)
                    })
                    .collect())
            }
            _ => Err(Error::type_error("value is not iterable")),
        }
    }

    fn array_receiver(&mut self, value: &Value) -> Result<(ArrayReceiver, u32), Error> {
        if let Value::Object(id) = value {
            let index = self.realm.check_object(*id)?;
            if let ObjectKind::Array { length } = self.realm.objects[index].kind {
                return Ok((ArrayReceiver::Script(index), length));
            }
        }
        if let Value::HostObject(id) = value {
            if self.host.uses_array_methods(*id) {
                let length = self.host.get(*id, "length").map_err(Error::host)?.number() as u32;
                return Ok((ArrayReceiver::Host(*id), length));
            }
        }
        Err(Error::type_error("array method requires an array receiver"))
    }

    fn call_builtin(
        &mut self,
        builtin: Builtin,
        receiver: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        match builtin {
            Builtin::Number => match args.first() {
                None => Ok(Value::Number(0.0)),
                Some(value) => match self.coerce_numeric(value)? {
                    Value::BigInt(big) => Ok(Value::Number(big.to_f64())),
                    numeric => Ok(numeric),
                },
            },
            Builtin::BigInt => self.bigint_function(args),
            Builtin::Boolean => Ok(Value::Bool(args.first().is_some_and(Value::is_truthy))),
            Builtin::FunctionConstructor => self.dynamic_function("function", args),
            Builtin::String => Ok(Value::String(match args.first() {
                Some(symbol @ Value::Symbol(..)) => symbol.to_js_string(),
                Some(value) => self.string_conversion(value.clone())?,
                None => String::new(),
            })),
            Builtin::TrustedHtml
            | Builtin::TrustedScript
            | Builtin::TrustedScriptUrl
            | Builtin::TrustedCreatePolicy
            | Builtin::TrustedCreateHtml
            | Builtin::TrustedCreateScript
            | Builtin::TrustedCreateScriptUrl
            | Builtin::TrustedIsHtml
            | Builtin::TrustedIsScript
            | Builtin::TrustedIsScriptUrl
            | Builtin::TrustedHtmlToString
            | Builtin::TrustedScriptToString
            | Builtin::TrustedScriptUrlToString
            | Builtin::TrustedGetPropertyType
            | Builtin::TrustedGetAttributeType => {
                self.nested(|this| this.call_trusted_builtin(builtin, receiver, args))
            }
            Builtin::ArrayBuffer
            | Builtin::Uint8Array
            | Builtin::Float32Array
            | Builtin::Int8Array
            | Builtin::Uint8ClampedArray
            | Builtin::Int16Array
            | Builtin::Uint16Array
            | Builtin::Int32Array
            | Builtin::Uint32Array
            | Builtin::Float64Array => {
                Err(Error::type_error("binary data constructors require new"))
            }
            Builtin::ArrayBufferIsView => {
                let is_view = match args.first() {
                    Some(Value::Float32Array(_)) => true,
                    Some(Value::Object(id)) => matches!(
                        self.realm.objects[self.realm.check_object(*id)?].kind,
                        ObjectKind::TypedArray(_)
                    ),
                    _ => false,
                };
                Ok(Value::Bool(is_view))
            }
            Builtin::Json => Err(Error::type_error("JSON is not callable")),
            Builtin::JsonParse => self
                .realm
                .parse_json(args.first().cloned().unwrap_or(Value::Undefined)),
            Builtin::Promise
            | Builtin::PromiseResolve
            | Builtin::PromiseReject
            | Builtin::PromiseThen
            | Builtin::PromiseCatch
            | Builtin::PromiseFinally
            | Builtin::PromiseAll
            | Builtin::PromiseRace
            | Builtin::QueueMicrotask => {
                self.nested(|this| this.call_promise_builtin(builtin, receiver, args))
            }
            Builtin::Pop => {
                let (_, length) = self.array_receiver(&receiver)?;
                if length == 0 {
                    return Ok(Value::Undefined);
                }
                let key = (length - 1).to_string();
                let value = self.get_property(&receiver, &key)?;
                if !self.delete_property(&receiver, &key)? {
                    return Err(Error::type_error("cannot delete array element"));
                }
                self.set_property(&receiver, "length", Value::Number(f64::from(length - 1)))?;
                Ok(value)
            }
            Builtin::StringTrim => {
                if matches!(receiver, Value::Null | Value::Undefined) {
                    return Err(Error::type_error("String.trim receiver"));
                }
                let text = receiver.to_js_string();
                let trimmed = text.trim_matches(|c| matches!(c, '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'));
                Ok(Value::String(trimmed.into()))
            }
            Builtin::StringIndexOf => {
                if matches!(receiver, Value::Null | Value::Undefined) {
                    return Err(Error::type_error("String.indexOf receiver"));
                }
                let text: Vec<u16> = receiver.to_js_string().encode_utf16().collect();
                let needle: Vec<u16> = args
                    .first()
                    .unwrap_or(&Value::Undefined)
                    .to_js_string()
                    .encode_utf16()
                    .collect();
                let raw = args.get(1).map_or(0.0, Value::number);
                let start = if raw.is_nan() {
                    0
                } else {
                    raw.max(0.0).min(text.len() as f64) as usize
                };
                let found = if needle.is_empty() {
                    Some(start)
                } else if needle.len() > text.len().saturating_sub(start) {
                    None
                } else {
                    let mut found = None;
                    for pos in start..=text.len() - needle.len() {
                        let mut matched = true;
                        for (offset, unit) in needle.iter().enumerate() {
                            self.step()?;
                            if text[pos + offset] != *unit {
                                matched = false;
                                break;
                            }
                        }
                        if matched {
                            found = Some(pos);
                            break;
                        }
                    }
                    found
                };
                Ok(Value::Number(found.map_or(-1.0, |index| index as f64)))
            }
            Builtin::Concat => {
                let output = self.realm.new_object(ObjectKind::Array { length: 0 })?;
                let mut position = 0u32;
                for value in std::iter::once(&receiver).chain(args.iter()) {
                    let is_array = if let Value::Object(id) = value {
                        let index = self.realm.check_object(*id)?;
                        matches!(self.realm.objects[index].kind, ObjectKind::Array { .. })
                    } else {
                        false
                    };
                    if is_array {
                        let (_, length) = self.array_receiver(value)?;
                        if (position as usize).saturating_add(length as usize) > MAX_PROPERTIES {
                            return Err(Error::limit("array elements"));
                        }
                        for index in 0..length {
                            self.step()?;
                            let key = index.to_string();
                            if self.has_property(value, &key)? {
                                let item = self.get_property(value, &key)?;
                                self.set_property(&output, &position.to_string(), item)?;
                            }
                            position += 1;
                        }
                    } else {
                        if position as usize >= MAX_PROPERTIES {
                            return Err(Error::limit("array elements"));
                        }
                        self.set_property(&output, &position.to_string(), value.clone())?;
                        position += 1;
                    }
                }
                self.set_property(&output, "length", Value::Number(f64::from(position)))?;
                Ok(output)
            }
            Builtin::Error
            | Builtin::TypeError
            | Builtin::ReferenceError
            | Builtin::RangeError
            | Builtin::SyntaxError
            | Builtin::URIError
            | Builtin::EvalError => {
                let object = self.realm.new_object(ObjectKind::Ordinary)?;
                let prototype = self.get_property(&self.realm.builtin(builtin), "prototype")?;
                self.set_prototype(&object, &prototype)?;
                if let Some(message) = args.first().filter(|v| **v != Value::Undefined) {
                    self.set_property(&object, "message", Value::String(message.to_js_string()))?;
                    if let Value::Object(id) = object {
                        let i = self.realm.check_object(id)?;
                        self.realm.objects[i]
                            .non_enumerable
                            .insert("message".into());
                    }
                }
                if let Some(options @ Value::Object(_)) = args.get(1) {
                    if self.has_property(options, "cause")? {
                        let cause = self.get_property(options, "cause")?;
                        self.define_data(&object, &Value::String("cause".into()), cause, false)?;
                    }
                }
                self.attach_stack(&object, SkipFrames::None)?;
                Ok(object)
            }
            Builtin::ErrorToString => {
                if !matches!(receiver, Value::Object(_) | Value::HostObject(_)) {
                    return Err(Error::type_error("Error.toString requires an object"));
                }
                let name = self.get_property(&receiver, "name")?;
                let message = self.get_property(&receiver, "message")?;
                let name = if name == Value::Undefined {
                    "Error".into()
                } else {
                    name.to_js_string()
                };
                let message = if message == Value::Undefined {
                    String::new()
                } else {
                    message.to_js_string()
                };
                check_size(Value::String(if name.is_empty() {
                    message
                } else if message.is_empty() {
                    name
                } else {
                    format!("{name}: {message}")
                }))
            }
            Builtin::WeakMap | Builtin::WeakSet => {
                let is_map = builtin == Builtin::WeakMap;
                let collection = self.realm.new_object(ObjectKind::WeakCollection {
                    is_map,
                    entries: Vec::new(),
                })?;
                if let Some(iterable) = args
                    .first()
                    .filter(|v| !matches!(v, Value::Null | Value::Undefined))
                {
                    for item in self.spread_values(iterable.clone())? {
                        if is_map {
                            if !matches!(item, Value::Object(_) | Value::HostObject(_)) {
                                return Err(Error::type_error("WeakMap entry must be an object"));
                            }
                            let key = self.get_property(&item, "0")?;
                            let value = self.get_property(&item, "1")?;
                            self.call_builtin(
                                Builtin::WeakSetEntry,
                                collection.clone(),
                                &[key, value],
                            )?;
                        } else {
                            self.call_builtin(Builtin::WeakAdd, collection.clone(), &[item])?;
                        }
                    }
                }
                Ok(collection)
            }
            Builtin::WeakGet
            | Builtin::WeakSetEntry
            | Builtin::WeakAdd
            | Builtin::WeakHas
            | Builtin::WeakDelete => {
                let Value::Object(id) = receiver else {
                    return Err(Error::type_error("invalid weak collection receiver"));
                };
                let index = self.realm.check_object(id)?;
                let ObjectKind::WeakCollection { is_map, entries } =
                    &self.realm.objects[index].kind
                else {
                    return Err(Error::type_error("invalid weak collection receiver"));
                };
                if (builtin == Builtin::WeakGet || builtin == Builtin::WeakSetEntry) && !is_map
                    || builtin == Builtin::WeakAdd && *is_map
                {
                    return Err(Error::type_error("invalid weak collection receiver"));
                }
                let key = args.first().cloned().unwrap_or(Value::Undefined);
                let valid = matches!(
                    key,
                    Value::Object(_)
                        | Value::HostObject(_)
                        | Value::HostFunction(_)
                        | Value::Float32Array(_)
                );
                let found = entries
                    .iter()
                    .position(|(stored, _)| strict_equal(stored, &key));
                match builtin {
                    Builtin::WeakGet => {
                        Ok(found.map_or(Value::Undefined, |i| entries[i].1.clone()))
                    }
                    Builtin::WeakHas => Ok(Value::Bool(found.is_some())),
                    Builtin::WeakDelete => {
                        if let Some(i) = found {
                            let ObjectKind::WeakCollection { entries, .. } =
                                &mut self.realm.objects[index].kind
                            else {
                                unreachable!()
                            };
                            entries.remove(i);
                        }
                        Ok(Value::Bool(found.is_some()))
                    }
                    Builtin::WeakSetEntry | Builtin::WeakAdd => {
                        if !valid {
                            return Err(Error::type_error("weak collection key must be an object"));
                        }
                        let value = if builtin == Builtin::WeakSetEntry {
                            args.get(1).cloned().unwrap_or(Value::Undefined)
                        } else {
                            Value::Undefined
                        };
                        if found.is_none() && entries.len() >= MAX_PROPERTIES {
                            return Err(Error::limit("weak collection entries"));
                        }
                        self.realm.account_for("", &value)?;
                        let ObjectKind::WeakCollection { entries, .. } =
                            &mut self.realm.objects[index].kind
                        else {
                            unreachable!()
                        };
                        if let Some(i) = found {
                            entries[i].1 = value;
                        } else {
                            entries.push((key, value));
                        }
                        Ok(Value::Object(id))
                    }
                    _ => unreachable!(),
                }
            }
            Builtin::MapConstructor => {
                let map = self.realm.new_object(ObjectKind::MapCollection {
                    entries: Vec::new(),
                })?;
                if let Some(iterable) = args
                    .first()
                    .filter(|v| !matches!(v, Value::Null | Value::Undefined))
                {
                    for pair in self.spread_values(iterable.clone())? {
                        if !matches!(pair, Value::Object(_) | Value::HostObject(_)) {
                            return Err(Error::type_error("Map entry must be an object"));
                        }
                        let key = self.get_property(&pair, "0")?;
                        let value = self.get_property(&pair, "1")?;
                        self.call_builtin(Builtin::MapSet, map.clone(), &[key, value])?;
                    }
                }
                Ok(map)
            }
            Builtin::MapIteratorNext => {
                let Value::Object(id) = receiver else {
                    return Err(Error::type_error("invalid Map iterator"));
                };
                let index = self.realm.check_object(id)?;
                let ObjectKind::MapIterator {
                    map,
                    index: position,
                    mode,
                } = self.realm.objects[index].kind
                else {
                    return Err(Error::type_error("invalid Map iterator"));
                };
                let map_index = self.realm.check_object(map)?;
                let ObjectKind::MapCollection { entries } = &self.realm.objects[map_index].kind
                else {
                    unreachable!()
                };
                let next = entries
                    .iter()
                    .enumerate()
                    .skip(position)
                    .find_map(|(i, entry)| entry.clone().map(|entry| (i, entry)));
                let done = next.is_none();
                let value = if let Some((position, (key, value))) = next {
                    if let ObjectKind::MapIterator { index, .. } =
                        &mut self.realm.objects[index].kind
                    {
                        *index = position + 1;
                    }
                    match mode {
                        1 => key,
                        2 => value,
                        _ => self.map_pair(key, value)?,
                    }
                } else {
                    Value::Undefined
                };
                let result = self.realm.new_object(ObjectKind::Ordinary)?;
                self.set_property(&result, "done", Value::Bool(done))?;
                self.set_property(&result, "value", value)?;
                Ok(result)
            }
            Builtin::MapSet
            | Builtin::MapGet
            | Builtin::MapHas
            | Builtin::MapDelete
            | Builtin::MapClear
            | Builtin::MapEntries
            | Builtin::MapKeys
            | Builtin::MapValues
            | Builtin::MapForEach => {
                let Value::Object(id) = receiver else {
                    return Err(Error::type_error("Map method requires Map"));
                };
                let index = self.realm.check_object(id)?;
                if !matches!(
                    self.realm.objects[index].kind,
                    ObjectKind::MapCollection { .. }
                ) {
                    return Err(Error::type_error("Map method requires Map"));
                }
                let key = args.first().cloned().unwrap_or(Value::Undefined);
                let found = self.realm.objects[index].collection_find(&key);
                let ObjectKind::MapCollection { entries } = &self.realm.objects[index].kind else {
                    unreachable!()
                };
                match builtin {
                    Builtin::MapGet => Ok(found
                        .and_then(|i| entries[i].as_ref().map(|(_, v)| v.clone()))
                        .unwrap_or(Value::Undefined)),
                    Builtin::MapHas => Ok(Value::Bool(found.is_some())),
                    Builtin::MapSet => {
                        let value = args.get(1).cloned().unwrap_or(Value::Undefined);
                        if found.is_none() && entries.len() >= MAX_PROPERTIES {
                            return Err(Error::limit("Map entries"));
                        }
                        self.realm.account_for("", &key)?;
                        self.realm.account_for("", &value)?;
                        let ObjectKind::MapCollection { entries } =
                            &mut self.realm.objects[index].kind
                        else {
                            unreachable!()
                        };
                        if let Some(i) = found {
                            entries[i].as_mut().unwrap().1 = value;
                        } else {
                            let key = if matches!(key, Value::Number(n) if n == 0.0) {
                                Value::Number(0.0)
                            } else {
                                key
                            };
                            let position = entries.len();
                            entries.push(Some((key.clone(), value)));
                            self.realm.objects[index].collection_added(&key, position);
                        }
                        Ok(Value::Object(id))
                    }
                    Builtin::MapDelete => {
                        if let Some(i) = found {
                            let ObjectKind::MapCollection { entries } =
                                &mut self.realm.objects[index].kind
                            else {
                                unreachable!()
                            };
                            entries[i] = None;
                            self.realm.objects[index].collection_removed(&key);
                        }
                        Ok(Value::Bool(found.is_some()))
                    }
                    Builtin::MapClear => {
                        let ObjectKind::MapCollection { entries } =
                            &mut self.realm.objects[index].kind
                        else {
                            unreachable!()
                        };
                        for entry in entries {
                            *entry = None;
                        }
                        self.realm.objects[index].lookup = None;
                        Ok(Value::Undefined)
                    }
                    Builtin::MapEntries | Builtin::MapKeys | Builtin::MapValues => {
                        self.realm.new_object(ObjectKind::MapIterator {
                            map: id,
                            index: 0,
                            mode: if builtin == Builtin::MapKeys {
                                1
                            } else if builtin == Builtin::MapValues {
                                2
                            } else {
                                0
                            },
                        })
                    }
                    Builtin::MapForEach => {
                        let callback = args.first().cloned().unwrap_or(Value::Undefined);
                        let this_arg = args.get(1).cloned().unwrap_or(Value::Undefined);
                        let mut cursor = 0;
                        loop {
                            self.step()?;
                            let ObjectKind::MapCollection { entries } =
                                &self.realm.objects[index].kind
                            else {
                                unreachable!()
                            };
                            let Some((i, (key, value))) = entries
                                .iter()
                                .enumerate()
                                .skip(cursor)
                                .find_map(|(i, entry)| entry.clone().map(|e| (i, e)))
                            else {
                                break;
                            };
                            cursor = i + 1;
                            self.invoke(
                                callback.clone(),
                                this_arg.clone(),
                                &[value, key, Value::Object(id)],
                            )?;
                        }
                        Ok(Value::Undefined)
                    }
                    _ => unreachable!(),
                }
            }
            Builtin::RegExp => {
                let pattern = args.first().cloned().unwrap_or(Value::Undefined);
                let flags_argument = args.get(1).cloned().unwrap_or(Value::Undefined);
                let (source, old_flags) = if let Value::Object(id) = &pattern {
                    let index = self.realm.check_object(*id)?;
                    if let ObjectKind::Regex { source, flags } = &self.realm.objects[index].kind {
                        (source.clone(), flags.clone())
                    } else if self.is_regexp(&pattern)? {
                        let source = self.get_property(&pattern, "source")?;
                        let source = self.coerce_text(&source)?;
                        let flags = if flags_argument == Value::Undefined {
                            let flags = self.get_property(&pattern, "flags")?;
                            self.coerce_text(&flags)?
                        } else {
                            String::new()
                        };
                        (source, flags)
                    } else {
                        (self.coerce_text(&pattern)?, String::new())
                    }
                } else if matches!(pattern, Value::Undefined) {
                    (String::new(), String::new())
                } else {
                    (self.coerce_text(&pattern)?, String::new())
                };
                let flags = if flags_argument == Value::Undefined {
                    old_flags
                } else {
                    self.coerce_text(&flags_argument)?
                };
                self.new_regex(source, flags)
            }
            Builtin::RegExpTest => self.call_regexp_native(Native::RegExpTest, receiver, args),
            Builtin::SetForEach => {
                let Value::Object(id) = receiver else {
                    return Err(Error::type_error("Set method requires a Set receiver"));
                };
                let index = self.realm.check_object(id)?;
                if !matches!(self.realm.objects[index].kind, ObjectKind::Set { .. }) {
                    return Err(Error::type_error("Set method requires a Set receiver"));
                }
                let callback = args.first().cloned().unwrap_or(Value::Undefined);
                let callable = match callback {
                    Value::HostFunction(_) => true,
                    Value::Object(id) => matches!(
                        self.realm.objects[self.realm.check_object(id)?].kind,
                        ObjectKind::Function(_)
                            | ObjectKind::BoundFunction { .. }
                            | ObjectKind::PromiseCallback(_)
                            | ObjectKind::Builtin(_)
                            | ObjectKind::Native(_)
                    ),
                    _ => false,
                };
                if !callable {
                    return Err(Error::type_error("Set forEach callback is not callable"));
                }
                let this_arg = args.get(1).cloned().unwrap_or(Value::Undefined);
                let mut cursor = 0;
                loop {
                    self.step()?;
                    let ObjectKind::Set { values } = &self.realm.objects[index].kind else {
                        unreachable!()
                    };
                    let Some((position, value)) = values
                        .iter()
                        .enumerate()
                        .skip(cursor)
                        .find_map(|(i, v)| v.clone().map(|v| (i, v)))
                    else {
                        break;
                    };
                    cursor = position + 1;
                    self.invoke(
                        callback.clone(),
                        this_arg.clone(),
                        &[value.clone(), value, Value::Object(id)],
                    )?;
                }
                Ok(Value::Undefined)
            }
            Builtin::SetIteratorNext => {
                let Value::Object(id) = receiver else {
                    return Err(Error::type_error("invalid Set iterator"));
                };
                let index = self.realm.check_object(id)?;
                let ObjectKind::SetIterator {
                    set,
                    index: position,
                } = self.realm.objects[index].kind
                else {
                    return Err(Error::type_error("invalid Set iterator"));
                };
                let set_index = self.realm.check_object(set)?;
                let ObjectKind::Set { values } = &self.realm.objects[set_index].kind else {
                    unreachable!()
                };
                let next = values
                    .iter()
                    .enumerate()
                    .skip(position)
                    .find_map(|(i, v)| v.clone().map(|v| (i, v)));
                let value = next.as_ref().map(|(_, v)| v.clone());
                if value.is_some() {
                    if let ObjectKind::SetIterator { index, .. } =
                        &mut self.realm.objects[index].kind
                    {
                        *index = next.unwrap().0 + 1;
                    }
                }
                let result = self.realm.new_object(ObjectKind::Ordinary)?;
                self.set_property(&result, "done", Value::Bool(value.is_none()))?;
                self.set_property(&result, "value", value.unwrap_or(Value::Undefined))?;
                Ok(result)
            }
            Builtin::Set => {
                let set = self
                    .realm
                    .new_object(ObjectKind::Set { values: Vec::new() })?;
                if let Some(value) = args.first() {
                    if !matches!(value, Value::Null | Value::Undefined) {
                        for item in self.spread_values(value.clone())? {
                            self.step()?;
                            self.call_builtin(Builtin::SetAdd, set.clone(), &[item])?;
                        }
                    }
                }
                Ok(set)
            }
            Builtin::SetAdd
            | Builtin::SetHas
            | Builtin::SetDelete
            | Builtin::SetClear
            | Builtin::SetValues => {
                let Value::Object(id) = receiver else {
                    return Err(Error::type_error("Set method requires a Set receiver"));
                };
                let index = self.realm.check_object(id)?;
                let value = args.first().cloned().unwrap_or(Value::Undefined);
                if !matches!(self.realm.objects[index].kind, ObjectKind::Set { .. }) {
                    return Err(Error::type_error("Set method requires a Set receiver"));
                }
                let found = self.realm.objects[index].collection_find(&value);
                let ObjectKind::Set { values } = &self.realm.objects[index].kind else {
                    unreachable!()
                };
                match builtin {
                    Builtin::SetHas => Ok(Value::Bool(found.is_some())),
                    Builtin::SetAdd => {
                        if found.is_none() {
                            if values.len() >= MAX_PROPERTIES {
                                return Err(Error::limit("Set items"));
                            }
                            self.realm.account_for("", &value)?;
                            let ObjectKind::Set { values } = &mut self.realm.objects[index].kind
                            else {
                                unreachable!()
                            };
                            let value = if matches!(value, Value::Number(n) if n == 0.0) {
                                Value::Number(0.0)
                            } else {
                                value
                            };
                            let position = values.len();
                            values.push(Some(value.clone()));
                            self.realm.objects[index].collection_added(&value, position);
                        }
                        Ok(Value::Object(id))
                    }
                    Builtin::SetDelete => {
                        if let Some(pos) = found {
                            let ObjectKind::Set { values } = &mut self.realm.objects[index].kind
                            else {
                                unreachable!()
                            };
                            values[pos] = None;
                            self.realm.objects[index].collection_removed(&value);
                        }
                        Ok(Value::Bool(found.is_some()))
                    }
                    Builtin::SetClear => {
                        let ObjectKind::Set { values } = &mut self.realm.objects[index].kind else {
                            unreachable!()
                        };
                        for value in values {
                            *value = None;
                        }
                        self.realm.objects[index].lookup = None;
                        Ok(Value::Undefined)
                    }
                    Builtin::SetValues => self
                        .realm
                        .new_object(ObjectKind::SetIterator { set: id, index: 0 }),
                    _ => unreachable!(),
                }
            }
            Builtin::FunctionBind => {
                let callable = match &receiver {
                    Value::HostFunction(_) => true,
                    Value::Object(id) => matches!(
                        self.realm.objects[self.realm.check_object(*id)?].kind,
                        ObjectKind::Function(_)
                            | ObjectKind::BoundFunction { .. }
                            | ObjectKind::PromiseCallback(_)
                            | ObjectKind::Builtin(_)
                            | ObjectKind::Native(_)
                    ),
                    _ => false,
                };
                if !callable {
                    return Err(Error::type_error("bind receiver is not callable"));
                }
                let bound_receiver = args.first().cloned().unwrap_or(Value::Undefined);
                let bound_args = args.get(1..).unwrap_or(&[]).to_vec();
                for value in &bound_args {
                    self.realm.account_for("", value)?;
                }
                let target_name = match self.get_property(&receiver, "name")? {
                    Value::String(name) => name,
                    _ => String::new(),
                };
                let bound = self.realm.new_object(ObjectKind::BoundFunction {
                    target: receiver,
                    receiver: bound_receiver,
                    args: bound_args,
                })?;
                if let Value::Object(id) = &bound {
                    let object = &mut self.realm.objects[id.index];
                    object
                        .properties
                        .insert("name".into(), Value::String(format!("bound {target_name}")));
                    object.property_order.push("name".into());
                    object.non_enumerable.insert("name".into());
                    object.non_writable.insert("name".into());
                }
                Ok(bound)
            }
            Builtin::FunctionCall => {
                let this_arg = args.first().cloned().unwrap_or(Value::Undefined);
                self.invoke(receiver, this_arg, args.get(1..).unwrap_or(&[]))
            }
            Builtin::ObjectHasOwnProperty => {
                let key = args.first().unwrap_or(&Value::Undefined);
                let key_name = self.realm.property_name(key);
                self.realize_function_properties(&receiver);
                let found = match &receiver {
                    Value::Null | Value::Undefined => {
                        return Err(Error::type_error(
                            "cannot convert null or undefined to object",
                        ));
                    }
                    Value::Object(id) => {
                        let object = &self.realm.objects[self.realm.check_object(*id)?];
                        {
                            let key = key_name.clone();
                            object.properties.contains_key(&key)
                                || matches!(object.kind, ObjectKind::Array { .. })
                                    && key == "length"
                                || matches!(object.kind, ObjectKind::Function(_))
                                    && !object.function_props_realized
                                    && matches!(key.as_str(), "length" | "name")
                                || matches!(object.kind, ObjectKind::TypedArray(view)
                                    if binary::view_index(view, &key).is_some())
                        }
                    }
                    Value::HostObject(id) => {
                        let global = self.host.is_global_object(*id)
                            && self.realm.objects[self.engine_global().index]
                                .properties
                                .contains_key(&key_name);
                        global
                            || match self.host.own_keys(*id).map_err(Error::host)? {
                                Some(keys) => keys.contains(&key_name),
                                None => self.host.has_property(*id, &key_name).unwrap_or(false),
                            }
                    }
                    Value::String(text) => {
                        if matches!(key, Value::Symbol(..)) {
                            false
                        } else {
                            let key = key.to_js_string();
                            key == "length"
                                || array_index(&key)
                                    .is_some_and(|i| (i as usize) < text.encode_utf16().count())
                        }
                    }
                    _ => false,
                };
                Ok(Value::Bool(found))
            }
            Builtin::Proxy => Err(Error::type_error("Constructor Proxy requires 'new'")),
            Builtin::ObjectGetOwnPropertyNames => {
                let value = args.first().unwrap_or(&Value::Undefined);
                let keys = if self.proxy_of(value)?.is_some() {
                    self.own_keys_of(value)?
                        .into_iter()
                        .filter_map(|key| match key {
                            Value::String(name) => Some(name),
                            _ => None,
                        })
                        .collect()
                } else {
                    self.own_property_names(value)?
                };
                let result = self.realm.new_object(ObjectKind::Array { length: 0 })?;
                for (index, key) in keys.into_iter().enumerate() {
                    self.set_property(&result, &index.to_string(), Value::String(key))?;
                }
                Ok(result)
            }
            Builtin::StringToUpperCase => {
                if matches!(receiver, Value::Null | Value::Undefined) {
                    return Err(Error::type_error("String.toUpperCase receiver"));
                }
                check_size(Value::String(receiver.to_js_string().to_uppercase()))
            }
            Builtin::StringToLowerCase => {
                if matches!(receiver, Value::Null | Value::Undefined) {
                    return Err(Error::type_error("String.toLowerCase receiver"));
                }
                check_size(Value::String(receiver.to_js_string().to_lowercase()))
            }
            Builtin::StringSlice => {
                let Value::String(text) = receiver else {
                    return Err(Error::type_error("String.slice receiver must be a string"));
                };
                let units: Vec<u16> = text.encode_utf16().collect();
                let len = units.len() as f64;
                let index = |value: &Value| {
                    let number = value.number();
                    let n = if number.is_nan() { 0.0 } else { number.trunc() };
                    if n < 0.0 {
                        (len + n).max(0.0) as usize
                    } else {
                        n.min(len) as usize
                    }
                };
                let start = args.first().map_or(0, index);
                let end = args
                    .get(1)
                    .filter(|v| **v != Value::Undefined)
                    .map_or(units.len(), index)
                    .max(start);
                Ok(Value::String(String::from_utf16_lossy(&units[start..end])))
            }
            Builtin::NumberToString => {
                let Value::Number(number) = receiver else {
                    return Err(Error::type_error(
                        "Number.toString receiver must be a number",
                    ));
                };
                let radix = args
                    .first()
                    .filter(|v| **v != Value::Undefined)
                    .map_or(10.0, Value::number);
                let radix = if radix.is_nan() { 0.0 } else { radix.trunc() };
                if !(2.0..=36.0).contains(&radix) {
                    return Err(Error::range("invalid radix"));
                }
                if radix == 10.0 || !number.is_finite() || number == 0.0 {
                    return Ok(Value::String(Value::Number(number).to_js_string()));
                }
                Ok(Value::String(crate::radix::number_to_radix(
                    number,
                    radix as u32,
                )))
            }
            Builtin::MathFloor | Builtin::MathClz32 | Builtin::MathLog | Builtin::MathMin => {
                if args.iter().any(|value| matches!(value, Value::Symbol(..))) {
                    return Err(Error::type_error("cannot convert symbol to number"));
                }
                let number = args.first().unwrap_or(&Value::Undefined).number();
                let result = match builtin {
                    Builtin::MathFloor => number.floor(),
                    Builtin::MathClz32 => f64::from(to_uint32(number).leading_zeros()),
                    Builtin::MathLog => number.ln(),
                    Builtin::MathMin => {
                        args.iter().map(Value::number).fold(f64::INFINITY, |a, b| {
                            if a.is_nan() || b.is_nan() {
                                f64::NAN
                            } else if a == 0.0 && b == 0.0 {
                                if a.is_sign_negative() || b.is_sign_negative() {
                                    -0.0
                                } else {
                                    0.0
                                }
                            } else {
                                a.min(b)
                            }
                        })
                    }
                    _ => unreachable!(),
                };
                Ok(Value::Number(result))
            }
            Builtin::MathRandom => {
                let mut bytes = [0u8; 8];
                std::fs::File::open("/dev/urandom")
                    .and_then(|mut file| file.read_exact(&mut bytes))
                    .map_err(|_| Error::type_error("random source unavailable"))?;
                Ok(Value::Number(
                    (u64::from_ne_bytes(bytes) >> 11) as f64 / 9007199254740992.0,
                ))
            }
            Builtin::Math => Err(Error::type_error("Math is not callable")),
            Builtin::DateNow => {
                let milliseconds = match SystemTime::now().duration_since(UNIX_EPOCH) {
                    Ok(duration) => duration.as_millis() as f64,
                    Err(error) => -(error.duration().as_millis() as f64),
                };
                Ok(Value::Number(milliseconds))
            }
            Builtin::Date => Ok(Value::String(self.date_to_string())),
            Builtin::ObjectGetOwnPropertyDescriptor => {
                let target = args.first().unwrap_or(&Value::Undefined);
                let key = args.get(1).unwrap_or(&Value::Undefined);
                self.realize_function_properties(target);
                if let Some((_, proxy_target, handler)) = self.proxy_of(target)? {
                    let key = self.coerce_property_key(key)?;
                    return self.proxy_get_own_property_descriptor(proxy_target, handler, &key);
                }
                let key_name = self.realm.property_name(key);
                let descriptor = match target {
                    Value::Null | Value::Undefined => {
                        return Err(Error::type_error(
                            "cannot convert null or undefined to object",
                        ));
                    }
                    Value::Object(id) => {
                        let object = &self.realm.objects[self.realm.check_object(*id)?];
                        {
                            let name = key_name.clone();
                            if let Some(binding) = object
                                .module_exports
                                .as_ref()
                                .and_then(|exports| exports.get(&name))
                            {
                                let value = self.read_local_binding(binding.0, &binding.1)?;
                                Some((Some(value), None, true, true, false))
                            } else if let Some(value) = object.properties.get(&name) {
                                let accessor = object.accessors.get(&name).cloned();
                                Some((
                                    if accessor.is_some() {
                                        None
                                    } else {
                                        Some(value.clone())
                                    },
                                    accessor,
                                    !object.non_writable.contains(&name),
                                    !object.non_enumerable.contains(&name),
                                    !object.non_configurable.contains(&name),
                                ))
                            } else if let (ObjectKind::Array { length }, "length") =
                                (&object.kind, name.as_str())
                            {
                                Some((
                                    Some(Value::Number(f64::from(*length))),
                                    None,
                                    true,
                                    false,
                                    false,
                                ))
                            } else if let ObjectKind::Function(closure) = &object.kind {
                                match name.as_str() {
                                    _ if object.function_props_realized => None,
                                    "length" => Some((
                                        Some(Value::Number(closure.function.length() as f64)),
                                        None,
                                        false,
                                        false,
                                        true,
                                    )),
                                    "name" => Some((
                                        Some(Value::String(
                                            closure.function.name.clone().unwrap_or_default(),
                                        )),
                                        None,
                                        false,
                                        false,
                                        true,
                                    )),
                                    _ => None,
                                }
                            } else {
                                None
                            }
                        }
                    }
                    Value::HostObject(_) if !matches!(key, Value::Symbol(..)) => {
                        let owned = self.call_builtin(
                            Builtin::ObjectHasOwnProperty,
                            target.clone(),
                            std::slice::from_ref(key),
                        )?;
                        if owned == Value::Bool(true) {
                            let value = self.get_property(target, &key_name)?;
                            Some((Some(value), None, true, true, true))
                        } else {
                            None
                        }
                    }
                    Value::String(text) if !matches!(key, Value::Symbol(..)) => {
                        let name = key.to_js_string();
                        if name == "length" {
                            Some((
                                Some(Value::Number(text.encode_utf16().count() as f64)),
                                None,
                                false,
                                false,
                                false,
                            ))
                        } else {
                            array_index(&name)
                                .and_then(|i| text.encode_utf16().nth(i as usize))
                                .and_then(|unit| char::from_u32(u32::from(unit)))
                                .map(|ch| {
                                    (
                                        Some(Value::String(ch.to_string())),
                                        None,
                                        false,
                                        true,
                                        false,
                                    )
                                })
                        }
                    }
                    _ => None,
                };
                let Some((value, accessor, writable, enumerable, configurable)) = descriptor else {
                    return Ok(Value::Undefined);
                };
                let result = self.realm.new_object(ObjectKind::Ordinary)?;
                if let Some(value) = value {
                    self.set_property(&result, "value", value)?;
                    self.set_property(&result, "writable", Value::Bool(writable))?;
                } else if let Some((getter, setter)) = accessor {
                    self.set_property(&result, "get", getter)?;
                    self.set_property(&result, "set", setter)?;
                }
                self.set_property(&result, "enumerable", Value::Bool(enumerable))?;
                self.set_property(&result, "configurable", Value::Bool(configurable))?;
                Ok(result)
            }
            Builtin::ObjectDefineProperty => {
                let Some(Value::Object(target)) = args.first() else {
                    return Err(Error::type_error(
                        "Object.defineProperty target must be an object",
                    ));
                };
                self.realize_function_properties(&Value::Object(*target));
                if let Some((proxy_target, handler)) = self.proxy_ref(*target)? {
                    let key = self.coerce_property_key(args.get(1).unwrap_or(&Value::Undefined))?;
                    let descriptor = args.get(2).cloned().unwrap_or(Value::Undefined);
                    self.proxy_define_property(proxy_target, handler, &key, &descriptor)?;
                    return Ok(Value::Object(*target));
                }
                let key = args.get(1).unwrap_or(&Value::Undefined);
                let key = self.realm.property_name(key);
                let descriptor = args.get(2).unwrap_or(&Value::Undefined);
                if !matches!(descriptor, Value::Object(_)) {
                    return Err(Error::type_error("property descriptor must be an object"));
                }
                let has_value = self.has_property(descriptor, "value")?;
                let has_writable = self.has_property(descriptor, "writable")?;
                let has_get = self.has_property(descriptor, "get")?;
                let has_set = self.has_property(descriptor, "set")?;
                if (has_value || has_writable) && (has_get || has_set) {
                    return Err(Error::type_error("invalid property descriptor"));
                }
                let enumerable = if self.has_property(descriptor, "enumerable")? {
                    Some(self.get_property(descriptor, "enumerable")?.is_truthy())
                } else {
                    None
                };
                let configurable = if self.has_property(descriptor, "configurable")? {
                    Some(self.get_property(descriptor, "configurable")?.is_truthy())
                } else {
                    None
                };
                let writable = if has_writable {
                    Some(self.get_property(descriptor, "writable")?.is_truthy())
                } else {
                    None
                };
                let value = if has_value {
                    Some(self.get_property(descriptor, "value")?)
                } else {
                    None
                };
                let getter = if has_get {
                    Some(self.get_property(descriptor, "get")?)
                } else {
                    None
                };
                let setter = if has_set {
                    Some(self.get_property(descriptor, "set")?)
                } else {
                    None
                };
                for function in getter.iter().chain(setter.iter()) {
                    if *function != Value::Undefined
                        && !matches!(function, Value::HostFunction(_) | Value::Object(_))
                    {
                        return Err(Error::type_error("accessor must be callable"));
                    }
                    if let Value::Object(id) = function {
                        if !matches!(
                            self.realm.objects[self.realm.check_object(*id)?].kind,
                            ObjectKind::Function(_)
                                | ObjectKind::BoundFunction { .. }
                                | ObjectKind::PromiseCallback(_)
                                | ObjectKind::Builtin(_)
                                | ObjectKind::Native(_)
                        ) {
                            return Err(Error::type_error("accessor must be callable"));
                        }
                    }
                }
                let index = self.realm.check_object(*target)?;
                let object = &self.realm.objects[index];
                let exists = object.properties.contains_key(&key);
                if let Some(exports) = &object.module_exports {
                    let binding = exports
                        .get(&key)
                        .ok_or_else(|| Error::type_error("module namespace cannot be extended"))?;
                    if has_get
                        || has_set
                        || configurable == Some(true)
                        || enumerable == Some(false)
                        || writable == Some(false)
                    {
                        return Err(Error::type_error(
                            "cannot reconfigure module namespace export",
                        ));
                    }
                    if let Some(value) = &value {
                        let current = self.read_local_binding(binding.0, &binding.1)?;
                        if !same_value_zero(value, &current)
                            || different_zero_signs(value, &current)
                        {
                            return Err(Error::type_error(
                                "cannot redefine module namespace export",
                            ));
                        }
                    }
                    return Ok(Value::Object(*target));
                }
                if object.non_configurable.contains(&key) {
                    return Err(Error::type_error(
                        "cannot redefine non-configurable property",
                    ));
                }
                if !exists && object.properties.len() >= MAX_PROPERTIES {
                    return Err(Error::limit("object properties"));
                }
                if let Some(value) = &value {
                    self.realm.account_for(&key, value)?;
                }
                let object = &mut self.realm.objects[index];
                if !exists {
                    object.property_order.push(key.clone());
                    object.properties.insert(key.clone(), Value::Undefined);
                }
                if has_get || has_set {
                    let old = object
                        .accessors
                        .remove(&key)
                        .unwrap_or((Value::Undefined, Value::Undefined));
                    object.accessors.insert(
                        key.clone(),
                        (getter.unwrap_or(old.0), setter.unwrap_or(old.1)),
                    );
                } else if has_value || has_writable {
                    object.accessors.remove(&key);
                    if let Some(value) = value {
                        object.properties.insert(key.clone(), value);
                    }
                }
                if !exists || enumerable.is_some() {
                    if enumerable.unwrap_or(false) {
                        object.non_enumerable.remove(&key);
                    } else {
                        object.non_enumerable.insert(key.clone());
                    }
                }
                if !exists || configurable.is_some() {
                    if configurable.unwrap_or(false) {
                        object.non_configurable.remove(&key);
                    } else {
                        object.non_configurable.insert(key.clone());
                    }
                }
                if !exists || writable.is_some() {
                    if writable.unwrap_or(false) {
                        object.non_writable.remove(&key);
                    } else {
                        object.non_writable.insert(key.clone());
                    }
                }
                Ok(Value::Object(*target))
            }
            Builtin::Array => {
                let length = if let [Value::Number(length)] = args {
                    if !length.is_finite()
                        || *length < 0.0
                        || *length > f64::from(u32::MAX)
                        || length.fract() != 0.0
                    {
                        return Err(Error::range("invalid array length"));
                    }
                    *length as u32
                } else {
                    args.len() as u32
                };
                let array = self.realm.new_object(ObjectKind::Array { length })?;
                if !matches!(args, [Value::Number(_)]) {
                    for (index, value) in args.iter().enumerate() {
                        self.set_property(&array, &index.to_string(), value.clone())?;
                    }
                }
                Ok(array)
            }
            Builtin::ArrayIsArray => {
                let mut current = args.first().cloned();
                let mut result = false;
                while let Some(Value::Object(id)) = current {
                    if let Some((target, _)) = self.proxy_ref(id)? {
                        current = Some(Value::Object(target));
                        continue;
                    }
                    result = matches!(
                        self.realm.objects[self.realm.check_object(id)?].kind,
                        ObjectKind::Array { .. }
                    );
                    break;
                }
                Ok(Value::Bool(result))
            }
            Builtin::Symbol => {
                let description = match args.first() {
                    None | Some(Value::Undefined) => None,
                    Some(Value::Symbol(..)) => {
                        return Err(Error::type_error("cannot convert symbol to string"));
                    }
                    Some(value) => Some(value.to_js_string()),
                };
                Ok(Value::Symbol(
                    NEXT_SYMBOL.fetch_add(1, AtomicOrdering::Relaxed),
                    description,
                ))
            }
            Builtin::SymbolFor => {
                let key = args.first().unwrap_or(&Value::Undefined);
                if matches!(key, Value::Symbol(..)) {
                    return Err(Error::type_error("cannot convert symbol to string"));
                }
                let key = key.to_js_string();
                let id = *SYMBOL_REGISTRY
                    .get_or_init(|| Mutex::new(HashMap::new()))
                    .lock()
                    .map_err(|_| Error::type_error("symbol registry unavailable"))?
                    .entry(key.clone())
                    .or_insert_with(|| NEXT_SYMBOL.fetch_add(1, AtomicOrdering::Relaxed));
                Ok(Value::Symbol(id, Some(key)))
            }
            Builtin::SymbolKeyFor => {
                let Some(Value::Symbol(value, _)) = args.first() else {
                    return Err(Error::type_error("Symbol.keyFor requires a symbol"));
                };
                Ok(SYMBOL_REGISTRY
                    .get_or_init(|| Mutex::new(HashMap::new()))
                    .lock()
                    .map_err(|_| Error::type_error("symbol registry unavailable"))?
                    .iter()
                    .find_map(|(key, symbol)| (value == symbol).then(|| Value::String(key.clone())))
                    .unwrap_or(Value::Undefined))
            }
            Builtin::ObjectGetOwnPropertySymbols => {
                let arg = args.first().unwrap_or(&Value::Undefined);
                if matches!(arg, Value::Null | Value::Undefined) {
                    return Err(Error::type_error(
                        "cannot convert null or undefined to object",
                    ));
                }
                let symbols = self.own_symbol_keys(arg, false)?;
                let result = self.realm.new_object(ObjectKind::Array { length: 0 })?;
                for (index, symbol) in symbols.into_iter().enumerate() {
                    self.set_property(&result, &index.to_string(), symbol)?;
                }
                Ok(result)
            }
            Builtin::Object => match args.first() {
                None | Some(Value::Null | Value::Undefined) => {
                    self.realm.new_object(ObjectKind::Ordinary)
                }
                Some(
                    value @ (Value::Object(_) | Value::HostObject(_) | Value::HostFunction(_)),
                ) => Ok(value.clone()),
                Some(primitive) => self.primitive_wrapper(primitive.clone()),
            },
            Builtin::ObjectCreate => {
                let prototype = args.first().cloned().unwrap_or(Value::Undefined);
                let result = self.realm.new_object(ObjectKind::Ordinary)?;
                self.set_prototype(&result, &prototype)?;
                let properties = args.get(1).cloned().unwrap_or(Value::Undefined);
                if properties != Value::Undefined {
                    self.call_native(
                        Native::ObjectDefineProperties,
                        Value::Undefined,
                        &[result.clone(), properties],
                    )?;
                }
                Ok(result)
            }
            Builtin::ObjectGetPrototypeOf => {
                let Some(Value::Object(id)) = args.first() else {
                    return Err(Error::type_error("expected object"));
                };
                if let Some((target, handler)) = self.proxy_ref(*id)? {
                    return self.proxy_get_prototype_of(target, handler);
                }
                let index = self.realm.check_object(*id)?;
                Ok(self.realm.objects[index]
                    .prototype
                    .map_or(Value::Null, Value::Object))
            }
            Builtin::ObjectSetPrototypeOf => {
                let target = args.first().cloned().unwrap_or(Value::Undefined);
                self.set_prototype(&target, args.get(1).unwrap_or(&Value::Undefined))?;
                Ok(target)
            }
            Builtin::ObjectKeys => {
                let value = args.first().unwrap_or(&Value::Undefined);
                let keys = if self.proxy_of(value)?.is_some() {
                    self.proxy_enumerable_keys(value)?
                } else {
                    self.own_keys(value)?
                };
                let result = self.realm.new_object(ObjectKind::Array { length: 0 })?;
                for (index, key) in keys.into_iter().enumerate() {
                    self.set_property(&result, &index.to_string(), Value::String(key))?;
                }
                Ok(result)
            }
            Builtin::ObjectAssign => {
                let target = args.first().cloned().unwrap_or(Value::Undefined);
                if !matches!(target, Value::Object(_) | Value::HostObject(_)) {
                    return Err(Error::type_error("Object.assign target must be an object"));
                }
                for source in args.iter().skip(1) {
                    if matches!(source, Value::Null | Value::Undefined) {
                        continue;
                    }
                    for key in self.own_keys(source)? {
                        let value = self.get_property(source, &key)?;
                        self.set_property(&target, &key, value)?;
                    }
                    for key in self.own_symbol_keys(source, true)? {
                        let value = self.get_key(source, &key)?;
                        self.set_key(&target, &key, value)?;
                    }
                }
                Ok(target)
            }
            Builtin::Push => self.push_array(receiver, args),
            Builtin::Split => self.split_string(receiver, args),
            Builtin::Reduce => self.reduce_array(receiver, args),
            Builtin::Includes => self.includes_array(receiver, args),
            _ => self.array_callback(builtin, receiver, args),
        }
    }

    fn own_property_names(&mut self, value: &Value) -> Result<Vec<String>, Error> {
        self.realize_function_properties(value);
        if let Value::Object(id) = value {
            if let Ok(Some((target, _))) = self.proxy_ref(*id) {
                return self.own_property_names(&Value::Object(target));
            }
        }
        match value {
            Value::Object(id) => {
                let object = &self.realm.objects[self.realm.check_object(*id)?];
                let mut indices: Vec<_> = object
                    .property_order
                    .iter()
                    .filter_map(|key| array_index(key).map(|index| (index, key.clone())))
                    .collect();
                indices.sort_by_key(|(index, _)| *index);
                let mut keys = match object.kind {
                    ObjectKind::TypedArray(view) => binary::view_keys(view)?,
                    _ => Vec::new(),
                };
                keys.extend(indices.into_iter().map(|(_, key)| key));
                if matches!(object.kind, ObjectKind::Array { .. }) {
                    keys.push("length".into());
                }
                keys.extend(
                    object
                        .property_order
                        .iter()
                        .filter(|key| array_index(key).is_none() && !key.starts_with('\0'))
                        .cloned(),
                );
                Ok(keys)
            }
            Value::String(text) => {
                let mut keys = (0..text.encode_utf16().count())
                    .map(|index| index.to_string())
                    .collect::<Vec<_>>();
                keys.push("length".into());
                Ok(keys)
            }
            _ => self.own_keys(value),
        }
    }

    fn own_keys(&mut self, value: &Value) -> Result<Vec<String>, Error> {
        self.realize_function_properties(value);
        if let Value::Object(id) = value {
            if let Ok(Some((target, _))) = self.proxy_ref(*id) {
                return self.own_keys(&Value::Object(target));
            }
        }
        match value {
            Value::Object(id) => {
                let object = &self.realm.objects[self.realm.check_object(*id)?];
                let mut indices: Vec<_> = object
                    .property_order
                    .iter()
                    .filter(|key| !object.non_enumerable.contains(*key))
                    .filter_map(|key| array_index(key).map(|index| (index, key.clone())))
                    .collect();
                indices.sort_by_key(|(index, _)| *index);
                let mut keys = match object.kind {
                    ObjectKind::TypedArray(view) => binary::view_keys(view)?,
                    _ => Vec::new(),
                };
                keys.extend(indices.into_iter().map(|(_, key)| key));
                keys.extend(
                    object
                        .property_order
                        .iter()
                        .filter(|key| {
                            array_index(key).is_none()
                                && !object.non_enumerable.contains(*key)
                                && !key.starts_with('\0')
                        })
                        .cloned(),
                );
                Ok(keys)
            }
            Value::Null | Value::Undefined => Err(Error::type_error(
                "cannot convert null or undefined to object",
            )),
            Value::Bool(_) | Value::Number(_) | Value::Symbol(..) => Ok(Vec::new()),
            Value::String(text) => Ok((0..text.encode_utf16().count())
                .map(|index| index.to_string())
                .collect()),
            Value::Float32Array(data) => Ok((0..data.borrow().len())
                .map(|index| index.to_string())
                .collect()),
            Value::HostObject(id) => self.host_own_keys(*id),
            _ => Err(Error::type_error("cannot enumerate host object")),
        }
    }

    /// The own enumerable keys of a host object: those the host reports, plus (for the host's
    /// global object) the variables and functions scripts have created.
    fn host_own_keys(&mut self, id: u64) -> Result<Vec<String>, Error> {
        let reported = self.host.own_keys(id).map_err(Error::host)?;
        let is_global = self.host.is_global_object(id);
        if reported.is_none() && !is_global {
            return Err(Error::type_error("cannot enumerate host object"));
        }
        let mut keys = reported.unwrap_or_default();
        if is_global {
            let global = Value::Object(self.engine_global());
            for key in self.own_keys(&global)? {
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        Ok(keys)
    }

    fn array_callback(
        &mut self,
        method: Builtin,
        receiver: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        let (array, length) = self.array_receiver(&receiver)?;
        let callback = args.first().cloned().unwrap_or(Value::Undefined);
        if self.type_name(&callback)? != "function" {
            return Err(Error::type_error("array callback is not callable"));
        }
        let this_arg = args.get(1).cloned().unwrap_or(Value::Undefined);
        let output = match method {
            Builtin::Map => self.realm.new_object(ObjectKind::Array { length })?,
            Builtin::Some => Value::Bool(false),
            Builtin::Every => Value::Bool(true),
            Builtin::Filter => self.realm.new_object(ObjectKind::Array { length: 0 })?,
            _ => Value::Undefined,
        };
        let mut output_index = 0;
        for index in 0..length {
            self.step()?;
            let key = index.to_string();
            let value = match array {
                ArrayReceiver::Script(array) => {
                    self.realm.objects[array].properties.get(&key).cloned()
                }
                ArrayReceiver::Host(id) => Some(
                    self.host
                        .get(id, &key)
                        .map_err(Error::host)
                        .and_then(check_size)?,
                ),
            };
            if value.is_none() && method != Builtin::Find {
                continue;
            }
            let value = value.unwrap_or(Value::Undefined);
            let mapped = self.invoke(
                callback.clone(),
                this_arg.clone(),
                &[
                    value.clone(),
                    Value::Number(f64::from(index)),
                    receiver.clone(),
                ],
            )?;
            match method {
                Builtin::Some if mapped.is_truthy() => return Ok(Value::Bool(true)),
                Builtin::Every if !mapped.is_truthy() => return Ok(Value::Bool(false)),
                Builtin::Filter if mapped.is_truthy() => {
                    self.set_property(&output, &output_index.to_string(), value)?;
                    output_index += 1;
                }
                Builtin::Find if mapped.is_truthy() => return Ok(value),
                Builtin::Map => self.set_property(&output, &key, mapped)?,
                _ => {}
            }
        }
        Ok(output)
    }

    fn array_element(&mut self, array: ArrayReceiver, index: u32) -> Result<Option<Value>, Error> {
        let key = index.to_string();
        match array {
            ArrayReceiver::Script(id) => Ok(self.realm.objects[id].properties.get(&key).cloned()),
            ArrayReceiver::Host(id) => self
                .host
                .get(id, &key)
                .map(Some)
                .map_err(Error::host)
                .and_then(|value| value.map_or(Ok(None), |value| check_size(value).map(Some))),
        }
    }

    fn reduce_array(&mut self, receiver: Value, args: &[Value]) -> Result<Value, Error> {
        let (array, length) = self.array_receiver(&receiver)?;
        let callback = args.first().cloned().unwrap_or(Value::Undefined);
        if self.type_name(&callback)? != "function" {
            return Err(Error::type_error("array callback is not callable"));
        }
        let mut accumulator = args.get(1).cloned();
        for index in 0..length {
            self.step()?;
            let Some(value) = self.array_element(array, index)? else {
                continue;
            };
            accumulator = Some(if let Some(previous) = accumulator {
                self.invoke(
                    callback.clone(),
                    Value::Undefined,
                    &[
                        previous,
                        value,
                        Value::Number(f64::from(index)),
                        receiver.clone(),
                    ],
                )?
            } else {
                value
            });
        }
        accumulator.ok_or_else(|| Error::type_error("reduce of empty array with no initial value"))
    }

    fn includes_array(&mut self, receiver: Value, args: &[Value]) -> Result<Value, Error> {
        let (array, length) = self.array_receiver(&receiver)?;
        let search = args.first().cloned().unwrap_or(Value::Undefined);
        let from = args.get(1).map_or(0.0, Value::number);
        let from = if from.is_nan() { 0.0 } else { from.trunc() };
        let start = if from < 0.0 {
            (f64::from(length) + from).max(0.0)
        } else {
            from
        };
        for index in (start.min(f64::from(length)) as u32)..length {
            self.step()?;
            let value = self
                .array_element(array, index)?
                .unwrap_or(Value::Undefined);
            if value == search
                || matches!((&value, &search), (Value::Number(a), Value::Number(b)) if a.is_nan() && b.is_nan())
            {
                return Ok(Value::Bool(true));
            }
        }
        Ok(Value::Bool(false))
    }

    fn split_string(&mut self, receiver: Value, args: &[Value]) -> Result<Value, Error> {
        let Value::String(text) = receiver else {
            return Err(Error::type_error("split requires a string receiver"));
        };
        let limit = args
            .get(1)
            .filter(|value| **value != Value::Undefined)
            .map_or(u32::MAX as usize, |value| {
                to_uint32(value.number()) as usize
            });
        let result = self.realm.new_object(ObjectKind::Array { length: 0 })?;
        if limit == 0 {
            return Ok(result);
        }
        let separator = args.first().filter(|value| **value != Value::Undefined);
        if let Some(object @ Value::Object(_)) = separator {
            let splitter = self.get_key(object, &Value::Symbol(9, Some("Symbol.split".into())))?;
            if !matches!(splitter, Value::Undefined | Value::Null) {
                if !self.is_callable(&splitter) {
                    return Err(Error::type_error("Symbol.split is not a function"));
                }
                let limit = args.get(1).cloned().unwrap_or(Value::Undefined);
                return self.invoke(splitter, object.clone(), &[Value::String(text), limit]);
            }
        }
        let Some(separator) = separator else {
            self.set_property(&result, "0", Value::String(text))?;
            return Ok(result);
        };
        let separator = separator.to_js_string();
        if separator.is_empty() {
            for (index, ch) in text.chars().take(limit).enumerate() {
                self.step()?;
                if ch.len_utf16() != 1 {
                    return Err(Error::type_error(
                        "split into unpaired UTF-16 surrogates is unsupported",
                    ));
                }
                self.set_property(&result, &index.to_string(), Value::String(ch.to_string()))?;
            }
        } else {
            for (index, piece) in text.split(&separator).take(limit).enumerate() {
                self.step()?;
                self.set_property(&result, &index.to_string(), Value::String(piece.into()))?;
            }
        }
        Ok(result)
    }
}

const SYMBOL_PREFIX: &str = "\0@";

fn symbol_from_name(name: &str) -> Option<u64> {
    name.strip_prefix(SYMBOL_PREFIX)?.parse().ok()
}

impl Realm {
    /// The internal property name that stands for a symbol key.
    fn property_name(&mut self, key: &Value) -> String {
        match key {
            Value::Symbol(id, _) => {
                self.symbol_keys.entry(*id).or_insert_with(|| key.clone());
                format!("{SYMBOL_PREFIX}{id}")
            }
            other => other.to_js_string(),
        }
    }
}

fn regexp_flag_name(key: &str) -> Option<char> {
    Some(match key {
        "global" => 'g',
        "ignoreCase" => 'i',
        "multiline" => 'm',
        "dotAll" => 's',
        "unicode" => 'u',
        "unicodeSets" => 'v',
        "sticky" => 'y',
        "hasIndices" => 'd',
        _ => return None,
    })
}

fn to_uint32(number: f64) -> u32 {
    number.trunc().rem_euclid(f64::from(u32::MAX) + 1.0) as u32
}

fn has_block_binding(statement: &Stmt) -> bool {
    matches!(
        statement,
        Stmt::Declare(Declaration::Const | Declaration::Let, _)
            | Stmt::Destructure(Declaration::Const | Declaration::Let, _)
            | Stmt::Class(_)
            | Stmt::Function(_)
    )
}

fn redeclaration(name: &str) -> Error {
    Error::syntax_detail(format_args!("identifier {name} has already been declared"))
}

fn array_index(key: &str) -> Option<u32> {
    if key.is_empty()
        || !key.bytes().all(|ch| ch.is_ascii_digit())
        || (key.len() > 1 && key.starts_with('0'))
    {
        return None;
    }
    key.parse().ok().filter(|index| *index != u32::MAX)
}

fn check_size(value: Value) -> Result<Value, Error> {
    if matches!(&value, Value::String(text) if text.len() > MAX_STRING_BYTES) {
        Err(Error::limit("string size"))
    } else {
        Ok(value)
    }
}

fn different_zero_signs(left: &Value, right: &Value) -> bool {
    matches!((left, right), (Value::Number(left), Value::Number(right))
        if *left == 0.0 && *right == 0.0 && left.is_sign_negative() != right.is_sign_negative())
}

fn same_value_zero(left: &Value, right: &Value) -> bool {
    matches!((left, right), (Value::Number(a), Value::Number(b)) if a.is_nan() && b.is_nan())
        || strict_equal(left, right)
}

fn strict_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Float32Array(a), Value::Float32Array(b)) => Rc::ptr_eq(a, b),
        _ => left == right,
    }
}

fn short_circuits(op: Binary, left: &Value) -> bool {
    match op {
        Binary::And => !left.is_truthy(),
        Binary::Or => left.is_truthy(),
        Binary::Nullish => !matches!(left, Value::Null | Value::Undefined),
        _ => false,
    }
}

fn binary(op: Binary, left: Value, right: Value) -> Result<Value, Error> {
    let stringy = matches!(left, Value::String(_)) || matches!(right, Value::String(_));
    if !(stringy && matches!(op, Binary::Add)) {
        if let Some(result) = bigint_ops::bigint_binary(op, &left, &right)? {
            return Ok(result);
        }
    }
    Ok(match op {
        Binary::Add if stringy => {
            let mut text = left.to_js_string();
            let tail = right.to_js_string();
            if text.len().saturating_add(tail.len()) > MAX_STRING_BYTES {
                return Err(Error::limit("string size"));
            }
            text.push_str(&tail);
            Value::String(text)
        }
        Binary::Add => Value::Number(left.number() + right.number()),
        Binary::Subtract => Value::Number(left.number() - right.number()),
        Binary::Multiply => Value::Number(left.number() * right.number()),
        Binary::Divide => Value::Number(left.number() / right.number()),
        Binary::Remainder => Value::Number(left.number() % right.number()),
        Binary::Exponent => Value::Number(js_pow(left.number(), right.number())),
        Binary::BitAnd => Value::Number(f64::from(
            (to_uint32(left.number()) & to_uint32(right.number())) as i32,
        )),
        Binary::BitOr => Value::Number(f64::from(
            (to_uint32(left.number()) | to_uint32(right.number())) as i32,
        )),
        Binary::BitXor => Value::Number(f64::from(
            (to_uint32(left.number()) ^ to_uint32(right.number())) as i32,
        )),
        Binary::LeftShift => Value::Number(f64::from(
            (to_uint32(left.number()) as i32).wrapping_shl(to_uint32(right.number()) & 31),
        )),
        Binary::RightShift => Value::Number(f64::from(
            (to_uint32(left.number()) as i32) >> (to_uint32(right.number()) & 31),
        )),
        Binary::UnsignedRightShift => Value::Number(f64::from(
            to_uint32(left.number()) >> (to_uint32(right.number()) & 31),
        )),
        Binary::StrictEqual => Value::Bool(strict_equal(&left, &right)),
        Binary::StrictNotEqual => Value::Bool(!strict_equal(&left, &right)),
        Binary::Equal => Value::Bool(loose_equal(&left, &right)),
        Binary::NotEqual => Value::Bool(!loose_equal(&left, &right)),
        Binary::Less => Value::Bool(compare(&left, &right) == Some(Ordering::Less)),
        Binary::LessEqual => Value::Bool(matches!(
            compare(&left, &right),
            Some(Ordering::Less | Ordering::Equal)
        )),
        Binary::Greater => Value::Bool(compare(&left, &right) == Some(Ordering::Greater)),
        Binary::GreaterEqual => Value::Bool(matches!(
            compare(&left, &right),
            Some(Ordering::Greater | Ordering::Equal)
        )),
        Binary::And | Binary::Or | Binary::Nullish => right,
        Binary::In | Binary::Instanceof => unreachable!(),
    })
}

fn js_pow(base: f64, exponent: f64) -> f64 {
    if exponent.is_nan() || (base.abs() == 1.0 && exponent.is_infinite()) {
        return f64::NAN;
    }
    base.powf(exponent)
}

fn loose_equal(left: &Value, right: &Value) -> bool {
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return bigint_ops::bigint_loose_equal(left, right);
    }
    match (left, right) {
        (Value::Undefined, Value::Null) | (Value::Null, Value::Undefined) => true,
        (Value::Number(_), Value::String(_) | Value::Bool(_))
        | (Value::String(_) | Value::Bool(_), Value::Number(_))
        | (Value::String(_), Value::Bool(_))
        | (Value::Bool(_), Value::String(_)) => left.number() == right.number(),
        _ => strict_equal(left, right),
    }
}

fn compare(left: &Value, right: &Value) -> Option<Ordering> {
    if let (Value::String(left), Value::String(right)) = (left, right) {
        return Some(left.encode_utf16().cmp(right.encode_utf16()));
    }
    if matches!(left, Value::BigInt(_)) || matches!(right, Value::BigInt(_)) {
        return bigint_ops::bigint_compare(left, right);
    }
    left.number().partial_cmp(&right.number())
}

#[cfg(test)]
mod parameter_tests {
    use super::*;

    fn eval(source: &str) -> Value {
        Realm::new().eval(source, &mut ()).expect("evaluate script")
    }

    #[test]
    fn defaults_use_undefined_and_initialize_left_to_right() {
        assert_eq!(
            eval(
                r#"
                let order = '';
                function f(a, b = (order += 'b', a + 1), c = (order += 'c', b + 1)) {
                    return [a, b, c];
                }
                const arrow = (a = (x => x + 1)(2), b = a + 1) => a + b;
                const values = f(3, undefined, null);
                const other = f(1);
                values[0] === 3 && values[1] === 4 && values[2] === null &&
                    other[2] === 3 && order === 'bbc' && arrow() === 7 &&
                    f.length === 1 && arrow.length === 0 &&
                    Object.getOwnPropertyDescriptor(f, 'length').value === 1
                "#,
            ),
            Value::Bool(true)
        );
    }

    #[test]
    fn defaults_use_the_parameter_scope_and_unmapped_arguments() {
        assert_eq!(
            eval(
                r#"
                let outer = 5;
                function example(a = 1, readA = () => a, outerValue = outer, count = arguments.length) {
                    var a = 17;
                    var outer = 21;
                    return [a, readA(), outerValue, count, arguments[0]];
                }
                let first = example();
                let second = example(8);
                let tdz = false;
                try { ((a = b, b = 1) => a)(); } catch (e) { tdz = e.name === 'ReferenceError'; }
                first[0] === 17 && first[1] === 1 && first[2] === 5 &&
                    first[3] === 0 && first[4] === undefined &&
                    second[0] === 17 && second[1] === 8 && second[3] === 1 && second[4] === 8 && tdz
                "#,
            ),
            Value::Bool(true)
        );
    }

    #[test]
    fn invalid_non_simple_parameters_are_rejected_before_execution() {
        for source in [
            "function f(a, a = 1) {}",
            "function f(a = 1) { 'use strict'; }",
            "(a = 1) => { let a; }",
            "async (a = await (1)) => a",
            "(a, ...b,) => a",
            "({a}, {a}) => a",
        ] {
            let error = Realm::new().eval(source, &mut ()).unwrap_err();
            assert!(matches!(error.kind, Failure::Syntax), "{source}: {error}");
        }
        assert_eq!(
            eval(r#"function f(a = 1) { 'use\x20strict'; return a; } f()"#),
            Value::Number(1.0)
        );
    }
}
