use super::{Host, Realm, Value};

fn evaluate(source: &str) -> Value {
    Realm::new().eval(source, &mut ()).expect("execute script")
}

#[test]
fn in_checks_existence_not_value_and_preserves_for_syntax() {
    assert_eq!(evaluate("let o = {a: undefined}; let a = [, 2]; let n = 0; (n++, 'a') in o && n === 1 && !('b' in o) && !(0 in a) && 1 in a && 'length' in a && 'push' in a"), Value::Bool(true));
    assert_eq!(evaluate("let o = {x: 1}; let n = 0; for (let k in o) n++; for (let x = ('x' in o); x; x = false) n++; n"), Value::Number(2.0));
    assert!(Realm::new().eval("'x' in null", &mut ()).is_err());
    struct TestHost;
    impl Host for TestHost {
        fn get_global(&mut self, name: &str) -> Result<Option<Value>, String> {
            Ok((name == "host").then_some(Value::HostObject(1)))
        }
        fn has_property(&mut self, _: u64, name: &str) -> Result<bool, String> {
            Ok(name == "exists")
        }
    }
    assert_eq!(
        Realm::new()
            .eval("'exists' in host && !('missing' in host)", &mut TestHost)
            .unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn delete_removes_own_properties_and_preserves_array_length() {
    assert_eq!(evaluate("let o = {a: 1, b: 2}; let n = 0; let a = [1, 2]; let result = delete o[(n++, 'a')]; o.a = 3; let keys = ''; for (let k in o) keys += k; result && n === 1 && keys === 'ba' && delete a[0] && a.length === 2 && a[0] === undefined && !(delete a.length)"), Value::Bool(true));
    assert_eq!(evaluate("let x = 1; let n = 0; !(delete x) && delete absent && delete (n++) && n === 1 && !(delete 'abc'[0]) && delete 'abc'[4]"), Value::Bool(true));
    assert!(Realm::new().eval("delete null.x", &mut ()).is_err());
}

#[test]
fn labelled_control_flows_through_nested_statements() {
    assert_eq!(evaluate("let n = 0; outer: inner: for (let i = 0; i < 3; i++) { for (let j = 0; j < 3; j++) { if (j === 1) continue outer; n++; } } n === 3"), Value::Bool(true));
    assert_eq!(evaluate("let n = 0; exit: { for (let x of [1, 2]) { switch(x) { case 2: break exit; } n += x; } n = 99; } n === 1"), Value::Bool(true));
    assert_eq!(
        evaluate("let n = 0; a: b: while (n < 4) { n++; if (n < 3) continue a; break b; } n"),
        Value::Number(3.0)
    );
    for source in [
        "break missing;",
        "a: { continue a; }",
        "a: a: while (true) break;",
        "a: while (true) { function f() { break a; } }",
        "a: { break\na; }",
    ] {
        assert!(Realm::new().eval(source, &mut ()).is_err(), "{source}");
    }
}

#[test]
fn for_in_enumerates_supported_own_keys_in_order() {
    assert_eq!(evaluate("let o = {z: 1, 10: 1, 2: 1, a: 1}; let s = ''; let fs = []; for (let k in o) { s += k + ','; fs.push(() => k); } s === '2,10,z,a,' && fs[0]() === '2' && fs[3]() === 'a'"), Value::Bool(true));
    assert_eq!(evaluate("let s = ''; let a = [, 5]; a.x = 3; for (var k in a) s += k; for (let n in null) s += 'bad'; for (let n in '🌏') s += n; s === '1x01' && k === 'x'"), Value::Bool(true));
    assert_eq!(
        evaluate("let o = {}; for (o.k in {a: 1, b: 2}) { if (o.k === 'a') continue; break; } o.k"),
        Value::String("b".into())
    );
}

#[test]
fn switch_matches_falls_through_and_respects_scope() {
    assert_eq!(evaluate("let s = ''; switch (2) { case 1: s += 'a'; break; default: s += 'd'; case 2: s += 'b'; case 3: s += 'c'; break; } s === 'bc'"), Value::Bool(true));
    assert_eq!(evaluate("let s = ''; let i = 0; switch (4) { case ++i: s += 'a'; default: s += 'd'; case ++i: s += 'b'; } s === 'db' && i === 2"), Value::Bool(true));
    assert_eq!(evaluate("let x = 0; for (let i = 0; i < 3; i++) { switch(i) { case 1: continue; default: x++; break; } x += 10; } x === 22"), Value::Bool(true));
    assert_eq!(
        evaluate("switch (1) { case 1: let x = 4; case 2: x += 1; x; break; }"),
        Value::Number(5.0)
    );
    for source in [
        "switch (1) { default: break; default: break; }",
        "switch (1) { case 1: continue; }",
        "switch (1) { case 1: let x; case 2: let x; }",
        "switch (2) { case 1: let x = 1; case 2: x; }",
    ] {
        assert!(Realm::new().eval(source, &mut ()).is_err(), "{source}");
    }
}

#[test]
fn void_evaluates_operand_and_returns_undefined() {
    assert_eq!(
        evaluate("let x = 0; (void ++x) === undefined && x === 1 && (void 0 + 2) !== (void 0)"),
        Value::Bool(true)
    );
}

#[test]
fn for_of_iterates_and_scopes_bindings() {
    assert_eq!(evaluate("let fs = []; for (const x of [1, 2, 3]) { fs.push(() => x); } fs[0]() === 1 && fs[1]() === 2 && fs[2]() === 3"), Value::Bool(true));
    assert_eq!(evaluate("let a = [1, 2]; let total = 0; for (let x of a) { total += x; if (x === 1) a.push(3); if (x === 2) continue; if (x === 3) break; } total"), Value::Number(6.0));
    assert_eq!(evaluate("let s = ''; for (var x of '🌏a') s += x; let o = {}; for (o.x of [3, 4]) {} s === '🌏a' && x === 'a' && o.x === 4"), Value::Bool(true));
    for source in [
        "for (const x of x) {}",
        "for (let x of [1]) { var x; }",
        "for (1 of [1]) {}",
        "for (let x = 1 of [1]) {}",
        "for (let x of null) {}",
    ] {
        assert!(Realm::new().eval(source, &mut ()).is_err(), "{source}");
    }
}

#[test]
fn template_literals_evaluate_substitutions_and_escapes() {
    assert_eq!(
        evaluate(
            r#"let n = 0; let s = `a${++n}${{x: `b${n}`}.x}\n\x43\u0044\`\${z}`; s === 'a1b1\nCD`${z}' && n === 1"#
        ),
        Value::Bool(true)
    );
    assert_eq!(evaluate("`a\r\nb`"), Value::String("a\nb".into()));
    assert_eq!(
        evaluate("`${(1, 2)}:${false}:${null}`"),
        Value::String("2:false:null".into())
    );
    for source in ["`abc", "`${1", "`${}`", r"`\8`", "`x${1}y"] {
        assert!(Realm::new().eval(source, &mut ()).is_err(), "{source}");
    }
}

#[test]
fn bitwise_operators_convert_and_obey_precedence() {
    assert_eq!(evaluate("(4098 & 4096) === 4096 && (1 | 2 ^ 3 & 1) === 3 && (8 >> 1 + 1) === 2 && (1 << 2 + 1) === 8 && (2 < 3 & 1) === 1"), Value::Bool(true));
    assert_eq!(evaluate("(~0) === -1 && (-1 >>> 0) === 4294967295 && (-8 >> 34) === -2 && (1 << -1) === -2147483648 && (4294967297 | 0) === 1 && (Infinity | 0) === 0 && (NaN | 0) === 0"), Value::Bool(true));
    assert_eq!(
        evaluate("let a = 3; a <<= 2; a |= 1; a &= 15; a ^= 3; a >>= 1; a >>>= 1; a"),
        Value::Number(3.0)
    );
}

#[test]
fn regex_literals_and_division_are_distinct() {
    assert_eq!(
        evaluate(r#"let r = /\/+/g; r.source === '\\/+' && r.flags === 'g' && 24 / 3 / 2 === 4"#),
        Value::Bool(true)
    );
    assert_eq!(
        evaluate(r#"let r = /[a/b\]]+/mi; r.flags === 'im' && r !== /[a/b\]]+/mi"#),
        Value::Bool(true)
    );
    assert_eq!(
        evaluate("let n = 0; if (true) /x/.source; n = 8 / 2; n"),
        Value::Number(4.0)
    );
    for source in ["/abc", "/abc/gg", "/abc/z", "/abc/uv", "/abc\n/"] {
        assert!(Realm::new().eval(source, &mut ()).is_err(), "{source}");
    }
}

#[test]
fn nullish_coalescing_short_circuits_and_requires_grouping() {
    assert_eq!(evaluate("let n = 0; let f = () => { n++; return 9; }; (null ?? f()) === 9 && (undefined ?? 3) === 3 && (0 ?? f()) === 0 && (false ?? f()) === false && ('' ?? f()) === '' && n === 1"), Value::Bool(true));
    assert_eq!(evaluate("(null ?? false) || 4"), Value::Number(4.0));
    assert_eq!(evaluate("null ?? (false || 4)"), Value::Number(4.0));
    assert_eq!(evaluate("null ?? undefined ?? 7"), Value::Number(7.0));
    for source in [
        "null ?? false || 4",
        "false && null ?? 4",
        "null ?? false && 4",
        "false || null ?? 4",
    ] {
        assert!(Realm::new().eval(source, &mut ()).is_err(), "{source}");
    }
}

#[test]
fn logical_assignment_short_circuits_and_reuses_its_reference() {
    assert_eq!(
        evaluate("const zero = 0; const one = 1; (zero &&= absent) === 0 && (one ||= absent) === 1 && (zero ??= absent) === 0"),
        Value::Bool(true)
    );
    assert_eq!(
        evaluate(
            "let reads = 0; let writes = 0; let keys = 0; let value = null;
             let object = {};
             Object.defineProperty(object, 'x', {
                 get: function () { reads++; return value; },
                 set: function (next) { writes++; value = next; }
             });
             let key = () => { keys++; return 'x'; };
             let first = (object[key()] ??= 3);
             let second = (object[key()] &&= false);
             let third = (object[key()] ||= 7);
             let fourth = (object[key()] ||= absent);
             first === 3 && second === false && third === 7 && fourth === 7 &&
                 value === 7 && reads === 4 && writes === 3 && keys === 4"
        ),
        Value::Bool(true)
    );
    assert_eq!(
        evaluate("let first = null; let second = 0; first ??= second ||= 5; first + second"),
        Value::Number(10.0)
    );
}

#[test]
fn evaluates_primitives_conditions_and_updates() {
    assert_eq!(
        evaluate(
            "let rate = 2; rate *= 3; let before = rate++;              if (before == '6' && rate === 7) { rate + .5; } else { 0; }"
        ),
        Value::Number(7.5)
    );
    assert_eq!(
        evaluate("'Ready ' + (2 + 3) + ' 🚀'"),
        Value::String("Ready 5 🚀".into())
    );
    assert_eq!(
        evaluate(r#"'\uD83D\uDE80'.length === 2 && 0x3f + 0b1 === 64"#),
        Value::Bool(true)
    );
    assert_eq!(
        evaluate("false && absent; null == undefined ? typeof absent : absent"),
        Value::String("undefined".into())
    );
}

#[test]
fn compares_strings_by_utf16_and_handles_nan_relations() {
    assert_eq!(
        evaluate("'🌏' < '' && !('🌏' > '') && !(0 / 0 <= 1) && (0 / 0 !== 0 / 0)"),
        Value::Bool(true)
    );
}

#[test]
fn evaluates_arrays_objects_and_identity() {
    assert_eq!(
        evaluate(
            "let items = [4,,]; let copy = items; copy[1] = 8;              let object = { items, 'key': 3 };              items.push(object.key); items.length = 2;              object.items === items && items[2] === undefined && items.length === 2              && items[0] + items[1] === 12 && items !== [4, 8]"
        ),
        Value::Bool(true)
    );
}

#[test]
fn spreads_arrays_strings_and_host_iterables_in_order() {
    let mut host = Document::default();
    let result = Realm::new()
        .eval(
            "let seen = ''; function mark(s) { seen += s; return s; } \
         let list = [mark('a'), ...[mark('b'), ,], ...document.nodes, ...'🌏Z', mark('c'), ,]; \
         seen === 'abc' && list.length === 9 && list[2] === undefined && \
         list[3] === document.getElementById('status') && list[4] === 7 && \
         list[5] === '🌏' && list[6] === 'Z' && list[7] === 'c' && list[8] === undefined",
            &mut host,
        )
        .unwrap();
    assert_eq!(result, Value::Bool(true));
    assert_eq!(host.iterations, 1);
    let error = Realm::new().eval("[...document]", &mut host).unwrap_err();
    assert!(error.to_string().contains("not iterable"));
}

#[test]
fn array_callbacks_handle_sparse_arrays_mutations_and_short_circuiting() {
    assert_eq!(
        evaluate(
            "let input = [1, , 3, 4]; let context = { target: 3 }; let seen = ''; \
             let some = input.some(function(value, i, array) { \
                 seen += i; if (array !== input) return false; return value === this.target; \
             }, context); \
             let found = input.find((value, i) => { seen += i; return i === 1; }); \
             let changed = input.find((value, i) => { if (i === 0) input[0] = 9; return i === 0; }); \
             let mapped = input.map((value, i) => value + i); \
             let visited = ''; let returned = mapped.forEach((value, i) => visited += i); \
             some === true && seen === '0201' && found === undefined && changed === 1 && \
             ![].some(() => true) && [].find(() => true) === undefined && mapped.length === 4 && \
             mapped[0] === 9 && mapped[2] === 5 && visited === '023' && returned === undefined"
        ),
        Value::Bool(true)
    );
    assert_eq!(
        evaluate(
            "let input = [0, 1, 2]; let visited = ''; \
             input.some((value, index) => { if (index === 0) { input.length = 1; input[3] = 3; } \
             visited += index; return false; }); visited"
        ),
        Value::String("0".into())
    );
    let error = Realm::new().eval("[].some(1)", &mut ()).unwrap_err();
    assert!(error.to_string().contains("not callable"));
}

#[test]
fn splits_strings_with_separator_and_uint32_limit() {
    assert_eq!(
        evaluate(
            "let words = 'en-US'.split('-'); let empty = 'a,,'.split(','); \
             let letters = '你好'.split('', 1); \
             words.length === 2 && words[0] === 'en' && words[1] === 'US' && \
             empty.length === 3 && empty[1] === '' && empty[2] === '' && \
             letters.length === 1 && letters[0] === '你' && \
             'abc'.split()[0] === 'abc' && 'abc'.split(undefined, 1)[0] === 'abc' && \
             ''.split('').length === 0 && ''.split('-')[0] === '' && \
             'a-b-c'.split('-', -1).length === 3 && 'a-b-c'.split('-', 4294967297).length === 1 && \
             'a-b-c'.split('-', 0).length === 0 && 'a-b-c'.split('-', Infinity).length === 0"
        ),
        Value::Bool(true)
    );
}

#[test]
fn persists_realm_and_retains_closures() {
    let mut realm = Realm::new();
    assert_eq!(
        realm.eval(
            "let after = makeCounter(4);              function makeCounter(initial) { let count = initial; return () => ++count; }              let before = after(); before",
            &mut (),
        ).unwrap(),
        Value::Number(5.0)
    );
    assert_eq!(realm.eval("after()", &mut ()).unwrap(), Value::Number(6.0));
    let callback = realm.eval("after", &mut ()).unwrap();
    assert_eq!(
        realm
            .call(callback, Value::Undefined, &[], &mut ())
            .unwrap(),
        Value::Number(7.0)
    );
}

#[test]
fn handles_lexical_scope_and_this() {
    assert_eq!(
        evaluate(
            "let outside = 3;              let o = { outside: 8, make: function() { return () => this.outside; } };              let yes = o.make(); { let outside = 2; var result = yes() + outside; }              result + outside"
        ),
        Value::Number(13.0)
    );
    assert_eq!(
        evaluate("function f() { return\n42; } f()"),
        Value::Undefined
    );
}

#[test]
fn evaluates_loops_and_early_returns() {
    assert_eq!(
        evaluate(
            "function sum() { let i = 0, total = 0;              while (i < 10) { ++i; if (i === 2) continue; if (i === 5) break; total += i; }              return total; } sum()"
        ),
        Value::Number(8.0)
    );
}

#[test]
fn counted_loops_evaluate_clauses_left_to_right() {
    assert_eq!(
        evaluate(
            "let updates = 0; let value = skipped; for (var skipped; false;) {} \
             for (var i = 0, j = 5; i < 4; i++, j--, updates++) { \
                 if (i === 1) continue; if (i === 3) break; } \
             let successes = 0; for (; successes < 2;) successes++; \
             for (;;) { ++successes; break; } \
             value === undefined && updates === 3 && i === 3 && j === 2 && successes === 3"
        ),
        Value::Bool(true)
    );
    assert_eq!(
        evaluate("function sample() { for (const result = 9;;) return result; } sample()"),
        Value::Number(9.0)
    );
}

#[test]
fn counted_loops_capture_a_distinct_let_environment() {
    assert_eq!(
        evaluate(
            "let callbacks = [], updates = []; let i = 99; \
             for (let i = 0, original = () => i; i < 3; updates.push(() => i), i++) { \
                 callbacks.push([() => i, original]); } \
             i === 99 && callbacks[0][0]() === 0 && callbacks[1][0]() === 1 && \
             callbacks[2][0]() === 2 && callbacks[2][1]() === 0 && \
             updates[0]() === 1 && updates[1]() === 2 && updates[2]() === 3"
        ),
        Value::Bool(true)
    );
    assert_eq!(
        evaluate("let callbacks = []; for (var j = 0; j < 2; j++) callbacks.push(() => j); callbacks[0]() === 2 && callbacks[1]() === 2"),
        Value::Bool(true)
    );
    assert_eq!(
        evaluate("let callbacks = []; for (let i = 0; i < 3; i++) { let base = 10; callbacks.push(() => base + i); } callbacks[0]() === 10 && callbacks[2]() === 12"),
        Value::Bool(true)
    );
}

#[test]
fn does_not_accumulate_scopes_in_uncaptured_loop_iterations() {
    let mut realm = Realm::new();
    for _ in 0..4 {
        assert_eq!(
            realm
                .eval("for (let i = 0; i < 5000; i++) i;", &mut ())
                .unwrap(),
            Value::Number(4999.0)
        );
    }
}

#[test]
fn do_while_checks_after_the_first_iteration() {
    assert_eq!(
        evaluate(
            "let n = 0, checks = 0; \
             do { ++n; if (n === 1) continue; if (n === 3) break; } while (++checks < 8) \
             do { n++; } while (false); n === 4 && checks === 2"
        ),
        Value::Bool(true)
    );
    assert_eq!(
        evaluate("do { 5; break; } while (false)"),
        Value::Number(5.0)
    );
}

#[test]
fn rejects_invalid_loop_bindings_before_evaluation() {
    let mut realm = Realm::new();
    realm.eval("let changed = false", &mut ()).unwrap();
    for source in [
        "changed = true; for (let i = 0, i = 1;;) break;",
        "changed = true; for (let i = 0;;) { if (false) var i; break; }",
        "changed = true; for (const i;;) break;",
        "changed = true; for (;;) continue missing;",
    ] {
        let error = realm.eval(source, &mut ()).unwrap_err();
        assert!(
            error.to_string().starts_with("SyntaxError"),
            "{source}: {error}"
        );
        assert_eq!(realm.eval("changed", &mut ()).unwrap(), Value::Bool(false));
    }
    let error = realm
        .eval("let i = 3; for (let i = i;;) break;", &mut ())
        .unwrap_err();
    assert!(error.to_string().starts_with("ReferenceError"));
}

#[derive(Default)]
struct Document {
    text: String,
    callback: Option<Value>,
    iterations: usize,
}

impl Host for Document {
    fn get_global(&mut self, name: &str) -> Result<Option<Value>, String> {
        Ok((name == "document").then_some(Value::HostObject(1)))
    }

    fn get(&mut self, object: u64, name: &str) -> Result<Value, String> {
        Ok(match (object, name) {
            (1, "getElementById") => Value::HostFunction(8),
            (1, "nodes") => Value::HostObject(3),
            (2, "textContent") => Value::String(self.text.clone()),
            (2, "listen") => Value::HostFunction(9),
            _ => Value::Undefined,
        })
    }

    fn set(&mut self, object: u64, name: &str, value: Value) -> Result<(), String> {
        if (object, name) != (2, "textContent") {
            return Err("unknown property".into());
        }
        self.text = value.to_js_string();
        Ok(())
    }

    fn call(&mut self, function: u64, receiver: Value, args: &[Value]) -> Result<Value, String> {
        match (function, receiver, args) {
            (8, Value::HostObject(1), [Value::String(name)]) if name == "status" => {
                Ok(Value::HostObject(2))
            }
            (9, Value::HostObject(2), [callback]) => {
                self.callback = Some(callback.clone());
                Ok(Value::Undefined)
            }
            _ => Err("unexpected method call or receiver".into()),
        }
    }

    fn iterable(&mut self, object: u64) -> Result<Option<Vec<Value>>, String> {
        if object != 3 {
            return Ok(None);
        }
        self.iterations += 1;
        Ok(Some(vec![Value::HostObject(2), Value::Number(7.0)]))
    }
}

#[test]
fn calls_host_methods_and_dispatches_stored_callback() {
    let mut host = Document::default();
    let mut realm = Realm::new();
    let result = realm.eval(
        "let status = document.getElementById('status');          status.textContent = 'Ready ' + (2+3);          status.listen(function(message) { this.textContent += message; });          status === document.getElementById('status');",
        &mut host,
    ).unwrap();
    assert_eq!(result, Value::Bool(true));
    assert_eq!(host.text, "Ready 5");
    let callback = host.callback.take().unwrap();
    realm
        .call(
            callback,
            Value::HostObject(2),
            &[Value::String("!".into())],
            &mut host,
        )
        .unwrap();
    assert_eq!(host.text, "Ready 5!");
}

#[test]
fn reports_errors_and_bounds_work() {
    let mut realm = Realm::new();
    for (source, message) in [
        ("let x = ;", "SyntaxError"),
        ("let class = 1", "SyntaxError"),
        ("return 1", "SyntaxError"),
        ("{ let x = x; }", "ReferenceError"),
        ("const x = 1; x = 2", "TypeError"),
        ("let y; let y;", "SyntaxError"),
        ("null.field", "TypeError"),
        ("[].length = -1", "RangeError"),
        ("while (true);", "execution steps"),
        ("for (;;);", "execution steps"),
        (
            "function recur() { return recur(); } recur()",
            "RangeError: Maximum call stack",
        ),
    ] {
        let error = realm.eval(source, &mut ()).unwrap_err();
        assert!(error.to_string().contains(message), "{source}: {error}");
    }

    let nested = format!("{}0{}", "(".repeat(2048), ")".repeat(2048));
    assert!(realm
        .eval(&nested, &mut ())
        .unwrap_err()
        .to_string()
        .contains("nesting"));
    assert!(realm
        .eval(&"1+".repeat(super::MAX_EXPRESSION_HEIGHT + 1), &mut ())
        .unwrap_err()
        .to_string()
        .contains("expression depth"));
    assert!(realm
        .eval(&" ".repeat(super::MAX_SOURCE_BYTES + 1), &mut ())
        .unwrap_err()
        .to_string()
        .contains("source size"));

    let blocks = format!(
        "function deep() {{ {}return deep();{} }} deep()",
        "{".repeat(24),
        "}".repeat(24)
    );
    assert!(realm
        .eval(&blocks, &mut ())
        .unwrap_err()
        .to_string()
        .contains("Maximum call stack"));
}

#[test]
fn rejects_an_object_from_another_realm() {
    let mut realm = Realm::new();
    let callback = realm.eval("() => 1", &mut ()).unwrap();
    let error = Realm::new()
        .call(callback, Value::Undefined, &[], &mut ())
        .unwrap_err();
    assert!(error.to_string().contains("different realm"));
}

#[test]
fn handles_throw_catch_and_finally_completions() {
    assert_eq!(evaluate("let x = {}; let got; try { throw x; } catch (e) { got = e; } finally { x.done = true; } got === x && got.done"), Value::Bool(true));
    assert_eq!(
        evaluate("function f() { try { return 1; } finally { return 2; } } f()"),
        Value::Number(2.0)
    );
    assert_eq!(evaluate("let n = 0; for (let i = 0; i < 3; i++) { try { if (i < 2) continue; break; } finally { n++; } } n"), Value::Number(3.0));
    assert_eq!(
        evaluate("let result; try { missing(); } catch (e) { result = e.name; } result"),
        Value::String("ReferenceError".into())
    );
    assert_eq!(
        evaluate("let e = 9; try { throw 1; } catch (e) { let f = () => e; e = f() + 1; } e"),
        Value::Number(9.0)
    );
    assert_eq!(evaluate("function f() { try { throw 5; } finally { let x = 1; } } try { f(); } catch (e) { e; }"), Value::Number(5.0));
    assert_eq!(
        evaluate("try { throw 1; } catch { 7; }"),
        Value::Number(7.0)
    );
    assert_eq!(
        evaluate("try { throw 1; } catch (e) { var caught = e; } caught"),
        Value::Number(1.0)
    );
}

#[test]
fn rejects_invalid_exception_syntax_and_preserves_limits() {
    for source in ["throw\n1", "try {}", "try {} catch () {}", "try 1 catch {}"] {
        assert!(Realm::new().eval(source, &mut ()).is_err(), "{source}");
    }
    let error = Realm::new()
        .eval("try { while (true) {} } catch (e) { 42; }", &mut ())
        .unwrap_err();
    assert!(error.to_string().contains("resource limit"));
    let error = Realm::new().eval("throw 'bad'", &mut ()).unwrap_err();
    assert_eq!(error.to_string(), "Uncaught bad");
}

#[test]
fn array_filter_every_reduce_and_includes_follow_sparse_semantics() {
    assert_eq!(evaluate("let a = [1, , 3, 4]; let visited = ''; let selected = a.filter((v, i) => { visited += i; return v > 1; }); \
        let total = a.reduce((sum, v, i) => sum + v + i, 0); \
        visited === '023' && selected.length === 2 && selected[0] === 3 && selected[1] === 4 && \
        total === 13 && a.reduce((x, y) => x + y) === 8 && a.every(v => v > 0) && \
        !a.every(v => v < 4) && [].every(() => false) && a.includes(undefined) && \
        [NaN].includes(NaN) && a.includes(3, -2) && !a.includes(1, 1)"), Value::Bool(true));
    assert_eq!(evaluate("let a = [1, 2, 3]; let seen = ''; let r = a.filter((v, i) => { seen += i; if (i === 0) a.length = 1; return true; }); seen === '0' && r.length === 1"), Value::Bool(true));
    assert!(Realm::new()
        .eval("[,].reduce((a, b) => a + b)", &mut ())
        .unwrap_err()
        .to_string()
        .contains("TypeError"));
    assert!(Realm::new()
        .eval("[].every(1)", &mut ())
        .unwrap_err()
        .to_string()
        .contains("not callable"));
}

#[test]
fn object_keys_and_assign_copy_own_properties_in_order() {
    assert_eq!(evaluate("let source = { z: 1, '3': 3, a: 2, '1': 1 }; let target = { old: 8 }; let result = Object.assign(target, null, source, { a: 9 }); let keys = Object.keys(result); result === target && result.a === 9 && keys.length === 5 && keys[0] === '1' && keys[1] === '3' && keys[2] === 'old' && keys[3] === 'z' && keys[4] === 'a'"), Value::Bool(true));
    assert_eq!(evaluate("let a = [1, 2, 3]; a.length = 1; a[2] = 4; let keys = Object.keys(a); keys.length === 2 && keys[0] === '0' && keys[1] === '2'"), Value::Bool(true));
    assert!(Realm::new().eval("Object.keys(null)", &mut ()).is_err());
}

#[test]
fn float32_arrays_are_mutable_and_visible_to_host_calls() {
    struct Upload(Vec<f32>);
    impl Host for Upload {
        fn get_global(&mut self, name: &str) -> Result<Option<Value>, String> {
            Ok((name == "upload").then_some(Value::HostFunction(1)))
        }
        fn call(&mut self, _: u64, _: Value, args: &[Value]) -> Result<Value, String> {
            let Value::Float32Array(data) = &args[0] else {
                return Err("expected float array".into());
            };
            self.0 = data.borrow().clone();
            Ok(Value::Undefined)
        }
    }
    let mut host = Upload(Vec::new());
    let result = Realm::new().eval("let a = new Float32Array([1, 0.1, -2]); a[0] = 3; upload(a); let b = new Float32Array(2); b[1] = 4; a !== new Float32Array([3, 0.1, -2]) && a === a && a.length === 3 && a.byteLength === 12 && b[0] === 0 && b[1] === 4", &mut host).unwrap();
    assert_eq!(result, Value::Bool(true));
    assert_eq!(host.0, vec![3.0, 0.1_f32, -2.0]);
}

#[test]
fn token_limit_is_bounded() {
    assert!(super::lexer::tokenize_limited(&";".repeat(999), 1000).is_ok());
    assert!(super::lexer::tokenize_limited(&";".repeat(1000), 1000).is_err());
    // Minified bundles of several megabytes lex to far more than the old 131,072 tokens.
    assert!(super::lexer::tokenize(&";".repeat(300_000)).is_ok());
}

#[test]
fn prototype_chains_constructors_and_instanceof() {
    assert_eq!(evaluate("function A(x){this.x=x} A.prototype.y=2; let a=new A(3); a.x===3 && a.y===2 && a instanceof A && a instanceof Object && 'y' in a"), Value::Bool(true));
    assert_eq!(evaluate("function A(){} function B(){} B.prototype=Object.create(A.prototype); let b=new B(); b instanceof A && b instanceof B && Object.getPrototypeOf(b)===B.prototype"), Value::Bool(true));
    assert_eq!(evaluate("let p={x:1}; let o=Object.create(p); o.x=2; delete o.x; o.x===1 && Object.keys(o).length===0"), Value::Bool(true));
    assert_eq!(
        evaluate("function A(){return {x:4}} new A().x"),
        Value::Number(4.0)
    );
    assert!(Realm::new()
        .eval(
            "let a={}; let b=Object.create(a); Object.setPrototypeOf(a,b)",
            &mut ()
        )
        .is_err());
    assert!(Realm::new().eval("1 instanceof {}", &mut ()).is_err());
}

#[test]
fn optional_chaining_short_circuits_and_preserves_receivers() {
    assert_eq!(
        evaluate("let n=0; let a=null; a?.x.y(n++); a?.[n++]; a?.(n++); n===0"),
        Value::Bool(true)
    );
    assert_eq!(evaluate("let o={x:3, f:function(a){return this.x+a}}; o?.f(2)===5 && o.f?.(4)===7 && o?.['f']?.(1)===4"), Value::Bool(true));
    assert_eq!(
        evaluate("let a={x:null}; a?.x?.y === undefined"),
        Value::Bool(true)
    );
    assert!(Realm::new()
        .eval("let a={x:null}; a?.x.y", &mut ())
        .is_err());
    assert!(Realm::new().eval("let a=null; (a?.x).y", &mut ()).is_err());
}

#[test]
fn array_destructuring_declarations() {
    assert_eq!(evaluate("let n=0; function f(){n++; return [2,3]}; let [a,b,c]=f(); a===2 && b===3 && c===undefined && n===1"), Value::Bool(true));
    assert_eq!(
        evaluate("const [a,,c]='abc'; a==='a' && c==='c'"),
        Value::Bool(true)
    );
    assert_eq!(
        evaluate("function f(){var [a]=[4]; return a} f()"),
        Value::Number(4.0)
    );
    assert!(Realm::new().eval("let [a,a]=[1,2]", &mut ()).is_err());
    assert!(Realm::new().eval("let [a]=null", &mut ()).is_err());
}

#[test]
fn rethrown_errors_keep_value_and_descriptive_message() {
    assert_eq!(
        evaluate("let x={name:'Problem', message:'bad'}; try { throw x } catch(e) { e===x }"),
        Value::Bool(true)
    );
    let error = Realm::new()
        .eval("try { missing.value } catch(e) { throw e }", &mut ())
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("ReferenceError: missing is not defined"));
}

#[test]
fn symbols_preserve_identity_and_property_enumeration() {
    assert_eq!(evaluate("let a=Symbol('x'); let b=Symbol('x'); let o={x:1}; o[a]=2; o[b]=3; let keys=Object.keys(o); let syms=Object.getOwnPropertySymbols(o); let copy=Object.assign({},o); typeof a==='symbol' && a!==b && o[a]===2 && o[b]===3 && keys.length===1 && syms.length===2 && syms[0]===a && syms[1]===b && copy[a]===2 && a in o && delete o[a] && !(a in o)"), Value::Bool(true));
    assert_eq!(evaluate("Symbol.for('x')===Symbol.for('x') && Symbol.keyFor(Symbol.for('x'))==='x' && Symbol.keyFor(Symbol('x'))===undefined && Symbol.iterator===Symbol.iterator && typeof Symbol.toStringTag==='symbol'"), Value::Bool(true));
    assert!(Realm::new().eval("new Symbol()", &mut ()).is_err());
    assert!(Realm::new().eval("Symbol.keyFor('x')", &mut ()).is_err());
}

#[test]
fn array_constructor_and_is_array() {
    assert_eq!(evaluate("let a=Array(3); let b=new Array(1,2); Array.isArray(a) && a.length===3 && !(0 in a) && b.length===2 && b[1]===2 && Array.isArray([]) && !Array.isArray({}) && a instanceof Array && Object.getPrototypeOf(a)===Array.prototype && Array.isArray(Array.prototype)"), Value::Bool(true));
    assert!(Realm::new().eval("Array(-1)", &mut ()).is_err());
    assert!(Realm::new().eval("Array(1.5)", &mut ()).is_err());
}

#[test]
fn object_define_property_descriptors() {
    assert_eq!(evaluate("let o={}; let d={value:4}; Object.defineProperty(o,'x',d); o.x=7; o.x===4 && Object.keys(o).length===0 && !delete o.x"), Value::Bool(true));
    assert_eq!(evaluate("let o={v:2}; Object.defineProperty(o,'x',{get:function(){return this.v},set:function(x){this.v=x},enumerable:true,configurable:true}); let p=Object.create(o); p.v=4; let a=p.x; p.x=8; a===4 && p.v===8 && o.v===2 && Object.keys(o).length===2 && delete o.x"), Value::Bool(true));
    assert!(Realm::new()
        .eval("Object.defineProperty({},'x',{get:1})", &mut ())
        .is_err());
    assert!(Realm::new()
        .eval(
            "Object.defineProperty({},'x',{value:1,get:function(){}})",
            &mut ()
        )
        .is_err());
}

#[test]
fn own_property_names_include_nonenumerable_and_order_indices() {
    assert_eq!(evaluate("let o={b:1,'3':2,'1':3}; Object.defineProperty(o,'hidden',{value:4}); let names=Object.getOwnPropertyNames(o); names.length===4 && names[0]==='1' && names[1]==='3' && names[2]==='b' && names[3]==='hidden' && Object.keys(o).length===3 && typeof Object.getOwnPropertyNames([1]).join===\"function\""), Value::Bool(true));
    assert_eq!(evaluate("let a=Object.getOwnPropertyNames([1,2]); a.length===3 && a[0]==='0' && a[1]==='1' && a[2]==='length'"), Value::Bool(true));
}

#[test]
fn has_own_property_and_function_call_use_receivers() {
    assert_eq!(evaluate("let s=Symbol(); let p={inherited:1}; let o=Object.create(p); o[s]=2; o.x=3; Object.prototype.hasOwnProperty.call(o,s) && o.hasOwnProperty('x') && !o.hasOwnProperty('inherited') && !o.hasOwnProperty(Symbol()) && [1].hasOwnProperty('length')"), Value::Bool(true));
    assert_eq!(
        evaluate("function f(x){return this.n+x} f.call({n:2},3)===5"),
        Value::Bool(true)
    );
}

#[test]
fn own_property_descriptor_reports_attributes_and_accessors() {
    assert_eq!(evaluate("let p={inherited:1}; let o=Object.create(p); o.x=3; let d=Object.getOwnPropertyDescriptor(o,'x'); let g=function(){return 2}; Object.defineProperty(o,'y',{get:g,enumerable:true}); let a=Object.getOwnPropertyDescriptor(o,'y'); let s=Symbol(); o[s]=7; let sd=Object.getOwnPropertyDescriptor(o,s); d.value===3 && d.writable && d.enumerable && d.configurable && a.get===g && a.set===undefined && !a.configurable && a.enumerable && !('value' in a) && sd.value===7 && sd.writable && Object.getOwnPropertyDescriptor(o,'inherited')===undefined && Object.getOwnPropertyDescriptor([1],'length').value===1 && Object.getOwnPropertyDescriptor('abc','0').value==='a'"), Value::Bool(true));
    assert!(Realm::new()
        .eval("Object.getOwnPropertyDescriptor(null,'x')", &mut ())
        .is_err());
}

#[test]
fn date_now_returns_unix_milliseconds() {
    let value = evaluate("Date.now()");
    let Value::Number(milliseconds) = value else {
        panic!("Date.now did not return a number")
    };
    let expected = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as f64;
    assert!((milliseconds - expected).abs() < 10_000.0);
}

#[test]
fn math_operations_used_by_react() {
    assert_eq!(evaluate("Math.floor(-1.2)===-2 && Math.clz32(1)===31 && Math.clz32(0)===32 && Math.log(1)===0 && Math.LN2>0.69 && Math.min(4,2,3)===2 && Math.min()===Infinity && Math.random()>=0 && Math.random()<1"), Value::Bool(true));
}

#[test]
fn string_slice_and_number_to_string() {
    assert_eq!(evaluate("'abcdef'.slice(2,4)==='cd' && 'abc'.slice(-2)==='bc' && 'abc'.slice(2,1)==='' && (255).toString(16)==='ff' && (0.5).toString(2)==='0.1' && (10).toString()==='10'"), Value::Bool(true));
}

#[test]
fn set_uses_identity_same_value_zero_and_insertion_order() {
    assert_eq!(evaluate("let a = {}; let b = {}; let s = new Set([NaN, NaN, -0, 0, a, b, a]); s.size === 4 && s.has(NaN) && s.has(a) && !s.has({}) && s.add(3) === s && s.delete(a) && !s.delete(a) && [...s][3] === 3"), Value::Bool(true));
    assert_eq!(evaluate("let s = new Set('aba'); let v = ''; for (let x of s) v += x; s.clear(); v === 'ab' && s.size === 0"), Value::Bool(true));
    assert!(Realm::new().eval("new Set(1)", &mut ()).is_err());
}

#[test]
fn number_to_string_uses_shortest_radix_representation() {
    assert_eq!(evaluate("(0.1).toString(2) === '0.0001100110011001100110011001100110011001100110011001101' && (0.1).toString(16) === '0.1999999999999a' && (1e20).toString(16) === '56bc75e2d63100000'"), Value::Bool(true));
}

#[test]
fn regexp_constructor_tests_and_state() {
    assert_eq!(
        evaluate(
            r#"let r = RegExp('^ab[0-9]+$', 'i'); r.test('AB42') && !r.test('xAB42') && !r.test('ab')"#
        ),
        Value::Bool(true)
    );
    assert_eq!(
        evaluate(
            r#"let r = new RegExp('a', 'g'); r.test('aba') && r.lastIndex === 1 && r.test('aba') && r.lastIndex === 3 && !r.test('aba') && r.lastIndex === 0"#
        ),
        Value::Bool(true)
    );
    assert_eq!(
        evaluate(
            r#"let r = /a/y; r.lastIndex = 1; r.test('ba') && r.lastIndex === 2 && !r.test('ba') && r.lastIndex === 0"#
        ),
        Value::Bool(true)
    );
    for source in ["RegExp('(')", "RegExp('x', 'gg')"] {
        assert!(Realm::new().eval(source, &mut ()).is_err(), "{source}");
    }
}

#[test]
fn map_identity_order_and_live_iteration() {
    assert_eq!(evaluate("let a = {}; let b = {}; let m = new Map([[NaN, 1], [NaN, 2], [-0, 3], [a, 4], [b, 5]]); m.size === 4 && m.get(NaN) === 2 && m.get(0) === 3 && m.get(a) === 4 && !m.has({}) && m.set(a, 8) === m && m.get(a) === 8"), Value::Bool(true));
    assert_eq!(evaluate("let m = new Map([[1, 'a'], [2, 'b']]); let s = ''; for (let pair of m) { s += pair[1]; if (pair[0] === 1) { m.delete(2); m.set(3, 'c'); } } let it = m.entries(); let first = it.next(); let second = it.next(); let end = it.next(); s === 'ac' && first.value[0] === 1 && second.value[0] === 3 && end.done"), Value::Bool(true));
    assert_eq!(evaluate("let m = new Map([[1, 2]]); let n = 0; m.forEach((v, k, map) => { n += v + k; if (k === 1) map.set(2, 3); }); n === 8 && [...m].length === 2 && m.delete(1) && !m.has(1)"), Value::Bool(true));
}

#[test]
fn regexp_backtracks_and_stops_catastrophic_patterns_at_the_step_budget() {
    assert_eq!(
        evaluate(
            r#"let r = RegExp('^[\\r\\n]*a[0-9]*b[ ]*:', 'i'); r.test('\nA123b :') && !r.test('\na123b x') && RegExp('^[a]*a[b]*b$').test('aaabb') && RegExp('^(a+)+$').test('aaaa') && RegExp('^a*a*$').test('aaa')"#
        ),
        Value::Bool(true)
    );
    let hostile = r#"RegExp('^(a+)+$').test('aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa!')"#;
    assert!(Realm::new().eval(hostile, &mut ()).is_err());
    let nested = format!("RegExp('{}')", "(".repeat(5000));
    assert!(Realm::new().eval(&nested, &mut ()).is_err());
}

#[test]
fn string_lowercase() {
    assert_eq!(evaluate("'Animation'.toLowerCase() === 'animation' && 'ÉCOLE'.toLowerCase() === 'école' && 'İ'.toLowerCase() === 'i̇' && 'straße'.toUpperCase() === 'STRASSE'"), Value::Bool(true));
}

#[test]
fn weak_collections_enforce_object_keys_and_identity() {
    assert_eq!(evaluate("let a = {}, b = {}; let m = new WeakMap([[a, 1]]); let s = new WeakSet([a]); m.set(b, 2).set(a, 3) === m && m.get(a) === 3 && m.get({}) === undefined && !m.has(1) && !m.delete(1) && s.has(a) && !s.has(b) && s.add(b) === s && s.delete(a) && !s.has(a) && m.size === undefined"), Value::Bool(true));
    for source in [
        "new WeakMap().set(1, 2)",
        "new WeakSet().add('x')",
        "new WeakMap([[1, 2]])",
    ] {
        assert!(Realm::new().eval(source, &mut ()).is_err(), "{source}");
    }
}

#[test]
fn error_constructors_and_prototypes() {
    assert_eq!(evaluate("let e = new TypeError('bad'); e.name === 'TypeError' && e.message === 'bad' && e.toString() === 'TypeError: bad' && e instanceof TypeError && e instanceof Error && !(e instanceof RangeError) && Error().toString() === 'Error' && Object.keys(e).length === 0"), Value::Bool(true));
    assert_eq!(evaluate("let ok = false; try { null.x; } catch(e) { ok = e instanceof TypeError && e.name === 'TypeError'; } ok"), Value::Bool(true));
}

#[test]
fn ordinary_arguments_and_arrow_inheritance() {
    assert_eq!(evaluate("function f(a,b) { let arrow = () => arguments[0]; arguments[0] = 3; let x = a === 3 && arrow() === 3 && arguments.length === 2; b = 9; x = x && arguments[1] === 9; delete arguments[0]; a = 5; return x && arguments[0] === undefined && Object.keys(arguments).length === 1; } f(1, 2)"), Value::Bool(true));
    assert_eq!(evaluate("function f(a) { 'use strict'; arguments[0] = 3; return a === 1 && arguments[0] === 3; } f(1)"), Value::Bool(true));
    assert_eq!(
        evaluate("function f(arguments) { return arguments; } f(7) === 7"),
        Value::Bool(true)
    );
}

#[test]
fn array_concat_preserves_holes_and_order() {
    assert_eq!(evaluate("let a = [1,,3], b = a.concat([4,5], 6); b.length === 6 && b[0] === 1 && !(1 in b) && b[2] === 3 && b[3] === 4 && b[5] === 6 && a.length === 3"), Value::Bool(true));
}

#[test]
fn set_foreach_tracks_mutations() {
    assert_eq!(evaluate("let s = new Set([1,2]); let seen = ''; s.forEach((v,k,owner) => { seen += v; if (v === 1) { owner.delete(2); owner.add(3); } }); seen === '13'"), Value::Bool(true));
    assert!(Realm::new().eval("new Set().forEach(1)", &mut ()).is_err());
}

#[test]
fn function_bind_preserves_receiver_and_arguments() {
    assert_eq!(evaluate("let obj = {n: 4}; function add(a,b) { return this.n + a + b; } let f = add.bind(obj, 2); typeof f === 'function' && f(3) === 9 && f.bind({n: 100}, 1)() === 7"), Value::Bool(true));
    assert_eq!(evaluate("function C(a,b) { this.n = a + b; } let B = C.bind(null, 2); let x = new B(3); x.n === 5 && x instanceof C"), Value::Bool(true));
}

#[test]
fn string_index_of_and_array_pop() {
    assert_eq!(evaluate("'a🌏b🌏'.indexOf('b') === 3 && 'abc'.indexOf('', 99) === 3 && 'abc'.indexOf('z') === -1 && 'undefined'.indexOf() === 0"), Value::Bool(true));
    assert_eq!(evaluate("let a = [1,,3]; a.pop() === 3 && a.length === 2 && a.pop() === undefined && a.length === 1 && a.pop() === 1 && a.pop() === undefined"), Value::Bool(true));
}

#[test]
fn string_trim_uses_ecmascript_whitespace() {
    assert_eq!(evaluate("' \\n\\ufeffhello\\u00a0 '.trim() === 'hello' && '\\u0085x\\u0085'.trim() === '\\u0085x\\u0085'"), Value::Bool(true));
}

#[test]
fn modules_have_live_bindings_and_share_one_dependency_instance() {
    let mut realm = Realm::new();
    realm
        .eval("let log = ''; let read; let namespace;", &mut ())
        .unwrap();
    let mut resolve = |_: &str, name: &str| {
        let source = match name {
            "./dep.js" => "log += 'd'; export let counter = 0; export function bump() { counter++; } export default 3;",
            "./forward.js" => "export {default as value} from './dep.js'; export * from './dep.js';",
            _ => return Err(format!("missing module {name}")),
        };
        Ok((name.into(), source.into()))
    };
    realm
        .evaluate_module(
            "one",
            r#"
        import value, * as dep from './dep.js';
        import {bump, counter, value as forwarded} from './forward.js';
        var privateValue = 7;
        bump();
        if (this !== undefined || forwarded !== value || dep.counter !== counter) throw 'binding';
        let assignmentFailed = false;
        try { counter = 9; } catch (e) { assignmentFailed = true; }
        if (!assignmentFailed) throw 'writable import';
        namespace = dep;
        read = () => counter + privateValue;
        log += '1';
    "#,
            &mut (),
            &mut resolve,
        )
        .unwrap();
    realm
        .evaluate_module(
            "two",
            r#"
        import * as dep from './dep.js';
        import './forward.js';
        if (dep !== namespace || dep.counter !== 1) throw 'namespace identity';
        dep.bump();
        log += '2';
    "#,
            &mut (),
            &mut resolve,
        )
        .unwrap();
    assert_eq!(
        realm
            .eval("log + read() + typeof privateValue", &mut ())
            .unwrap(),
        Value::String("d129undefined".into())
    );
}

#[test]
fn modules_link_before_side_effects_and_preserve_live_cyclic_exports() {
    let mut realm = Realm::new();
    realm.eval("let result = '';", &mut ()).unwrap();
    let mut resolve = |_: &str, name: &str| {
        let source = match name {
            "side" => "result += 'side';",
            "peer" => "import {make} from 'entry'; export const answer = make();",
            "entry" => "",
            "left" => "export const shared = 1;",
            "right" => "export const shared = 2;",
            "ambiguous" => "export * from 'left'; export * from 'right';",
            _ => return Err(format!("no module {name}")),
        };
        Ok((name.into(), source.into()))
    };
    let error = realm
        .evaluate_module(
            "bad",
            "import 'side'; import {missing} from 'side';",
            &mut (),
            &mut resolve,
        )
        .unwrap_err();
    assert!(error.to_string().contains("does not export missing"));
    let error = realm
        .evaluate_module(
            "bad",
            "import {shared} from 'ambiguous';",
            &mut (),
            &mut resolve,
        )
        .unwrap_err();
    assert!(error.to_string().contains("ambiguous export shared"));
    realm.evaluate_module("entry", "import {answer} from 'peer'; export function make() { return 'cycle'; } result += answer;", &mut (), &mut resolve).unwrap();
    assert_eq!(
        realm.eval("result", &mut ()).unwrap(),
        Value::String("cycle".into())
    );
}

#[test]
fn module_cycle_failure_is_cached_for_each_member() {
    let mut realm = Realm::new();
    realm.eval("let runs = 0;", &mut ()).unwrap();
    let mut resolve = |_: &str, name: &str| {
        let source = if name == "peer" {
            "import 'entry'; runs++;"
        } else {
            ""
        };
        Ok((name.into(), source.into()))
    };
    let entry = realm
        .evaluate_module(
            "entry",
            "import 'peer'; throw 'cycle failed';",
            &mut (),
            &mut resolve,
        )
        .unwrap_err();
    let peer = realm
        .evaluate_module("peer", "", &mut (), &mut resolve)
        .unwrap_err();
    assert_eq!(entry.to_string(), peer.to_string());
    assert_eq!(realm.eval("runs", &mut ()).unwrap(), Value::Number(1.0));
}

#[test]
fn import_meta_uses_the_module_url_and_has_stable_identity() {
    let mut realm = Realm::new();
    assert!(realm.eval("import.meta.url", &mut ()).is_err());
    assert!(super::module_dependencies("import.other").is_err());
    assert_eq!(
        super::module_dependencies("import.meta.url; import './dependency.js';").unwrap(),
        ["./dependency.js"],
    );

    realm
        .evaluate_module_with_url(
            "inline-module:0",
            "https://example.test/page",
            r#"
                import {meta as dependency} from './dependency.js';
                import.meta.url;
                const own = import.meta;
                function readMeta() { return import.meta; }
                if (own.url !== 'https://example.test/page') throw 'inline URL';
                if (dependency.url !== 'https://example.test/assets/dependency.js') throw 'dependency URL';
                if (dependency === own || readMeta() !== own) throw 'metadata identity';
                if (Object.getPrototypeOf(own) !== null) throw 'metadata prototype';
                own.url = 'changed';
                if (readMeta().url !== 'changed') throw 'writable metadata URL';
                if (!delete own.url || 'url' in own) throw 'configurable metadata URL';
            "#,
            &mut (),
            &mut |importer, specifier| {
                assert_eq!(importer, "inline-module:0");
                assert_eq!(specifier, "./dependency.js");
                Ok((
                    "https://example.test/assets/dependency.js".into(),
                    "export const meta = import.meta;".into(),
                ))
            },
        )
        .unwrap();
}

#[test]
fn module_dependency_discovery_uses_syntax_and_module_evaluation_errors_are_cached() {
    assert_eq!(
        super::module_dependencies(r#"/* import 'ignored' */ import {} from './x.js'; export {default} from "./y.js"; const text = "import 'ignored'";"#).unwrap(),
        ["./x.js", "./y.js"],
    );
    assert!(super::module_dependencies("function nested() { import './x.js'; }").is_err());
    assert!(Realm::new().eval("export let value = 1;", &mut ()).is_err());
    let mut realm = Realm::new();
    realm.eval("let count = 0", &mut ()).unwrap();
    for _ in 0..2 {
        assert!(realm
            .evaluate_module(
                "fail",
                "count++; throw 'error';",
                &mut (),
                &mut |_, _| unreachable!()
            )
            .is_err());
    }
    assert_eq!(realm.eval("count", &mut ()).unwrap(), Value::Number(1.0));
}

#[test]
fn object_method_shorthand_keeps_its_receiver_and_is_not_constructible() {
    assert_eq!(
        evaluate(
            r#"
            let compute = 3;
            let object = {
                base: 4,
                compute(value) { return this.base + arguments[0] + compute; },
                'quoted'() { return this; },
                5() { return this; },
                default() { return this; }
            };
            let threw = false;
            try { new object.compute(2); } catch (error) { threw = error.name === 'TypeError'; }
            object.compute(2) === 9 && object.compute.name === 'compute' &&
                object.compute.prototype === undefined && object.quoted() === object &&
                object[5]() === object && object.default() === object && threw
            "#,
        ),
        Value::Bool(true)
    );
}

#[test]
fn exponent_operator_is_right_associative_and_follows_javascript_special_cases() {
    assert_eq!(
        evaluate("let x = 3; x **= 2; let n = 1 ** Infinity; let m = (-1) ** Infinity; (2 ** 3 ** 2) === 512 && (-2) ** 2 === 4 && 2 ** -1 === 0.5 && NaN ** 0 === 1 && x === 9 && n !== n && m !== m"),
        Value::Bool(true)
    );
    for source in ["-2 ** 2", "typeof 2 ** 2"] {
        assert!(Realm::new().eval(source, &mut ()).is_err(), "{source}");
    }
}

#[test]
fn recursion_has_practical_depth_and_overflow_is_a_catchable_range_error() {
    assert_eq!(
        evaluate("function f(n) { return n ? 1 + f(n - 1) : 0; } f(20)"),
        Value::Number(20.0)
    );
    assert_eq!(
        evaluate("function g() { return g(); } let name = ''; try { g(); } catch (e) { name = e.name; } name"),
        Value::String("RangeError".into())
    );
}

#[test]
fn released_call_environments_do_not_break_closures_or_arguments() {
    assert_eq!(
        evaluate(
            r#"
            function plain(a) { let b = a + 1; return b * 2; }
            function counter() { let n = 0; return () => ++n; }
            function args() { return arguments; }
            let total = 0;
            for (let i = 0; i < 2000; i++) total += plain(i);
            let c = counter(); c(); c();
            let a = args(1, 2, 3);
            let d = counter();
            plain(1); plain(2);
            total === 4002000 && c() === 3 && d() === 1 && a.length === 3 && a[2] === 3
            "#
        ),
        Value::Bool(true)
    );
}

#[test]
fn object_literals_support_accessors_computed_keys_spread_and_proto() {
    assert_eq!(
        evaluate(
            r#"
            let key = 'dyn', sym = Symbol('s'), calls = 0;
            let base = { a: 1, b: 2 };
            let o = {
                get x() { calls++; return this.v; },
                set x(value) { this.v = value * 2; },
                [key + '1']: 5,
                [sym]: 6,
                ...base,
                a: 10,
                'quoted-key': 7,
                8: 'eight',
                async am() {},
                if: 1,
                __proto__: { inherited: 'yes' },
                f: function () {},
                g: () => 1,
                [key]() { return 4; }
            };
            o.x = 4;
            o.x === 8 && calls === 1 && o.dyn1 === 5 && o[sym] === 6 && o.b === 2 && o.a === 10 &&
                o['quoted-key'] === 7 && o[8] === 'eight' && o.if === 1 && o.inherited === 'yes' &&
                o.f.name === 'f' && o.g.name === 'g' && o.dyn() === 4 && o.dyn.name === 'dyn' &&
                Object.keys(o)[0] === '8' && Object.keys(o)[1] === 'x' && Object.keys(o).length === 12
            "#
        ),
        Value::Bool(true)
    );
}

#[test]
fn destructuring_patterns_defaults_rest_and_spread_calls() {
    assert_eq!(
        evaluate(
            r#"
            var [a, , b = 5, ...r] = [1, 2, undefined, 4, 5];
            let { x, y: { z = 9 } = {}, ...others } = { x: 1, p: 2, q: 3 };
            function f({ a, b } = { a: 1, b: 2 }, [c, d] = [3, 4], ...rest) { return a + b + c + d + rest.length; }
            function sum() { var s = 0; for (var i = 0; i < arguments.length; i++) s += arguments[i]; return s; }
            var arrow = ({ k }, [m]) => k + m;
            var seen = 0;
            for (const [k, v] of [[1, 2], [3, 4]]) seen += k * v;
            for (var { n } of [{ n: 7 }]) seen += n;
            var q1, q2; [q1, q2] = [q2, q1] = [1, 2];
            var o = {}; [o.a, o['b']] = [10, 20];
            ({ q1, q2 = 8 } = { q1: 3 });
            var caught = '';
            try { throw { message: 'boom' }; } catch ({ message }) { caught = message; }
            try { null.x; } catch ({ name }) { caught += name; }
            const { length } = 'hello';
            a === 1 && b === 5 && r.length === 2 && r[0] === 4 && x === 1 && z === 9 &&
                others.p === 2 && others.q === 3 && !('x' in others) &&
                f() === 10 && f({ a: 10, b: 20 }, [30, 40], 1, 2, 3) === 103 &&
                arrow({ k: 1 }, [2]) === 3 && sum(...[1, 2, 3], 4, ...[5]) === 15 &&
                seen === 21 && q1 === 3 && q2 === 8 && o.a === 10 && o.b === 20 &&
                caught === 'boomTypeError' && length === 5
            "#
        ),
        Value::Bool(true)
    );
    for source in [
        "let [a] = null;",
        "let {a} = undefined;",
        "let [a];",
        "const {a};",
        "({a: 1} = {});",
    ] {
        assert!(Realm::new().eval(source, &mut ()).is_err(), "{source}");
    }
}

#[test]
fn classes_support_inheritance_fields_private_names_and_super() {
    assert_eq!(
        evaluate(
            r#"
            class A {
                static count = 0;
                #secret = 42;
                x = 1;
                constructor(y) { this.y = y; A.count++; }
                get secret() { return this.#secret; }
                set secret(v) { this.#secret = v; }
                hello() { return 'A.hello ' + this.y; }
                static make(y) { return new this(y); }
                #priv() { return 'p' + this.x; }
                callPriv() { return this.#priv(); }
                static #sp = 7;
                static getSp() { return A.#sp; }
                static { A.init = 'block'; }
                has(o) { return #secret in o; }
            }
            class B extends A {
                z = this.x + 10;
                constructor(y) { super(y); this.w = 2; }
                hello() { return 'B>' + super.hello(); }
                static make2() { return super.make(5); }
            }
            class C extends B {}
            class E extends Error { constructor(m) { super(m); this.name = 'E'; } }
            class M extends Map { constructor() { super(); this.q = 1; } }
            var b = new B(3), c = new C(8), e = new E('oops'), m = new M();
            m.set(1, 2);
            b.secret = 9;
            var threw = '';
            try { A(); } catch (err) { threw = err.name; }
            function F() { return new.target === F; }
            b.hello() === 'B>A.hello 3' && b.x === 1 && b.y === 3 && b.z === 11 && b.w === 2 &&
                b.secret === 9 && A.count === 2 && b instanceof A && b instanceof B &&
                b.callPriv() === 'p1' && A.getSp() === 7 && A.init === 'block' &&
                b.has(b) && !b.has({}) && Object.keys(b).length === 4 &&
                B.make2() instanceof B && c.hello() === 'B>A.hello 8' && c.z === 11 &&
                e.message === 'oops' && e.name === 'E' && e instanceof Error && e instanceof E &&
                threw === 'TypeError' && new F() instanceof F && m.get(1) === 2 && m.q === 1 &&
                typeof class {} === 'function'
            "#
        ),
        Value::Bool(true)
    );
}

#[test]
fn new_expressions_bind_only_their_own_argument_list() {
    assert_eq!(
        evaluate(
            r#"
            function F(v) { this.v = v; }
            F.prototype.m = function () { return this.v; };
            var o = { G: F };
            new F(1).m() === 1 && new F(2).v === 2 && new o.G(3).v === 3 && new F instanceof F
            "#
        ),
        Value::Bool(true)
    );
}

#[test]
fn standard_array_methods_work_generically() {
    assert_eq!(
        evaluate(
            r#"
            var a = [3, 1, 2];
            var parts = [
                a.join('-'), a.slice(1).join(), [1, 2, 3, 4].splice(1, 2).join(),
                a.indexOf(2), a.lastIndexOf(3), [1, 2, 3].reverse().join(''),
                [3, 1, 10, 2].sort().join(), [3, 1, 10, 2].sort(function (x, y) { return x - y; }).join(),
                [1, [2, [3]]].flat(Infinity).join(), [1, 2].flatMap(function (x) { return [x, x]; }).join(),
                [1, 2, 3].reduceRight(function (p, c) { return p + c; }, ''),
                Array.from('abc').join(), Array.from({ length: 2, 0: 'x', 1: 'y' }).join(),
                Array.of(7, 8).join(), [1, 2, 3].at(-1), [1, 2, 3].findLast(function (x) { return x < 3; }),
                [NaN].includes(NaN), [1, 2, 3].fill(0, 1).join(), [1, 2, 3, 4, 5].copyWithin(0, 3).join(),
                Array.prototype.map.call('ab', function (c) { return c + c; }).join(),
                Array.prototype.push.call({ length: 1 }, 'z'), [1, 2].concat([3], 4).join()
            ];
            var b = [1, 2, 3]; b.shift(); b.unshift(9, 8); b.length = 4;
            parts.push(b.join(), [].concat.length);
            parts.join('|')
            "#
        ),
        Value::String("3-1-2|1,2|2,3|2|0|321|1,10,2,3|1,2,3,10|1,2,3|1,1,2,2|321|a,b,c|x,y|7,8|3|2|true|1,0,0|4,5,3,4,5|aa,bb|2|1,2,3,4|9,8,2,3|1".into())
    );
}

#[test]
fn standard_string_number_and_math_functions_work() {
    assert_eq!(
        evaluate(
            r#"
            var out = ['abc'.charAt(1), 'abc'.charCodeAt(2), 'abc'.substring(2, 0), 'abcdef'.substr(-3, 2),
                'x'.padStart(3, 'ab'), 'x'.padEnd(3), 'ab'.repeat(2), ' a '.trimStart() + '|', 'abc'.startsWith('b', 1),
                'abc'.endsWith('b', 2), 'abc'.includes('c'), 'abcabc'.lastIndexOf('b'), 'a-b-c'.replace('-', '+'),
                'a-b-c'.replaceAll('-', '$&$&'), 'abc'.replace('b', function (m, i) { return i; }), 'abc'.at(-1),
                String.fromCharCode(72, 105), String.fromCodePoint(128512).length, 'abc'.concat(1, 2),
                (255).toString(16), (1.005).toFixed(2), (0).toFixed(1), (1234.5678).toExponential(2), (0.00001234).toPrecision(2),
                (123456).toPrecision(2), parseInt('  42px'), parseInt('0x1f'), parseInt('z', 36), parseFloat('3.14abc'),
                parseFloat('.5e1'), isNaN('x'), isFinite('12'), Number.isInteger(5), Number.isSafeInteger(2 ** 53),
                Number('12') + Number(), Boolean(''), new Number(5) + 1, typeof new String('x'), new Boolean(false) ? 't' : 'f',
                Math.max(1, 3, 2), Math.min(), Math.round(2.5), Math.round(-2.5), Math.sign(-3), Math.trunc(-4.7), Math.hypot(3, 4),
                Math.atan2(1, 1).toFixed(3), Math.cbrt(27), Math.imul(65536, 65536), Math.fround(5.5), Math.PI > 3.14,
                Number.MAX_SAFE_INTEGER, Number.EPSILON > 0, encodeURIComponent('a b&c/é'), decodeURIComponent('a%20b%C3%A9'),
                encodeURI('a b/c?d'), escape('a b'), unescape('%u0041%42')];
            out.join('|')
            "#
        ),
        Value::String("b|99|ab|de|abx|x  |abab|a ||true|true|true|4|a+b-c|a--b--c|a1c|c|Hi|2|abc12|ff|1.00|0.0|1.23e+3|0.000012|1.2e+5|42|31|35|3.14|5|true|true|true|false|12|false|6|object|t|3|Infinity|3|-2|-1|-4|5|0.785|3|0|5.5|true|9007199254740991|true|a%20b%26c%2F%C3%A9|a bé|a%20b/c?d|a%20b|AB".into())
    );
}

#[test]
fn object_statics_reflect_and_json_stringify_work() {
    assert_eq!(
        evaluate(
            r#"
            var o = { a: 1, b: [1, { c: 2 }], d: undefined, e: function () {}, f: null };
            var frozen = Object.freeze({ x: 1 });
            frozen.x = 2; frozen.y = 3;
            var r = [
                JSON.stringify(o), JSON.stringify([undefined, function () {}]), JSON.stringify('a"b\n'),
                JSON.stringify({ a: 1, b: [1] }, null, 2), JSON.stringify({ a: 1, b: 2 }, ['b']),
                JSON.stringify({ a: 1, b: 2 }, function (k, v) { return k === 'a' ? undefined : v; }),
                JSON.stringify({ toJSON: function () { return 5; } }), JSON.stringify(undefined),
                Object.values({ a: 1, b: 2 }).join(), Object.entries({ a: 1 }).join(), Object.fromEntries([['a', 1]]).a,
                frozen.x, frozen.y, Object.isFrozen(frozen), Object.isExtensible(frozen), Object.is(NaN, NaN), Object.is(0, -0),
                Object.hasOwn({ q: 1 }, 'q'), Reflect.has({ z: 1 }, 'z'), Reflect.ownKeys({ a: 1, [Symbol.iterator]: 2 }).length,
                Reflect.apply(Math.max, null, [1, 5]), Reflect.construct(Array, [2]).length === 2,
                Reflect.getPrototypeOf([]) === Array.prototype, Reflect.defineProperty({}, 'x', { value: 1 }),
                Object.prototype.toString.call([]), Object.prototype.toString.call(null), Object.prototype.toString.call(function () {}),
                (function () { return Object.prototype.toString.call(arguments); })(), typeof globalThis, globalThis === globalThis.globalThis,
                Function.prototype.apply.call(Math.max, null, [4, 9]), Object.getPrototypeOf(function () {}) === Function.prototype
            ];
            r.join('|')
            "#
        ),
        Value::String("{\"a\":1,\"b\":[1,{\"c\":2}],\"f\":null}|[null,null]|\"a\\\"b\\n\"|{\n  \"a\": 1,\n  \"b\": [\n    1\n  ]\n}|{\"b\":2}|{\"b\":2}|5||1,2|a,1|1|1||true|false|true|false|true|true|2|5|true|true|true|[object Array]|[object Null]|[object Function]|[object Arguments]|object|true|9|true".into())
    );
}

#[test]
fn iterator_protocol_drives_for_of_spread_and_destructuring() {
    assert_eq!(
        evaluate(
            r#"
            var log = [];
            function counter(limit) {
                var i = 0;
                var it = {
                    next: function () { return i < limit ? { value: i++, done: false } : { value: undefined, done: true }; },
                    return: function () { log.push('closed'); return {}; }
                };
                it[Symbol.iterator] = function () { return this; };
                return it;
            }
            var seen = [];
            for (var v of counter(10)) { if (v === 2) break; seen.push(v); }
            var spread = [...counter(3)];
            var [a, b] = counter(5);
            var m = new Map([[1, 'a']]);
            var s = new Set([5]);
            var arr = ['x', 'y'];
            var keys = [], entries = [];
            for (var k of arr.keys()) keys.push(k);
            for (var e of arr.entries()) entries.push(e.join(':'));
            var chars = [];
            for (var c of 'a\u{1F600}b') chars.push(c.length);
            var it = arr[Symbol.iterator]();
            var first = it.next();
            [seen.join(), log.join(), spread.join(), a, b, m instanceof Map, s instanceof Set,
                Map.prototype.get.call(m, 1), Set.prototype.has.call(s, 5), keys.join(), entries.join(),
                chars.join(), first.value, first.done, it.next().value, it.next().done,
                typeof arr[Symbol.iterator], arr[Symbol.iterator] === arr.values,
                Array.from(counter(2)).join(), Math.max(...counter(4)),
                Object.prototype.toString.call(arr.values()), String(Symbol.iterator)].join('|')
            "#
        ),
        Value::String("0,1|closed,closed|0,1,2|0|1|true|true|a|true|0,1|0:x,1:y|1,2,1|x|false|y|true|function|true|0,1|3|[object Array Iterator]|Symbol(Symbol.iterator)".into())
    );
}

#[test]
fn function_constructor_and_global_eval() {
    assert_eq!(
        evaluate(
            r#"
            var caught = '';
            try { eval('('); } catch (e) { caught = e instanceof SyntaxError; }
            var f = new Function('a', 'b', 'return a + b');
            [f(1, 2), Function('return 7')(), eval('1 + 2'), eval(5), caught, f.name, (0, eval)('var globalViaEval = 3; globalViaEval')].join('|')
            "#
        ),
        Value::String("3|7|3|5|true|anonymous|3".into())
    );
}

#[test]
fn strict_mode_changes_receivers_failed_writes_and_early_errors() {
    assert_eq!(
        evaluate(
            r#"
            function sloppy() { return this; }
            function strict() { 'use strict'; return this; }
            var frozen = Object.freeze({ x: 1 });
            function sloppyWrite() { frozen.x = 2; return frozen.x; }
            function strictWrite() { 'use strict'; try { frozen.x = 2; } catch (e) { return e.name; } return 'no error'; }
            function strictUndeclared() { 'use strict'; try { undeclaredStrictVariable = 1; } catch (e) { return e.name; } }
            function sloppyUndeclared() { undeclaredSloppyVariable = 5; return undeclaredSloppyVariable; }
            function strictDelete() { 'use strict'; try { delete Object.prototype; } catch (e) { return e.name; } }
            class K { m() { return this; } }
            var detached = new K().m;
            [sloppy() === globalThis, strict(), sloppyWrite(), strictWrite(), strictUndeclared(), sloppyUndeclared(),
                strictDelete(), detached(), typeof sloppy.call(5), typeof strict.call(5), this === globalThis].join('|')
            "#
        ),
        Value::String("true||1|TypeError|ReferenceError|5|TypeError||object|number|true".into())
    );
    for source in [
        "'use strict'; delete x;",
        "function f() { 'use strict'; var eval; }",
        "function f(eval) { 'use strict'; }",
        "'use strict'; var let;",
        "function f() { 'use strict'; arguments = 1; }",
    ] {
        let error = Realm::new().eval(source, &mut ()).unwrap_err();
        assert!(
            error.to_string().starts_with("SyntaxError"),
            "{source}: {error}"
        );
    }
}

#[test]
fn generators_yield_resume_delegate_and_unwind_through_finally() {
    assert_eq!(
        evaluate(
            r#"
            function* count(n) { for (var i = 0; i < n; i++) { var x = yield i; if (x) { i += x; } } return 'end'; }
            var g = count(5);
            var log = [g.next().value, g.next(2).value, g.next().value, JSON.stringify(g.next())];
            function* inner() { var a = yield 1; var b = yield 2; return a + b; }
            function* outer() { var r = yield* inner(); yield r; yield* [10, 11]; }
            var o = outer(); var parts = [o.next().value, o.next(5).value, o.next(6).value, o.next().value, o.next().value, o.next().done];
            var trace = [];
            function* guarded() { try { yield 1; yield 2; } finally { trace.push('cleanup'); } }
            for (var v of guarded()) { trace.push(v); break; }
            var it = guarded(); it.next();
            var returned = JSON.stringify(it.return(9)) + JSON.stringify(it.next());
            function* catcher() { try { yield 1; } catch (e) { yield 'caught ' + e; } }
            var c = catcher(); c.next();
            var thrown = c.throw('boom').value;
            var objectGen = { *items() { yield 1; yield 2; } };
            class K { static *s() { yield 's'; } *[Symbol.iterator]() { yield 'k1'; yield 'k2'; } }
            var spread = [...objectGen.items(), ...K.s(), ...new K()];
            var proto = Object.getPrototypeOf(count) === Object.getPrototypeOf(function*(){});
            var tag = Object.prototype.toString.call(count(1));
            var self = count(1)[Symbol.iterator]() !== undefined;
            var errors = [];
            try { new count(); } catch (e) { errors.push(e.name); }
            var running; function* reenter() { try { running.next(); } catch (e) { yield e.name; } }
            running = reenter();
            errors.push(running.next().value);
            [log.join('|'), parts.join(), trace.join(), returned, thrown, spread.join(), proto, tag, self, errors.join()].join('/')
            "#
        ),
        Value::String(
            "0|3|4|{\"value\":\"end\",\"done\":true}/1,2,11,10,11,true/1,cleanup,cleanup/{\"value\":9,\"done\":true}{\"done\":true}/caught boom/1,2,s,k1,k2/true/[object Generator]/true/TypeError,TypeError"
                .into()
        )
    );
}

#[test]
fn async_generators_for_await_and_await_in_loops_and_try() {
    let mut realm = Realm::new();
    realm
        .eval(
            r#"
            var trace = [];
            async function* ticker(n) { for (var i = 0; i < n; i++) { yield await Promise.resolve(i); } return 'done'; }
            async function consume() {
                for await (var v of ticker(3)) { trace.push(v); }
                for await (var w of [Promise.resolve('a'), 'b']) { trace.push(w); }
                var g = ticker(1);
                trace.push(JSON.stringify(await g.next()), JSON.stringify(await g.next()), JSON.stringify(await g.next()));
                try { await Promise.reject(new Error('bad')); } catch (e) { trace.push(e.message); } finally { trace.push('fin'); }
                var results = [];
                for (var i = 0; i < 3; i++) { results.push(await i); }
                trace.push(results.join('') + (await 1 + await 2));
            }
            consume().then(() => trace.push('end'));
            "#,
            &mut (),
        )
        .unwrap();
    realm.drain_jobs(&mut ());
    assert_eq!(
        realm.eval("trace.join('|')", &mut ()).unwrap(),
        Value::String(
            "0|1|2|a|b|{\"value\":0,\"done\":false}|{\"value\":\"done\",\"done\":true}|{\"done\":true}|bad|fin|0123|end"
                .into()
        )
    );
}

#[test]
fn classic_for_loops_accept_destructuring_declarations() {
    assert_eq!(
        evaluate(
            r#"
            var out = [], fns = [];
            for (let [a, b] = [1, 2]; a < 4; a++) { out.push(a + b); fns.push(() => a); }
            for (const { x, y = 7 } = { x: 5 }; out.length < 5; out.push(x + y)) {}
            for (var [p, q] = [8, 9]; p < 9; p++) {}
            out.join() + '/' + fns.map(f => f()).join() + '/' + p + q
            "#
        ),
        Value::String("3,4,5,12,12/1,2,3/99".into())
    );
}

#[test]
fn date_constructs_parses_formats_and_does_calendar_math() {
    assert_eq!(
        evaluate(
            r#"
var d = new Date(Date.UTC(2020, 1, 29, 13, 45, 30, 123));
var out = [];
out.push(d.toISOString(), d.getTime(), d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate(), d.getUTCDay(), d.getUTCHours(), d.getUTCMinutes(), d.getUTCSeconds(), d.getUTCMilliseconds());
out.push(d.toUTCString(), JSON.stringify({ d }), typeof Date.now(), Date.parse('2000-01-01T00:00:00Z'), Date.parse('2000-01-01T00:00:00.5+02:00'));
out.push(Date.parse('Sat, 01 Jan 2000 00:00:00 GMT'), Date.parse('Jan 2, 2000 10:00:00 GMT'), Date.parse('garbage'), new Date(NaN).getTime(), String(new Date(NaN)));
var e = new Date(0); e.setUTCFullYear(2001); e.setUTCMonth(13); e.setUTCDate(40); e.setUTCHours(25, 61, 61, 1001);
out.push(e.toISOString(), new Date(8.64e15).toISOString(), new Date(8.64e15 + 1).getTime(), new Date(2019, 0).getMonth(), new Date(99, 0).getFullYear());
out.push(new Date(-1).toISOString(), new Date(-62198755200000).toISOString(), d - new Date(Date.UTC(2020, 1, 29)), d + 1 === d.toString() + '1');
out.push(Object.prototype.toString.call(d), d instanceof Date, Date.length, Date.prototype.constructor === Date, Date.prototype.toGMTString === Date.prototype.toUTCString);
out.push(new Date(d).getTime() === d.getTime(), typeof Date(), new Date(2020, 5, 15, 12).getTimezoneOffset() === new Date(2020, 5, 15, 12).getTimezoneOffset());
var local = new Date(2021, 11, 25, 10, 20, 30, 40);
out.push(local.getFullYear(), local.getMonth(), local.getDate(), local.getHours(), local.getMinutes(), local.getSeconds(), local.getMilliseconds());
out.push(d.toJSON(), new Date(NaN).toJSON());
class D2 extends Date { hello() { return this.getUTCFullYear(); } }
out.push(new D2(0).hello());
try { Date.prototype.getTime.call({}); } catch (x) { out.push(x.name); }
try { new Date(NaN).toISOString(); } catch (x) { out.push(x.name); }
out.join('|')
"#
        ),
        Value::String(
            r#"2020-02-29T13:45:30.123Z|1582983930123|2020|1|29|6|13|45|30|123|Sat, 29 Feb 2020 13:45:30 GMT|{"d":"2020-02-29T13:45:30.123Z"}|number|946684800000|946677600500|946684800000|946807200000|NaN|NaN|Invalid Date|2002-03-13T02:02:02.001Z|+275760-09-13T00:00:00.000Z|NaN|0|1999|1969-12-31T23:59:59.999Z|-000001-01-01T00:00:00.000Z|49530123|true|[object Date]|true|7|true|true|true|string|true|2021|11|25|10|20|30|40|2020-02-29T13:45:30.123Z||1970|TypeError|RangeError"#.into()
        )
    );
}

#[test]
fn regexp_captures_named_groups_lookaround_and_string_methods() {
    assert_eq!(
        evaluate(
            r#"
var out = [];
var m = /(\d+)-(?<word>[a-z]+)/.exec('xx 12-ab yy');
out.push(m[0], m[1], m[2], m.index, m.groups.word, m.input, m.length);
out.push(/a(b)?c/.exec('ac')[1], 'aaa'.replace(/a/g, 'b'), 'abc'.replace(/(b)/, '[$1$&$`$\']'));
out.push('2020-01-02'.replace(/(\d+)-(\d+)-(\d+)/, '$3/$2/$1'), 'x'.replace(/(?<n>x)/, '<$<n>>'));
out.push('a1b22c333'.match(/\d+/g).join(), 'abc'.match(/z/), 'abc'.search(/c/), 'abc'.search(/z/));
out.push('a, b ,c'.split(/\s*,\s*/).join('|'), 'abc'.split(/(b)/).join('|'), 'abc'.split(/(?:)/).join('|'), ''.split(/x/).length, ''.split(/(?:)/).length);
out.push([...'a1b2'.matchAll(/\d/g)].map(function (x) { return x[0] + x.index; }).join());
var g = /a/g; out.push(g.test('aa'), g.lastIndex, g.test('aa'), g.lastIndex, g.test('aa'), g.lastIndex);
out.push(/^b/m.test('a\nb'), /a.c/s.test('a\nc'), /a.c/.test('a\nc'), /A/i.test('a'), /\bfoo\b/.test('a foo b'));
out.push(/(a+)+b/.test('aaaaaaaaaaaaaaac') , /(?<=\$)\d+/.exec('cost $42')[0], /(?<!\$)\b\d+/.exec('$42 17')[0]);
out.push(/(\w)\1/.exec('abccd')[0], /\u{1F600}/u.test('\u{1F600}'), /^.$/u.test('\u{1F600}'), /^.$/.test('\u{1F600}'));
out.push(String(/a\/b/g), new RegExp('a/b').source, new RegExp('').source, /x/gimsuy.flags, /x/dg.hasIndices, /x/g.global, /x/.sticky);
out.push(/a(?=b)/.exec('ab')[0], /a(?!b)/.exec('abac').index, /[^]/.test('\n'), /[\d-x]/.test('-'), /\cJ/.test('\n'));
var s = /x/y; s.lastIndex = 1; out.push(s.test('ax'), s.lastIndex, s.test('ax'), s.lastIndex);
out.push('aBc'.replace(/b/i, function (m, o, str) { return '[' + m + o + str + ']'; }), 'abcabc'.replaceAll(/b/g, 'X'));
try { 'a'.replaceAll(/a/, 'b'); } catch (e) { out.push(e.name); }
try { new RegExp('('); } catch (e) { out.push(e.name); }
try { new RegExp('a', 'gg'); } catch (e) { out.push(e.name); }
out.push(Object.prototype.toString.call(/x/), /x/ instanceof RegExp, typeof /x/.exec, RegExp.prototype.toString.call(/a/g));
out.push('x'.match({ [Symbol.match]: function (s) { return 'custom' + s; } }));
var d = /(?<y>\d{4})/d.exec('in 2024'); out.push(d.indices[0].join(), d.indices.groups.y.join());
out.join('|')
"#
        ),
        Value::String(
            r#"12-ab|12|ab|3|ab|xx 12-ab yy|3||bbb|a[bbac]c|02/01/2020|<x>|1,22,333||2|-1|a|b|c|a|b|c|a|b|c|1|0|11,23|true|1|true|2|false|0|true|true|false|true|true|false|42|17|cc|true|true|false|/a\/b/g|a\/b|(?:)|gimsuy|true|true|false|a|2|true|true|true|true|2|false|0|a[B1aBc]c|aXcaXc|TypeError|SyntaxError|SyntaxError|[object RegExp]|true|function|/a/g|customx|3,7|3,7"#.into()
        )
    );
}

#[test]
fn symbol_keys_support_accessors_attributes_and_descriptors() {
    assert_eq!(
        evaluate(
            r#"
var out = [];
var s = Symbol('k'), t = Symbol();
var o = { get [s]() { return 'g' + this.x; }, set [s](v) { this.x = v; }, x: 1, [t]: 5 };
out.push(o[s], (o[s] = 7, o.x), o[t], Object.keys(o).join(), Object.getOwnPropertySymbols(o).length);
var d = Object.getOwnPropertyDescriptor(o, s);
out.push(typeof d.get, typeof d.set, d.enumerable, d.configurable);
Object.defineProperty(o, t, { value: 9, writable: false, enumerable: false, configurable: false });
var e = Object.getOwnPropertyDescriptor(o, t);
out.push(e.value, e.writable, e.enumerable, e.configurable);
'use strict';
out.push(delete o[t], o[t], Reflect.ownKeys(o).length, t in o, o.hasOwnProperty(t), Object.prototype.propertyIsEnumerable.call(o, t));
class C { static get [Symbol.species]() { return 4; } get [s]() { return 'cg'; } static [t]() { return 'sm'; } *[Symbol.iterator]() { yield 1; yield 2; } }
out.push(C[Symbol.species], new C()[s], C[t](), [...new C()].join(), C.prototype[Symbol.iterator].name);
var spread = { ...{ [s]: 1 }, ...{ [t]: 2 } };
out.push(spread[s], spread[t], Object.assign({}, { [s]: 3 })[s]);
out.push(Object.getOwnPropertyNames(o).join(), JSON.stringify(o), Object.prototype.toString.call({ [Symbol.toStringTag]: 'Z' }));
var fz = Object.freeze({ [s]: 1 }); fz[s] = 2; out.push(fz[s], Object.isFrozen(fz));
async function* ag() { yield 1; }
out.push(typeof ag()[Symbol.asyncIterator], [][Symbol.iterator] === [].values, 'ab'[Symbol.iterator]().next().value);
out.push(Symbol.prototype[Symbol.toStringTag], Object.getOwnPropertyDescriptor(Map.prototype, Symbol.toStringTag) === undefined);
out.join('|')
"#
        ),
        Value::String(
            r#"g1|7|5|x|2|function|function|true|true|9|false|false|false|false|9|3|true|true|false|4|cg|sm|1,2|[Symbol.iterator]|1|2|3|x|{"x":7}|[object Z]|1|true|function|true|a|Symbol|false"#.into()
        )
    );
}

#[test]
fn anonymous_functions_and_classes_are_named_by_their_binding_or_key() {
    assert_eq!(
        evaluate(
            r#"
var out = [];
var a = function () {}; out.push(a.name);
let b = () => {}; out.push(b.name);
const c = class {}; out.push(c.name);
var d; d = function () {}; out.push(d.name);
var o = { e: function () {}, f: () => {}, g: class {}, ['h' + 1]: function () {}, [Symbol('sy')]: function () {}, get i() { return 1; } };
out.push(o.e.name, o.f.name, o.g.name, o.h1.name, Object.getOwnPropertyDescriptor(o, 'i').get.name);
var [p = function () {}, q = () => {}, r = class {}] = [];
out.push(p.name, q.name, r.name);
var { s = function () {}, t: u = () => {} } = {};
out.push(s.name, u.name);
function fn(v = function () {}, w = class {}) { return v.name + w.name; }
out.push(fn());
var x1; [x1 = function () {}] = []; out.push(x1.name);
var x2; ({ x2 = () => {} } = {}); out.push(x2.name);
var l1 = null; l1 ??= function () {}; out.push(l1.name);
var l2 = 0; l2 ||= () => {}; out.push(l2.name);
class K { static sf = function () {}; if1 = () => {}; #pm = function () {}; static m() {} getPm() { return this.#pm.name; } }
out.push(K.sf.name, new K().if1.name, new K().getPm(), K.m.name);
var cls = class Named {}; out.push(cls.name);
var cc = class { static name() {} }; out.push(typeof cc.name);
out.push((function () {}).name === '', (() => {}).name === '', (class {}).name === '');
out.push(Object.getOwnPropertyDescriptor(a, 'name').configurable, Object.getOwnPropertyDescriptor(a, 'name').writable);
var bound = a.bind(null); out.push(bound.name);
var sym = Symbol('desc'); var o2 = { [sym]() {} };
out.push(o2[sym].name);
let ng = function* () {}; out.push(ng.name);
let na = async () => {}; out.push(na.name);
out.join('|')
"#
        ),
        Value::String(
            r#"a|b|c|d|e|f|g|h1|get i|p|q|r|s|u|vw|x1|x2|l1|l2|sf|if1|#pm|m|Named|function|true|true|true|true|false|bound a|[desc]|ng|na"#.into()
        )
    );
}

#[test]
fn identifiers_decode_unicode_escapes_but_never_become_keywords() {
    assert_eq!(
        evaluate(
            r#"
var out = [];
var \u0061bc = 5; out.push(abc, \u{61}bc);
var o = { \u0069f: 1, br\u0065ak: 2, \u0061sync: 3, get: 4 };
out.push(o.if, o.\u0062reak, o.async);
var v\u0061r_ = 7; out.push(v\u0061r_);
class \u0041 { m\u0031() { return 'm1'; } }
out.push(new A().m1());
try { eval('var v\\u0061r = 1;'); out.push('no'); } catch (e) { out.push(e.name); }
try { eval('\\u0069f (1) {}'); out.push('no'); } catch (e) { out.push(e.name); }
try { eval('var \\u0069f;'); out.push('no'); } catch (e) { out.push(e.name); }
var \u0061sync = 9; out.push(async);
function f(\u0061, b) { return a + b; } out.push(f(1, 2));
var \u{1D49C} = 4; out.push(\u{1D49C});
out.join('|')
"#
        ),
        Value::String("5|5|1|2|3|7|m1|SyntaxError|SyntaxError|SyntaxError|9|3|4".into())
    );
}

#[test]
fn private_names_are_checked_for_duplicates_references_and_delete() {
    assert_eq!(
        evaluate(
            r#"
var out = [];
function bad(src) { try { new Function(src); return 'ok'; } catch (e) { return e.name; } }
out.push(bad('class C { #x; m() { delete this.#x; } }'));
out.push(bad('class C { #x; m() { delete (this.#x); } }'));
out.push(bad('class C { #x; m() { delete this.#x.y; } }'));
out.push(bad('class C { #x; #x; }'));
out.push(bad('class C { get #x() {} set #x(v) {} }'));
out.push(bad('class C { get #x() {} static set #x(v) {} }'));
out.push(bad('class C { #constructor; }'));
out.push(bad('class C { m() { this.#y; } }'));
out.push(bad('class C { #y; m() { class D { n(o) { return o.#y; } } } }'));
out.push(bad('class C extends (o.#x) { #x }'));
out.push(bad('function f() { return this.#x; }'));
out.push(bad('class C { #x; static has(o) { return #x in o; } }'));
out.join('|')
"#
        ),
        Value::String("SyntaxError|SyntaxError|ok|SyntaxError|ok|SyntaxError|SyntaxError|SyntaxError|ok|SyntaxError|SyntaxError|ok".into())
    );
}

#[test]
fn lexical_redeclarations_are_early_errors_in_every_scope() {
    assert_eq!(
        evaluate(
            r#"
var out = [];
function bad(src) { try { new Function(src); return 'ok'; } catch (e) { return e.name; } }
out.push(bad('let a; let a;'));
out.push(bad('let a; var a;'));
out.push(bad('var a; let a;'));
out.push(bad('{ let a; { var a; } }'));
out.push(bad('{ let a; { let a; } }'));
out.push(bad('{ function f() {} function f() {} }'));
out.push(bad('"use strict"; { function f() {} function f() {} }'));
out.push(bad('{ function* f() {} function f() {} }'));
out.push(bad('function f() {} var f; function f() {}'));
out.push(bad('let f; function f() {}'));
out.push(bad('switch (0) { case 1: let a; default: let a; }'));
out.push(bad('switch (0) { case 1: function f() {} default: var f }'));
out.push(bad('try {} catch (e) { let e; }'));
out.push(bad('try {} catch (e) { var e; }'));
out.push(bad('(function (a) { let a; })'));
out.push(bad('(function (a) { var a; })'));
out.push(bad('class A {} class A {}'));
out.push(bad('class A {} var A;'));
out.push(bad('{ class A {} } var A;'));
out.join('|')
"#
        ),
        Value::String("SyntaxError|SyntaxError|SyntaxError|SyntaxError|ok|ok|SyntaxError|SyntaxError|ok|SyntaxError|SyntaxError|SyntaxError|SyntaxError|ok|SyntaxError|ok|SyntaxError|SyntaxError|ok".into())
    );
}

#[test]
fn numeric_literals_support_separators_and_legacy_octal() {
    assert_eq!(
        evaluate(
            r#"
var out = [];
function t(src) { try { return String(new Function('return ' + src)()); } catch (e) { return e.name; } }
out.push(1_000, 0xF_F, 0b1_0, 0o1_7, 1_0.5_5, 1e1_0, .5_5);
['1_', '1__0', '0_1', '0x_1', '1._5', '1_.5', '1e_1', '1_e1', '0b1_', '017', '019', '08.5', '"use strict"; 017', '010 + 1', '09e1', '07.5', '0.5_1'].forEach(function (s) { out.push(t(s)); });
out.join('|')
"#
        ),
        Value::String("1000|255|2|15|10.55|10000000000|0.55|SyntaxError|SyntaxError|SyntaxError|SyntaxError|SyntaxError|SyntaxError|SyntaxError|SyntaxError|SyntaxError|15|19|8.5|use strict|9|90|SyntaxError|0.51".into())
    );
}

/// Runs `source` and returns whether it finished (value or error) without panicking.
fn survives(source: &str) -> bool {
    std::panic::catch_unwind(|| {
        let _ = Realm::new().eval(source, &mut ());
    })
    .is_ok()
}

#[test]
fn hostile_inputs_fail_cleanly_within_bounded_time() {
    let started = std::time::Instant::now();
    let deep_parens = format!("{}1{}", "(".repeat(100_000), ")".repeat(100_000));
    let deep_array = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    let deep_blocks = format!("{}{}", "{".repeat(100_000), "}".repeat(100_000));
    let deep_json = format!(
        "JSON.parse('{}1{}')",
        "[".repeat(200_000),
        "]".repeat(200_000)
    );
    let many_alternations = format!(
        "new RegExp('{}x', 'g').test('y'.repeat(10000))",
        "(a|".repeat(5_000) + &")".repeat(5_000)
    );
    let cases: Vec<String> = vec![
        deep_parens,
        deep_array,
        deep_blocks,
        deep_json,
        many_alternations,
        "var s = 'x'; for (var i = 0; i < 40; i++) s += s; s.length".into(),
        "new Array(4294967295).join('x')".into(),
        "'a'.repeat(2**31)".into(),
        "'a'.padStart(2**30, 'bc')".into(),
        "var a = []; a[4294967294] = 1; a.length".into(),
        "var a = []; a.length = 4294967295; a.push(1)".into(),
        "[].concat.apply([], new Array(100000).fill([1,2,3,4,5,6,7,8,9,10]))".into(),
        "(function f() { return f(); })()".into(),
        "(function* g() { yield* g(); })().next()".into(),
        "async function f() { await f(); } f()".into(),
        "var o = {}; o.o = o; JSON.stringify(o)".into(),
        "var o = {}; for (var i = 0; i < 100000; i++) o['k' + i] = i; Object.keys(o).length".into(),
        "/(a*)*b/.test('a'.repeat(100))".into(),
        "/(?:a+)+$/.test('a'.repeat(60) + '!')".into(),
        "'x'.replace(/x/g, '$'.repeat(100000))".into(),
        "'abc'.split(/(?:)/u, 4294967295).length".into(),
        "new Date(8.64e15 + 1).getTime()".into(),
        "new Date(NaN).toISOString()".into(),
        "String.fromCodePoint(1114112)".into(),
        "new RegExp('[', 'u')".into(),
        "new RegExp('(?<a>x)(?<a>y)')".into(),
        "'\\u{110000}'".into(),
        "var \\u{110000} = 1".into(),
        "`${`${`${`".into(),
        "class A extends A {}".into(),
        "class A { static { return } }".into(),
        "function f(a = b, b) {} f()".into(),
        "for (const x of (function* () { while (true) yield 1; })()) ;".into(),
        "Array.from({ length: 2 ** 32 })".into(),
        "Array.prototype.fill.call({ length: 2 ** 53 - 1 }, 0)".into(),
        "label: label: ;".into(),
        "0b2 + 0xg + 1__0 + 08n".into(),
        "'\\u00'".into(),
        "/(?<=a)+/.test('a')".into(),
        "/\\p{Lu}/u.test('A') + /\\p{Nope}/u".into(),
    ];
    for case in &cases {
        let shown: String = case.chars().take(60).collect();
        assert!(survives(case), "panicked on {shown}");
    }
    assert!(
        started.elapsed().as_secs() < 60,
        "hostile inputs took {:?}",
        started.elapsed()
    );
}

#[test]
fn mutated_programs_never_panic_the_parser_or_runtime() {
    const SEEDS: &[&str] = &[
        "class A { #p = 1; static s = 2; get g() { return this.#p; } set g(v) { this.#p = v; } *gen() { yield 1; } async am() { await 1; } }",
        "const { a, b: [c, ...d], ...e } = { a: 1, b: [2, 3, 4], f: 5 }; let [x = 1, , y] = [undefined, 2, 3];",
        "function* g() { const r = yield 1; try { yield r; } finally { yield 3; } } for (const v of g()) v;",
        "async function f() { for await (const x of [1, Promise.resolve(2)]) await x; } f().then(() => 1, () => 2);",
        "label: for (var i = 0; i < 3; i++) { switch (i) { case 1: continue label; default: break label; } }",
        "const m = new Map([[1, 2]]); const s = new Set([1, 2]); [...m, ...s].map((q) => q).filter(Boolean).reduce((p, q) => p + q, 0);",
        "'aXbxc'.replace(/(?<n>x)/gi, '[$<n>$1$&]').split(/(x)/i).join(',').match(/\\w+/g);",
        "new Date(2020, 1, 29, 12).toISOString() + new Date('2020-02-30').getTime() + Date.UTC(2000, 0);",
        "JSON.stringify({ a: [1, { b: 2 }], c: 'x' }, null, 2) + JSON.parse('{\"k\":[1,2,{\"z\":null}]}').k.length;",
        "var o = { get a() { return 1; }, set a(v) {}, ['c' + 1]: 2, __proto__: null, async *ag() {} }; Object.entries(o);",
        "`t${1 + 1}u${[1, 2].map((v) => `<${v}>`).join('')}`; String.raw`a\\n${1}`;",
        "try { null.x; } catch ({ message }) { message; } finally { 1; } throw new TypeError('x', { cause: 1 });",
        "var s = Symbol('d'); var o = { [s]: 1, [Symbol.iterator]: function* () { yield 1; } }; [...o]; Object.getOwnPropertySymbols(o);",
        "0x1f + 0b101 + 0o17 + 1_000 + .5e-3 + 017 + 08.5; a?.b?.[c]?.(d) ?? e; x ||= 1; y &&= 2; z ??= 3; 2 ** 3 ** 2;",
        "\\u0061bc = 1; var \\u{62}\\u0063 = 2; ({ \\u0069f: 1 }).if;",
    ];
    const SNIPPETS: &[&str] = &[
        "(",
        ")",
        "{",
        "}",
        "[",
        "]",
        ";",
        ",",
        "=>",
        "...",
        "?.",
        "??",
        "`",
        "${",
        "'",
        "\"",
        "/",
        "/(",
        "\\u",
        "\\",
        "#",
        "@",
        "yield",
        "await",
        "async",
        "function",
        "class",
        "super",
        "new.target",
        "import(",
        "x => x",
        "let ",
        "var ",
        "const ",
        "delete ",
        "typeof ",
        "in ",
        "of ",
        "static ",
        "get ",
        "set ",
        "*",
        "**",
        "<<",
        ">>>",
        "0x",
        "1e",
        "1_",
        ".5",
        "08",
        "\u{2028}",
        "\u{feff}",
        "\0",
        "\u{1f600}",
        "é",
        "\u{d7ff}",
        "/*",
        "*/",
        "//",
        "<!--",
        "-->",
    ];
    // xorshift: deterministic so a failure reproduces.
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = move |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % bound as u64) as usize
    };
    let started = std::time::Instant::now();
    for round in 0..600 {
        let mut text: String = SEEDS[next(SEEDS.len())].to_owned();
        for _ in 0..1 + next(4) {
            let chars: Vec<char> = text.chars().collect();
            let at = next(chars.len() + 1);
            match next(4) {
                0 => text = chars[..at].iter().collect(),
                1 => {
                    let end = (at + 1 + next(8)).min(chars.len());
                    text = chars[..at].iter().chain(chars[end..].iter()).collect();
                }
                2 => {
                    let snippet = SNIPPETS[next(SNIPPETS.len())];
                    text = chars[..at].iter().collect::<String>()
                        + snippet
                        + &chars[at..].iter().collect::<String>();
                }
                _ => {
                    let other = SEEDS[next(SEEDS.len())];
                    text = chars[..at].iter().collect::<String>() + other;
                }
            }
        }
        assert!(survives(&text), "round {round} panicked on {text:?}");
    }
    assert!(
        started.elapsed().as_secs() < 120,
        "fuzzing took {:?}",
        started.elapsed()
    );
}

#[test]
fn tagged_templates_pass_frozen_cooked_and_raw_strings_once_per_site() {
    assert_eq!(
        evaluate(
            r#"
function t(s, ...v) { return s.join('|') + '#' + v.join(',') + '#' + s.raw.join('|') + '#' + Object.isFrozen(s) + Object.isFrozen(s.raw); }
var out = [];
out.push(t`a${1}b\n${2}c`);
out.push(t`\u{zz}${1}\xg`);
function id(s) { return s; }
function f() { return id`x`; }
out.push(f() === f(), id`x` === id`x`);
var o = { m(s, a) { return this === o ? 'ok' + a : 'bad'; } };
out.push(o.m`q${5}`);
out.push(String.raw`a\n${1}bA`);
out.push(String.raw`line1
line2`.length);
out.push(`x${1}y`);
out.push(id`a\u{zz}`[0] === undefined, id`a\u{zz}`.raw[0]);
try { eval('`\\u{zz}`'); out.push('no'); } catch (e) { out.push(e.name); }
out.join('|')
"#
        ),
        Value::String(r#"a|b
|c#1,2#a|b\n|c#truetrue||#1#\u{zz}|\xg#truetrue|true|false|ok5|a\n1bA|11|x1y|true|a\u{zz}|SyntaxError"#.into())
    );
}

#[test]
fn prelude_provides_modern_array_set_promise_and_error_apis() {
    assert_eq!(
        evaluate(
            r#"
var out = [];
out.push([1, 2, 3].toReversed().join(), [3, 1, 2].toSorted().join(), [1, 2, 3].toSpliced(1, 1, 'a', 'b').join(), [1, 2, 3].with(-1, 9).join());
var g = Object.groupBy([1, 2, 3, 4], function (n) { return n % 2 ? 'odd' : 'even'; });
out.push(Object.keys(g).join(), g.odd.join(), Map.groupBy([1, 2, 3], function (n) { return n > 1; }).get(true).join());
out.push(String.raw`a\n${1}b`, 'x'.anchor('q"r'), 'abc'.isWellFormed());
var a = new Set([1, 2, 3]), b = new Set([2, 3, 4]);
out.push([...a.union(b)].join(), [...a.intersection(b)].join(), [...a.difference(b)].join(), [...a.symmetricDifference(b)].join());
out.push(a.isSubsetOf(new Set([1, 2, 3, 4])), a.isSupersetOf(new Set([1])), a.isDisjointFrom(new Set([9])));
var o = {}; o.__defineGetter__('x', function () { return 7; });
out.push(o.x, typeof o.__lookupGetter__('x'));
var e = new AggregateError([new Error('a')], 'many');
out.push(e instanceof Error, e.errors.length, e.message, e.name, Error.isError(e), Error.isError({}));
out.push(new WeakRef(o).deref() === o, typeof FinalizationRegistry);
out.push(RegExp.escape('a.b*c'), RegExp.escape('1a'));
var r = Promise.withResolvers();
out.push(typeof r.resolve, typeof Promise.try, typeof Promise.allSettled, typeof Promise.any);
out.push(typeof __gustDefineGlobal);
out.join('|')
"#
        ),
        Value::String(r#"3,2,1|1,2,3|1,a,b,3|1,2,9|odd,even|1,3|2,3|a\n1b|<a name="q&quot;r">x</a>|true|1,2,3,4|2,3|1|1,4|true|true|true|7|function|true|1|many|AggregateError|true|false|true|function|\x61\.b\*c|\x31a|function|function|function|function|undefined"#.into())
    );
}

#[test]
fn object_create_applies_property_descriptors() {
    assert_eq!(
        evaluate(
            r#"
var out = [];
var o = Object.create({ p: 1 }, { a: { value: 2, enumerable: true }, b: { get: function () { return 3; } } });
out.push(o.a, o.b, o.p, Object.keys(o).join(), Object.getOwnPropertyNames(o).join());
var d = Object.create(null, undefined);
out.push(Object.getPrototypeOf(d));
try { Object.create(null, null); } catch (e) { out.push(e.name); }
var o2 = Object.defineProperties({}, { x: { value: 1, writable: true }, y: { value: 2 } });
out.push(Object.getOwnPropertyNames(o2).join(), o2.x, o2.y);
out.join('|')
"#
        ),
        Value::String("2|3|1|a|a,b||TypeError|x,y|1|2".into())
    );
}

#[test]
fn proxy_traps_intercept_property_access_calls_and_reflection() {
    assert_eq!(
        evaluate(
            r#"
var out = [];
var log = [];
var target = { a: 1, b: 2 };
var p = new Proxy(target, {
  get(t, k, r) { log.push('get:' + String(k)); return k in t ? t[k] : 'dflt'; },
  set(t, k, v) { log.push('set:' + k); t[k] = v * 2; return true; },
  has(t, k) { log.push('has:' + k); return k !== 'hidden' && k in t; },
  deleteProperty(t, k) { log.push('del:' + k); delete t[k]; return true; },
  ownKeys(t) { log.push('keys'); return Reflect.ownKeys(t); },
  getPrototypeOf() { return Array.prototype; },
});
out.push(p.a, p.zzz);
p.c = 5;
out.push(target.c, 'a' in p, 'hidden' in p);
delete p.a;
out.push(Object.keys(p).join(), p instanceof Array);
out.push(log.join(','));
var fp = new Proxy(function (a, b) { return a + b; }, {
  apply(t, thisArg, args) { return 'applied:' + t(...args); },
  construct(t, args) { return { made: args.length }; },
});
out.push(typeof fp, fp(1, 2), new fp(1, 2, 3).made);
var plain = new Proxy({}, {});
plain.x = 1;
out.push(plain.x, Array.isArray(new Proxy([], {})), typeof plain);
var r = Proxy.revocable({}, {});
r.revoke();
try { r.proxy.x; } catch (e) { out.push(e.name); }
try { Proxy({}, {}); } catch (e) { out.push(e.name); }
try { new Proxy(1, {}); } catch (e) { out.push(e.name); }
var arrp = new Proxy([1, 2, 3], {});
out.push(arrp.length, arrp.map(function (x) { return x * 2; }).join());
out.join('|')
"#
        ),
        Value::String(
            "1|dflt|10|true|false|b,c|true|get:a,get:zzz,set:c,has:a,has:hidden,del:a,keys|function|applied:3|3|1|true|object|TypeError|TypeError|TypeError|3|2,4,6"
                .into()
        )
    );
}
