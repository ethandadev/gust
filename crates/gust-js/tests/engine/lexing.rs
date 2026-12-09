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
