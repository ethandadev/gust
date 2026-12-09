//! `Symbol.species` and subclassing of the built-in constructors.

use super::{failure, text};
use gust_js::Realm;

/// Evaluates `source`, drains the microtask queue, then reads the global `result`.
fn settled(source: &str) -> String {
    let mut realm = Realm::new();
    realm
        .eval(source, &mut ())
        .unwrap_or_else(|error| panic!("script failed: {error}\n{source}"));
    let errors = realm.drain_jobs(&mut ());
    assert!(errors.is_empty(), "job errors: {errors:?}");
    realm
        .eval("String(result)", &mut ())
        .expect("read result")
        .to_js_string()
}

#[test]
fn species_getters_exist_and_return_this() {
    for name in [
        "Array",
        "Promise",
        "RegExp",
        "Map",
        "Set",
        "ArrayBuffer",
        "Object.getPrototypeOf(Uint8Array)",
    ] {
        assert_eq!(
            text(&format!("{name}[Symbol.species] === {name}")),
            "true",
            "{name}"
        );
    }
    assert_eq!(
        text("Object.getOwnPropertyDescriptor(Array, Symbol.species).get.name"),
        "get [Symbol.species]"
    );
    assert_eq!(
        text("typeof Object.getOwnPropertyDescriptor(Array, Symbol.species).set"),
        "undefined"
    );
}

#[test]
fn array_methods_use_the_species_constructor() {
    assert_eq!(
        text("class A extends Array {} const a = new A(1, 2, 3); [a.map(x => x) instanceof A, a.filter(x => x) instanceof A, a.slice(1) instanceof A, a.concat([1]) instanceof A, a.splice(0, 1) instanceof A, a.flat() instanceof A, a.flatMap(x => [x]) instanceof A].join()"),
        "true,true,true,true,true,true,true"
    );
    assert_eq!(
        text("class A extends Array { static get [Symbol.species]() { return Array; } } const a = new A(1, 2, 3); [a.map(x => x) instanceof A, Array.isArray(a.map(x => x))].join()"),
        "false,true"
    );
    // A species that is undefined or null falls back to a plain Array.
    assert_eq!(
        text("class A extends Array { static get [Symbol.species]() { return undefined; } } new A(1).map(x => x).constructor === Array"),
        "true"
    );
    // The species constructor receives the length for map and slice, 0 for filter.
    assert_eq!(
        text("const seen = []; class A extends Array { constructor(...args) { super(...args); seen.push(args.join()); } } const a = new A(3); seen.length = 0; a.map(x => x); a.filter(x => true); a.slice(1); seen.join('|')"),
        "3|0|2"
    );
    assert_eq!(
        text("class A extends Array {} const r = new A(3, 4, 5).map(x => x * 2); [r.length, r[0], r[2]].join()"),
        "3,6,10"
    );
    assert!(
        failure("const a = [1]; a.constructor = { [Symbol.species]: 1 }; a.map(x => x)")
            .contains("TypeError")
    );
    // Plain arrays keep their behaviour, holes included.
    assert_eq!(text("[1, , 3].slice(0).hasOwnProperty(1)"), "false");
    assert_eq!(text("[1, 2, 3].map(x => x + 1).join()"), "2,3,4");
}

#[test]
fn promise_subclassing_and_species() {
    assert_eq!(
        text("class P extends Promise {} const p = P.resolve(1); [p instanceof P, p.then(() => 1) instanceof P, p.catch(() => 1) instanceof P, p.finally(() => 1) instanceof P].join()"),
        "true,true,true,true"
    );
    assert_eq!(
        text("class P extends Promise {} [Promise.all.call(P, []) instanceof P, Promise.race.call(P, []) instanceof P, P.reject(1).catch(() => {}) instanceof P, P.allSettled([]) instanceof P, P.any([1]) instanceof P].join()"),
        "true,true,true,true,true"
    );
    assert_eq!(
        text("class P extends Promise { constructor(f) { super(f); this.tag = 'x'; } } const p = new P(r => r(1)); [p.tag, p.then(() => 1).tag].join()"),
        "x,x"
    );
    // Promise.prototype.then honours a species override on the constructor.
    assert_eq!(
        text("class P extends Promise { static get [Symbol.species]() { return Promise; } } const p = P.resolve(1); [p instanceof P, p.then(() => 1) instanceof P, p.then(() => 1) instanceof Promise].join()"),
        "true,false,true"
    );
    assert!(failure("Promise.resolve.call(1, 1)").contains("TypeError"));
    assert!(failure("Promise.resolve.call(function () {}, 1)").contains("TypeError"));
    assert_eq!(
        settled("var result; class P extends Promise {} P.resolve(2).then(v => v * 21).then(v => { result = v; });"),
        "42"
    );
    assert_eq!(
        settled("var result; class P extends Promise {} P.reject(new Error('no')).catch(e => e.message).then(v => { result = v; });"),
        "no"
    );
    assert_eq!(
        settled("var result; class P extends Promise {} P.resolve(7).finally(() => 1).then(v => { result = v; });"),
        "7"
    );
    assert_eq!(
        settled("var result; class P extends Promise {} Promise.all.call(P, [1, P.resolve(2)]).then(v => { result = v.join(); });"),
        "1,2"
    );
    // A custom thenable capability: the executor protocol is honoured.
    assert_eq!(
        settled("var result; function Fake(executor) { executor(v => { result = 'resolved:' + v; }, () => {}); } Fake.resolve = Promise.resolve; Promise.resolve.call(Fake, 5);"),
        "resolved:5"
    );
    assert!(
        failure("function Bad(executor) {} Promise.resolve.call(Bad, 1)").contains("TypeError")
    );
}

#[test]
fn other_builtins_subclass_cleanly() {
    assert_eq!(
        text("class D extends Date { foo() { return this.getTime(); } } const d = new D(5); [d.foo(), d instanceof D].join()"),
        "5,true"
    );
    assert_eq!(
        text("class M extends Map {} class S extends Set {} const m = new M([[1, 2]]); [m.get(1), new S([1]).has(1), m instanceof M].join()"),
        "2,true,true"
    );
    assert_eq!(
        text("class E extends Error { constructor(m) { super(m); this.name = 'E'; } } const e = new E('hi'); [e.message, e instanceof Error, String(e)].join()"),
        "hi,true,E: hi"
    );
    assert_eq!(
        text("class B extends ArrayBuffer {} const b = new B(8); [b.byteLength, b.slice(0) instanceof B].join()"),
        "8,true"
    );
    assert_eq!(
        text("class U extends Uint8Array {} const u = new U(2); [u.map(x => x) instanceof U, u.subarray(0) instanceof U, u.slice() instanceof U].join()"),
        "true,true,true"
    );
    assert_eq!(
        text("class R extends RegExp {} const r = new R('a', 'g'); [r.test('a'), r instanceof R].join()"),
        "true,true"
    );
    assert_eq!(
        text("function F() {} F.prototype = Object.create(Date.prototype); const d = Reflect.construct(Date, [1], F); [Object.getPrototypeOf(d) === F.prototype, d.getTime()].join()"),
        "true,1"
    );
}
