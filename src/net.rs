use std::ffi::c_void;
use std::fmt;
use std::slice;
use std::time::Duration;

/// Where a response body came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheState {
    /// Downloaded in full.
    Network,
    /// Served from the in-memory cache without contacting the server.
    Fresh,
    /// The server confirmed a stored copy with `304 Not Modified`.
    Revalidated,
}

#[derive(Debug)]
pub struct Response {
    pub url: String,
    pub status: u16,
    pub content_type: String,
    pub restricts_scripts: bool,
    pub body: Vec<u8>,
    pub headers_elapsed: Option<Duration>,
    /// The protocol the system negotiated, such as `h2` or `http/1.1`. Empty when unknown.
    pub protocol: String,
    pub cache: CacheState,
}

/// A stable category for a failed load, so the interface can choose a title and advice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    InvalidUrl,
    InsecureScheme,
    Certificate,
    Tls,
    Dns,
    Connection,
    Offline,
    Timeout,
    TooManyRedirects,
    RedirectBlocked,
    TooLarge,
    BadResponse,
    Blocked,
    Cancelled,
    Internal,
}

#[allow(dead_code)]
impl ErrorKind {
    // Keep these values identical to the Rustweb error enum in native/net.m.
    fn from_native(code: u8) -> Self {
        match code {
            1 => Self::InvalidUrl,
            2 => Self::InsecureScheme,
            3 => Self::Certificate,
            4 => Self::Tls,
            5 => Self::Dns,
            6 => Self::Connection,
            7 => Self::Offline,
            8 => Self::Timeout,
            9 => Self::TooManyRedirects,
            10 => Self::RedirectBlocked,
            11 => Self::TooLarge,
            12 => Self::BadResponse,
            13 => Self::Blocked,
            14 => Self::Cancelled,
            _ => Self::Internal,
        }
    }

    /// A short machine-readable name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidUrl => "invalid-url",
            Self::InsecureScheme => "insecure-scheme",
            Self::Certificate => "certificate",
            Self::Tls => "tls",
            Self::Dns => "dns",
            Self::Connection => "connection",
            Self::Offline => "offline",
            Self::Timeout => "timeout",
            Self::TooManyRedirects => "too-many-redirects",
            Self::RedirectBlocked => "redirect-blocked",
            Self::TooLarge => "too-large",
            Self::BadResponse => "bad-response",
            Self::Blocked => "blocked",
            Self::Cancelled => "cancelled",
            Self::Internal => "internal",
        }
    }

    /// A short heading for an error page.
    pub fn title(self) -> &'static str {
        match self {
            Self::InvalidUrl => "Invalid address",
            Self::InsecureScheme => "HTTPS required",
            Self::Certificate => "Certificate not trusted",
            Self::Tls => "Secure connection failed",
            Self::Dns => "Server not found",
            Self::Connection => "Could not connect",
            Self::Offline => "No internet connection",
            Self::Timeout => "Request timed out",
            Self::TooManyRedirects => "Too many redirects",
            Self::RedirectBlocked => "Redirect blocked",
            Self::TooLarge => "Response too large",
            Self::BadResponse => "Unexpected response",
            Self::Blocked => "Blocked by security policy",
            Self::Cancelled => "Cancelled",
            Self::Internal => "Network error",
        }
    }

    /// One sentence of advice for an error page.
    pub fn help(self) -> &'static str {
        match self {
            Self::InvalidUrl => "Check the address for typing mistakes.",
            Self::InsecureScheme => "Gust only opens addresses that begin with https://.",
            Self::Certificate => {
                "The site could not prove its identity, so Gust did not send or show anything."
            }
            Self::Tls => "The server and Gust could not agree on a secure connection.",
            Self::Dns => "Check the address, or try again in a moment.",
            Self::Connection => "The server may be down or blocking connections.",
            Self::Offline => "Check your network connection.",
            Self::Timeout => "The server took too long to answer.",
            Self::TooManyRedirects => "The site keeps sending Gust to other addresses.",
            Self::RedirectBlocked => "The site tried to send Gust somewhere it will not go.",
            Self::TooLarge => "The response is larger than Gust will load.",
            Self::BadResponse => "The server's answer could not be read.",
            Self::Blocked => "The response broke a rule that protects the page's origin.",
            Self::Cancelled => "The load was stopped.",
            Self::Internal => "Try again.",
        }
    }
}

/// A failed load, with a category for the interface and a detail for the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetError {
    pub kind: ErrorKind,
    pub detail: String,
}

impl NetError {
    fn new(kind: ErrorKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for NetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.kind.title(), self.detail)
    }
}

impl std::error::Error for NetError {}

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

// Keep this layout identical to RustwebFetchResponse in native/net.m.
#[repr(C)]
#[derive(Default)]
struct NativeResponse {
    owner: *const c_void,
    url: NativeBytes,
    content_type: NativeBytes,
    body: NativeBytes,
    error: NativeBytes,
    protocol: NativeBytes,
    headers_elapsed_nanos: u64,
    status: u16,
    has_headers_elapsed: u8,
    restricts_scripts: u8,
    error_kind: u8,
    cache_state: u8,
}

impl NativeResponse {
    fn bytes(&self, bytes: NativeBytes) -> &[u8] {
        if bytes.len == 0 || bytes.data.is_null() {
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
        out: *mut NativeResponse,
    );
    fn rustweb_release_fetch_response(owner: *const c_void);
    fn rustweb_clear_cache();
}

pub fn fetch(url: &str) -> Result<Response, String> {
    fetch_typed(url).map_err(|error| error.to_string())
}

/// Like [`fetch`], but the error says what kind of failure it was.
pub fn fetch_typed(url: &str) -> Result<Response, NetError> {
    fetch_inner(url, "", &[])
}

pub fn fetch_script(document_url: &str, src: &str) -> Result<String, String> {
    fetch_script_typed(document_url, src).map_err(|error| error.to_string())
}

pub fn fetch_script_typed(document_url: &str, src: &str) -> Result<String, NetError> {
    fetch_script_inner(document_url, src, &[])
}

/// Forgets every cached response.
#[allow(dead_code)]
pub fn clear_cache() {
    // SAFETY: The native cache serializes its own access.
    unsafe { rustweb_clear_cache() };
}

fn fetch_script_inner(
    document_url: &str,
    src: &str,
    fixture_root: &[u8],
) -> Result<String, NetError> {
    if document_url.is_empty() {
        return Err(NetError::new(
            ErrorKind::InvalidUrl,
            "expected an absolute HTTPS document URL",
        ));
    }

    let response = fetch_inner(src, document_url, fixture_root)?;
    String::from_utf8(response.body).map_err(|_| {
        NetError::new(
            ErrorKind::BadResponse,
            "script response is not valid UTF-8",
        )
    })
}

#[cfg(test)]
pub(crate) fn fetch_with_fixture_root(url: &str, der: &[u8]) -> Result<Response, NetError> {
    if der.is_empty() {
        return Err(NetError::new(
            ErrorKind::Internal,
            "missing fixture root certificate",
        ));
    }

    fetch_inner(url, "", der)
}

#[cfg(test)]
pub(crate) fn fetch_script_with_fixture_root(
    document_url: &str,
    src: &str,
    der: &[u8],
) -> Result<String, NetError> {
    if der.is_empty() {
        return Err(NetError::new(
            ErrorKind::Internal,
            "missing fixture root certificate",
        ));
    }

    fetch_script_inner(document_url, src, der)
}

fn fetch_inner(url: &str, document_url: &str, fixture_root: &[u8]) -> Result<Response, NetError> {
    let mut raw = NativeResponse::default();
    // SAFETY: The input slices stay alive through this synchronous call. The native side
    // initializes raw and retains the allocations needed to copy out the result.
    unsafe {
        rustweb_fetch(
            NativeBytes::borrowed(url.as_bytes()),
            NativeBytes::borrowed(document_url.as_bytes()),
            NativeBytes::borrowed(fixture_root),
            &mut raw,
        );
    }

    if raw.owner.is_null() {
        return Err(NetError::new(
            ErrorKind::Internal,
            "the macOS HTTPS loader returned no response",
        ));
    }

    if raw.error.len != 0 {
        return Err(NetError::new(
            ErrorKind::from_native(raw.error_kind),
            String::from_utf8_lossy(raw.bytes(raw.error)).into_owned(),
        ));
    }

    let content_type = String::from_utf8_lossy(raw.bytes(raw.content_type)).into_owned();
    let body = raw.bytes(raw.body).to_vec();
    let restricts_scripts =
        raw.restricts_scripts != 0 || (is_html(&content_type) && declares_content_security_policy(&body));
    Ok(Response {
        url: String::from_utf8_lossy(raw.bytes(raw.url)).into_owned(),
        status: raw.status,
        content_type,
        restricts_scripts,
        body,
        headers_elapsed: (raw.has_headers_elapsed != 0)
            .then(|| Duration::from_nanos(raw.headers_elapsed_nanos)),
        protocol: String::from_utf8_lossy(raw.bytes(raw.protocol)).into_owned(),
        cache: match raw.cache_state {
            1 => CacheState::Fresh,
            2 => CacheState::Revalidated,
            _ => CacheState::Network,
        },
    })
}

fn is_html(content_type: &str) -> bool {
    let essence = content_type.split(';').next().unwrap_or("").trim();
    essence.is_empty()
        || essence.eq_ignore_ascii_case("text/html")
        || essence.eq_ignore_ascii_case("application/xhtml+xml")
}

fn find_ignoring_case(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle))
}

/// Whether a `<meta http-equiv>` tag may set a Content-Security-Policy. The renderer
/// does not evaluate a policy, so a page that declares one runs no scripts at all.
/// This errs toward restricting: an `http-equiv` value with a character reference could
/// spell the header name without containing it, so any such value counts.
fn declares_content_security_policy(body: &[u8]) -> bool {
    // The renderer refuses larger documents, so later bytes can never run.
    let body = &body[..body.len().min(8 * 1024 * 1024)];
    let mut offset = 0;
    while let Some(start) = find_ignoring_case(&body[offset..], b"<meta").map(|at| at + offset) {
        let mut quote = None;
        let mut end = body.len().min(start + 4096);
        for (index, &byte) in body[start..end].iter().enumerate() {
            match (quote, byte) {
                (None, b'"' | b'\'') => quote = Some(byte),
                (Some(open), _) if open == byte => quote = None,
                (None, b'>') => {
                    end = start + index;
                    break;
                }
                _ => {}
            }
        }
        let tag = &body[start..end];
        if find_ignoring_case(tag, b"content-security-policy").is_some()
            || (find_ignoring_case(tag, b"http-equiv").is_some() && tag.contains(&b'&'))
        {
            return true;
        }
        offset = start + b"<meta".len();
    }
    false
}

#[cfg(test)]
#[path = "../tests/support/net.rs"]
mod tests;
