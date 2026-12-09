//! Hostile-input limits: big sources, deep nesting and stack safety.

use super::{failure, run, text};
use gust_js::{Realm, Value};

#[test]
fn deeply_nested_but_reasonable_code_parses_and_runs() {
    let parens = format!("{}41 + 1{}", "(".repeat(400), ")".repeat(400));
    assert_eq!(run(&parens), Value::Number(42.0));
    let arrays = format!("{}7{}", "[".repeat(300), "]".repeat(300));
    assert_eq!(
        run(&format!(
            "var a = {arrays}; var n = 0; while (Array.isArray(a)) {{ a = a[0]; n++ }} n + a"
        )),
        Value::Number(307.0)
    );
    let blocks = format!("var x = 0; {}x = 5;{} x", "{".repeat(300), "}".repeat(300));
    assert_eq!(run(&blocks), Value::Number(5.0));
    let calls = format!(
        "var f = function (x) {{ return x + 1 }}; {}0{}",
        "f(".repeat(300),
        ")".repeat(300)
    );
    assert_eq!(run(&calls), Value::Number(300.0));
}

#[test]
fn long_binary_and_member_chains_are_fine() {
    let sum = format!("0{}", "+1".repeat(2000));
    assert_eq!(run(&sum), Value::Number(2000.0));
    let concat = format!("'a'{}", "+'b'".repeat(1500));
    assert_eq!(text(&concat).len(), 1501);
    let chain = format!("var o = {{}}; o.x = o; o{}.x === o", ".x".repeat(1000));
    assert_eq!(run(&chain), Value::Bool(true));
}

#[test]
fn hostile_nesting_fails_cleanly_on_any_stack() {
    for opener in [
        "(",
        "[",
        "{",
        "function f(){",
        "a?",
        "!",
        "-",
        "new ",
        "`${",
        "x=>",
    ] {
        let source = opener.repeat(100_000);
        let error = failure(&source);
        assert!(!error.is_empty(), "{opener}");
    }
    let source = "(".repeat(200_000);
    assert!(Realm::new().eval(&source, &mut ()).is_err());
}

#[test]
fn nesting_is_accepted_up_to_the_limit_and_rejected_beyond_it() {
    let at = |n: usize| format!("{}0{}", "(".repeat(n), ")".repeat(n));
    assert!(Realm::new().eval(&at(480), &mut ()).is_ok());
    let error = failure(&at(600));
    assert!(error.contains("nesting"), "{error}");
}

#[test]
fn runs_on_a_small_thread_stack_without_overflowing() {
    // Secondary threads on macOS get 512 KiB; the engine brings its own large stack.
    let handle = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let nested = format!("{}1{}", "(".repeat(450), ")".repeat(450));
            let value = Realm::new().eval(&nested, &mut ()).unwrap().to_js_string();
            let deep = Realm::new()
                .eval("function f(n){return n?1+f(n-1):0} f(300)", &mut ())
                .unwrap()
                .to_js_string();
            (value, deep)
        })
        .unwrap();
    let (value, deep) = handle.join().unwrap();
    assert_eq!(value, "1");
    assert_eq!(deep, "300");
}

#[test]
fn large_sources_parse() {
    // About 5 MiB of statements (above the old 4 MiB cap) and far more than 131,072 tokens.
    let statement = "var v = a ? 1 : 2, w = [1, 2, 3].length;\n";
    let source = format!(
        "var a = 1;\n{}v + w",
        statement.repeat(5 * 1024 * 1024 / statement.len())
    );
    assert!(source.len() > 4 * 1024 * 1024);
    assert_eq!(run(&source), Value::Number(4.0));
}

#[test]
fn source_over_the_cap_is_refused() {
    let source = " ".repeat(16 * 1024 * 1024 + 1);
    let error = failure(&source);
    assert!(error.contains("source size"), "{error}");
}

#[test]
fn maps_and_sets_with_many_entries_stay_fast_and_correct() {
    // Lookups are hashed: 60k insertions would take minutes with a linear scan.
    let source = "
        var m = new Map(), s = new Set();
        for (var i = 0; i < 30000; i++) { m.set('k' + i, i); s.add(i); s.add(i); }
        var ok = m.size === 30000 && s.size === 30000 && m.get('k29999') === 29999;
        m.delete('k5'); s.delete(5);
        ok = ok && !m.has('k5') && !s.has(5) && m.size === 29999 && s.size === 29999;
        m.set('k5', 'again'); s.add(5); s.add(NaN); s.add(NaN); s.add(-0);
        var o = {}, o2 = {}; m.set(o, 1); m.set(o2, 2);
        ok = ok && m.get('k5') === 'again' && s.has(NaN) && s.has(0) && s.size === 30001
            && m.get(o) === 1 && m.get(o2) === 2 && m.get({}) === undefined;
        m.clear(); s.clear();
        m.set(1n, 'a'); for (var i = 0; i < 30; i++) m.set(i + 0.5, i);
        ok && m.size === 0 + 31 && m.get(1n) === 'a' && m.get(2n) === undefined && !s.has(1)
    ";
    assert_eq!(text(source), "true");
}
