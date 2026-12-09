//! The Objective-C callers pass raw pointers across the FFI boundary. These calls give the
//! exported functions pointers that a buggy or compromised caller could send, and expect a
//! quiet refusal instead of undefined behavior. A null context is safe: Objective-C
//! messages to nil do nothing.

use super::*;
use std::ptr::{null, null_mut};

#[test]
fn exported_functions_refuse_null_pointers() {
    let context = null_mut();
    gust_rust_load(null(), context);
    gust_rust_fetch_script(null(), null(), 0, context);
    gust_rust_fetch_script(c"https://example.com/".as_ptr(), null(), 4, context);
    gust_rust_fetch_script(null(), b"a.js".as_ptr(), 4, context);
    gust_rust_collect_scripts(null(), context);
    gust_rust_provide_script(null_mut(), 0, b"x".as_ptr(), 1);
    gust_rust_close_document(null_mut());
    gust_drop_pixels(null_mut(), 0);
    gust_rust_paint_document(null_mut(), 10, 10, 1.0, 0.0, true, context);

    assert!(!gust_rust_click_document(null_mut(), 0, true));
    assert!(!gust_rust_might_request_scripts(null(), 100));
    // A nonzero length with no bytes cannot open a document.
    assert!(gust_rust_open_document(null(), 5, false, context).is_null());
}

#[test]
fn exported_functions_refuse_invalid_text_and_sizes() {
    let context = null_mut();
    // Bytes that are not UTF-8 must not reach a string constructor.
    let invalid = [0xff_u8, 0xfe];
    let url = std::ffi::CString::new(invalid.to_vec()).unwrap();
    gust_rust_load(url.as_ptr(), context);
    gust_rust_fetch_script(
        c"https://example.com/".as_ptr(),
        invalid.as_ptr(),
        invalid.len(),
        context,
    );

    // The scan only runs on bounded, nonempty inputs.
    assert!(!gust_rust_might_request_scripts(b"<script".as_ptr(), 6));
    assert!(gust_rust_might_request_scripts(
        b"<script src=a.js>".as_ptr(),
        17
    ));
    // An oversized length is refused before any byte is read.
    assert!(!gust_rust_might_request_scripts(
        b"x".as_ptr(),
        8 * 1024 * 1024 + 1
    ));

    // An empty document opens and closes cleanly.
    let document = gust_rust_open_document(null(), 0, false, context);
    assert!(!document.is_null());
    gust_rust_close_document(document);

    // A script larger than the limit is ignored rather than copied.
    let document = gust_rust_open_document(b"<p>x</p>".as_ptr(), 8, true, context);
    assert!(!document.is_null());
    gust_rust_provide_script(document, 0, b"x".as_ptr(), 256 * 1024 + 1);
    gust_rust_close_document(document);
}
