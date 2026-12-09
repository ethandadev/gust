//! Direct and indirect `eval`, and the `Function` constructor.

use super::{failure, text};

#[test]
fn direct_eval_sees_and_changes_the_surrounding_scope() {
    assert_eq!(
        text("function f() { var x = 5; return eval('x + 1'); } f()"),
        "6"
    );
    assert_eq!(text("function f(a) { return eval('a * 2'); } f(21)"), "42");
    assert_eq!(
        text("function f() { let y = 1; eval('y = 2'); return y; } f()"),
        "2"
    );
    assert_eq!(
        text("function f() { const k = 3; return (() => eval('k + 1'))(); } f()"),
        "4"
    );
    assert_eq!(
        text("function f() { return eval('this.v'); } f.call({ v: 9 })"),
        "9"
    );
    assert_eq!(
        text("class A { m() { return eval('this.constructor.name'); } } new A().m()"),
        "A"
    );
    assert_eq!(
        text("function f() { return eval('arguments.length'); } f(1, 2, 3)"),
        "3"
    );
    assert_eq!(
        text("function f() { return eval('new.target === undefined'); } f()"),
        "true"
    );
}

#[test]
fn sloppy_direct_eval_declares_vars_in_the_calling_function() {
    assert_eq!(
        text("function f() { eval('var z = 7'); return z; } f()"),
        "7"
    );
    assert_eq!(
        text("function f() { eval('function g() { return 4; }'); return g(); } f()"),
        "4"
    );
    assert_eq!(text("var out; { eval('var q = 1'); out = q; } out"), "1");
    assert_eq!(
        text("function f() { 'use strict'; eval('var z = 7'); return typeof z; } f()"),
        "undefined"
    );
    assert_eq!(
        text("function f() { eval('let w = 7'); return typeof w; } f()"),
        "undefined"
    );
}

#[test]
fn indirect_eval_runs_in_the_global_scope() {
    assert_eq!(
        text("var g = 'global'; function f() { var g = 'local'; return (0, eval)('g'); } f()"),
        "global"
    );
    assert_eq!(
        text("function f() { var g2 = 1; var e = eval; return e('typeof g2'); } f()"),
        "undefined"
    );
    assert_eq!(text("(0, eval)('var made = 1'); made"), "1");
    assert_eq!(text("(0, eval)('this') === globalThis"), "true");
}

#[test]
fn eval_reports_syntax_errors_as_catchable_exceptions() {
    assert_eq!(
        text("try { eval('var ='); } catch (e) { e.constructor.name }"),
        "SyntaxError"
    );
    assert_eq!(text("eval(42)"), "42");
    assert_eq!(text("eval('1;2;3')"), "3");
    assert_eq!(text("eval('')"), "undefined");
}

#[test]
fn function_constructor_builds_global_scope_functions() {
    assert_eq!(text("new Function('a', 'b', 'return a + b')(2, 3)"), "5");
    assert_eq!(text("Function('return 7')()"), "7");
    assert_eq!(text("new Function('a, b', 'return a * b')(3, 4)"), "12");
    assert_eq!(
        text("new Function('...r', 'return r.length')(1, 2, 3)"),
        "3"
    );
    assert_eq!(text("new Function('a = 2', 'return a')()"), "2");
    assert_eq!(text("new Function().length"), "0");
    assert_eq!(text("new Function('a', 'b', 'return 1').length"), "2");
    assert_eq!(text("new Function('return 1').name"), "anonymous");
    assert_eq!(
        text("function f() { var local = 1; return new Function('return typeof local')(); } f()"),
        "undefined"
    );
    assert_eq!(text("new Function('return this')() === globalThis"), "true");
    assert_eq!(text("var gv = 11; new Function('return gv')()"), "11");
    assert_eq!(text("new Function('return typeof arguments')()"), "object");
    assert_eq!(
        text("new Function('a', 'return a').constructor === Function"),
        "true"
    );
    assert_eq!(
        text("Object.getPrototypeOf(new Function()) === Function.prototype"),
        "true"
    );
}

#[test]
fn function_constructor_validates_its_source() {
    assert_eq!(
        text("try { new Function('a', '}) ; (function(){') } catch (e) { e.constructor.name }"),
        "SyntaxError"
    );
    assert_eq!(
        text("try { new Function('a b', 'return 1') } catch (e) { e.constructor.name }"),
        "SyntaxError"
    );
    assert_eq!(
        text("try { new Function('a', 'let a;') } catch (e) { e.constructor.name }"),
        "SyntaxError"
    );
    assert!(failure("new Function('return 1 +')()").contains("Syntax"));
}

#[test]
fn function_to_string_returns_source_text() {
    assert_eq!(
        text("function add(a, b) { return a + b; } add.toString()"),
        "function add(a, b) { return a + b; }"
    );
    assert_eq!(text("(x => x * 2).toString()"), "x => x * 2");
    assert_eq!(
        text("({ m(a) { return a; } }).m.toString()"),
        "m(a) { return a; }"
    );
    assert_eq!(
        text("class K { constructor() {} }; K.toString()"),
        "class K { constructor() {} }"
    );
    assert_eq!(
        text("new Function('a', 'b', 'return a').toString()"),
        "function anonymous(a,b\n) {\nreturn a\n}"
    );
    assert_eq!(
        text("Math.max.toString().includes('[native code]')"),
        "true"
    );
    assert_eq!(
        text("async function af() {} af.toString()"),
        "async function af() {}"
    );
    assert_eq!(
        text("function* gen() { yield 1; } gen.toString()"),
        "function* gen() { yield 1; }"
    );
}

#[test]
fn direct_eval_corner_cases() {
    // Global code: vars and functions become globals.
    assert_eq!(
        text("eval('var gx = 3; function gf() { return gx; }'); gf() + globalThis.gx"),
        "6"
    );
    // Block scoped declarations stay inside the eval.
    assert_eq!(text("eval('let hidden = 1'); typeof hidden"), "undefined");
    assert_eq!(text("eval('const k = 2; k * 3')"), "6");
    // Nested scopes and closures created by eval keep the caller's variables alive.
    assert_eq!(
        text("function mk() { var n = 10; return eval('(function () { return ++n; })'); } const inc = mk(); inc(); inc()"),
        "12"
    );
    // Only the plain name `eval` makes a direct call.
    assert_eq!(
        text("function f() { var v = 'local'; var o = { eval }; return typeof o.eval('typeof v'); } var v = 'global'; f()"),
        "string"
    );
    assert_eq!(
        text("function f() { var v = 'local'; return [eval('v'), (0, eval)('v'), (eval)('v')].join(); } var v = 'global'; f()"),
        "local,global,local"
    );
    // A user-defined eval is an ordinary function.
    assert_eq!(
        text("function f() { var eval = function (s) { return 'mine:' + s; }; return eval('x'); } f()"),
        "mine:x"
    );
    // Strictness is inherited and can be declared by the eval code itself.
    assert_eq!(
        text("function f() { 'use strict'; try { eval('undeclared = 1'); return 'no'; } catch (e) { return e.constructor.name; } } f()"),
        "ReferenceError"
    );
    assert_eq!(
        text("function f() { eval(\"'use strict'; var inner = 1\"); return typeof inner; } f()"),
        "undefined"
    );
    // Inside generators and async functions.
    assert_eq!(
        text("function* g() { var a = 5; yield eval('a + 1'); } g().next().value"),
        "6"
    );
    assert_eq!(
        text(
            "var r; (async function () { var a = 7; r = await eval('Promise.resolve(a)'); })(); r"
        ),
        "undefined"
    );
    // Errors thrown by the eval code reach the caller and carry a stack.
    assert_eq!(
        text("function f() { try { eval('null.x'); } catch (e) { return typeof e.stack; } } f()"),
        "string"
    );
    assert_eq!(
        text("function f() { try { eval('throw new Error(\"boom\")'); } catch (e) { return e.message; } } f()"),
        "boom"
    );
    // Eval of eval, and eval creating a binding another eval sees.
    assert_eq!(
        text("function f() { eval('var shared = 4'); return eval('shared + 1'); } f()"),
        "5"
    );
    assert_eq!(
        text("function f() { return eval('eval(\"1 + 2\")'); } f()"),
        "3"
    );
    // A `let` in the function conflicts with an eval `var` of the same name.
    assert_eq!(
        text("function f() { let clash = 1; try { eval('var clash = 2'); } catch (e) { return e.constructor.name; } } f()"),
        "SyntaxError"
    );
    // Parameters and the arguments object are visible and writable.
    assert_eq!(text("function f(p) { eval('p = 9'); return p; } f(1)"), "9");
    assert_eq!(
        text("function f(a, b) { return eval('arguments[1]'); } f(1, 'two')"),
        "two"
    );
}

#[test]
fn an_embedder_can_forbid_compiling_strings_for_every_eval_form() {
    struct NoEval;
    impl gust_js::Host for NoEval {
        fn allow_string_compilation(&self) -> Result<(), String> {
            Err("eval blocked by policy".into())
        }
    }
    let mut host = NoEval;
    for source in [
        "eval('1')",
        "(0, eval)('1')",
        "function f() { var x = 1; return eval('x'); } f()",
        "new Function('return 1')",
    ] {
        let mut realm = gust_js::Realm::new();
        let error = realm.eval(source, &mut host).unwrap_err().to_string();
        assert!(
            error.contains("eval blocked by policy"),
            "{source}: {error}"
        );
    }
    let mut realm = gust_js::Realm::new();
    // Non-string arguments are returned as they are, without compiling anything.
    assert_eq!(
        realm.eval("eval(7)", &mut host).unwrap(),
        gust_js::Value::Number(7.0)
    );
}
