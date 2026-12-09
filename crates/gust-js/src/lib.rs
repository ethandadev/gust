//! Gust's original ECMAScript interpreter and its browser-host boundary.
//!
//! # Embedding
//!
//! A [`Realm`] is a persistent set of globals; [`Realm::eval`] runs a classic script in it and
//! [`Realm::call`] invokes a callback the host retained. Everything the script can reach beyond
//! the language itself is supplied by a [`Host`].
//!
//! # Host objects and host functions
//!
//! A host exposes opaque things as [`Value::HostObject`] and [`Value::HostFunction`] ids. The
//! engine makes them behave like ordinary JavaScript values:
//!
//! * A host function is a `Function`: `f.call`, `f.apply`, `f.bind`, `f.toString`,
//!   `Function.prototype.call.call(f, ...)`, `Reflect.apply(f, ...)` and `f instanceof Function`
//!   all work. [`Host::get_function`] supplies its own properties (`name`, `length`,
//!   `prototype`, statics) and wins over the `Function.prototype` fallback.
//! * A host object inherits `Object.prototype` (`hasOwnProperty`, `toString`, `valueOf`, ...)
//!   for any name [`Host::get`] leaves `undefined`, and `obj instanceof Object` is true.
//! * [`Host::own_keys`] makes a host object enumerable: `for-in`, `Object.keys/values/entries`,
//!   spread, `Object.assign`, `JSON.stringify`, `hasOwnProperty`, `Object.hasOwn` and
//!   `Object.getOwnPropertyDescriptor` all use it. Without it a host object has no own
//!   properties that can be listed (DOM nodes, whose state lives on accessors, need nothing).
//! * A host constructor is a [`Value::HostFunction`] for which [`Host::construct`] returns the
//!   new object; [`Host::has_instance`] answers `x instanceof Ctor`, and
//!   `Ctor.prototype` is whatever [`Host::get_function`] returns for `"prototype"` (a
//!   [`Value::HostObject`] is fine). Subclassing a host constructor with `class extends` is not
//!   supported: script objects cannot also be host objects.
//! * Making the host's `window` the global object: return it from [`Host::global_object`] and
//!   from [`Host::get_global`]. Then `window === globalThis`, top-level `this === window`,
//!   `var x` and `function f` declarations become properties of `window`, and `window.y = 1`
//!   creates a global `y`. Names the host owns (as reported by [`Host::has_property`]) stay with
//!   the host.
//! * Float32 typed arrays passed to host functions arrive as [`Value::Float32Array`]; other
//!   binary data goes through [`Host::buffer_source_argument`].
//!
//! # Errors
//!
//! Failures the host returns as `Err(String)` surface as catchable errors named `HostError`.
//! Script errors carry a V8-style `stack` (`Error.captureStackTrace`, `Error.stackTraceLimit`);
//! pass a URL to [`Realm::eval_with_url`] to see it in the frames.

mod bigint;
mod lexer;
mod parser;
mod radix;
mod regex;
mod runtime;
mod stack;

use std::cell::RefCell;
use std::fmt::{self, Display, Formatter};
use std::rc::Rc;

pub use self::bigint::BigInt;
pub use self::runtime::{DynamicImportRequest, Realm, TrustedType};

/// Lists the static dependencies of an ECMAScript module in source order.
pub fn module_dependencies(source: &str) -> Result<Vec<String>, Error> {
    Ok(parser::parse_module(source)?
        .requests
        .into_iter()
        .map(|request| request.specifier)
        .collect())
}

const MAX_SOURCE_BYTES: usize = 16 * 1024 * 1024;
/// Deepest syntactic nesting (blocks, parentheses, calls, literals) the parser accepts.
/// Together with [`stack::remaining`] this bounds parser recursion on any thread.
const MAX_NESTING: usize = 512;
/// Tallest expression tree (a long `a + b + c ...` chain is as tall as it is long).
const MAX_EXPRESSION_HEIGHT: usize = 4096;
const MAX_STEPS: usize = 3_000_000;
const MAX_STRING_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ObjectId {
    realm: u64,
    index: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Symbol(u64, Option<String>),
    /// An arbitrary-precision integer (`1n`). Shared, so cloning a value is cheap.
    BigInt(Rc<BigInt>),
    Object(ObjectId),
    HostObject(u64),
    HostFunction(u64),
    /// Mutable float data shared with host calls.
    Float32Array(Rc<RefCell<Vec<f32>>>),
}

impl Value {
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Null => false,
            Self::Bool(value) => *value,
            Self::Number(value) => *value != 0.0 && !value.is_nan(),
            Self::String(value) => !value.is_empty(),
            Self::BigInt(value) => !value.is_zero(),
            _ => true,
        }
    }

    /// Formats primitive values for text-based host bindings. Host objects and
    /// script objects are represented by a generic label.
    pub fn to_js_string(&self) -> String {
        self.to_string()
    }

    fn number(&self) -> f64 {
        match self {
            Self::Null => 0.0,
            Self::Bool(value) => f64::from(u8::from(*value)),
            Self::Number(value) => *value,
            Self::String(value) => string_number(value),
            _ => f64::NAN,
        }
    }
}

impl Display for Value {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undefined => f.write_str("undefined"),
            Self::Null => f.write_str("null"),
            Self::Bool(value) => value.fmt(f),
            Self::Number(value) => f.write_str(&number_string(*value)),
            Self::String(value) => f.write_str(value),
            Self::BigInt(value) => write!(f, "{value}"),
            Self::Symbol(_, description) => {
                write!(f, "Symbol({})", description.as_deref().unwrap_or(""))
            }
            Self::Object(_) | Self::HostObject(_) | Self::Float32Array(_) => {
                f.write_str("[object Object]")
            }
            Self::HostFunction(_) => f.write_str("[object Function]"),
        }
    }
}

/// An embedder supplies named globals and the behavior of its opaque objects.
/// IDs and any JavaScript callbacks retained by the host belong to this realm.
pub trait Host {
    /// Identifies a host property that consumes a Trusted Type.
    fn trusted_property_sink(&self, _object: u64, _name: &str) -> Option<TrustedType> {
        None
    }

    /// Identifies the argument and type consumed by a host injection sink.
    fn trusted_call_sink(
        &self,
        _function: u64,
        _receiver: &Value,
        _args: &[Value],
    ) -> Option<(usize, TrustedType)> {
        None
    }

    /// Reports whether this document requires Trusted Types at injection sinks.
    fn require_trusted_types(&self) -> bool {
        false
    }

    /// Checks whether this document may create the named policy.
    fn allow_trusted_type_policy(&self, _name: &str, _duplicate: bool) -> bool {
        true
    }

    /// Reports whether `eval` and `Function` may compile a string. An embedder that enforces
    /// a Content-Security-Policy without `'unsafe-eval'` returns the message of the `EvalError`.
    fn allow_string_compilation(&self) -> Result<(), String> {
        Ok(())
    }

    /// Constructs an opaque host object from a host constructor.
    fn construct(&mut self, _constructor: u64, _args: &[Value]) -> Result<Option<Value>, String> {
        Ok(None)
    }

    fn get_function(&mut self, _function: u64, _name: &str) -> Result<Value, String> {
        Ok(Value::Undefined)
    }

    /// Implements instance checks for host functions that act as constructors.
    fn has_instance(&mut self, _constructor: u64, _value: &Value) -> Result<Option<bool>, String> {
        Ok(None)
    }
    /// Identifies an opaque host object that is (a view of) the global object: reads of
    /// the realm's global variables and functions through it succeed, and a write of a name
    /// that the host does not own (see `has_property`) creates a global in the realm.
    fn is_global_object(&self, _object: u64) -> bool {
        false
    }

    /// The host's own global object, usually a `window` host object.
    ///
    /// When this returns a value, `globalThis`, top-level `this`, the default receiver of
    /// sloppy-mode calls and the receiver of indirect `eval` are that value, so
    /// `window === globalThis` and `this === window`. The value must be a host object for which
    /// `is_global_object` is also true. Writing a property of it that `has_property` does not
    /// report creates an ordinary global variable that bare identifiers then resolve.
    fn global_object(&self) -> Option<Value> {
        None
    }

    fn get_global(&mut self, _name: &str) -> Result<Option<Value>, String> {
        Ok(None)
    }

    fn get(&mut self, _object: u64, _name: &str) -> Result<Value, String> {
        Ok(Value::Undefined)
    }

    fn set(&mut self, _object: u64, _name: &str, _value: Value) -> Result<(), String> {
        Err("this host property cannot be assigned".into())
    }

    /// Deletes a host property, returning whether the operation succeeded.
    fn delete(&mut self, _object: u64, _name: &str) -> Result<bool, String> {
        Ok(false)
    }

    /// The own enumerable string-keyed properties of a host object, in order, or `None` when
    /// the object does not enumerate (the default). The engine uses it for `for-in`,
    /// `Object.keys/values/entries/assign`, spread, `JSON.stringify`, `hasOwnProperty`,
    /// `Object.hasOwn` and `Object.getOwnPropertyDescriptor`. A name reported here is an own
    /// property whose value `get` returns.
    fn own_keys(&mut self, _object: u64) -> Result<Option<Vec<String>>, String> {
        Ok(None)
    }

    /// Reports whether a host property exists, including inherited properties.
    fn has_property(&mut self, _object: u64, _name: &str) -> Result<bool, String> {
        Err("host property existence is unavailable".into())
    }

    fn call(&mut self, _function: u64, _receiver: Value, _args: &[Value]) -> Result<Value, String> {
        Err("this host function is unavailable".into())
    }

    /// Selects an argument that the runtime must snapshot as a BufferSource.
    fn buffer_source_argument(&self, _function: u64) -> Option<usize> {
        None
    }

    /// Calls a host function with the selected buffer or view's exact bytes.
    fn call_with_buffer_source(
        &mut self,
        _function: u64,
        _receiver: Value,
        _args: &[Value],
        _bytes: Vec<u8>,
    ) -> Result<Value, String> {
        Err("this host function is unavailable".into())
    }

    /// Returns iterable values in order, or `None` when the object is not iterable.
    fn iterable(&mut self, _object: u64) -> Result<Option<Vec<Value>>, String> {
        Ok(None)
    }

    /// Exposes array methods on a dense host collection with length and indexed properties.
    fn uses_array_methods(&self, _object: u64) -> bool {
        false
    }
}

impl Host for () {}

#[derive(Clone, Debug)]
pub struct Error {
    kind: Failure,
    message: String,
}

#[derive(Clone, Debug)]
enum Failure {
    Syntax,
    Runtime(&'static str),
    Limit,
    Thrown(Value),
    /// A generator `return()` unwinding the suspended body through its `finally` blocks.
    Return(Value),
}

impl Error {
    fn syntax(offset: usize, detail: impl Display) -> Self {
        Self {
            kind: Failure::Syntax,
            message: format!(" at byte {offset}: {detail}"),
        }
    }

    fn syntax_detail(detail: impl Display) -> Self {
        Self {
            kind: Failure::Syntax,
            message: format!(": {detail}"),
        }
    }

    fn type_error(detail: impl Display) -> Self {
        Self::runtime("TypeError", detail)
    }

    /// A failed property write: silent in sloppy code, a TypeError in strict code.
    fn readonly(detail: impl Display) -> Self {
        Self::runtime("TypeErrorSilent", detail)
    }

    fn reference(detail: impl Display) -> Self {
        Self::runtime("ReferenceError", detail)
    }

    fn range(detail: impl Display) -> Self {
        Self::runtime("RangeError", detail)
    }

    fn limit(detail: &str) -> Self {
        Self {
            kind: Failure::Limit,
            message: detail.into(),
        }
    }

    fn host(detail: String) -> Self {
        Self::runtime("HostError", detail)
    }

    fn runtime(name: &'static str, detail: impl Display) -> Self {
        Self {
            kind: Failure::Runtime(name),
            message: detail.to_string(),
        }
    }

    fn thrown(value: Value, message: String) -> Self {
        Self {
            kind: Failure::Thrown(value),
            message,
        }
    }

    fn returned(value: Value) -> Self {
        Self {
            kind: Failure::Return(value),
            message: "generator return".into(),
        }
    }

    fn catchable(&self) -> bool {
        matches!(&self.kind, Failure::Runtime(_) | Failure::Thrown(_))
    }
}

impl Display for Error {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match &self.kind {
            Failure::Syntax => write!(f, "SyntaxError{}", self.message),
            Failure::Runtime("TypeErrorSilent") => write!(f, "TypeError: {}", self.message),
            Failure::Runtime(name) => write!(f, "{name}: {}", self.message),
            Failure::Limit => write!(f, "JavaScript resource limit exceeded: {}", self.message),
            Failure::Thrown(_) => write!(f, "Uncaught {}", self.message),
            Failure::Return(_) => write!(f, "{}", self.message),
        }
    }
}

impl std::error::Error for Error {}

fn string_number(value: &str) -> f64 {
    let text = value.trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
    match text {
        "" => return 0.0,
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }

    let radix = match text.as_bytes().get(..2) {
        Some(b"0x" | b"0X") => Some(16),
        Some(b"0b" | b"0B") => Some(2),
        Some(b"0o" | b"0O") => Some(8),
        _ => None,
    };
    if let Some(radix) = radix {
        if text.len() == 2 {
            return f64::NAN;
        }
        return text[2..].chars().fold(0.0, |value, ch| {
            value * f64::from(radix) + ch.to_digit(radix).map_or(f64::NAN, f64::from)
        });
    }

    if text
        .bytes()
        .all(|ch| ch.is_ascii_digit() || matches!(ch, b'.' | b'+' | b'-' | b'e' | b'E'))
    {
        text.parse().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

fn number_string(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    if value == f64::INFINITY {
        return "Infinity".into();
    }
    if value == f64::NEG_INFINITY {
        return "-Infinity".into();
    }
    if value.is_nan() {
        return "NaN".into();
    }
    if !(1e-6..1e21).contains(&value.abs()) {
        let mut scientific = format!("{value:e}");
        let exponent = scientific.find('e').expect("scientific notation");
        if scientific.as_bytes()[exponent + 1] != b'-' {
            scientific.insert(exponent + 1, '+');
        }
        return scientific;
    }
    value.to_string()
}

#[cfg(test)]
mod tests;
