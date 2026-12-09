//! `Error.stack`, `Error.captureStackTrace` and `Error.stackTraceLimit`.

use super::{run, text};
use gust_js::{Realm, Value};

fn with_url(source: &str) -> Value {
    Realm::new()
        .eval_with_url(source, "https://example.test/app.js", &mut ())
        .unwrap_or_else(|error| panic!("{error}\n{source}"))
}

#[test]
fn stack_starts_with_the_error_string_and_lists_frames_innermost_first() {
    let stack = with_url(
        "function inner() { return new Error('boom'); }\nfunction outer() { return inner(); }\nouter().stack",
    )
    .to_js_string();
    let lines: Vec<&str> = stack.lines().collect();
    assert_eq!(lines[0], "Error: boom");
    assert_eq!(lines[1], "    at inner (https://example.test/app.js:1:27)");
    assert_eq!(lines[2], "    at outer (https://example.test/app.js:2:27)");
    assert_eq!(lines[3], "    at https://example.test/app.js:3:1");
    assert_eq!(lines.len(), 4);
}

#[test]
fn stack_is_an_own_non_enumerable_writable_property() {
    assert_eq!(
        text("var e = new TypeError('x'); var d = Object.getOwnPropertyDescriptor(e, 'stack'); [typeof e.stack, d.enumerable, d.writable, d.configurable, Object.keys(e).length].join()"),
        "string,false,true,true,0"
    );
    assert_eq!(
        text("var e = new RangeError('r'); e.stack = 'mine'; e.stack"),
        "mine"
    );
    assert_eq!(text("new Error().stack.split('\\n')[0]"), "Error");
    assert_eq!(
        text("var e = new Error('m'); e.name = 'Late'; e.stack.split('\\n')[0]"),
        "Error: m"
    );
}

#[test]
fn subclasses_and_engine_errors_have_stacks() {
    assert_eq!(
        text("class MyError extends Error {} new MyError('sub').stack.split('\\n')[0]"),
        "Error: sub"
    );
    assert_eq!(
        text("function f() { null.x; } var s; try { f(); } catch (e) { s = e.stack; } s.split('\\n')[0] + '|' + s.split('\\n')[1].trim().startsWith('at f')"),
        "TypeError: cannot read x from null|true"
    );
}

#[test]
fn stack_trace_limit_controls_the_frame_count() {
    assert_eq!(
        text("function r(n) { return n ? r(n - 1) : new Error('d'); } r(20).stack.split('\\n').length"),
        "11"
    );
    assert_eq!(
        text("Error.stackTraceLimit = 3; function r(n) { return n ? r(n - 1) : new Error('d'); } r(20).stack.split('\\n').length"),
        "4"
    );
    assert_eq!(
        text("Error.stackTraceLimit = 0; new Error('z').stack"),
        "Error: z"
    );
    assert_eq!(
        run("Error.stackTraceLimit = undefined; new Error('n').stack === undefined"),
        Value::Bool(true)
    );
    assert_eq!(
        text("var d = Object.getOwnPropertyDescriptor(Error, 'stackTraceLimit'); [d.value, d.writable, d.enumerable, d.configurable].join()"),
        "10,true,true,true"
    );
}

#[test]
fn capture_stack_trace_decorates_any_object_and_can_hide_frames() {
    assert_eq!(
        text("var o = { name: 'Custom', message: 'hi' }; Error.captureStackTrace(o); o.stack.split('\\n')[0]"),
        "Custom: hi"
    );
    assert_eq!(
        text("function Failure(m) { this.message = m; Error.captureStackTrace(this, Failure); } function user() { return new Failure('q'); } var s = user().stack.split('\\n'); s[1].trim().split(' ')[1]"),
        "user"
    );
    assert_eq!(
        text("function Failure(m) { this.message = m; Error.captureStackTrace(this); } function user() { return new Failure('q'); } user().stack.split('\\n')[1].trim().split(' ')[1]"),
        "Failure"
    );
    assert_eq!(
        text("typeof Error.captureStackTrace + ',' + Error.captureStackTrace.length"),
        "function,2"
    );
    assert!(Realm::new()
        .eval("Error.captureStackTrace(1)", &mut ())
        .is_err());
}

#[test]
fn prelude_frames_are_hidden() {
    let stack = text("var s; try { new Uint8Array(2).with(5, 1); } catch (e) { s = e.stack; } s");
    assert!(!stack.contains("gust:prelude"), "{stack}");
    assert!(stack.starts_with("RangeError"), "{stack}");
}
