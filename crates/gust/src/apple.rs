use crate::nanos;
use gust_net::net;
use gust_render as render;
use std::ffi::{c_char, c_void, CStr, CString};
use std::panic::catch_unwind;
use std::slice;
use std::time::{Duration, Instant};

/// Linked stylesheets and modules collected per document. Scripts have their own budget in
/// the renderer (64 external scripts).
const MAX_STYLESHEETS: usize = 16;
const MAX_MODULES: usize = 16;
/// One external script or stylesheet body handed to the renderer.
const MAX_RESOURCE_BYTES: usize = 16 * 1024 * 1024;

extern "C" {
    fn gust_run_browser(url: *const c_char, setup_ns: u64);
    fn gust_run_renderer();
    fn gust_verify_renderer(path: *const c_char) -> i32;
    fn gust_verify_page_socket() -> i32;
    fn gust_verify_mse(path: *const c_char) -> i32;
    fn gust_verify_live_import() -> i32;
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
        csp: *const u8,
        csp_len: usize,
        restricts_scripts: bool,
        restricts_styles: bool,
        restricts_forms: bool,
        restricts_sockets: bool,
        restricts_media: bool,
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
    fn gust_add_video(
        context: *mut c_void,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        element: usize,
        source: *const u8,
        len: usize,
        muted: bool,
        controls: bool,
    );
    fn gust_set_error(context: *mut c_void, message: *const u8, len: usize);
    fn gust_add_external_resource(
        context: *mut c_void,
        slot: usize,
        kind: u8,
        src: *const u8,
        len: usize,
    );
    fn gust_set_resource_source(context: *mut c_void, source: *const u8, len: usize);
    fn gust_set_resource_url(context: *mut c_void, url: *const u8, len: usize);
    fn gust_add_module_import(
        context: *mut c_void,
        request: u32,
        importer: *const u8,
        importer_len: usize,
        specifier: *const u8,
        specifier_len: usize,
    );
    fn gust_add_script_error(context: *mut c_void, message: *const u8, len: usize);
    fn gust_add_script_fetch(
        context: *mut c_void,
        token: u32,
        url: *const u8,
        url_len: usize,
        cors: u8,
    );
    fn gust_set_buffered_video(context: *mut c_void, bytes: *const u8, len: usize);
    fn gust_set_module_response(
        context: *mut c_void,
        url: *const u8,
        url_len: usize,
        source: *const u8,
        source_len: usize,
    );
    fn gust_add_module_dependency(context: *mut c_void, specifier: *const u8, len: usize);
    fn gust_add_cookie_write(context: *mut c_void, value: *const u8, len: usize);
    fn gust_add_socket_command(
        context: *mut c_void,
        kind: u8,
        id: u32,
        value: *const u8,
        len: usize,
        code: u16,
    );
    fn gust_set_form_input(context: *mut c_void, value: *const u8, len: usize, password: bool);
    fn gust_set_form_action(context: *mut c_void, action: *const u8, len: usize, post: bool);
    fn gust_add_form_field(
        context: *mut c_void,
        name: *const u8,
        name_len: usize,
        value: *const u8,
        value_len: usize,
    );
}

/// The renderer hands out each document as an opaque pointer. A null pointer is refused.
fn document_mut<'a>(document: *mut c_void) -> Option<&'a mut render::RenderDocument> {
    // SAFETY: Non-null handles come from `gust_rust_open_document` and stay live until
    // `gust_rust_close_document`, and the renderer serializes use of each handle.
    unsafe { document.cast::<render::RenderDocument>().as_mut() }
}

fn document_ref<'a>(document: *const c_void) -> Option<&'a render::RenderDocument> {
    // SAFETY: See `document_mut`.
    unsafe { document.cast::<render::RenderDocument>().as_ref() }
}

/// Borrows a NUL-terminated UTF-8 string from the native caller, or None when it is null
/// or not UTF-8.
fn c_str<'a>(text: *const c_char) -> Option<&'a str> {
    if text.is_null() {
        return None;
    }
    // SAFETY: The native caller passes a live NUL-terminated string for the call.
    unsafe { CStr::from_ptr(text) }.to_str().ok()
}

/// Borrows `len` bytes from the native caller. An empty slice needs no pointer, and a
/// nonempty length with a null pointer is refused.
fn byte_slice<'a>(data: *const u8, len: usize) -> Option<&'a [u8]> {
    if len == 0 {
        return Some(&[]);
    }
    if data.is_null() || len > isize::MAX as usize {
        return None;
    }
    // SAFETY: The native caller owns `len` readable bytes for the duration of the call.
    Some(unsafe { slice::from_raw_parts(data, len) })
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

pub fn verify_page_socket() -> Result<(), String> {
    match unsafe { gust_verify_page_socket() } {
        0 => Ok(()),
        _ => Err("browser WebSocket verification failed".into()),
    }
}

pub fn verify_mse(path: &str) -> Result<(), String> {
    let path = CString::new(path).map_err(|_| "media path contains a NUL byte")?;
    match unsafe { gust_verify_mse(path.as_ptr()) } {
        0 => Ok(()),
        _ => Err("MediaSource playback verification failed".into()),
    }
}

pub fn verify_live_import() -> Result<(), String> {
    match unsafe { gust_verify_live_import() } {
        0 => Ok(()),
        _ => Err("live module import verification failed".into()),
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
    load_page(url, context, net::browse);
}

#[no_mangle]
extern "C" fn gust_rust_load_from(
    url: *const c_char,
    initiator: *const c_char,
    context: *mut c_void,
) {
    load_page(url, context, |url| {
        let initiator = c_str(initiator).ok_or("navigation initiator is not valid UTF-8")?;
        net::browse_from(url, initiator)
    });
}

#[no_mangle]
extern "C" fn gust_rust_post_form(
    url: *const c_char,
    document_url: *const c_char,
    body: *const c_char,
    context: *mut c_void,
) {
    load_page(url, context, |url| {
        let document_url = c_str(document_url).ok_or("form document URL is not valid UTF-8")?;
        let body = c_str(body).ok_or("form data is not valid UTF-8")?;
        net::submit_form(url, document_url, body)
    });
}

fn load_page(
    url: *const c_char,
    context: *mut c_void,
    fetch: impl FnOnce(&str) -> Result<net::Response, String> + std::panic::UnwindSafe,
) {
    let result = catch_unwind(|| {
        // The native caller supplies a live NUL-terminated UTF-8 string and context.
        let url = c_str(url).ok_or("URL is not valid UTF-8")?;
        let before_fetch = Instant::now();
        let page = fetch(url)?;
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
                page.csp.as_ptr(),
                page.csp.len(),
                page.restricts_scripts,
                page.restricts_styles,
                page.restricts_forms,
                page.restricts_sockets,
                page.restricts_media,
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
    url: *const u8,
    url_len: usize,
    csp: *const u8,
    csp_len: usize,
    cookies: *const u8,
    cookies_len: usize,
    context: *mut c_void,
) -> *mut c_void {
    let result = catch_unwind(|| {
        // NSData owns the buffer for the duration of this call, and the parser
        // retains its own DOM.
        let body = byte_slice(body, len).ok_or("document body pointer is null")?;
        // An empty URL and policy describe a document that did not come from the network.
        let text = |bytes: *const u8, len: usize| {
            if len == 0 {
                return Ok(String::new());
            }
            byte_slice(bytes, len)
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .map(str::to_owned)
                .ok_or("document security context is not valid UTF-8")
        };
        let url = text(url, url_len)?;
        let context = render::SecurityContext {
            user_agent: if url.is_empty() {
                String::new()
            } else {
                gust_net::useragent::user_agent_for(&url)
            },
            url,
            csp: text(csp, csp_len)?,
            cookies: text(cookies, cookies_len)?,
        };
        render::RenderDocument::prepare_in(body, scripts_allowed, &context)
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
extern "C" fn gust_rust_might_request_resources(body: *const u8, len: usize) -> bool {
    if !(5..=8 * 1024 * 1024).contains(&len) {
        return false;
    }
    let Some(bytes) = byte_slice(body, len) else {
        return false;
    };
    let mut has_script = false;
    for (offset, byte) in bytes.iter().enumerate() {
        if *byte != b'<' {
            continue;
        }
        let tail = &bytes[offset + 1..];
        if tail
            .get(..4)
            .is_some_and(|tag| tag.eq_ignore_ascii_case(b"link"))
        {
            return true;
        }
        has_script |= tail
            .get(..6)
            .is_some_and(|tag| tag.eq_ignore_ascii_case(b"script"));
    }
    has_script
        && (bytes
            .windows(3)
            .any(|text| text.eq_ignore_ascii_case(b"src"))
            || bytes
                .windows(6)
                .any(|text| text.eq_ignore_ascii_case(b"module")))
}

#[no_mangle]
extern "C" fn gust_rust_collect_resources(
    document: *const c_void,
    styles_allowed: bool,
    context: *mut c_void,
) {
    let _ = catch_unwind(|| {
        // The renderer serializes use of this document.
        let Some(document) = document_ref(document) else {
            return;
        };
        // Kind 0 is a plain script; 4 and 5 are `crossorigin` (anonymous / use-credentials) and
        // must be fetched with a CORS check.
        for fetch in document.external_script_fetches() {
            let kind = match fetch.cors {
                None => 0,
                Some(render::CrossOrigin::Anonymous) => 4,
                Some(render::CrossOrigin::UseCredentials) => 5,
            };
            unsafe {
                gust_add_external_resource(
                    context,
                    fetch.slot,
                    kind,
                    fetch.url.as_ptr(),
                    fetch.url.len(),
                )
            };
        }
        if styles_allowed {
            for (slot, href) in document.external_stylesheets().take(MAX_STYLESHEETS) {
                unsafe { gust_add_external_resource(context, slot, 1, href.as_ptr(), href.len()) };
            }
        }
        for (slot, inline, input) in document.module_requests().take(MAX_MODULES) {
            unsafe {
                gust_add_external_resource(
                    context,
                    slot,
                    if inline { 3 } else { 2 },
                    input.as_ptr(),
                    input.len(),
                )
            };
        }
    });
}

#[no_mangle]
extern "C" fn gust_rust_fetch_module(
    document_url: *const c_char,
    url: *const c_char,
    context: *mut c_void,
) {
    let result = catch_unwind(|| {
        let document_url = c_str(document_url).ok_or("invalid document URL")?;
        let url = c_str(url).ok_or("invalid module URL")?;
        let (resolved, source) = net::fetch_browser_module(document_url, url)?;
        unsafe {
            gust_set_module_response(
                context,
                resolved.as_ptr(),
                resolved.len(),
                source.as_ptr(),
                source.len(),
            )
        };
        Ok(())
    });
    report_error(context, result, "module fetch stopped unexpectedly");
}

#[no_mangle]
extern "C" fn gust_rust_module_dependencies(
    source: *const u8,
    len: usize,
    context: *mut c_void,
) -> bool {
    catch_unwind(|| {
        if len > 256 * 1024 {
            return false;
        }
        let Some(bytes) = byte_slice(source, len) else {
            return false;
        };
        let Ok(source) = std::str::from_utf8(bytes) else {
            return false;
        };
        let Ok(specifiers) = crate::js::module_dependencies(source) else {
            return false;
        };
        if specifiers.len() > 32 {
            return false;
        }
        for specifier in specifiers {
            unsafe { gust_add_module_dependency(context, specifier.as_ptr(), specifier.len()) };
        }
        true
    })
    .unwrap_or(false)
}

#[no_mangle]
extern "C" fn gust_rust_provide_module(document: *mut c_void, slot: usize, key: *const c_char) {
    let _ = catch_unwind(|| {
        let (Some(key), Some(document)) = (c_str(key), document_mut(document)) else {
            return;
        };
        document.provide_module_entry(slot, key);
    });
}

#[no_mangle]
extern "C" fn gust_rust_provide_module_source(
    document: *mut c_void,
    key: *const c_char,
    source: *const u8,
    len: usize,
) {
    if len > 256 * 1024 {
        return;
    }
    let _ = catch_unwind(|| {
        let (Some(key), Some(bytes), Some(document)) =
            (c_str(key), byte_slice(source, len), document_mut(document))
        else {
            return;
        };
        let Ok(source) = std::str::from_utf8(bytes) else {
            return;
        };
        document.provide_module_source(key, source);
    });
}

#[no_mangle]
extern "C" fn gust_rust_provide_module_edge(
    document: *mut c_void,
    importer: *const c_char,
    specifier: *const c_char,
    resolved: *const c_char,
) {
    let _ = catch_unwind(|| {
        let (Some(importer), Some(specifier), Some(resolved), Some(document)) = (
            c_str(importer),
            c_str(specifier),
            c_str(resolved),
            document_mut(document),
        ) else {
            return;
        };
        document.provide_module_edge(importer, specifier, resolved);
    });
}

#[no_mangle]
extern "C" fn gust_rust_fetch_resource(
    document_url: *const c_char,
    src: *const u8,
    len: usize,
    stylesheet: bool,
    cors: u8,
    context: *mut c_void,
) {
    let result = catch_unwind(|| {
        let document_url = c_str(document_url).ok_or("invalid document URL")?;
        if len == 0 {
            return Err("empty resource URL".into());
        }
        let src = byte_slice(src, len)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .ok_or("invalid resource URL")?;
        let source = if stylesheet {
            net::fetch_browser_resource(document_url, src, true)?
        } else if cors != 0 {
            let (url, source) = gust_net::fetch::fetch_script(document_url, src, cors == 2)
                .map_err(String::from)?;
            unsafe { gust_set_resource_url(context, url.as_ptr(), url.len()) };
            source
        } else {
            let (url, source) = net::fetch_browser_module(document_url, src)?;
            unsafe { gust_set_resource_url(context, url.as_ptr(), url.len()) };
            source
        };
        unsafe { gust_set_resource_source(context, source.as_ptr(), source.len()) };
        Ok(())
    });
    report_error(context, result, "resource fetch stopped unexpectedly");
}

#[no_mangle]
extern "C" fn gust_rust_provide_script_url(document: *mut c_void, slot: usize, url: *const c_char) {
    if url.is_null() {
        return;
    }
    let Ok(url) = (unsafe { CStr::from_ptr(url) }).to_str() else {
        return;
    };
    let Some(document) = document_mut(document) else {
        return;
    };
    document.provide_script_url(slot, url);
}

#[no_mangle]
extern "C" fn gust_rust_drain_module_imports(document: *mut c_void, context: *mut c_void) {
    let _ = catch_unwind(|| {
        let Some(document) = document_mut(document) else {
            return;
        };
        for request in document.drain_module_imports() {
            unsafe {
                gust_add_module_import(
                    context,
                    request.id,
                    request.referrer.as_ptr(),
                    request.referrer.len(),
                    request.specifier.as_ptr(),
                    request.specifier.len(),
                );
            }
        }
    });
}

/// Reports the script and policy errors recorded since the last call.
#[no_mangle]
extern "C" fn gust_rust_drain_script_errors(document: *mut c_void, context: *mut c_void) {
    let _ = catch_unwind(|| {
        let Some(document) = document_mut(document) else {
            return;
        };
        for message in document.take_new_script_errors() {
            unsafe { gust_add_script_error(context, message.as_ptr(), message.len()) };
        }
    });
}

/// Hands the external scripts that script inserted since the last call to the browser, which
/// fetches each one. `cors` is 0 for a plain load, 1 for `crossorigin="anonymous"` and 2 for
/// `use-credentials`.
#[no_mangle]
extern "C" fn gust_rust_drain_script_fetches(document: *mut c_void, context: *mut c_void) {
    let _ = catch_unwind(|| {
        let Some(document) = document_mut(document) else {
            return;
        };
        for fetch in document.drain_script_fetches() {
            let cors = match fetch.cors {
                None => 0,
                Some(render::CrossOrigin::Anonymous) => 1,
                Some(render::CrossOrigin::UseCredentials) => 2,
            };
            unsafe {
                gust_add_script_fetch(
                    context,
                    fetch.token,
                    fetch.url.as_ptr(),
                    fetch.url.len(),
                    cors,
                )
            };
        }
    });
}

/// Delivers an inserted script's source and final URL, or an `error` message when `url` is null.
#[no_mangle]
extern "C" fn gust_rust_complete_inserted_script(
    document: *mut c_void,
    token: u32,
    source: *const u8,
    len: usize,
    url: *const c_char,
    error: *const c_char,
) -> bool {
    catch_unwind(|| {
        let Some(document) = document_mut(document) else {
            return false;
        };
        let fetched = match (c_str(url), byte_slice(source, len)) {
            (Some(url), Some(bytes)) if error.is_null() => std::str::from_utf8(bytes)
                .map(|source| (source, url))
                .map_err(|_| "The script is not valid UTF-8"),
            _ => Err(c_str(error).unwrap_or("The script could not be loaded")),
        };
        document.complete_inserted_script(token, fetched)
    })
    .unwrap_or(false)
}

#[no_mangle]
extern "C" fn gust_rust_complete_module_import(
    document: *mut c_void,
    request: u32,
    key: *const c_char,
    error: *const c_char,
) -> bool {
    catch_unwind(|| {
        let response = if !key.is_null() && error.is_null() {
            unsafe { CStr::from_ptr(key) }
                .to_str()
                .map_err(|_| "Invalid module key")
        } else if !error.is_null() {
            Err(unsafe { CStr::from_ptr(error) }
                .to_str()
                .unwrap_or("Module load failed"))
        } else {
            Err("Module load failed")
        };
        let Some(document) = document_mut(document) else {
            return false;
        };
        document.complete_module_import(request, response)
    })
    .unwrap_or(false)
}

#[no_mangle]
extern "C" fn gust_rust_form_input(
    document: *const c_void,
    node: usize,
    context: *mut c_void,
) -> bool {
    catch_unwind(|| {
        let Some(document) = document_ref(document) else {
            return false;
        };
        if !document.is_editable_input(node) {
            return false;
        }
        let value = document.input_value(node).unwrap_or_default();
        unsafe {
            gust_set_form_input(
                context,
                value.as_ptr(),
                value.len(),
                document.input_is_password(node),
            )
        };
        true
    })
    .unwrap_or(false)
}

#[no_mangle]
extern "C" fn gust_rust_form_set_input(
    document: *mut c_void,
    node: usize,
    value: *const u8,
    len: usize,
) -> bool {
    catch_unwind(|| {
        if len > 64 * 1024 {
            return false;
        }
        let Some(value) = byte_slice(value, len) else {
            return false;
        };
        let Ok(value) = std::str::from_utf8(value) else {
            return false;
        };
        let Some(document) = document_mut(document) else {
            return false;
        };
        document.set_input_value(node, value.to_owned()).is_ok()
    })
    .unwrap_or(false)
}

#[no_mangle]
extern "C" fn gust_rust_form_submission(
    document: *const c_void,
    node: usize,
    implicit: bool,
    context: *mut c_void,
) -> bool {
    catch_unwind(|| {
        let Some(document) = document_ref(document) else {
            return false;
        };
        let Some(submission) = document.form_submission(node, implicit) else {
            return false;
        };
        unsafe {
            gust_set_form_action(
                context,
                submission.action.as_ptr(),
                submission.action.len(),
                matches!(submission.method, render::FormMethod::Post),
            );
            for (name, value) in &submission.fields {
                gust_add_form_field(
                    context,
                    name.as_ptr(),
                    name.len(),
                    value.as_ptr(),
                    value.len(),
                );
            }
        }
        true
    })
    .unwrap_or(false)
}

#[no_mangle]
extern "C" fn gust_rust_provide_resource(
    document: *mut c_void,
    slot: usize,
    source: *const u8,
    len: usize,
    stylesheet: bool,
) {
    if len > 0 && len <= MAX_RESOURCE_BYTES {
        let _ = catch_unwind(|| {
            let Some(source) =
                byte_slice(source, len).and_then(|bytes| std::str::from_utf8(bytes).ok())
            else {
                return;
            };
            let Some(document) = document_mut(document) else {
                return;
            };
            if stylesheet {
                document.provide_stylesheet(slot, source);
            } else {
                document.provide_script(slot, source);
            }
        });
    }
}

#[no_mangle]
extern "C" fn gust_rust_warm_up() {
    // Lay out and paint a tiny fixed document so Core Text font discovery and glyph caches
    // are populated before the first real page. Failure only skips the warm-up.
    let _ = catch_unwind(|| {
        if let Ok(document) = render::RenderDocument::new(
            b"<!doctype html><title>Gust</title><h1>Gust</h1><p>Warm <b>up</b> text.</p>",
            false,
        ) {
            let _ = document.paint(64, 64, 1.0);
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
    let result = catch_unwind(|| {
        // XPC keeps the document alive and serializes DOM events with paint.
        let Some(document) = document_mut(document) else {
            return false;
        };
        document.click(node, trusted)
    });
    result.unwrap_or(false)
}

/// Browser process: the cookies a script at `url` may read, written into `buffer`. Returns the
/// byte length, which can exceed `capacity` (nothing is then written).
#[no_mangle]
extern "C" fn gust_rust_document_cookies(
    url: *const c_char,
    buffer: *mut u8,
    capacity: usize,
) -> usize {
    catch_unwind(|| {
        let Some(url) = c_str(url) else {
            return 0;
        };
        let cookies = net::document_cookie(url);
        if cookies.len() <= capacity && !buffer.is_null() {
            // SAFETY: The caller provides `capacity` writable bytes.
            unsafe { buffer.copy_from_nonoverlapping(cookies.as_ptr(), cookies.len()) };
        }
        cookies.len()
    })
    .unwrap_or(0)
}

/// Browser process: applies a page's `document.cookie` assignment to the cookie jar.
#[no_mangle]
extern "C" fn gust_rust_set_document_cookie(url: *const c_char, value: *const c_char) -> bool {
    catch_unwind(|| match (c_str(url), c_str(value)) {
        (Some(url), Some(value)) => net::set_document_cookie(url, value),
        _ => false,
    })
    .unwrap_or(false)
}

/// Renderer process: hands the cookie writes a page made to `gust_add_cookie_write`.
#[no_mangle]
extern "C" fn gust_rust_drain_cookie_writes(document: *mut c_void, context: *mut c_void) {
    let _ = catch_unwind(|| {
        let Some(document) = document_mut(document) else {
            return;
        };
        for write in document.drain_cookie_writes() {
            unsafe { gust_add_cookie_write(context, write.as_ptr(), write.len()) };
        }
    });
}

#[no_mangle]
extern "C" fn gust_rust_drain_sockets(document: *mut c_void, context: *mut c_void) {
    let _ = catch_unwind(|| {
        let Some(document) = document_mut(document) else {
            return;
        };
        for command in document.drain_websocket_commands() {
            let (kind, id, text, code) = match command {
                render::WebSocketCommand::Open { id, url } => (0, id, url, 0),
                render::WebSocketCommand::Send { id, text } => (1, id, text, 0),
                render::WebSocketCommand::Close { id, code, reason } => (2, id, reason, code),
            };
            unsafe { gust_add_socket_command(context, kind, id, text.as_ptr(), text.len(), code) };
        }
    });
}

#[no_mangle]
extern "C" fn gust_rust_video_event(
    document: *mut c_void,
    node: usize,
    source: *const c_char,
    kind: u8,
    current_time: f64,
    duration: f64,
    paused: bool,
    ended: bool,
    ready_state: u8,
    network_state: u8,
) -> bool {
    catch_unwind(|| {
        use render::VideoPlaybackEvent as Event;
        let Some(source) = c_str(source) else {
            return false;
        };
        let event = match kind {
            0 => Event::LoadedMetadata,
            1 => Event::Play,
            2 => Event::Playing,
            3 => Event::Pause,
            4 => Event::TimeUpdate,
            5 => Event::Ended,
            6 => Event::Error,
            _ => return false,
        };
        let Some(document) = document_mut(document) else {
            return false;
        };
        document.update_video_playback(
            node,
            source,
            render::VideoPlaybackState {
                current_time,
                duration,
                paused,
                ended,
                ready_state,
                network_state,
            },
            event,
        )
    })
    .unwrap_or(false)
}

#[no_mangle]
extern "C" fn gust_rust_buffered_video(
    document: *const c_void,
    node: usize,
    key: *const c_char,
    context: *mut c_void,
) {
    let _ = catch_unwind(|| {
        let Some(key) = c_str(key) else {
            return;
        };
        let Some(document) = document_ref(document) else {
            return;
        };
        if let Some(bytes) = document.buffered_video(node, key) {
            unsafe { gust_set_buffered_video(context, bytes.as_ptr(), bytes.len()) };
        }
    });
}

#[no_mangle]
extern "C" fn gust_rust_socket_event(
    document: *mut c_void,
    id: u32,
    kind: u8,
    text: *const u8,
    len: usize,
    code: u16,
    clean: bool,
) {
    let _ = catch_unwind(|| {
        if len > 64 * 1024 {
            return;
        }
        let Some(bytes) = byte_slice(text, len) else {
            return;
        };
        let Ok(text) = std::str::from_utf8(bytes) else {
            return;
        };
        let event = match kind {
            0 => render::WebSocketEvent::Open,
            1 => render::WebSocketEvent::Message(text.to_owned()),
            2 => render::WebSocketEvent::Error,
            3 => render::WebSocketEvent::Close {
                code,
                reason: text.to_owned(),
                was_clean: clean,
            },
            _ => return,
        };
        let Some(document) = document_mut(document) else {
            return;
        };
        document.dispatch_websocket_event(id, event);
    });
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
    let result = catch_unwind(|| {
        // The renderer serializes painting and replacement for each handle.
        let document = document_mut(document).ok_or("document handle is null")?;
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
            for video in &frame.videos {
                let rect = &video.rect;
                gust_add_video(
                    context,
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    rect.element,
                    video.source.as_ptr(),
                    video.source.len(),
                    video.muted,
                    video.controls,
                );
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
#[path = "tests/ffi.rs"]
mod ffi_tests;

#[cfg(test)]
mod png_tests {
    use super::write_png;
    use std::process::Command;

    // Pseudo-random but deterministic BGRA pixels with the requested alpha rule.
    fn frame(width: u32, height: u32, alpha: impl Fn(usize) -> u8) -> Vec<u8> {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as u8
        };
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for index in 0..(width * height) as usize {
            // Flat runs with occasional noise exercise both filter and match paths.
            let noisy = index.is_multiple_of(7) || (index / width as usize).is_multiple_of(5);
            let a = alpha(index);
            let channel = |value: u8| (u16::from(value) * u16::from(a) / 255) as u8;
            let (b, g, r) = if noisy {
                (next(), next(), next())
            } else {
                (30, 90, 200)
            };
            pixels.extend([channel(b), channel(g), channel(r), a]);
        }
        pixels
    }

    // Decode through the system's own PNG reader (sips) into a bottom-up or
    // top-down BMP and return RGB triples in top-down order.
    fn decode(png: &std::path::Path) -> (u32, u32, Vec<[u8; 3]>) {
        let bmp = png.with_extension("bmp");
        let status = Command::new("/usr/bin/sips")
            .args(["-s", "format", "bmp"])
            .arg(png)
            .arg("--out")
            .arg(&bmp)
            .output()
            .expect("run sips");
        assert!(status.status.success(), "sips rejected the PNG");
        let data = std::fs::read(&bmp).expect("read bmp");
        let offset = u32::from_le_bytes(data[10..14].try_into().unwrap()) as usize;
        let width = i32::from_le_bytes(data[18..22].try_into().unwrap());
        let height = i32::from_le_bytes(data[22..26].try_into().unwrap());
        let depth = u16::from_le_bytes(data[28..30].try_into().unwrap()) as usize;
        let (w, h) = (width as usize, height.unsigned_abs() as usize);
        let stride = (w * depth).div_ceil(32) * 4;
        let mut out = Vec::with_capacity(w * h);
        for y in 0..h {
            let row = if height < 0 { y } else { h - 1 - y };
            for x in 0..w {
                let i = offset + row * stride + x * depth / 8;
                out.push([data[i + 2], data[i + 1], data[i]]);
            }
        }
        (w as u32, h as u32, out)
    }

    fn roundtrip(name: &str, width: u32, height: u32, alpha: impl Fn(usize) -> u8, exact: bool) {
        let directory =
            std::env::temp_dir().join(format!("gust-png-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let png = directory.join("frame.png");
        let pixels = frame(width, height, alpha);
        write_png(png.to_str().unwrap(), &pixels, width, height).expect("write png");
        let (w, h, decoded) = decode(&png);
        assert_eq!((w, h), (width, height));
        for (index, rgb) in decoded.iter().enumerate() {
            let (b, g, r, a) = (
                pixels[index * 4],
                pixels[index * 4 + 1],
                pixels[index * 4 + 2],
                pixels[index * 4 + 3],
            );
            // Un-premultiplied output of a premultiplied input rounds by a step at most.
            let expected = if a == 255 {
                [r, g, b]
            } else if a == 0 {
                [0, 0, 0]
            } else {
                let up =
                    |c: u8| ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
                [up(r), up(g), up(b)]
            };
            if exact || a == 255 {
                assert_eq!(*rgb, expected, "pixel {index} in {name}");
            }
        }
        std::fs::remove_dir_all(&directory).ok();
    }

    #[test]
    fn opaque_frames_survive_every_band_layout() {
        roundtrip("tiny", 1, 1, |_| 255, true);
        roundtrip("small", 37, 53, |_| 255, true);
        // Large enough to be encoded in parallel bands, with a height that does not divide evenly.
        roundtrip("banded", 800, 603, |_| 255, true);
        roundtrip("wide", 2001, 90, |_| 255, true);
    }

    #[test]
    fn translucent_frames_keep_their_alpha_path() {
        // Only fully opaque pixels are compared byte for byte; the system decoder
        // premultiplies translucent pixels again before writing a BMP.
        roundtrip(
            "translucent",
            64,
            64,
            |i| if i % 3 == 0 { 255 } else { 128 },
            false,
        );
        roundtrip(
            "translucent-banded",
            800,
            603,
            |i| if i % 5 == 0 { 255 } else { 200 },
            false,
        );
    }

    #[test]
    fn existing_output_survives_a_failed_write() {
        let directory = std::env::temp_dir().join(format!("gust-png-keep-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let png = directory.join("frame.png");
        std::fs::write(&png, b"previous screenshot").unwrap();
        // Dimensions that do not match the buffer are rejected before any file is touched.
        assert!(write_png(png.to_str().unwrap(), &[0; 16], 8, 8).is_err());
        assert_eq!(std::fs::read(&png).unwrap(), b"previous screenshot");
        std::fs::remove_dir_all(&directory).ok();
    }
}
