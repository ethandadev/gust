//! Iterator helpers, `Array.fromAsync` and `Error` causes.

use super::{failure, text};
use gust_js::Realm;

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
fn iterator_global_and_prototype() {
    assert_eq!(text("typeof Iterator"), "function");
    assert_eq!(
        text("Iterator.prototype === Object.getPrototypeOf(Object.getPrototypeOf([][Symbol.iterator]()))"),
        "true"
    );
    assert_eq!(text("Iterator.prototype[Symbol.toStringTag]"), "Iterator");
    assert_eq!(text("Iterator.prototype.constructor === Iterator"), "true");
    assert!(failure("new Iterator()").contains("TypeError"));
    assert!(failure("Iterator()").contains("TypeError"));
    assert_eq!(
        text("class It extends Iterator { next() { return { done: true }; } } new It() instanceof Iterator"),
        "true"
    );
    // Assigning through a derived object defines an own property.
    assert_eq!(
        text("const o = Object.create(Iterator.prototype); o[Symbol.toStringTag] = 'x'; [Object.hasOwn(o, Symbol.toStringTag), Iterator.prototype[Symbol.toStringTag]].join()"),
        "true,Iterator"
    );
    assert!(failure("Iterator.prototype[Symbol.toStringTag] = 'x'").contains("TypeError"));
}

#[test]
fn lazy_helpers() {
    let numbers = "function* nums() { yield 1; yield 2; yield 3; yield 4; yield 5; }";
    let run = |expression: &str| text(&format!("{numbers} {expression}"));
    assert_eq!(run("nums().map(x => x * 2).toArray().join()"), "2,4,6,8,10");
    assert_eq!(run("nums().filter(x => x % 2).toArray().join()"), "1,3,5");
    assert_eq!(run("nums().take(2).toArray().join()"), "1,2");
    assert_eq!(run("nums().drop(3).toArray().join()"), "4,5");
    assert_eq!(
        run("nums().flatMap(x => [x, x]).take(5).toArray().join()"),
        "1,1,2,2,3"
    );
    assert_eq!(run("nums().map((x, i) => i).toArray().join()"), "0,1,2,3,4");
    assert_eq!(run("nums().reduce((a, b) => a + b)"), "15");
    assert_eq!(run("nums().reduce((a, b) => a + b, 10)"), "25");
    assert_eq!(run("nums().some(x => x > 4)"), "true");
    assert_eq!(run("nums().every(x => x > 0)"), "true");
    assert_eq!(run("nums().find(x => x > 2)"), "3");
    assert_eq!(
        run("let sum = 0; nums().forEach(x => { sum += x; }); sum"),
        "15"
    );
    assert_eq!(
        run("Object.prototype.toString.call(nums().map(x => x))"),
        "[object Iterator Helper]"
    );
    // Helpers are lazy.
    assert_eq!(
        run("let calls = 0; const h = nums().map(x => { calls++; return x; }); const before = calls; h.next(); before + ':' + calls"),
        "0:1"
    );
}

#[test]
fn helper_errors_and_closing() {
    assert!(failure("Iterator.prototype.map.call(1, x => x)").contains("TypeError"));
    assert!(failure("[].values().map(1)").contains("TypeError"));
    assert!(failure("[].values().take(-1)").contains("RangeError"));
    assert!(failure("[].values().take(NaN)").contains("RangeError"));
    assert!(failure("[].values().reduce((a, b) => a)").contains("TypeError"));
    // Early exit closes the underlying iterator.
    assert_eq!(
        text("let closed = 0; const it = { next() { return { value: 1, done: false }; }, return() { closed++; return {}; }, __proto__: Iterator.prototype }; it.take(2).toArray(); it.some(x => true); it.find(x => true); closed"),
        "3"
    );
    // A throwing callback closes it too.
    assert_eq!(
        text("let closed = 0; const it = { next() { return { value: 1, done: false }; }, return() { closed++; return {}; }, __proto__: Iterator.prototype }; try { it.map(x => { throw 1; }).next(); } catch (e) {} closed"),
        "1"
    );
    // return() on a helper closes the source; afterwards next() reports completion.
    assert_eq!(
        text("let closed = 0; const it = { next() { return { value: 1, done: false }; }, return() { closed++; return {}; }, __proto__: Iterator.prototype }; const h = it.map(x => x); h.next(); h.return(); [closed, h.next().done].join()"),
        "1,true"
    );
    // A helper cannot be resumed while it is running.
    assert!(
        failure("let h; function* g() { h.next(); yield 1; } h = g().map(x => x); h.next()")
            .contains("TypeError")
    );
}

#[test]
fn iterator_from() {
    assert_eq!(
        text("Iterator.from([1, 2, 3]).map(x => x + 1).toArray().join()"),
        "2,3,4"
    );
    assert_eq!(text("Iterator.from('ab').toArray().join()"), "a,b");
    let own = "const it = [1].values(); Iterator.from(it) === it";
    assert_eq!(text(own), "true");
    assert_eq!(
        text("const wrapped = Iterator.from({ i: 0, next() { return { value: this.i++, done: this.i > 3 }; } }); [wrapped instanceof Iterator, wrapped.toArray().join()].join()"),
        "true,0,1,2"
    );
    assert!(failure("Iterator.from(5)").contains("TypeError"));
}

#[test]
fn array_from_async() {
    assert_eq!(text("typeof Array.fromAsync"), "function");
    assert_eq!(text("Array.fromAsync.length"), "1");
    assert_eq!(
        settled("var result; Array.fromAsync([1, Promise.resolve(2), 3]).then(a => { result = a.join(); });"),
        "1,2,3"
    );
    assert_eq!(
        settled("var result; async function* g() { yield 1; yield 2; } Array.fromAsync(g(), x => x * 10).then(a => { result = a.join(); });"),
        "10,20"
    );
    assert_eq!(
        settled("var result; Array.fromAsync({ length: 2, 0: 'a', 1: Promise.resolve('b') }).then(a => { result = a.join(); });"),
        "a,b"
    );
    assert_eq!(
        settled(
            "var result; Array.fromAsync([1], 5).catch(e => { result = e.constructor.name; });"
        ),
        "TypeError"
    );
    assert_eq!(
        settled("var result; Array.fromAsync(new Set([1, 2])).then(a => { result = Array.isArray(a) + ':' + a.length; });"),
        "true:2"
    );
}

#[test]
fn error_cause() {
    assert_eq!(text("new Error('a', { cause: 1 }).cause"), "1");
    assert_eq!(
        text("Object.getOwnPropertyDescriptor(new Error('a', { cause: 0 }), 'cause').enumerable"),
        "false"
    );
    assert_eq!(text("'cause' in new Error('a')"), "false");
    assert_eq!(text("'cause' in new Error('a', {})"), "false");
    assert_eq!(text("new TypeError('a', { cause: 'x' }).cause"), "x");
    assert_eq!(text("new AggregateError([], 'a', { cause: 7 }).cause"), "7");
}
