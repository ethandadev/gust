use std::ffi::c_void;
use std::fmt;
use std::ptr::{self, NonNull};
use std::slice;
use std::sync::OnceLock;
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
    /// True when scripts cannot run at all: a sandbox without `allow-scripts` and
    /// `allow-same-origin`, or a `Content-Security-Policy` header that cannot be parsed.
    /// Everything else in the policy is enforced by the renderer from [`Response::csp`].
    pub restricts_scripts: bool,
    pub restricts_styles: bool,
    pub restricts_forms: bool,
    pub restricts_sockets: bool,
    pub restricts_media: bool,
    /// The enforced `Content-Security-Policy` header value (repeated headers joined with commas),
    /// or empty. `Content-Security-Policy-Report-Only` is never read, so it can block nothing.
    pub csp: String,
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
    // Keep these values identical to the Rustweb error enum in platform/macos/net/net.m.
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
    pub(crate) fn new(kind: ErrorKind, detail: impl Into<String>) -> Self {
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

impl From<NetError> for String {
    fn from(error: NetError) -> Self {
        error.to_string()
    }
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

/// Per-request settings the native loader applies. Keep this layout identical to
/// `RustwebOptions` in platform/macos/net/net.m.
#[repr(C)]
struct NativeOptions {
    user_agent: NativeBytes,
    accept_language: NativeBytes,
    /// The page that started a navigation, empty when the person did.
    initiator: NativeBytes,
    /// The browsing session's cookie jar, or null for a request that keeps no cookies.
    cookie_jar: *const c_void,
    cookie_header: Option<
        unsafe extern "C" fn(
            *const c_void,
            *const u8,
            usize,
            *const u8,
            usize,
            *const u8,
            usize,
            u8,
            *mut u8,
            usize,
        ) -> usize,
    >,
    cookie_store: Option<
        unsafe extern "C" fn(
            *const c_void,
            *const u8,
            usize,
            *const u8,
            usize,
            *const u8,
            usize,
            u8,
            *const u8,
            usize,
        ),
    >,
    cookie_same_site: Option<unsafe extern "C" fn(*const u8, usize, *const u8, usize) -> bool>,
}

#[repr(C)]
#[derive(Default)]
struct NativeResponse {
    owner: *const c_void,
    url: NativeBytes,
    content_type: NativeBytes,
    body: NativeBytes,
    error: NativeBytes,
    protocol: NativeBytes,
    csp: NativeBytes,
    headers: NativeBytes,
    headers_elapsed_nanos: u64,
    status: u16,
    has_headers_elapsed: u8,
    restricts_scripts: u8,
    restricts_styles: u8,
    restricts_forms: u8,
    restricts_sockets: u8,
    restricts_media: u8,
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
        loads_stylesheet: u8,
        browser_session: *const c_void,
        form_body: NativeBytes,
        is_form_post: u8,
        options: *const NativeOptions,
        out: *mut NativeResponse,
    );
    fn rustweb_release_fetch_response(owner: *const c_void);
    #[allow(clippy::too_many_arguments)]
    fn rustweb_request(
        url: NativeBytes,
        method: NativeBytes,
        headers: NativeBytes,
        body: NativeBytes,
        document_url: NativeBytes,
        fixture_root: NativeBytes,
        use_cookies: u8,
        browser_session: *const c_void,
        options: *const NativeOptions,
        out: *mut NativeResponse,
    );
    fn rustweb_clear_cache();
    fn gust_create_browser_session(fixture_root: NativeBytes) -> *mut c_void;
    fn gust_release_browser_session(session: *const c_void);
}

/// One browsing session: the native connection pool plus its cookie jar. Foundation's own cookie
/// storage is switched off, so [`CookieJar`](crate::cookies::Jar) is the only place cookies live.
pub(crate) struct BrowserSession {
    handle: NonNull<c_void>,
    pub(crate) jar: crate::cookies::Jar,
    /// Successful CORS preflights, remembered for `Access-Control-Max-Age`.
    pub(crate) preflight: crate::fetch::PreflightCache,
}

// The retained native handle points to immutable configuration and a thread-safe NSURLSession,
// and the jar is behind a lock.
unsafe impl Send for BrowserSession {}
unsafe impl Sync for BrowserSession {}

impl BrowserSession {
    pub(crate) fn new(fixture_root: &[u8]) -> Option<Self> {
        NonNull::new(unsafe { gust_create_browser_session(NativeBytes::borrowed(fixture_root)) })
            .map(|handle| Self {
                handle,
                jar: crate::cookies::Jar::default(),
                preflight: crate::fetch::PreflightCache::default(),
            })
    }
}

impl Drop for BrowserSession {
    fn drop(&mut self) {
        unsafe { gust_release_browser_session(self.handle.as_ptr()) };
    }
}

pub(crate) fn browser_session() -> Option<&'static BrowserSession> {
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
    /// The URL of the page that started this navigation; empty for the address bar.
    initiator: &'a str,
}

pub fn fetch(url: &str) -> Result<Response, String> {
    Ok(fetch_inner(url, Request::default())?)
}

/// Like [`fetch`], but the error says what kind of failure it was.
#[allow(dead_code)]
pub fn fetch_typed(url: &str) -> Result<Response, NetError> {
    fetch_inner(url, Request::default())
}

/// Forgets every cached response.
#[allow(dead_code)]
pub fn clear_cache() {
    // SAFETY: The native cache serializes its own access.
    unsafe { rustweb_clear_cache() };
}

pub fn browse(url: &str) -> Result<Response, String> {
    browse_from(url, "")
}

/// Loads a document the way a navigation does. `initiator` is the URL of the page the person
/// clicked a link on, or empty for the address bar, a bookmark or a reload; it decides which
/// `SameSite` cookies travel.
pub fn browse_from(url: &str, initiator: &str) -> Result<Response, String> {
    Ok(fetch_inner(
        url,
        Request {
            browser: browser_session(),
            initiator,
            ..Request::default()
        },
    )?)
}

/// What `document.cookie` returns for a page at `url`: the browsing session's cookies for that
/// URL without the `HttpOnly` ones. Empty for anything but an HTTPS URL.
pub fn document_cookie(url: &str) -> String {
    if !url.starts_with("https://") {
        return String::new();
    }
    browser_session().map_or_else(String::new, |session| session.jar.script_visible(url))
}

/// Applies a `document.cookie = value` assignment made by a page at `url` to the browsing
/// session's jar with the same rules as a response header, except that a script cannot create or
/// replace an `HttpOnly` cookie. Returns whether the cookie was stored.
pub fn set_document_cookie(url: &str, value: &str) -> bool {
    url.starts_with("https://")
        && browser_session().is_some_and(|session| session.jar.set_from_script(url, value).is_ok())
}

pub fn submit_form(url: &str, document_url: &str, body: &str) -> Result<Response, String> {
    let browser = browser_session().ok_or("form submission requires macOS 12 or newer")?;
    Ok(fetch_inner(
        url,
        Request {
            document_url,
            browser: Some(browser),
            form_body: Some(body),
            ..Request::default()
        },
    )?)
}

pub fn fetch_browser_resource(
    document_url: &str,
    url: &str,
    stylesheet: bool,
) -> Result<String, String> {
    Ok(fetch_subresource(
        url,
        Request {
            document_url,
            loads_stylesheet: stylesheet,
            browser: browser_session(),
            ..Request::default()
        },
    )?)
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

fn fetch_subresource(url: &str, request: Request<'_>) -> Result<String, NetError> {
    if request.document_url.is_empty() {
        return Err(NetError::new(
            ErrorKind::InvalidUrl,
            "expected an absolute HTTPS document URL",
        ));
    }

    let resource = if request.loads_stylesheet {
        "stylesheet"
    } else {
        "script"
    };
    String::from_utf8(fetch_inner(url, request)?.body).map_err(|_| {
        NetError::new(
            ErrorKind::BadResponse,
            format!("{resource} response is not valid UTF-8"),
        )
    })
}

#[cfg(test)]
fn fetch_script(document_url: &str, src: &str) -> Result<String, NetError> {
    fetch_subresource(
        src,
        Request {
            document_url,
            ..Request::default()
        },
    )
}

#[cfg(test)]
fn fetch_stylesheet(document_url: &str, href: &str) -> Result<String, NetError> {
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
pub(crate) fn fetch_with_fixture_root(url: &str, der: &[u8]) -> Result<Response, NetError> {
    if der.is_empty() {
        return Err(NetError::new(
            ErrorKind::Internal,
            "missing fixture root certificate",
        ));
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
) -> Result<String, NetError> {
    if der.is_empty() {
        return Err(NetError::new(
            ErrorKind::Internal,
            "missing fixture root certificate",
        ));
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

fn fetch_inner(url: &str, request: Request<'_>) -> Result<Response, NetError> {
    let mut raw = NativeResponse::default();
    // Subresources and form posts identify as the document that made them, so a page and its
    // scripts never see two different browsers.
    let agent = crate::useragent::user_agent_for(if request.document_url.is_empty() {
        url
    } else {
        request.document_url
    });
    // Only requests made through a browsing session keep cookies; plain fetches send and store
    // none, whatever a server answers.
    let jar: *const c_void = request
        .browser
        .map_or(ptr::null(), |browser| ptr::from_ref(&browser.jar).cast());
    let options = NativeOptions {
        user_agent: NativeBytes::borrowed(agent.as_bytes()),
        accept_language: NativeBytes::borrowed(crate::useragent::ACCEPT_LANGUAGE.as_bytes()),
        initiator: NativeBytes::borrowed(request.initiator.as_bytes()),
        cookie_jar: jar,
        cookie_header: Some(crate::cookies::ffi::cookie_header),
        cookie_store: Some(crate::cookies::ffi::cookie_store),
        cookie_same_site: Some(crate::cookies::ffi::cookie_same_site),
    };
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
                .map_or(ptr::null(), |browser| browser.handle.as_ptr()),
            NativeBytes::borrowed(request.form_body.unwrap_or_default().as_bytes()),
            u8::from(request.form_body.is_some()),
            &options,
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

    Ok(Response {
        url: String::from_utf8_lossy(raw.bytes(raw.url)).into_owned(),
        status: raw.status,
        content_type: String::from_utf8_lossy(raw.bytes(raw.content_type)).into_owned(),
        restricts_scripts: raw.restricts_scripts != 0,
        restricts_styles: raw.restricts_styles != 0,
        restricts_forms: raw.restricts_forms != 0,
        restricts_sockets: raw.restricts_sockets != 0,
        restricts_media: raw.restricts_media != 0,
        csp: String::from_utf8_lossy(raw.bytes(raw.csp)).into_owned(),
        body: raw.bytes(raw.body).to_vec(),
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

#[cfg(test)]
#[path = "tests/net.rs"]
mod tests;

/// One HTTP exchange for [`crate::fetch`]: the caller's method, headers and body, no redirect
/// following and every response header returned.
pub(crate) struct Exchange<'a> {
    pub url: &'a str,
    pub method: &'a str,
    pub headers: &'a [(String, String)],
    pub body: &'a [u8],
    /// The document the request is made for: its site decides which cookies may travel, and a
    /// public document may not reach a private-network address.
    pub document_url: &'a str,
    pub use_cookies: bool,
    pub browser: Option<&'a BrowserSession>,
    pub fixture_root: &'a [u8],
}

pub(crate) struct RawResponse {
    pub url: String,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub(crate) fn exchange(request: &Exchange<'_>) -> Result<RawResponse, NetError> {
    let mut raw = NativeResponse::default();
    let agent = crate::useragent::user_agent_for(if request.document_url.is_empty() {
        request.url
    } else {
        request.document_url
    });
    let jar: *const c_void = request
        .browser
        .map_or(ptr::null(), |browser| ptr::from_ref(&browser.jar).cast());
    let options = NativeOptions {
        user_agent: NativeBytes::borrowed(agent.as_bytes()),
        accept_language: NativeBytes::borrowed(crate::useragent::ACCEPT_LANGUAGE.as_bytes()),
        initiator: NativeBytes::default(),
        cookie_jar: jar,
        cookie_header: Some(crate::cookies::ffi::cookie_header),
        cookie_store: Some(crate::cookies::ffi::cookie_store),
        cookie_same_site: Some(crate::cookies::ffi::cookie_same_site),
    };
    let header_text: String = request
        .headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\n"))
        .collect();
    // SAFETY: The input slices stay alive through this synchronous call. The native side
    // initializes raw and retains the allocations needed to copy out the result.
    unsafe {
        rustweb_request(
            NativeBytes::borrowed(request.url.as_bytes()),
            NativeBytes::borrowed(request.method.as_bytes()),
            NativeBytes::borrowed(header_text.as_bytes()),
            NativeBytes::borrowed(request.body),
            NativeBytes::borrowed(request.document_url.as_bytes()),
            NativeBytes::borrowed(request.fixture_root),
            u8::from(request.use_cookies),
            request
                .browser
                .map_or(ptr::null(), |browser| browser.handle.as_ptr()),
            &options,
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
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in String::from_utf8_lossy(raw.bytes(raw.headers)).lines() {
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
    Ok(RawResponse {
        url: String::from_utf8_lossy(raw.bytes(raw.url)).into_owned(),
        status: raw.status,
        headers,
        body: raw.bytes(raw.body).to_vec(),
    })
}
