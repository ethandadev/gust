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
    gust_rust_post_form(null(), null(), null(), context);
    gust_rust_post_form(
        c"https://example.com/".as_ptr(),
        null(),
        c"a=b".as_ptr(),
        context,
    );
    gust_rust_post_form(
        c"https://example.com/".as_ptr(),
        c"https://example.com/".as_ptr(),
        null(),
        context,
    );
    gust_rust_fetch_resource(null(), null(), 0, false, 0, context);
    gust_rust_fetch_resource(
        c"https://example.com/".as_ptr(),
        null(),
        4,
        true,
        0,
        context,
    );
    gust_rust_fetch_resource(null(), b"a.js".as_ptr(), 4, false, 0, context);
    gust_rust_fetch_resource(null(), b"a.js".as_ptr(), 4, false, 2, context);
    gust_rust_fetch_module(null(), null(), context);
    gust_rust_fetch_module(c"https://example.com/".as_ptr(), null(), context);
    gust_rust_collect_resources(null(), true, context);
    gust_rust_provide_resource(null_mut(), 0, b"x".as_ptr(), 1, false);
    gust_rust_provide_script_url(null_mut(), 0, c"https://example.com/".as_ptr());
    gust_rust_provide_module(null_mut(), 0, c"key".as_ptr());
    gust_rust_provide_module_source(null_mut(), c"key".as_ptr(), b"x".as_ptr(), 1);
    gust_rust_provide_module_edge(null_mut(), c"a".as_ptr(), c"b".as_ptr(), c"c".as_ptr());
    gust_rust_drain_module_imports(null_mut(), context);
    gust_rust_drain_script_fetches(null_mut(), context);
    gust_rust_drain_script_errors(null_mut(), context);
    assert!(!gust_rust_complete_inserted_script(
        null_mut(),
        1,
        b"x".as_ptr(),
        1,
        null(),
        null()
    ));
    gust_rust_drain_sockets(null_mut(), context);
    gust_rust_drain_cookie_writes(null_mut(), context);
    assert_eq!(gust_rust_document_cookies(null(), null_mut(), 0), 0);
    assert!(!gust_rust_set_document_cookie(null(), null()));
    gust_rust_buffered_video(null(), 0, c"key".as_ptr(), context);
    gust_rust_socket_event(null_mut(), 0, 0, null(), 0, 0, true);
    gust_rust_close_document(null_mut());
    gust_drop_pixels(null_mut(), 0);
    gust_rust_paint_document(null_mut(), 10, 10, 1.0, 0.0, true, context);

    assert!(!gust_rust_click_document(null_mut(), 0, true));
    assert!(!gust_rust_form_input(null(), 0, context));
    assert!(!gust_rust_form_set_input(null_mut(), 0, b"x".as_ptr(), 1));
    assert!(!gust_rust_form_submission(null(), 0, true, context));
    assert!(!gust_rust_complete_module_import(
        null_mut(),
        0,
        null(),
        null()
    ));
    assert!(!gust_rust_module_dependencies(null(), 4, context));
    assert!(!gust_rust_video_event(
        null_mut(),
        0,
        c"https://example.com/".as_ptr(),
        0,
        0.0,
        0.0,
        true,
        false,
        0,
        0
    ));
    assert!(!gust_rust_video_event(
        null_mut(),
        0,
        null(),
        0,
        0.0,
        0.0,
        true,
        false,
        0,
        0
    ));
    assert!(!gust_rust_might_request_resources(null(), 100));
    // A nonzero length with no bytes cannot open a document.
    assert!(
        gust_rust_open_document(null(), 5, false, null(), 0, null(), 0, null(), 0, context)
            .is_null()
    );
}

#[test]
fn exported_functions_refuse_invalid_text_and_sizes() {
    let context = null_mut();
    // Bytes that are not UTF-8 must not reach a string constructor.
    let invalid = [0xff_u8, 0xfe];
    let text = std::ffi::CString::new(invalid.to_vec()).unwrap();
    gust_rust_load(text.as_ptr(), context);
    gust_rust_fetch_resource(
        c"https://example.com/".as_ptr(),
        invalid.as_ptr(),
        invalid.len(),
        false,
        1,
        context,
    );
    gust_rust_fetch_module(text.as_ptr(), c"a.js".as_ptr(), context);
    gust_rust_fetch_module(c"https://example.com/".as_ptr(), text.as_ptr(), context);
    gust_rust_post_form(
        c"https://example.com/".as_ptr(),
        text.as_ptr(),
        c"a=b".as_ptr(),
        context,
    );
    assert!(!gust_rust_module_dependencies(
        invalid.as_ptr(),
        invalid.len(),
        context
    ));

    // The scan only runs on bounded, nonempty inputs.
    assert!(!gust_rust_might_request_resources(b"<script".as_ptr(), 6));
    assert!(gust_rust_might_request_resources(
        b"<script src=a.js>".as_ptr(),
        17
    ));
    // An oversized length is refused before any byte is read.
    assert!(!gust_rust_might_request_resources(
        b"x".as_ptr(),
        8 * 1024 * 1024 + 1
    ));
    assert!(!gust_rust_module_dependencies(
        b"x".as_ptr(),
        256 * 1024 + 1,
        context
    ));

    // An empty document opens and closes cleanly.
    let document =
        gust_rust_open_document(null(), 0, false, null(), 0, null(), 0, null(), 0, context);
    assert!(!document.is_null());
    gust_rust_close_document(document);

    // Resources larger than the limit are ignored rather than copied, and a null or
    // non-UTF-8 key never reaches a string constructor.
    let document = gust_rust_open_document(
        b"<p>x</p>".as_ptr(),
        8,
        true,
        null(),
        0,
        null(),
        0,
        null(),
        0,
        context,
    );
    assert!(!document.is_null());
    gust_rust_provide_resource(document, 0, b"x".as_ptr(), 16 * 1024 * 1024 + 1, false);
    gust_rust_provide_resource(document, 0, null(), 4, true);
    gust_rust_provide_module(document, 0, null());
    gust_rust_provide_module(document, 0, text.as_ptr());
    gust_rust_provide_module_source(document, null(), b"x".as_ptr(), 1);
    gust_rust_provide_module_source(document, c"key".as_ptr(), null(), 1);
    gust_rust_provide_module_source(document, c"key".as_ptr(), b"x".as_ptr(), 256 * 1024 + 1);
    gust_rust_provide_module_edge(document, null(), c"b".as_ptr(), c"c".as_ptr());
    gust_rust_provide_module_edge(document, c"a".as_ptr(), text.as_ptr(), c"c".as_ptr());
    gust_rust_socket_event(document, 0, 1, null(), 8, 0, true);
    gust_rust_socket_event(document, 0, 1, invalid.as_ptr(), invalid.len(), 0, true);
    gust_rust_socket_event(document, 0, 1, b"x".as_ptr(), 64 * 1024 + 1, 0, true);
    assert!(!gust_rust_form_set_input(document, 0, null(), 4));
    assert!(!gust_rust_form_set_input(
        document,
        0,
        b"x".as_ptr(),
        64 * 1024 + 1
    ));
    assert!(!gust_rust_video_event(
        document,
        0,
        text.as_ptr(),
        0,
        0.0,
        0.0,
        true,
        false,
        0,
        0
    ));
    gust_rust_close_document(document);
}
