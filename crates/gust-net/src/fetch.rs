//! `fetch(request) -> response`: the network layer's programmable request API.
//!
//! This is what `fetch()` and `XMLHttpRequest` in a page sit on. It implements the parts of the
//! Fetch Standard that decide what a page may send and read:
//!
//! * **Modes**: `same-origin` refuses cross-origin URLs, `no-cors` sends only simple requests and
//!   returns an opaque response (status 0, no headers, no body), `cors` follows the CORS protocol.
//! * **CORS**: an `Origin` header on cross-origin requests, a preflight (`OPTIONS` with
//!   `Access-Control-Request-Method` and `-Headers`, cached for `Access-Control-Max-Age`) for any
//!   method or header outside the safelist, and a check of `Access-Control-Allow-Origin`,
//!   `-Credentials`, `-Methods` and `-Headers` on the preflight and of `-Allow-Origin`/`-Credentials`
//!   on every cross-origin response, including each redirect hop. Wildcards are refused for
//!   credentialed requests. A cross-origin response only exposes the CORS-safelisted headers plus
//!   `Access-Control-Expose-Headers`.
//! * **Credentials**: `omit` sends and stores no cookies; `same-origin` only for same-origin hops;
//!   `include` also for cross-origin hops, subject to the cookie jar's own rules (no cookie ever
//!   travels on a request made for a page on another *site*, whatever `SameSite` says). `Set-Cookie`
//!   never appears in a response a page can read.
//! * **Redirects**: `follow` (at most 20 hops, each re-checked), `error`, or `manual`. A hop that
//!   leaves the request's origin through a cross-origin redirect makes the origin opaque (`Origin:
//!   null`), `Authorization` is dropped when a redirect changes origin, and `301`/`302` on `POST`
//!   and `303` become `GET`.
//! * **Referrer policy**: the `Referer` header follows the eight standard policies, defaulting to
//!   `strict-origin-when-cross-origin`.
//!
//! Everything is HTTPS only, with no URL credentials, and keeps the loader's limits: the document
//! may not reach private-network addresses unless it is itself on one, requests are at most 1 MiB,
//! responses at most 32 MiB. One native exchange (`rustweb_request`) is made per hop; redirects
//! are followed here so no hop can skip a check.
//!
//! The native loader cannot be reached from the sandboxed renderer. The page-facing bridge works
//! like the dynamic module import round trip: the renderer queues a request, the browser process
//! calls [`fetch`] with the document's URL and returns the response. This module is the browser
//! process half.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::net::{exchange, BrowserSession, ErrorKind, Exchange, NetError};

const MAX_REDIRECTS: usize = 20;
const MAX_HEADERS: usize = 64;
const DEFAULT_PREFLIGHT_SECONDS: u64 = 5;
const MAX_PREFLIGHT_SECONDS: u64 = 600;
const MAX_PREFLIGHT_ENTRIES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Cors,
    NoCors,
    SameOrigin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Credentials {
    Omit,
    SameOrigin,
    Include,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redirect {
    Follow,
    Error,
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ReferrerPolicy {
    NoReferrer,
    NoReferrerWhenDowngrade,
    SameOrigin,
    Origin,
    StrictOrigin,
    OriginWhenCrossOrigin,
    #[default]
    StrictOriginWhenCrossOrigin,
    UnsafeUrl,
}

impl ReferrerPolicy {
    /// Parses a `Referrer-Policy` token such as `no-referrer`. Unknown tokens give `None`.
    pub fn parse(token: &str) -> Option<Self> {
        Some(match token.trim().to_ascii_lowercase().as_str() {
            "no-referrer" => Self::NoReferrer,
            "no-referrer-when-downgrade" => Self::NoReferrerWhenDowngrade,
            "same-origin" => Self::SameOrigin,
            "origin" => Self::Origin,
            "strict-origin" => Self::StrictOrigin,
            "origin-when-cross-origin" => Self::OriginWhenCrossOrigin,
            "strict-origin-when-cross-origin" => Self::StrictOriginWhenCrossOrigin,
            "unsafe-url" => Self::UnsafeUrl,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResponseType {
    /// Same-origin: every header except `Set-Cookie` is visible.
    Basic,
    /// Cross-origin and permitted: only safelisted and exposed headers are visible.
    Cors,
    /// A `no-cors` cross-origin response: status 0, no headers, no body.
    Opaque,
    /// A `manual` redirect: the redirect itself, with status 0 and nothing readable.
    OpaqueRedirect,
}

#[derive(Clone, Debug)]
pub struct FetchRequest {
    /// The URL of the document making the request. Its origin is the request's origin, its
    /// registrable domain decides which cookies may travel, and it is the `Referer` source.
    pub document_url: String,
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub mode: Mode,
    pub credentials: Credentials,
    pub redirect: Redirect,
    pub referrer_policy: ReferrerPolicy,
}

impl FetchRequest {
    /// A `GET` with the defaults `fetch()` uses: `cors`, credentials `same-origin`, `follow`.
    pub fn new(document_url: &str, url: &str) -> Self {
        Self {
            document_url: document_url.to_owned(),
            url: url.to_owned(),
            method: "GET".into(),
            headers: Vec::new(),
            body: Vec::new(),
            mode: Mode::Cors,
            credentials: Credentials::SameOrigin,
            redirect: Redirect::Follow,
            referrer_policy: ReferrerPolicy::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct FetchResponse {
    pub response_type: ResponseType,
    pub status: u16,
    /// The URL of the final response, after any redirects.
    pub url: String,
    pub redirected: bool,
    /// The headers the page may read (lower-case names, repeated fields joined with `, `).
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl FetchResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Sends a request on the browsing session.
pub fn fetch(request: &FetchRequest) -> Result<FetchResponse, NetError> {
    let session = crate::net::browser_session()
        .ok_or_else(|| blocked("the browsing session is not available"))?;
    fetch_in(session, &[], request)
}

pub(crate) fn fetch_in(
    session: &BrowserSession,
    fixture_root: &[u8],
    request: &FetchRequest,
) -> Result<FetchResponse, NetError> {
    Fetcher {
        session,
        fixture_root,
    }
    .run(request)
}

/// The most a `crossorigin` script may be, matching the loader's limit for plain scripts.
const MAX_SCRIPT_BYTES: usize = 16 * 1024 * 1024;

/// Fetches a `<script crossorigin>` the way the HTML Standard asks: a CORS request, so the server
/// must name the document's origin in `Access-Control-Allow-Origin` (this is what stops a page
/// from reading a cross-origin script's bytes through its integrity digest), with cookies only for
/// `crossorigin="use-credentials"`. Returns the final URL and the source.
pub fn fetch_script(
    document_url: &str,
    url: &str,
    use_credentials: bool,
) -> Result<(String, String), NetError> {
    script_result(fetch(&script_request(document_url, url, use_credentials))?)
}

pub(crate) fn script_request(document_url: &str, url: &str, use_credentials: bool) -> FetchRequest {
    let mut request = FetchRequest::new(document_url, url);
    request.credentials = if use_credentials {
        Credentials::Include
    } else {
        Credentials::Omit
    };
    // Subresource loads never send a Referer, as before.
    request.referrer_policy = ReferrerPolicy::NoReferrer;
    request
}

pub(crate) fn script_result(response: FetchResponse) -> Result<(String, String), NetError> {
    if !(200..300).contains(&response.status) {
        return Err(NetError::new(
            ErrorKind::BadResponse,
            format!("script returned HTTP {}", response.status),
        ));
    }
    let content_type = response.header("content-type").unwrap_or("");
    if content_type.contains(',') || !is_javascript_type(&media_essence(content_type)) {
        return Err(blocked(
            "script response must have a JavaScript Content-Type",
        ));
    }
    if response.body.len() > MAX_SCRIPT_BYTES {
        return Err(NetError::new(
            ErrorKind::TooLarge,
            "script response body exceeds 16 MiB",
        ));
    }
    let source = String::from_utf8(response.body)
        .map_err(|_| NetError::new(ErrorKind::BadResponse, "script response is not valid UTF-8"))?;
    Ok((response.url, source))
}

/// JavaScript MIME type essences (https://mimesniff.spec.whatwg.org/#javascript-mime-type).
fn is_javascript_type(essence: &str) -> bool {
    matches!(
        essence,
        "application/ecmascript"
            | "application/javascript"
            | "application/x-ecmascript"
            | "application/x-javascript"
            | "text/ecmascript"
            | "text/javascript"
            | "text/javascript1.0"
            | "text/javascript1.1"
            | "text/javascript1.2"
            | "text/javascript1.3"
            | "text/javascript1.4"
            | "text/javascript1.5"
            | "text/jscript"
            | "text/livescript"
            | "text/x-ecmascript"
            | "text/x-javascript"
    )
}

fn blocked(detail: impl Into<String>) -> NetError {
    NetError::new(ErrorKind::Blocked, detail)
}

// ---------------------------------------------------------------------------------------------
// Origins and URLs

#[derive(Clone, Debug, PartialEq, Eq)]
struct Origin {
    host: String,
    port: u16,
}

impl Origin {
    fn serialize(&self) -> String {
        if self.port == 443 {
            format!("https://{}", self.host)
        } else {
            format!("https://{}:{}", self.host, self.port)
        }
    }
}

#[derive(Debug)]
struct Parsed {
    origin: Origin,
    /// `https://host[:port]/path?query` without fragment.
    without_fragment: String,
}

/// Splits an absolute HTTPS URL. URLs with credentials are rejected, as the loader does.
fn parse_https(url: &str) -> Result<Parsed, NetError> {
    let invalid = || {
        NetError::new(
            ErrorKind::InvalidUrl,
            "expected an absolute HTTPS URL without credentials",
        )
    };
    let rest = url
        .get(..8)
        .filter(|scheme| scheme.eq_ignore_ascii_case("https://"))
        .map(|_| &url[8..])
        .ok_or_else(|| {
            if url.contains("://") {
                NetError::new(
                    ErrorKind::InsecureScheme,
                    "expected an absolute HTTPS URL without credentials",
                )
            } else {
                invalid()
            }
        })?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() || authority.contains('@') || authority.contains(' ') {
        return Err(invalid());
    }
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, tail) = bracketed.split_once(']').ok_or_else(invalid)?;
        let port = match tail.strip_prefix(':') {
            Some(digits) => digits.parse().map_err(|_| invalid())?,
            None if tail.is_empty() => 443,
            None => return Err(invalid()),
        };
        (format!("[{}]", host.to_ascii_lowercase()), port)
    } else {
        match authority.rsplit_once(':') {
            Some((host, digits)) => (
                host.to_ascii_lowercase(),
                digits.parse().map_err(|_| invalid())?,
            ),
            None => (authority.to_ascii_lowercase(), 443),
        }
    };
    if host.is_empty() {
        return Err(invalid());
    }
    let tail = &rest[end..];
    let tail = tail.split('#').next().unwrap_or("");
    let path = if tail.is_empty() || tail.starts_with('?') {
        format!("/{tail}")
    } else {
        tail.to_owned()
    };
    let origin = Origin { host, port };
    let without_fragment = format!("{}{path}", origin.serialize());
    Ok(Parsed {
        origin,
        without_fragment,
    })
}

/// Resolves a `Location` value against the URL that returned it. Only the forms servers actually
/// send are handled: absolute, scheme-relative, path-absolute, query-only and path-relative.
fn resolve(base: &str, location: &str) -> Option<String> {
    let location = location.trim();
    if location.is_empty() || location.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    if location.contains("://") {
        return Some(location.to_owned());
    }
    let base = parse_https(base).ok()?;
    let site = base.origin.serialize();
    if let Some(network_path) = location.strip_prefix("//") {
        return Some(format!("https://{network_path}"));
    }
    if location.starts_with('/') {
        return Some(format!("{site}{location}"));
    }
    let path_and_query = base.without_fragment.strip_prefix(&site).unwrap_or("/");
    if location.starts_with('?') {
        let path = path_and_query.split('?').next().unwrap_or("/");
        return Some(format!("{site}{path}{location}"));
    }
    if location.starts_with('#') {
        return Some(format!("{}{location}", base.without_fragment));
    }
    let path = path_and_query.split('?').next().unwrap_or("/");
    let directory = &path[..path.rfind('/').map_or(0, |index| index + 1)];
    Some(format!("{site}{directory}{location}"))
}

// ---------------------------------------------------------------------------------------------
// Header rules

fn is_token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn clean_value(value: &str) -> bool {
    !value.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n')
}

/// Header names a page may never set. (The loader adds `Host`, `Content-Length`, cookies, the
/// user agent and the connection headers itself.)
fn is_forbidden_header(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("proxy-")
        || lower.starts_with("sec-")
        || matches!(
            lower.as_str(),
            "accept-charset"
                | "accept-encoding"
                | "access-control-request-headers"
                | "access-control-request-method"
                | "connection"
                | "content-length"
                | "cookie"
                | "cookie2"
                | "date"
                | "dnt"
                | "expect"
                | "host"
                | "keep-alive"
                | "origin"
                | "referer"
                | "set-cookie"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
                | "via"
                // The loader owns these two; a page can neither read nor replace them.
                | "user-agent"
        )
}

fn media_essence(value: &str) -> String {
    value
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

/// CORS-safelisted request headers (Fetch Standard section 2.2.2).
fn is_safelisted_request_header(name: &str, value: &str) -> bool {
    if value.len() > 128 {
        return false;
    }
    // Bytes that make a value unsafe: control characters and the CORS-unsafe set.
    let unsafe_byte =
        |b: u8| (b < 0x20 && b != b'\t') || b"\"():<>?@[\\]{}".contains(&b) || b == 0x7f;
    match name.to_ascii_lowercase().as_str() {
        "accept" => !value.bytes().any(unsafe_byte),
        "accept-language" | "content-language" => value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" *,-.;=".contains(&b)),
        "content-type" => {
            !value.bytes().any(unsafe_byte)
                && matches!(
                    media_essence(value).as_str(),
                    "application/x-www-form-urlencoded" | "multipart/form-data" | "text/plain"
                )
        }
        "range" => {
            // Only a simple single `bytes=N-` or `bytes=N-M` range.
            value.strip_prefix("bytes=").is_some_and(|spec| {
                let mut parts = spec.splitn(2, '-');
                let first = parts.next().unwrap_or("");
                let last = parts.next();
                !first.is_empty()
                    && first.bytes().all(|b| b.is_ascii_digit())
                    && last.is_some_and(|last| last.bytes().all(|b| b.is_ascii_digit()))
            })
        }
        _ => false,
    }
}

fn is_safelisted_method(method: &str) -> bool {
    matches!(method, "GET" | "HEAD" | "POST")
}

/// The lower-cased, sorted names of headers that force a preflight.
fn unsafe_headers(headers: &[(String, String)]) -> Vec<String> {
    let mut names: Vec<String> = headers
        .iter()
        .filter(|(name, value)| !is_safelisted_request_header(name, value))
        .map(|(name, _)| name.to_ascii_lowercase())
        .collect();
    names.sort();
    names.dedup();
    names
}

const SAFELISTED_RESPONSE_HEADERS: [&str; 7] = [
    "cache-control",
    "content-language",
    "content-length",
    "content-type",
    "expires",
    "last-modified",
    "pragma",
];

struct Headers(Vec<(String, String)>);

impl Headers {
    fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

fn list(value: Option<&str>) -> Vec<String> {
    value
        .map(|text| {
            text.split(',')
                .map(|item| item.trim().to_ascii_lowercase())
                .filter(|item| !item.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// Referrer

fn referrer_for(
    policy: ReferrerPolicy,
    document_url: &str,
    target_origin: &Origin,
) -> Option<String> {
    let document = parse_https(document_url).ok()?;
    let same_origin = document.origin == *target_origin;
    let full = document.without_fragment.clone();
    let origin_only = format!("{}/", document.origin.serialize());
    // Every load is HTTPS, so a downgrade cannot happen and `strict-*` equals its plain form.
    match policy {
        ReferrerPolicy::NoReferrer => None,
        ReferrerPolicy::NoReferrerWhenDowngrade | ReferrerPolicy::UnsafeUrl => Some(full),
        ReferrerPolicy::SameOrigin => same_origin.then_some(full),
        ReferrerPolicy::Origin | ReferrerPolicy::StrictOrigin => Some(origin_only),
        ReferrerPolicy::OriginWhenCrossOrigin | ReferrerPolicy::StrictOriginWhenCrossOrigin => {
            Some(if same_origin { full } else { origin_only })
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The preflight cache

#[derive(Clone, Debug)]
struct PreflightEntry {
    methods: Vec<String>,
    headers: Vec<String>,
    wildcard_methods: bool,
    wildcard_headers: bool,
    expires: Instant,
}

/// Remembers successful preflights for `Access-Control-Max-Age`, per browsing session.
#[derive(Default)]
pub(crate) struct PreflightCache(Mutex<HashMap<(String, String, bool), PreflightEntry>>);

impl PreflightCache {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<(String, String, bool), PreflightEntry>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn permits(&self, key: &(String, String, bool), method: &str, headers: &[String]) -> bool {
        let mut cache = self.lock();
        let now = Instant::now();
        cache.retain(|_, entry| entry.expires > now);
        cache.get(key).is_some_and(|entry| {
            (is_safelisted_method(method)
                || entry.wildcard_methods
                || entry
                    .methods
                    .iter()
                    .any(|known| known == &method.to_ascii_lowercase()))
                && headers.iter().all(|name| {
                    entry.headers.contains(name)
                        || (entry.wildcard_headers && name != "authorization")
                })
        })
    }

    fn store(&self, key: (String, String, bool), entry: PreflightEntry) {
        let mut cache = self.lock();
        if cache.len() >= MAX_PREFLIGHT_ENTRIES {
            cache.clear();
        }
        cache.insert(key, entry);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.lock().len()
    }
}

// ---------------------------------------------------------------------------------------------
// The algorithm

struct Fetcher<'a> {
    session: &'a BrowserSession,
    fixture_root: &'a [u8],
}

struct Hop<'a> {
    url: &'a str,
    method: &'a str,
    headers: &'a [(String, String)],
    body: &'a [u8],
    origin_header: Option<&'a str>,
    referrer: Option<String>,
    cookies: bool,
}

impl Fetcher<'_> {
    fn send(
        &self,
        request: &FetchRequest,
        hop: &Hop<'_>,
    ) -> Result<crate::net::RawResponse, NetError> {
        let mut headers: Vec<(String, String)> = hop.headers.to_vec();
        if !headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("accept"))
        {
            headers.push(("Accept".into(), "*/*".into()));
        }
        if let Some(origin) = hop.origin_header {
            headers.push(("Origin".into(), origin.to_owned()));
        }
        if let Some(referrer) = &hop.referrer {
            headers.push(("Referer".into(), referrer.clone()));
        }
        exchange(&Exchange {
            url: hop.url,
            method: hop.method,
            headers: &headers,
            body: hop.body,
            document_url: &request.document_url,
            use_cookies: hop.cookies,
            browser: Some(self.session),
            fixture_root: self.fixture_root,
        })
    }

    fn run(&self, request: &FetchRequest) -> Result<FetchResponse, NetError> {
        let document = parse_https(&request.document_url).map_err(|_| {
            NetError::new(
                ErrorKind::InvalidUrl,
                "expected an absolute HTTPS document URL",
            )
        })?;
        let request_origin = document.origin.clone();
        let mut current = parse_https(&request.url)?.without_fragment;
        let first_origin = parse_https(&current)?.origin;

        // Method and headers.
        let method = match request.method.to_ascii_uppercase().as_str() {
            "GET" | "HEAD" | "POST" | "PUT" | "DELETE" | "OPTIONS" => {
                request.method.to_ascii_uppercase()
            }
            _ if request.method == "PATCH" => "PATCH".to_owned(),
            "CONNECT" | "TRACE" | "TRACK" => return Err(blocked("forbidden request method")),
            _ => return Err(blocked("unsupported request method")),
        };
        if !request.body.is_empty() && matches!(method.as_str(), "GET" | "HEAD") {
            return Err(blocked("a GET or HEAD request cannot have a body"));
        }
        if request.headers.len() > MAX_HEADERS {
            return Err(blocked("too many request headers"));
        }
        let mut headers = Vec::new();
        for (name, value) in &request.headers {
            if !is_token(name) || !clean_value(value) {
                return Err(blocked("invalid request header"));
            }
            if !is_forbidden_header(name) {
                headers.push((name.clone(), value.trim().to_owned()));
            }
        }

        let first_cross_origin = first_origin != request_origin;
        match request.mode {
            Mode::SameOrigin if first_cross_origin => {
                return Err(blocked(
                    "same-origin mode does not allow cross-origin requests",
                ));
            }
            Mode::NoCors => {
                if !is_safelisted_method(&method) {
                    return Err(blocked("no-cors mode only allows GET, HEAD and POST"));
                }
                // Anything that is not a safelisted header is silently dropped.
                headers.retain(|(name, value)| is_safelisted_request_header(name, value));
            }
            _ => {}
        }

        let mut method = method;
        let mut body = request.body.clone();
        let mut tainted = false;
        let mut redirected = false;
        let mut hops = 0;
        loop {
            let hop_origin = parse_https(&current)?.origin;
            let cross_origin = hop_origin != request_origin;
            let cors = request.mode == Mode::Cors && (cross_origin || tainted);
            let origin_header = if tainted {
                Some("null".to_owned())
            } else if request.mode == Mode::Cors
                && (cross_origin || !matches!(method.as_str(), "GET" | "HEAD"))
                || request.mode == Mode::NoCors && method == "POST" && cross_origin
            {
                Some(request_origin.serialize())
            } else {
                None
            };
            let credentials = match request.credentials {
                Credentials::Include => true,
                Credentials::SameOrigin => !cross_origin && !tainted,
                Credentials::Omit => false,
            };
            let referrer =
                referrer_for(request.referrer_policy, &request.document_url, &hop_origin);

            if cors {
                let needed = unsafe_headers(&headers);
                if !is_safelisted_method(&method) || !needed.is_empty() {
                    self.preflight(
                        request,
                        &current,
                        &method,
                        &needed,
                        origin_header.as_deref().unwrap_or("null"),
                        credentials,
                    )?;
                }
            }

            let response = self.send(
                request,
                &Hop {
                    url: &current,
                    method: &method,
                    headers: &headers,
                    body: &body,
                    origin_header: origin_header.as_deref(),
                    referrer,
                    cookies: credentials,
                },
            )?;
            let response_headers = Headers(response.headers.clone());

            if cors {
                cors_check(
                    &response_headers,
                    origin_header.as_deref().unwrap_or("null"),
                    credentials,
                )?;
            }

            let is_redirect = matches!(response.status, 301 | 302 | 303 | 307 | 308)
                && response_headers.get("location").is_some();
            if is_redirect {
                match request.redirect {
                    Redirect::Error => {
                        return Err(NetError::new(
                            ErrorKind::RedirectBlocked,
                            "the request was redirected and redirect mode is error",
                        ))
                    }
                    Redirect::Manual => {
                        return Ok(FetchResponse {
                            response_type: ResponseType::OpaqueRedirect,
                            status: 0,
                            url: response.url,
                            redirected,
                            headers: Vec::new(),
                            body: Vec::new(),
                        })
                    }
                    Redirect::Follow => {}
                }
                hops += 1;
                if hops > MAX_REDIRECTS {
                    return Err(NetError::new(
                        ErrorKind::TooManyRedirects,
                        "too many redirects",
                    ));
                }
                let location = response_headers.get("location").unwrap_or("");
                let target = resolve(&current, location)
                    .and_then(|url| parse_https(&url).ok())
                    .ok_or_else(|| {
                        NetError::new(
                            ErrorKind::RedirectBlocked,
                            "redirect does not point to an HTTPS URL without credentials",
                        )
                    })?;
                if request.mode == Mode::SameOrigin && target.origin != request_origin {
                    return Err(blocked(
                        "same-origin mode does not allow a cross-origin redirect",
                    ));
                }
                // A hop that leaves the origin makes it opaque for the rest of the chain.
                if target.origin != hop_origin && hop_origin != request_origin {
                    tainted = true;
                }
                if target.origin != hop_origin {
                    headers.retain(|(name, _)| !name.eq_ignore_ascii_case("authorization"));
                }
                let to_get = response.status == 303 && method != "HEAD"
                    || matches!(response.status, 301 | 302) && method == "POST";
                if to_get {
                    method = "GET".into();
                    body.clear();
                    headers.retain(|(name, _)| {
                        let lower = name.to_ascii_lowercase();
                        !lower.starts_with("content-") || lower == "content-language"
                    });
                }
                current = target.without_fragment;
                redirected = true;
                continue;
            }

            return Ok(finish(
                request,
                &response,
                &response_headers,
                cors || cross_origin,
                redirected,
            ));
        }
    }

    /// The CORS-preflight fetch of section 4.8, with the result cache.
    fn preflight(
        &self,
        request: &FetchRequest,
        url: &str,
        method: &str,
        headers: &[String],
        origin: &str,
        credentials: bool,
    ) -> Result<(), NetError> {
        let key = (origin.to_owned(), url.to_owned(), credentials);
        if self.session.preflight.permits(&key, method, headers) {
            return Ok(());
        }
        let mut sent = vec![(
            "Access-Control-Request-Method".to_owned(),
            method.to_owned(),
        )];
        if !headers.is_empty() {
            sent.push((
                "Access-Control-Request-Headers".to_owned(),
                headers.join(","),
            ));
        }
        let target = parse_https(url)?.origin;
        let response = self.send(
            request,
            &Hop {
                url,
                method: "OPTIONS",
                headers: &sent,
                body: &[],
                origin_header: Some(origin),
                referrer: referrer_for(request.referrer_policy, &request.document_url, &target),
                // A preflight never carries credentials.
                cookies: false,
            },
        )?;
        let fail = |reason: String| blocked(format!("CORS preflight failed: {reason}"));
        if !(200..300).contains(&response.status) {
            return Err(fail(format!("HTTP {}", response.status)));
        }
        let response_headers = Headers(response.headers);
        cors_check(&response_headers, origin, credentials).map_err(|error| fail(error.detail))?;

        let methods = list(response_headers.get("access-control-allow-methods"));
        let allowed = list(response_headers.get("access-control-allow-headers"));
        let wildcard_methods = !credentials && methods.iter().any(|item| item == "*");
        let wildcard_headers = !credentials && allowed.iter().any(|item| item == "*");
        let method_ok = is_safelisted_method(method)
            || wildcard_methods
            || methods
                .iter()
                .any(|item| *item == method.to_ascii_lowercase());
        if !method_ok {
            return Err(fail(format!(
                "method {method} is not in Access-Control-Allow-Methods"
            )));
        }
        for name in headers {
            if !(allowed.contains(name) || wildcard_headers && name != "authorization") {
                return Err(fail(format!(
                    "header {name} is not in Access-Control-Allow-Headers"
                )));
            }
        }
        let seconds = response_headers
            .get("access-control-max-age")
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_PREFLIGHT_SECONDS)
            .min(MAX_PREFLIGHT_SECONDS);
        if seconds > 0 {
            self.session.preflight.store(
                key,
                PreflightEntry {
                    methods,
                    headers: allowed,
                    wildcard_methods,
                    wildcard_headers,
                    expires: Instant::now() + Duration::from_secs(seconds),
                },
            );
        }
        Ok(())
    }
}

/// The CORS check of the Fetch Standard (section 4.9): the response must name the request's
/// origin (or `*` when no credentials are involved) and, for credentialed requests, allow them.
fn cors_check(headers: &Headers, origin: &str, credentials: bool) -> Result<(), NetError> {
    let fail = |reason: &str| blocked(format!("CORS check failed: {reason}"));
    let Some(allowed) = headers.get("access-control-allow-origin") else {
        return Err(fail("no Access-Control-Allow-Origin header"));
    };
    if !credentials && allowed == "*" {
        return Ok(());
    }
    if allowed != origin {
        return Err(fail(&format!(
            "Access-Control-Allow-Origin is {allowed:?}, expected {origin:?}"
        )));
    }
    if credentials && headers.get("access-control-allow-credentials") != Some("true") {
        return Err(fail(
            "credentials were sent but Access-Control-Allow-Credentials is not true",
        ));
    }
    Ok(())
}

fn finish(
    request: &FetchRequest,
    response: &crate::net::RawResponse,
    headers: &Headers,
    cross_origin: bool,
    redirected: bool,
) -> FetchResponse {
    if cross_origin && request.mode == Mode::NoCors {
        return FetchResponse {
            response_type: ResponseType::Opaque,
            status: 0,
            url: response.url.clone(),
            redirected,
            headers: Vec::new(),
            body: Vec::new(),
        };
    }
    let credentials = request.credentials == Credentials::Include;
    let exposed = list(headers.get("access-control-expose-headers"));
    let all_exposed = !credentials && exposed.iter().any(|name| name == "*");
    let visible: Vec<(String, String)> = headers
        .0
        .iter()
        .filter(|(name, _)| {
            let lower = name.to_ascii_lowercase();
            if matches!(lower.as_str(), "set-cookie" | "set-cookie2") {
                return false;
            }
            !cross_origin
                || SAFELISTED_RESPONSE_HEADERS.contains(&lower.as_str())
                || exposed.contains(&lower)
                || all_exposed
        })
        .map(|(name, value)| (name.to_ascii_lowercase(), value.clone()))
        .collect();
    FetchResponse {
        response_type: if cross_origin {
            ResponseType::Cors
        } else {
            ResponseType::Basic
        },
        status: response.status,
        url: response.url.clone(),
        redirected,
        headers: visible,
        body: response.body.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_parse_to_origins_and_reject_credentials_and_other_schemes() {
        let parsed = parse_https("HTTPS://Example.COM:443/a/b?q=1#frag").unwrap();
        assert_eq!(parsed.origin.serialize(), "https://example.com");
        assert_eq!(parsed.without_fragment, "https://example.com/a/b?q=1");
        assert_eq!(
            parse_https("https://example.com").unwrap().without_fragment,
            "https://example.com/"
        );
        assert_eq!(
            parse_https("https://example.com:8443/")
                .unwrap()
                .origin
                .serialize(),
            "https://example.com:8443"
        );
        assert_eq!(
            parse_https("https://[::1]:8443/x")
                .unwrap()
                .origin
                .serialize(),
            "https://[::1]:8443"
        );
        for bad in [
            "https://user:pw@example.com/",
            "https:///x",
            "example.com/x",
        ] {
            assert_eq!(
                parse_https(bad).unwrap_err().kind,
                ErrorKind::InvalidUrl,
                "{bad}"
            );
        }
        assert_eq!(
            parse_https("http://example.com/").unwrap_err().kind,
            ErrorKind::InsecureScheme
        );
    }

    #[test]
    fn locations_resolve_against_the_redirecting_url() {
        let base = "https://example.com/a/b/c?x=1";
        for (location, expected) in [
            ("https://other.test/z", "https://other.test/z"),
            ("//cdn.test/z", "https://cdn.test/z"),
            ("/root", "https://example.com/root"),
            ("sibling", "https://example.com/a/b/sibling"),
            ("?y=2", "https://example.com/a/b/c?y=2"),
        ] {
            assert_eq!(
                resolve(base, location).as_deref(),
                Some(expected),
                "{location}"
            );
        }
        assert_eq!(resolve(base, ""), None);
        assert_eq!(resolve(base, "/x\r\nSet-Cookie: a=b"), None);
    }

    #[test]
    fn request_header_safelist_and_forbidden_names() {
        for (name, value, safe) in [
            ("Accept", "text/html", true),
            ("Accept", "a{b", false),
            ("Accept-Language", "en-US,en;q=0.9", true),
            (
                "Content-Type",
                "application/x-www-form-urlencoded; charset=UTF-8",
                true,
            ),
            ("Content-Type", "text/plain", true),
            ("Content-Type", "application/json", false),
            ("Range", "bytes=0-99", true),
            ("Range", "bytes=0-9,20-29", false),
            ("X-Custom", "1", false),
            ("Authorization", "Bearer x", false),
        ] {
            assert_eq!(
                is_safelisted_request_header(name, value),
                safe,
                "{name}: {value}"
            );
        }
        assert_eq!(
            unsafe_headers(&[
                ("X-B".into(), "1".into()),
                ("accept".into(), "*/*".into()),
                ("x-a".into(), "1".into())
            ]),
            ["x-a", "x-b"]
        );
        for name in [
            "Cookie",
            "host",
            "Sec-Fetch-Mode",
            "Proxy-Authorization",
            "Origin",
            "Referer",
            "Content-Length",
            "User-Agent",
        ] {
            assert!(is_forbidden_header(name), "{name}");
        }
        assert!(!is_forbidden_header("X-Requested-With"));
    }

    #[test]
    fn referrer_policies_choose_full_origin_or_nothing() {
        let document = "https://app.example.com/watch?v=1#t=2";
        let same = parse_https("https://app.example.com/api").unwrap().origin;
        let other = parse_https("https://api.other.test/").unwrap().origin;
        let full = Some("https://app.example.com/watch?v=1".to_owned());
        let origin = Some("https://app.example.com/".to_owned());
        for (policy, to_same, to_other) in [
            (ReferrerPolicy::NoReferrer, None, None),
            (ReferrerPolicy::SameOrigin, full.clone(), None),
            (ReferrerPolicy::Origin, origin.clone(), origin.clone()),
            (ReferrerPolicy::StrictOrigin, origin.clone(), origin.clone()),
            (
                ReferrerPolicy::OriginWhenCrossOrigin,
                full.clone(),
                origin.clone(),
            ),
            (
                ReferrerPolicy::StrictOriginWhenCrossOrigin,
                full.clone(),
                origin.clone(),
            ),
            (ReferrerPolicy::UnsafeUrl, full.clone(), full.clone()),
            (
                ReferrerPolicy::NoReferrerWhenDowngrade,
                full.clone(),
                full.clone(),
            ),
        ] {
            assert_eq!(referrer_for(policy, document, &same), to_same, "{policy:?}");
            assert_eq!(
                referrer_for(policy, document, &other),
                to_other,
                "{policy:?}"
            );
        }
        assert_eq!(
            ReferrerPolicy::parse(" Same-Origin "),
            Some(ReferrerPolicy::SameOrigin)
        );
        assert_eq!(ReferrerPolicy::parse("bogus"), None);
        assert_eq!(
            ReferrerPolicy::default(),
            ReferrerPolicy::StrictOriginWhenCrossOrigin
        );
    }

    fn headers(pairs: &[(&str, &str)]) -> Headers {
        Headers(
            pairs
                .iter()
                .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn the_cors_check_refuses_wildcards_for_credentials_and_mismatched_origins() {
        let origin = "https://app.test";
        assert!(cors_check(
            &headers(&[("Access-Control-Allow-Origin", "*")]),
            origin,
            false
        )
        .is_ok());
        assert!(cors_check(
            &headers(&[("Access-Control-Allow-Origin", origin)]),
            origin,
            false
        )
        .is_ok());
        assert!(cors_check(
            &headers(&[("Access-Control-Allow-Origin", "*")]),
            origin,
            true
        )
        .is_err());
        assert!(cors_check(
            &headers(&[("Access-Control-Allow-Origin", origin)]),
            origin,
            true
        )
        .is_err());
        assert!(cors_check(
            &headers(&[
                ("Access-Control-Allow-Origin", origin),
                ("Access-Control-Allow-Credentials", "true")
            ]),
            origin,
            true
        )
        .is_ok());
        assert!(cors_check(
            &headers(&[("Access-Control-Allow-Origin", "https://evil.test")]),
            origin,
            false
        )
        .is_err());
        assert!(cors_check(
            &headers(&[("Access-Control-Allow-Origin", "null")]),
            origin,
            false
        )
        .is_err());
        assert!(cors_check(
            &headers(&[("Access-Control-Allow-Origin", "null")]),
            "null",
            false
        )
        .is_ok());
        assert!(cors_check(&headers(&[]), origin, false).is_err());
        // Several values joined by a proxy are never a match.
        assert!(cors_check(
            &headers(&[(
                "Access-Control-Allow-Origin",
                "https://app.test, https://app.test"
            )]),
            origin,
            false
        )
        .is_err());
    }

    #[test]
    fn the_preflight_cache_expires_and_matches_methods_and_headers() {
        let cache = PreflightCache::default();
        let key = (
            "https://app.test".to_owned(),
            "https://api.test/x".to_owned(),
            false,
        );
        let entry = |seconds: u64, wildcard: bool| PreflightEntry {
            methods: vec!["put".into()],
            headers: vec!["x-a".into()],
            wildcard_methods: false,
            wildcard_headers: wildcard,
            expires: Instant::now() + Duration::from_secs(seconds),
        };
        assert!(!cache.permits(&key, "PUT", &[]));
        cache.store(key.clone(), entry(60, false));
        assert!(cache.permits(&key, "PUT", &["x-a".into()]));
        assert!(cache.permits(&key, "GET", &[]));
        assert!(!cache.permits(&key, "DELETE", &[]));
        assert!(!cache.permits(&key, "PUT", &["x-b".into()]));
        assert!(!cache.permits(&(key.0.clone(), key.1.clone(), true), "PUT", &[]));
        cache.store(key.clone(), entry(60, true));
        assert!(cache.permits(&key, "PUT", &["x-b".into()]));
        assert!(
            !cache.permits(&key, "PUT", &["authorization".into()]),
            "* never covers Authorization"
        );
        cache.store(key.clone(), entry(0, false));
        assert!(!cache.permits(&key, "PUT", &[]));
        assert_eq!(cache.len(), 0);
    }
}
