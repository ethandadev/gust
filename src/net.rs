use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::slice;
use std::sync::OnceLock;
use std::time::Duration;

pub struct Response {
    pub url: String,
    pub status: u16,
    pub content_type: String,
    pub restricts_scripts: bool,
    pub restricts_styles: bool,
    pub restricts_forms: bool,
    pub restricts_sockets: bool,
    pub restricts_media: bool,
    pub body: Vec<u8>,
    pub headers_elapsed: Option<Duration>,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NativeBytes {
    data: *const u8,
    len: usize,
}

impl NativeBytes {
    fn borrowed(bytes: &[u8]) -> Self {
        if bytes.is_empty() {
            return Self::default();
        }

        Self {
            data: bytes.as_ptr(),
            len: bytes.len(),
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct NativeResponse {
    owner: *const c_void,
    url: NativeBytes,
    content_type: NativeBytes,
    body: NativeBytes,
    error: NativeBytes,
    headers_elapsed_nanos: u64,
    status: u16,
    has_headers_elapsed: u8,
    restricts_scripts: u8,
    restricts_styles: u8,
    restricts_forms: u8,
    restricts_sockets: u8,
    restricts_media: u8,
}

impl NativeResponse {
    fn bytes(&self, bytes: NativeBytes) -> &[u8] {
        if bytes.len == 0 {
            return &[];
        }

        // SAFETY: The native result retains its nonempty buffers until its owner is released.
        // This reference cannot outlive the result.
        unsafe { slice::from_raw_parts(bytes.data, bytes.len) }
    }
}

impl Drop for NativeResponse {
    fn drop(&mut self) {
        if !self.owner.is_null() {
            // SAFETY: rustweb_fetch transferred one retain, released here exactly once.
            unsafe { rustweb_release_fetch_response(self.owner) };
        }
    }
}

unsafe extern "C" {
    fn rustweb_fetch(
        url: NativeBytes,
        document_url: NativeBytes,
        fixture_root: NativeBytes,
        loads_stylesheet: u8,
        browser_session: *const c_void,
        form_body: NativeBytes,
        is_form_post: u8,
        out: *mut NativeResponse,
    );
    fn rustweb_release_fetch_response(owner: *const c_void);
    fn gust_create_browser_session(fixture_root: NativeBytes) -> *mut c_void;
    fn gust_release_browser_session(session: *const c_void);
}

struct BrowserSession(NonNull<c_void>);

// The retained native handle points to immutable configuration and a thread-safe NSURLSession.
unsafe impl Send for BrowserSession {}
unsafe impl Sync for BrowserSession {}

impl BrowserSession {
    fn new(fixture_root: &[u8]) -> Option<Self> {
        NonNull::new(unsafe { gust_create_browser_session(NativeBytes::borrowed(fixture_root)) })
            .map(Self)
    }
}

impl Drop for BrowserSession {
    fn drop(&mut self) {
        unsafe { gust_release_browser_session(self.0.as_ptr()) };
    }
}

fn browser_session() -> Option<&'static BrowserSession> {
    static SESSION: OnceLock<Option<BrowserSession>> = OnceLock::new();
    SESSION.get_or_init(|| BrowserSession::new(&[])).as_ref()
}

#[derive(Default)]
struct Request<'a> {
    document_url: &'a str,
    fixture_root: &'a [u8],
    loads_stylesheet: bool,
    browser: Option<&'a BrowserSession>,
    form_body: Option<&'a str>,
}

pub fn fetch(url: &str) -> Result<Response, String> {
    fetch_inner(url, Request::default())
}

pub fn browse(url: &str) -> Result<Response, String> {
    fetch_inner(
        url,
        Request {
            browser: browser_session(),
            ..Request::default()
        },
    )
}

pub fn submit_form(url: &str, document_url: &str, body: &str) -> Result<Response, String> {
    let browser = browser_session().ok_or("form submission requires macOS 12 or newer")?;
    fetch_inner(
        url,
        Request {
            document_url,
            browser: Some(browser),
            form_body: Some(body),
            ..Request::default()
        },
    )
}

pub fn fetch_browser_resource(
    document_url: &str,
    url: &str,
    stylesheet: bool,
) -> Result<String, String> {
    fetch_subresource(
        url,
        Request {
            document_url,
            loads_stylesheet: stylesheet,
            browser: browser_session(),
            ..Request::default()
        },
    )
}

pub fn fetch_browser_module(document_url: &str, url: &str) -> Result<(String, String), String> {
    if document_url.is_empty() {
        return Err("expected an absolute HTTPS document URL".into());
    }
    let response = fetch_inner(
        url,
        Request {
            document_url,
            browser: browser_session(),
            ..Request::default()
        },
    )?;
    let source =
        String::from_utf8(response.body).map_err(|_| "module source is not valid UTF-8")?;
    Ok((response.url, source))
}

fn fetch_subresource(url: &str, request: Request<'_>) -> Result<String, String> {
    if request.document_url.is_empty() {
        return Err("expected an absolute HTTPS document URL".into());
    }

    let resource = if request.loads_stylesheet {
        "stylesheet"
    } else {
        "script"
    };
    String::from_utf8(fetch_inner(url, request)?.body)
        .map_err(|_| format!("{resource} response is not valid UTF-8"))
}

#[cfg(test)]
fn fetch_script(document_url: &str, src: &str) -> Result<String, String> {
    fetch_subresource(
        src,
        Request {
            document_url,
            ..Request::default()
        },
    )
}

#[cfg(test)]
fn fetch_stylesheet(document_url: &str, href: &str) -> Result<String, String> {
    fetch_subresource(
        href,
        Request {
            document_url,
            loads_stylesheet: true,
            ..Request::default()
        },
    )
}

#[cfg(test)]
pub(crate) fn fetch_with_fixture_root(url: &str, der: &[u8]) -> Result<Response, String> {
    if der.is_empty() {
        return Err("missing fixture root certificate".into());
    }

    fetch_inner(
        url,
        Request {
            fixture_root: der,
            ..Request::default()
        },
    )
}

#[cfg(test)]
pub(crate) fn fetch_script_with_fixture_root(
    document_url: &str,
    src: &str,
    der: &[u8],
) -> Result<String, String> {
    if der.is_empty() {
        return Err("missing fixture root certificate".into());
    }

    fetch_subresource(
        src,
        Request {
            document_url,
            fixture_root: der,
            ..Request::default()
        },
    )
}

fn fetch_inner(url: &str, request: Request<'_>) -> Result<Response, String> {
    let mut raw = NativeResponse::default();
    // SAFETY: The input slices stay alive through this synchronous call. The native side
    // initializes raw and retains the allocations needed to copy out the result.
    unsafe {
        rustweb_fetch(
            NativeBytes::borrowed(url.as_bytes()),
            NativeBytes::borrowed(request.document_url.as_bytes()),
            NativeBytes::borrowed(request.fixture_root),
            u8::from(request.loads_stylesheet),
            request
                .browser
                .map_or(ptr::null(), |browser| browser.0.as_ptr()),
            NativeBytes::borrowed(request.form_body.unwrap_or_default().as_bytes()),
            u8::from(request.form_body.is_some()),
            &mut raw,
        );
    }

    if raw.owner.is_null() {
        return Err("the macOS HTTPS loader returned no response".into());
    }

    if raw.error.len != 0 {
        return Err(String::from_utf8_lossy(raw.bytes(raw.error)).into_owned());
    }

    Ok(Response {
        url: String::from_utf8_lossy(raw.bytes(raw.url)).into_owned(),
        status: raw.status,
        content_type: String::from_utf8_lossy(raw.bytes(raw.content_type)).into_owned(),
        restricts_scripts: raw.restricts_scripts != 0,
        restricts_styles: raw.restricts_styles != 0,
        restricts_forms: raw.restricts_forms != 0,
        restricts_sockets: raw.restricts_sockets != 0,
        restricts_media: raw.restricts_media != 0,
        body: raw.bytes(raw.body).to_vec(),
        headers_elapsed: (raw.has_headers_elapsed != 0)
            .then(|| Duration::from_nanos(raw.headers_elapsed_nanos)),
    })
}

#[cfg(test)]
#[path = "../tests/support/net.rs"]
mod tests;
