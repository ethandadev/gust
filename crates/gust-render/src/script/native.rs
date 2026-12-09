//! The bridge between the page-facing JavaScript library (`prelude/*.js`) and the Rust host.
//!
//! Most of the web platform that is not the DOM tree itself (events, URL, fetch, observers,
//! storage, ...) is written in JavaScript and runs in the page's realm before any page
//! script. That library talks to the host through one opaque object, `__gust`, whose
//! members are the functions in [`NATIVES`]. The object is visible only while the library
//! is loading; afterwards the global name `__gust` stops resolving, so only the library's
//! own closures can reach it.
//!
//! Two registries let JavaScript extend host objects, which the interpreter treats as
//! opaque ids:
//!
//! * `__gust.method(class, name, fn)` makes `fn` the value of `name` on every host object
//!   of that class (`"Node"`, `"Element"`, `"Document"`, `"Window"`, ...), so DOM methods
//!   can be written in JavaScript and still be called as `node.method(...)`.
//! * `__gust.entry(name, fn)` publishes a function that Rust calls back into (event
//!   dispatch, mutation delivery, completed requests).

use gust_js::Value;

use super::{DocumentHost, NATIVE_FN};

pub(super) type NativeFn = fn(&mut DocumentHost<'_>, &[Value]) -> Result<Value, String>;

const MAX_METHODS: usize = 4096;
const MAX_CONSOLE_MESSAGES: usize = 1000;

fn text(args: &[Value], index: usize) -> String {
    args.get(index).unwrap_or(&Value::Undefined).to_js_string()
}

fn number(args: &[Value], index: usize) -> f64 {
    match args.get(index) {
        Some(Value::Number(n)) => *n,
        Some(Value::Bool(true)) => 1.0,
        Some(Value::String(s)) => s.trim().parse().unwrap_or(f64::NAN),
        _ => f64::NAN,
    }
}

fn is_callable(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Object(_) | Value::HostFunction(_)))
}

fn method(host: &mut DocumentHost<'_>, args: &[Value]) -> Result<Value, String> {
    let class = text(args, 0);
    let name = text(args, 1);
    let Some(function @ (Value::Object(_) | Value::HostFunction(_))) = args.get(2) else {
        return Err("Expected a function".into());
    };
    let class = super::class_name(&class).ok_or("Unknown host class")?;
    let total: usize = host.state.js_methods.values().map(Vec::len).sum();
    let slot = host.state.js_methods.entry(name).or_default();
    if let Some(existing) = slot.iter_mut().find(|(c, _)| *c == class) {
        existing.1 = function.clone();
    } else if total >= MAX_METHODS {
        return Err("Host method limit exceeded".into());
    } else {
        slot.push((class, function.clone()));
    }
    Ok(Value::Undefined)
}

fn proto(host: &mut DocumentHost<'_>, args: &[Value]) -> Result<Value, String> {
    let class = super::class_name(&text(args, 0)).ok_or("Unknown host class")?;
    if !is_callable(args.get(1)) && !matches!(args.get(1), Some(Value::Object(_))) {
        return Err("Expected a prototype object".into());
    }
    host.state.protos.insert(class, args[1].clone());
    Ok(Value::Undefined)
}

fn entry(host: &mut DocumentHost<'_>, args: &[Value]) -> Result<Value, String> {
    if !is_callable(args.get(1)) {
        return Err("Expected a function".into());
    }
    host.state.entries.insert(text(args, 0), args[1].clone());
    Ok(Value::Undefined)
}

fn node_id(_: &mut DocumentHost<'_>, args: &[Value]) -> Result<Value, String> {
    Ok(match args.first() {
        Some(Value::HostObject(id)) => Value::Number(*id as f64),
        _ => Value::Number(-1.0),
    })
}

fn log(host: &mut DocumentHost<'_>, args: &[Value]) -> Result<Value, String> {
    let level = text(args, 0);
    let message = text(args, 1);
    if std::env::var_os("GUST_CONSOLE").is_some() {
        eprintln!("console.{level}: {message}");
    }
    let messages = &mut host.state.console;
    if messages.len() >= MAX_CONSOLE_MESSAGES {
        messages.remove(0);
    }
    messages.push((level, message));
    Ok(Value::Undefined)
}

/// Milliseconds since the document's time origin, with sub-millisecond precision.
fn now(host: &mut DocumentHost<'_>, _: &[Value]) -> Result<Value, String> {
    Ok(Value::Number(
        host.state.time_origin.elapsed().as_secs_f64() * 1000.0,
    ))
}

/// Wall-clock milliseconds at the time origin (`performance.timeOrigin`).
fn time_origin(host: &mut DocumentHost<'_>, _: &[Value]) -> Result<Value, String> {
    let origin = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
        - host.state.time_origin.elapsed().as_secs_f64() * 1000.0;
    Ok(Value::Number(origin))
}

/// `n` random bytes as lowercase hex, from the system generator.
fn random_hex(_: &mut DocumentHost<'_>, args: &[Value]) -> Result<Value, String> {
    let count = number(args, 0);
    if !(0.0..=65_536.0).contains(&count) {
        return Err("Too many random bytes requested".into());
    }
    let mut bytes = vec![0u8; count as usize];
    super::fill_random(&mut bytes);
    Ok(Value::String(
        bytes.iter().map(|byte| format!("{byte:02x}")).collect(),
    ))
}

/// Reports an exception thrown by an event listener or callback so the embedder can print it.
fn report_error(host: &mut DocumentHost<'_>, args: &[Value]) -> Result<Value, String> {
    if host.state.pending_errors.len() < 64 {
        host.state.pending_errors.push(text(args, 0));
    }
    Ok(Value::Undefined)
}

/// Records that a listener for `type` exists, so the embedder can skip dispatching
/// events nobody listens for and track hits for click handlers.
fn note_listener(host: &mut DocumentHost<'_>, args: &[Value]) -> Result<Value, String> {
    let name = text(args, 0);
    if name.len() <= 128 && host.state.listener_types.len() < 1024 {
        host.state.listener_types.insert(name);
    }
    Ok(Value::Undefined)
}

/// The page URL, user agent, viewport width, height and pixel ratio, as one JSON line.
fn page_info(host: &mut DocumentHost<'_>, _: &[Value]) -> Result<Value, String> {
    let page = &host.state.page;
    Ok(Value::String(format!(
        "{{\"url\":{},\"userAgent\":{},\"width\":{},\"height\":{},\"scale\":{}}}",
        json_string(&page.url),
        json_string(&page.user_agent),
        page.viewport.0,
        page.viewport.1,
        page.scale
    )))
}

fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The class names JavaScript may build a prototype object for, comma separated.
fn class_names(_: &mut DocumentHost<'_>, _: &[Value]) -> Result<Value, String> {
    Ok(Value::String(super::classes::host_classes().join(",")))
}

/// The set of function names JavaScript can call through `__gust`.
pub(super) const NATIVES: &[(&str, NativeFn)] = &[
    ("method", method),
    ("entry", entry),
    ("proto", proto),
    ("id", node_id),
    ("log", log),
    ("now", now),
    ("timeOrigin", time_origin),
    ("randomHex", random_hex),
    ("reportError", report_error),
    ("noteListener", note_listener),
    ("classNames", class_names),
    ("pageInfo", page_info),
    ("netSend", super::net::send),
    ("netSendBytes", needs_buffer),
    ("netAbort", super::net::abort),
    ("netBody", super::net::body),
    ("netBodySize", super::net::body_size),
    ("netRelease", super::net::release),
];

/// Placeholder for natives whose first argument must be a buffer: the interpreter routes
/// those calls through `call_with_buffer_source`, so reaching this means it was not one.
fn needs_buffer(_: &mut DocumentHost<'_>, _: &[Value]) -> Result<Value, String> {
    Err("TypeError: expected an ArrayBuffer or typed array".into())
}

/// The function id of a native by name.
pub(super) fn function(name: &str) -> u64 {
    NATIVES
        .iter()
        .position(|(candidate, _)| *candidate == name)
        .map_or(0, |index| NATIVE_FN + index as u64)
}

pub(super) fn lookup(name: &str) -> Option<Value> {
    // The media-source URL object: `URL.createObjectURL` for MediaSource objects stays native.
    if name == "mseUrl" {
        return Some(Value::HostFunction(super::mse::URL));
    }
    NATIVES
        .iter()
        .position(|(candidate, _)| *candidate == name)
        .map(|index| Value::HostFunction(NATIVE_FN + index as u64))
}

pub(super) fn call(
    host: &mut DocumentHost<'_>,
    function: u64,
    args: &[Value],
) -> Result<Value, String> {
    let (_, native) = NATIVES
        .get((function - NATIVE_FN) as usize)
        .ok_or("Unknown native function")?;
    native(host, args)
}
