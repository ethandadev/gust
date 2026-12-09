use crate::{nanos, net, render};
use std::ffi::{c_char, c_void, CStr, CString};
use std::panic::catch_unwind;
use std::slice;
use std::time::{Duration, Instant};

extern "C" {
    fn gust_run_browser(url: *const c_char, setup_ns: u64);
    fn gust_run_renderer();
    fn gust_verify_renderer(path: *const c_char) -> i32;
    fn gust_write_png(path: *const c_char, pixels: *const u8, width: usize, height: usize) -> bool;

    fn gust_set_page(
        context: *mut c_void,
        url: *const u8,
        url_len: usize,
        content_type: *const u8,
        content_type_len: usize,
        body: *const u8,
        body_len: usize,
        status: u16,
        restricts_scripts: bool,
        headers_ns: u64,
        fetch_ns: u64,
    );
    fn gust_set_pixels(
        context: *mut c_void,
        pixels: *mut u8,
        len: usize,
        title: *const u8,
        title_len: usize,
        scroll_y: f64,
        content_height: f64,
        parse_ns: u64,
        script_ns: u64,
        style_ns: u64,
        layout_ns: u64,
        raster_ns: u64,
        render_ns: u64,
        timer_delay_ms: i64,
    );
    fn gust_add_link(
        context: *mut c_void,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        href: *const u8,
        href_len: usize,
    );
    fn gust_add_hit(context: *mut c_void, x: f64, y: f64, width: f64, height: f64, element: usize);
    fn gust_set_error(context: *mut c_void, message: *const u8, len: usize);
    fn gust_add_external_script(context: *mut c_void, slot: usize, src: *const u8, len: usize);
    fn gust_set_script_source(context: *mut c_void, source: *const u8, len: usize);
}

pub fn run_browser(url: &str, setup: Duration) -> Result<(), String> {
    let url = CString::new(url).map_err(|_| "URL contains a NUL byte")?;
    // AppKit runs on the main thread, and retains its own copy of the URL.
    unsafe { gust_run_browser(url.as_ptr(), nanos(setup)) };
    Ok(())
}

pub fn run_renderer() -> Result<(), String> {
    // The XPC service listener owns this thread until the service exits.
    unsafe { gust_run_renderer() };
    Err("renderer listener exited".into())
}

pub fn verify_renderer(path: &str) -> Result<(), String> {
    let path = CString::new(path).map_err(|_| "probe path contains a NUL byte")?;
    // The native verifier reads the string synchronously and reports the result.
    match unsafe { gust_verify_renderer(path.as_ptr()) } {
        0 => Ok(()),
        _ => Err("renderer verification failed".into()),
    }
}

pub fn write_png(path: &str, pixels: &[u8], width: u32, height: u32) -> Result<(), String> {
    let output = CString::new(path).map_err(|_| "PNG path contains a NUL byte")?;
    let (width, height) = (width as usize, height as usize);
    let expected = width
        .checked_mul(height)
        .and_then(|count| count.checked_mul(4));
    if expected != Some(pixels.len()) {
        return Err("PNG dimensions do not match the pixel buffer".into());
    }

    // ImageIO consumes the borrowed pixel buffer before returning.
    if unsafe { gust_write_png(output.as_ptr(), pixels.as_ptr(), width, height) } {
        Ok(())
    } else {
        Err(format!("could not write PNG to {path}"))
    }
}

#[no_mangle]
extern "C" fn gust_rust_load(url: *const c_char, context: *mut c_void) {
    let result = catch_unwind(|| {
        if url.is_null() {
            return Err("missing URL".into());
        }
        // The native caller supplies a live NUL-terminated UTF-8 string and context.
        let url = unsafe { CStr::from_ptr(url) }
            .to_str()
            .map_err(|_| "URL is not valid UTF-8")?;
        let before_fetch = Instant::now();
        let page = net::fetch(url)?;
        unsafe {
            gust_set_page(
                context,
                page.url.as_ptr(),
                page.url.len(),
                page.content_type.as_ptr(),
                page.content_type.len(),
                page.body.as_ptr(),
                page.body.len(),
                page.status,
                page.restricts_scripts,
                page.headers_elapsed.map_or(0, nanos),
                nanos(before_fetch.elapsed()),
            )
        };
        Ok::<(), String>(())
    });
    report_error(context, result, "page loader stopped unexpectedly");
}

#[no_mangle]
extern "C" fn gust_rust_open_document(
    body: *const u8,
    len: usize,
    scripts_allowed: bool,
    context: *mut c_void,
) -> *mut c_void {
    let result = catch_unwind(|| {
        if body.is_null() && len != 0 {
            return Err("missing document bytes".into());
        }
        // NSData owns the buffer for the duration of this call, and the parser
        // retains its own DOM.
        let body = if len == 0 {
            &[]
        } else {
            unsafe { slice::from_raw_parts(body, len) }
        };
        render::RenderDocument::prepare(body, scripts_allowed)
    });
    match result {
        Ok(Ok(document)) => Box::into_raw(Box::new(document)).cast(),
        Ok(Err(error)) => {
            report_error(context, Ok(Err(error)), "document could not be opened");
            std::ptr::null_mut()
        }
        Err(error) => {
            report_error(context, Err(error), "document could not be opened");
            std::ptr::null_mut()
        }
    }
}

#[no_mangle]
extern "C" fn gust_rust_might_request_scripts(body: *const u8, len: usize) -> bool {
    if body.is_null() || !(7..=8 * 1024 * 1024).contains(&len) {
        return false;
    }
    let bytes = unsafe { slice::from_raw_parts(body, len) };
    bytes
        .windows(7)
        .any(|bytes| bytes.eq_ignore_ascii_case(b"<script"))
        && bytes
            .windows(3)
            .any(|bytes| bytes.eq_ignore_ascii_case(b"src"))
}

#[no_mangle]
extern "C" fn gust_rust_collect_scripts(document: *const c_void, context: *mut c_void) {
    if document.is_null() {
        return;
    }
    // A panic must not unwind into the Objective-C caller.
    let _ = catch_unwind(|| {
        // The renderer serializes use of this document.
        let document = unsafe { &*document.cast::<render::RenderDocument>() };
        for (slot, src) in document.external_scripts().take(8) {
            unsafe { gust_add_external_script(context, slot, src.as_ptr(), src.len()) };
        }
    });
}

#[no_mangle]
extern "C" fn gust_rust_fetch_script(
    document_url: *const c_char,
    src: *const u8,
    len: usize,
    context: *mut c_void,
) {
    let result = catch_unwind(|| {
        if document_url.is_null() {
            return Err("missing document URL".into());
        }
        let document_url = unsafe { CStr::from_ptr(document_url) }
            .to_str()
            .map_err(|_| "invalid document URL")?;
        if len == 0 || src.is_null() {
            return Err("empty script URL".into());
        }
        let src = std::str::from_utf8(unsafe { slice::from_raw_parts(src, len) })
            .map_err(|_| "invalid script URL")?;
        let source = net::fetch_script(document_url, src)?;
        unsafe { gust_set_script_source(context, source.as_ptr(), source.len()) };
        Ok(())
    });
    report_error(context, result, "script fetch stopped unexpectedly");
}

#[no_mangle]
extern "C" fn gust_rust_provide_script(
    document: *mut c_void,
    slot: usize,
    source: *const u8,
    len: usize,
) {
    if document.is_null() || source.is_null() || len == 0 || len > 256 * 1024 {
        return;
    }
    // A panic must not unwind into the Objective-C caller.
    let _ = catch_unwind(|| {
        if let Ok(source) = std::str::from_utf8(unsafe { slice::from_raw_parts(source, len) }) {
            let document = unsafe { &mut *document.cast::<render::RenderDocument>() };
            document.provide_script(slot, source);
        }
    });
}

#[no_mangle]
extern "C" fn gust_rust_close_document(document: *mut c_void) {
    if !document.is_null() {
        // The renderer service relinquishes its sole ownership here.
        unsafe { drop(Box::from_raw(document.cast::<render::RenderDocument>())) };
    }
}

#[no_mangle]
extern "C" fn gust_rust_click_document(document: *mut c_void, node: usize, trusted: bool) -> bool {
    if document.is_null() {
        return false;
    }
    let result = catch_unwind(|| {
        // XPC keeps the document alive and serializes DOM events with paint.
        let document = unsafe { &mut *document.cast::<render::RenderDocument>() };
        document.click(node, trusted)
    });
    result.unwrap_or(false)
}

#[no_mangle]
extern "C" fn gust_rust_paint_document(
    document: *mut c_void,
    width: u32,
    height: u32,
    scale: f64,
    scroll_y: f64,
    report_initial: bool,
    context: *mut c_void,
) {
    if document.is_null() {
        report_error(context, Ok(Err("no open document".into())), "");
        return;
    }
    let result = catch_unwind(|| {
        // The renderer serializes painting and replacement for each handle.
        let document = unsafe { &mut *document.cast::<render::RenderDocument>() };
        let before_render = Instant::now();
        if !report_initial {
            document.run_due_timers();
        }
        document.run_scripts();
        if report_initial {
            for error in document.script_errors() {
                eprintln!("page script: {error}");
            }
        }
        let frame = document.paint_at(width, height, scale, scroll_y)?;
        let trace = frame.timings;
        let title = frame.title.as_deref().unwrap_or("");
        let pixels = frame.pixels.into_boxed_slice();
        let len = pixels.len();
        let pixels = Box::into_raw(pixels) as *mut u8;
        // Native code takes ownership of the pixels and copies the title and link strings.
        unsafe {
            gust_set_pixels(
                context,
                pixels,
                len,
                title.as_ptr(),
                title.len(),
                frame.scroll_y,
                frame.content_height,
                if report_initial {
                    nanos(trace.parse)
                } else {
                    0
                },
                if report_initial {
                    nanos(trace.script)
                } else {
                    0
                },
                nanos(trace.style),
                nanos(trace.layout),
                nanos(trace.raster),
                nanos(before_render.elapsed()),
                document.next_timer_delay().map_or(-1, |delay| {
                    delay.as_millis().saturating_add(1).min(i64::MAX as u128) as i64
                }),
            );
            for link in &frame.links {
                gust_add_link(
                    context,
                    link.x,
                    link.y,
                    link.width,
                    link.height,
                    link.href.as_ptr(),
                    link.href.len(),
                );
            }
            for hit in &frame.hits {
                gust_add_hit(context, hit.x, hit.y, hit.width, hit.height, hit.element);
            }
        }
        Ok::<(), String>(())
    });
    report_error(context, result, "renderer stopped unexpectedly");
}

#[no_mangle]
extern "C" fn gust_drop_pixels(pixels: *mut u8, len: usize) {
    if pixels.is_null() {
        return;
    }
    // NSData's deallocator returns the unique allocation given to gust_set_pixels.
    unsafe {
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
            pixels, len,
        )))
    };
}

fn report_error(
    context: *mut c_void,
    result: std::thread::Result<Result<(), String>>,
    panic_message: &str,
) {
    let error = match result {
        Ok(Ok(())) => return,
        Ok(Err(message)) => message,
        Err(_) => panic_message.into(),
    };
    // The native callback copies the message before returning.
    unsafe { gust_set_error(context, error.as_ptr(), error.len()) };
}

#[cfg(test)]
#[path = "../tests/support/ffi.rs"]
mod ffi_tests;
