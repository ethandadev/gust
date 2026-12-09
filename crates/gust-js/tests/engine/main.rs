//! Integration tests for the engine's public API (`Realm`, `Host`, `Value`).
//!
//! Each module covers one area; `run` evaluates a script and returns its completion value.

use gust_js::{Realm, Value};

mod bigint;
mod eval_scope;
mod globals;
mod host;
mod intl;
mod iterator_helpers;
mod lexing;
mod limits;
mod stacks;
mod subclassing;
mod text_coding;
mod typed_arrays;

/// Evaluates `source` in a fresh realm and returns the completion value.
pub fn run(source: &str) -> Value {
    match Realm::new().eval(source, &mut ()) {
        Ok(value) => value,
        Err(error) => panic!("script failed: {error}\n--- source ---\n{source}"),
    }
}

/// Evaluates `source` and returns the completion value formatted as a string.
pub fn text(source: &str) -> String {
    run(source).to_js_string()
}

/// Returns the error message of a script that must fail.
pub fn failure(source: &str) -> String {
    match Realm::new().eval(source, &mut ()) {
        Ok(value) => panic!("script should have failed but returned {value:?}\n{source}"),
        Err(error) => error.to_string(),
    }
}
