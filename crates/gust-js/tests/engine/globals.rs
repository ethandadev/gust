//! The global object: `this`, `globalThis`, declarations and the host-supplied `window`.

use super::{failure, run, text};
use gust_js::{Host, Realm, Value};
use std::collections::HashMap;

#[test]
fn this_and_global_this_are_the_global_object() {
    assert_eq!(run("this === globalThis"), Value::Bool(true));
    assert_eq!(
        run("(function () { return this; })() === globalThis"),
        Value::Bool(true)
    );
    assert_eq!(run("(0, eval)('this') === globalThis"), Value::Bool(true));
    assert_eq!(
        run("var f = new Function('return this'); f() === globalThis"),
        Value::Bool(true)
    );
    assert_eq!(
        run("'use strict'; (function () { return this; })() === undefined"),
        Value::Bool(true)
    );
    assert_eq!(
        run("var w = this; w.Array === Array && w.Object === Object"),
        Value::Bool(true)
    );
}

#[test]
fn declarations_become_global_properties_and_back() {
    assert_eq!(run("var a = 1; globalThis.a"), Value::Number(1.0));
    assert_eq!(
        run("function f() {} typeof globalThis.f"),
        Value::String("function".into())
    );
    assert_eq!(run("globalThis.b = 2; b"), Value::Number(2.0));
    assert_eq!(run("this.c = 3; c"), Value::Number(3.0));
    assert_eq!(run("d = 4; globalThis.d"), Value::Number(4.0));
    assert_eq!(run("var e = 1; globalThis.e = 5; e"), Value::Number(5.0));
    assert_eq!(run("var g = 1; g = 6; this.g"), Value::Number(6.0));
    assert_eq!(run("let l = 1; globalThis.l"), Value::Undefined);
    assert_eq!(run("const k = 1; 'k' in globalThis"), Value::Bool(false));
    assert_eq!(run("class C {} 'C' in globalThis"), Value::Bool(false));
}

#[test]
fn global_properties_have_the_right_attributes() {
    assert_eq!(run("var a = 1; delete globalThis.a"), Value::Bool(false));
    assert_eq!(
        run("globalThis.b = 1; delete globalThis.b && typeof b === 'undefined'"),
        Value::Bool(true)
    );
    assert_eq!(
        run("c = 1; delete c; typeof c"),
        Value::String("undefined".into())
    );
    assert_eq!(
        text("var a = 1; globalThis.b = 2; Object.keys(globalThis).join()"),
        "a,b"
    );
    assert_eq!(
        run("Object.keys(globalThis).indexOf('Array') < 0"),
        Value::Bool(true)
    );
    assert_eq!(
        run("'Array' in globalThis && globalThis.hasOwnProperty('Array')"),
        Value::Bool(true)
    );
    assert_eq!(
        text("var d = Object.getOwnPropertyDescriptor(globalThis, 'Math'); [d.writable, d.enumerable, d.configurable].join()"),
        "true,false,true"
    );
    assert_eq!(
        text("var x; var d = Object.getOwnPropertyDescriptor(globalThis, 'x'); [d.writable, d.enumerable, d.configurable].join()"),
        "true,true,false"
    );
    assert_eq!(
        text("var d = Object.getOwnPropertyDescriptor(globalThis, 'NaN'); [d.writable, d.enumerable, d.configurable].join()"),
        "false,false,false"
    );
}

#[test]
fn global_accessors_are_visible_as_identifiers() {
    assert_eq!(
        run("var n = 0; Object.defineProperty(globalThis, 'cnt', { get() { return ++n; }, configurable: true }); cnt + cnt"),
        Value::Number(3.0)
    );
    assert_eq!(
        run("var log = []; Object.defineProperty(globalThis, 'sink', { set(v) { log.push(v); }, configurable: true }); sink = 7; log[0]"),
        Value::Number(7.0)
    );
    assert_eq!(
        run("typeof hasOwnProperty"),
        Value::String("function".into())
    );
}

#[test]
fn undeclared_assignment_fails_in_strict_code_and_lexical_conflicts_are_errors() {
    assert!(failure("'use strict'; undeclared = 1").contains("ReferenceError"));
    assert_eq!(run("'use strict'; var s = 1; s = 2; s"), Value::Number(2.0));
    assert!(
        failure("var v; let v;").contains("SyntaxError")
            || failure("var v; let v;").contains("has already")
    );
    let mut realm = Realm::new();
    realm.eval("var shared = 1;", &mut ()).unwrap();
    assert!(realm.eval("let shared = 2;", &mut ()).is_err());
    realm.eval("let later = 1;", &mut ()).unwrap();
    assert!(realm.eval("var later;", &mut ()).is_err());
    assert_eq!(
        realm.eval("shared + later", &mut ()).unwrap(),
        Value::Number(2.0)
    );
}

#[test]
fn globals_persist_between_scripts() {
    let mut realm = Realm::new();
    realm
        .eval(
            "var counter = 10; function bump() { return ++counter; }",
            &mut (),
        )
        .unwrap();
    assert_eq!(
        realm.eval("bump() + globalThis.counter", &mut ()).unwrap(),
        Value::Number(22.0)
    );
    assert_eq!(
        realm.eval("this.counter", &mut ()).unwrap(),
        Value::Number(11.0)
    );
}

/// A browser-like host: `window` is its global object; `title` is a property it owns.
#[derive(Default)]
struct Window {
    own: HashMap<String, Value>,
}

const WINDOW: u64 = 7;

impl Host for Window {
    fn is_global_object(&self, object: u64) -> bool {
        object == WINDOW
    }
    fn global_object(&self) -> Option<Value> {
        Some(Value::HostObject(WINDOW))
    }
    fn get_global(&mut self, name: &str) -> Result<Option<Value>, String> {
        Ok(match name {
            "window" | "self" => Some(Value::HostObject(WINDOW)),
            _ => None,
        })
    }
    fn get(&mut self, object: u64, name: &str) -> Result<Value, String> {
        assert_eq!(object, WINDOW);
        Ok(self.own.get(name).cloned().unwrap_or(Value::Undefined))
    }
    fn set(&mut self, object: u64, name: &str, value: Value) -> Result<(), String> {
        assert_eq!(object, WINDOW);
        self.own.insert(name.to_owned(), value);
        Ok(())
    }
    fn has_property(&mut self, object: u64, name: &str) -> Result<bool, String> {
        assert_eq!(object, WINDOW);
        Ok(name == "title" || name == "onload" || self.own.contains_key(name))
    }
}

fn window(source: &str) -> Value {
    let mut host = Window::default();
    match Realm::new().eval(source, &mut host) {
        Ok(value) => value,
        Err(error) => panic!("{error}\n{source}"),
    }
}

#[test]
fn a_host_global_object_is_window_is_this_is_global_this() {
    assert_eq!(window("window === globalThis"), Value::Bool(true));
    assert_eq!(
        window("this === window && self === globalThis"),
        Value::Bool(true)
    );
    assert_eq!(
        window("(function () { return this; })() === window"),
        Value::Bool(true)
    );
    assert_eq!(window("(0, eval)('this') === window"), Value::Bool(true));
    assert_eq!(
        window("var window2 = this; window2 === window"),
        Value::Bool(true)
    );
}

#[test]
fn window_properties_and_global_variables_are_the_same_thing() {
    assert_eq!(window("var a = 1; window.a"), Value::Number(1.0));
    assert_eq!(window("window.b = 2; b"), Value::Number(2.0));
    assert_eq!(
        window("function f() { return 3 } window.f()"),
        Value::Number(3.0)
    );
    assert_eq!(window("globalThis.c = 4; window.c + c"), Value::Number(8.0));
    assert_eq!(window("d = 5; window.d"), Value::Number(5.0));
    assert_eq!(
        window("window.Array === Array && window.Math === Math"),
        Value::Bool(true)
    );
    assert_eq!(
        window("'a' in window || (window.a = 1, 'a' in window)"),
        Value::Bool(true)
    );
    assert_eq!(
        window("var q = 1; window.hasOwnProperty('q')"),
        Value::Bool(true)
    );
    assert_eq!(
        window("window.hasOwnProperty('Array') && !window.hasOwnProperty('zzz')"),
        Value::Bool(true)
    );
    assert_eq!(
        window("window.zzz = 1; delete window.zzz; typeof zzz"),
        Value::String("undefined".into())
    );
}

#[test]
fn names_the_host_owns_still_go_to_the_host() {
    let mut host = Window::default();
    let mut realm = Realm::new();
    realm
        .eval(
            "window.title = 'hi'; window.onload = 1; window.custom = 2;",
            &mut host,
        )
        .unwrap();
    assert_eq!(host.own.get("title"), Some(&Value::String("hi".into())));
    assert_eq!(host.own.get("onload"), Some(&Value::Number(1.0)));
    assert!(!host.own.contains_key("custom"));
    assert_eq!(
        realm.eval("window.custom + custom", &mut host).unwrap(),
        Value::Number(4.0)
    );
    assert_eq!(
        realm.eval("window.title", &mut host).unwrap(),
        Value::String("hi".into())
    );
}

#[test]
fn builtin_function_properties_are_ordinary_and_aliases_stay_identical() {
    assert_eq!(text("Number.parseFloat === parseFloat"), "true");
    assert_eq!(text("Number.parseInt === parseInt"), "true");
    assert_eq!(
        text("[Object.keys.length, Object.defineProperty.length, Map.prototype.set.length, Promise.resolve.length].join()"),
        "1,3,2,1"
    );
    assert_eq!(text("Object.keys.name + Promise.name"), "keysPromise");
    assert_eq!(
        text("delete String.prototype.localeCompare.length; String.prototype.localeCompare.hasOwnProperty('length')"),
        "false"
    );
    assert_eq!(
        text("function f(a, b) {} delete f.length; [f.hasOwnProperty('length'), f.length, f.hasOwnProperty('name')].join()"),
        "false,,true"
    );
}

#[test]
fn dynamic_function_kinds_have_their_own_constructors() {
    assert_eq!(
        text("const A = Object.getPrototypeOf(async function () {}).constructor; A.name + (A !== Function) + (new A('return 1')() instanceof Promise)"),
        "AsyncFunctiontruetrue"
    );
    assert_eq!(
        text("const G = Object.getPrototypeOf(function* () {}).constructor; [...new G('yield 1; yield 2')()].join()"),
        "1,2"
    );
    assert_eq!(text("(function () {}).constructor === Function"), "true");
    assert_eq!(
        text("Array.prototype.map.toString().includes('[native code]') && [].toLocaleString.toString().includes('[native code]')"),
        "true"
    );
}
