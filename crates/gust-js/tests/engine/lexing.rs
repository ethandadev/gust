use super::{run, text};
use gust_js::Value;

#[test]
fn question_dot_before_a_digit_is_a_conditional_not_optional_chaining() {
    assert_eq!(run("var c = 7, a = null; a?.5:c"), Value::Number(7.0));
    assert_eq!(run("var c = 7, a = 1; a?.5:c"), Value::Number(0.5));
    assert_eq!(run("var a = true; a?.25e1:0"), Value::Number(2.5));
    assert_eq!(text("var a = 0; (a?.5:.7) + ''"), "0.7");
}

#[test]
fn optional_chaining_still_works_with_identifiers_calls_and_brackets() {
    assert_eq!(run("var o = null; o?.x === undefined"), Value::Bool(true));
    assert_eq!(run("var o = {f(){return 3}}; o?.f()"), Value::Number(3.0));
    assert_eq!(run("var o = [4]; o?.[0]"), Value::Number(4.0));
    assert_eq!(run("var f = null; f?.(1) === undefined"), Value::Bool(true));
}

#[test]
fn new_with_a_parenthesized_callee_that_contains_a_call() {
    let setup = "function id(x) { return x; } var box = { C: function (n) { this.n = n; } }; ";
    assert_eq!(
        run(&format!("{setup}new (id(box).C)(5).n")),
        Value::Number(5.0)
    );
    assert_eq!(
        run(&format!("{setup}new (id(box.C))(6).n")),
        Value::Number(6.0)
    );
    assert_eq!(
        run(&format!("{setup}new (id(box)).C(7).n")),
        Value::Number(7.0)
    );
    assert_eq!(run(&format!("{setup}new box.C(8).n")), Value::Number(8.0));
    assert_eq!(
        run("var a = new Uint8Array(1); new (Object.getPrototypeOf(a).constructor)(3).length"),
        Value::Number(3.0)
    );
}
