//! An in-memory cookie jar for one browsing session.
//!
//! The jar follows RFC 6265bis (the "cookies, the sequel" draft that browsers implement) with
//! Gust's own privacy rules layered on top:
//!
//! * `Domain`, `Path`, `Secure`, `HttpOnly`, `Expires`/`Max-Age` and `SameSite`, with a missing
//!   `SameSite` meaning `Lax`, as in every current browser.
//! * The `__Secure-` and `__Host-` name prefixes.
//! * Size limits: 4096 bytes for a name and value together, 1024 for an attribute value, 50
//!   cookies per site-wide domain group and 3000 in all, evicting the least recently used.
//! * A built-in public suffix table, so a site can never set a cookie for `co.uk` or `github.io`
//!   and "same site" means the same registrable domain.
//! * **No third-party cookies.** A request made on behalf of a page on another site (a script,
//!   image or XHR to a different registrable domain) neither sends nor stores cookies, whatever
//!   `SameSite` says. Top-level navigations are first party, so `consent.youtube.com`, sign-in
//!   redirects and other chains between sites keep working, and `SameSite=Strict` is withheld
//!   from a navigation that a page on another site started.
//! * The jar lives in memory for the browsing session only. It is never written to disk.
//!
//! This module is pure Rust. The native loader in `platform/macos/net/net.m` calls into it per
//! request and per redirect hop through [`ffi`], with Foundation's own cookie storage switched off.

use std::collections::HashMap;
use std::sync::Mutex;

const MAX_NAME_VALUE_BYTES: usize = 4096;
const MAX_ATTRIBUTE_BYTES: usize = 1024;
const MAX_PER_GROUP: usize = 50;
const MAX_TOTAL: usize = 3000;
const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Browsers cap a cookie's lifetime at about 400 days.
const MAX_LIFETIME_SECONDS: u64 = 400 * 24 * 3600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SameSite {
    Strict,
    Lax,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// Lower-case, without a leading dot. For a host-only cookie this is the request host.
    pub domain: String,
    pub host_only: bool,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: SameSite,
    /// Unix seconds, or `None` for a session cookie.
    pub expires: Option<u64>,
    created: u64,
    accessed: u64,
}

/// Why a `Set-Cookie` header was not stored. Used by tests and diagnostics, never shown to pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    Malformed,
    TooLarge,
    ThirdParty,
    DomainMismatch,
    PublicSuffix,
    InsecureOrigin,
    Prefix,
    SameSiteNoneNeedsSecure,
    HttpOnlyFromScript,
    OverwritesHttpOnly,
}

/// Where a request or response sits, for the third-party and `SameSite` rules.
#[derive(Clone, Copy, Debug, Default)]
pub struct Context<'a> {
    /// The URL of the top-level document the request is made for. For a top-level navigation
    /// this is the request URL itself. `None` means "unknown": treated as third party.
    pub site_for_cookies: Option<&'a str>,
    /// The page that started a navigation, or `None` when the person did (address bar, reload).
    pub initiator: Option<&'a str>,
    /// Whether the request navigates the top-level document (as opposed to loading a resource).
    pub top_level_navigation: bool,
    /// GET and HEAD: `SameSite=Lax` cookies may travel on a cross-site top-level navigation.
    pub safe_method: bool,
    /// Some earlier URL in the redirect chain was cross-site with the initiator.
    pub chain_cross_site: bool,
}

#[derive(Default)]
pub struct CookieJar {
    cookies: Vec<Cookie>,
    clock: u64,
}

// ---------------------------------------------------------------------------------------------
// URLs and sites

#[derive(Clone, Debug, PartialEq, Eq)]
struct Origin {
    secure: bool,
    host: String,
    path: String,
}

fn parse_origin(url: &str) -> Option<Origin> {
    let (scheme, rest) = url.split_once("://")?;
    let secure = match scheme.to_ascii_lowercase().as_str() {
        "https" | "wss" => true,
        "http" | "ws" => false,
        _ => return None,
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let authority = authority.rsplit('@').next()?;
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next()?
    } else {
        authority.split(':').next()?
    };
    if host.is_empty() {
        return None;
    }
    let after = &rest[end..];
    let path = after.split(['?', '#']).next().unwrap_or("");
    Some(Origin {
        secure,
        host: host.trim_end_matches('.').to_ascii_lowercase(),
        path: if path.is_empty() {
            "/".into()
        } else {
            path.to_owned()
        },
    })
}

fn is_ip(host: &str) -> bool {
    host.parse::<std::net::IpAddr>().is_ok()
}

/// The registrable domain (eTLD+1) of a host, or the host itself for an address or a bare suffix.
pub fn registrable_domain(host: &str) -> String {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if is_ip(&host) || !host.contains('.') {
        return host;
    }
    let labels: Vec<&str> = host.split('.').collect();
    // The longest matching public suffix, with one label added.
    for start in 0..labels.len() {
        let suffix = labels[start..].join(".");
        if is_public_suffix(&suffix) {
            return if start == 0 {
                host
            } else {
                labels[start - 1..].join(".")
            };
        }
        // `*.ck` style rules: the suffix is one label longer than the listed name.
        if start + 1 < labels.len() && is_wildcard_suffix(&labels[start + 1..].join(".")) {
            return if start == 0 {
                host
            } else {
                labels[start - 1..].join(".")
            };
        }
    }
    // The default rule: any single-label TLD is a public suffix.
    labels[labels.len() - 2..].join(".")
}

fn is_public_suffix(candidate: &str) -> bool {
    !candidate.contains('.') || PUBLIC_SUFFIXES.contains(&candidate)
}

fn is_wildcard_suffix(parent: &str) -> bool {
    WILDCARD_SUFFIXES.contains(&parent)
}

/// Whether a whole name is a public suffix, including the `*.ck` wildcard rules.
fn is_suffix(name: &str) -> bool {
    is_public_suffix(name)
        || name
            .split_once('.')
            .is_some_and(|(_, parent)| is_wildcard_suffix(parent))
}

/// Whether two URLs are on the same site: the same scheme-insensitive registrable domain. (All
/// loads are HTTPS, so Gust does not need "schemeful" same-site.)
pub fn same_site(first: &str, second: &str) -> bool {
    match (parse_origin(first), parse_origin(second)) {
        (Some(a), Some(b)) => registrable_domain(&a.host) == registrable_domain(&b.host),
        _ => false,
    }
}

fn domain_matches(host: &str, domain: &str) -> bool {
    host == domain
        || (!is_ip(host)
            && host
                .strip_suffix(domain)
                .is_some_and(|rest| rest.ends_with('.')))
}

fn path_matches(request: &str, cookie: &str) -> bool {
    request == cookie
        || (request.starts_with(cookie)
            && (cookie.ends_with('/') || request[cookie.len()..].starts_with('/')))
}

fn default_path(request_path: &str) -> String {
    if !request_path.starts_with('/') {
        return "/".into();
    }
    match request_path.rfind('/') {
        Some(0) | None => "/".into(),
        Some(index) => request_path[..index].to_owned(),
    }
}

// ---------------------------------------------------------------------------------------------
// Dates

fn month(name: &str) -> Option<u64> {
    [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ]
    .iter()
    .position(|candidate| name.len() >= 3 && name[..3].eq_ignore_ascii_case(candidate))
    .map(|index| index as u64 + 1)
}

fn days_from_civil(year: i64, month: u64, day: u64) -> i64 {
    // Howard Hinnant's algorithm.
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = (year - era * 400) as u64;
    let shifted = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era as i64 - 719_468
}

/// The cookie-date parsing algorithm of RFC 6265 section 5.1.1. Returns Unix seconds.
pub fn parse_cookie_date(text: &str) -> Option<i64> {
    let mut time = None;
    let mut day = None;
    let mut month_number = None;
    let mut year = None;
    let delimiters = |c: char| matches!(c, '\t' | ' '..='/' | ';'..='@' | '['..='`' | '{'..='~');
    for token in text.split(delimiters).filter(|token| !token.is_empty()) {
        if time.is_none() {
            let parts: Vec<&str> = token.splitn(3, ':').collect();
            if let [h, m, s] = parts[..] {
                let digits = |value: &str, max: usize| -> Option<u64> {
                    let end = value
                        .find(|c: char| !c.is_ascii_digit())
                        .unwrap_or(value.len());
                    if end > 0 && end <= max {
                        value[..end].parse().ok()
                    } else {
                        None
                    }
                };
                if let (Some(h), Some(m), Some(s)) = (digits(h, 2), digits(m, 2), digits(s, 2)) {
                    time = Some((h, m, s));
                    continue;
                }
            }
        }
        let leading = token
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(token.len());
        if day.is_none() && (1..=2).contains(&leading) {
            day = token[..leading].parse::<u64>().ok();
            continue;
        }
        if month_number.is_none() {
            if let Some(found) = month(token) {
                month_number = Some(found);
                continue;
            }
        }
        if year.is_none() && (2..=4).contains(&leading) {
            year = token[..leading].parse::<i64>().ok();
        }
    }
    let (mut year, month, day, (h, m, s)) = (year?, month_number?, day?, time?);
    if (70..=99).contains(&year) {
        year += 1900;
    } else if (0..=69).contains(&year) {
        year += 2000;
    }
    if !(1..=31).contains(&day) || year < 1601 || h > 23 || m > 59 || s > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + (h * 3600 + m * 60 + s) as i64)
}

// ---------------------------------------------------------------------------------------------
// Parsing

fn is_control(text: &str) -> bool {
    text.bytes()
        .any(|byte| (byte < 0x20 && byte != b'\t') || byte == 0x7f)
}

struct Parsed {
    name: String,
    value: String,
    domain: Option<String>,
    path: Option<String>,
    secure: bool,
    http_only: bool,
    same_site: Option<SameSite>,
    max_age: Option<i64>,
    expires: Option<i64>,
}

fn parse(header: &str) -> Result<Parsed, Rejection> {
    let mut parts = header.split(';');
    let pair = parts.next().unwrap_or("");
    let (name, value) = match pair.split_once('=') {
        Some((name, value)) => (name.trim(), value.trim()),
        // A cookie without '=' is a value with an empty name (RFC 6265bis).
        None => ("", pair.trim()),
    };
    if is_control(name) || is_control(value) || (name.is_empty() && value.is_empty()) {
        return Err(Rejection::Malformed);
    }
    if name.len() + value.len() > MAX_NAME_VALUE_BYTES {
        return Err(Rejection::TooLarge);
    }
    let mut parsed = Parsed {
        name: name.to_owned(),
        value: value.to_owned(),
        domain: None,
        path: None,
        secure: false,
        http_only: false,
        same_site: None,
        max_age: None,
        expires: None,
    };
    for attribute in parts {
        let (key, argument) = attribute
            .split_once('=')
            .map_or((attribute.trim(), ""), |(key, value)| {
                (key.trim(), value.trim())
            });
        if argument.len() > MAX_ATTRIBUTE_BYTES {
            continue;
        }
        match key.to_ascii_lowercase().as_str() {
            "expires" => parsed.expires = parse_cookie_date(argument),
            "max-age" => {
                let digits = argument.strip_prefix('-').unwrap_or(argument);
                if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                    parsed.max_age = Some(argument.parse::<i64>().unwrap_or(
                        if argument.starts_with('-') {
                            i64::MIN
                        } else {
                            i64::MAX
                        },
                    ));
                }
            }
            "domain" => {
                let domain = argument.trim_start_matches('.').to_ascii_lowercase();
                parsed.domain = (!domain.is_empty()).then_some(domain);
            }
            "path" => {
                parsed.path = argument.starts_with('/').then(|| argument.to_owned());
            }
            "secure" => parsed.secure = true,
            "httponly" => parsed.http_only = true,
            "samesite" => {
                parsed.same_site = match argument.to_ascii_lowercase().as_str() {
                    "strict" => Some(SameSite::Strict),
                    "lax" => Some(SameSite::Lax),
                    "none" => Some(SameSite::None),
                    _ => None,
                };
            }
            _ => {}
        }
    }
    Ok(parsed)
}

/// Splits the combined `Set-Cookie` value Foundation returns (repeated fields are joined with
/// commas) back into one header per cookie, without splitting inside an `Expires` date.
pub fn split_set_cookie(combined: &str) -> Vec<&str> {
    let bytes = combined.as_bytes();
    let mut cookies = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b',' {
            // A comma starts a new cookie when what follows looks like `name=`, i.e. the next
            // '=' comes before the next ';' or ','.
            let rest = &combined[index + 1..];
            let trimmed = rest.trim_start();
            let boundary = trimmed.find(['=', ';', ',']);
            let new_cookie = boundary.is_some_and(|at| {
                trimmed.as_bytes()[at] == b'='
                    && at > 0
                    && !trimmed[..at].contains(char::is_whitespace)
            });
            if new_cookie {
                cookies.push(combined[start..index].trim());
                start = index + 1;
            }
        }
        index += 1;
    }
    let last = combined[start..].trim();
    if !last.is_empty() {
        cookies.push(last);
    }
    cookies.retain(|cookie| !cookie.is_empty());
    cookies
}

// ---------------------------------------------------------------------------------------------
// The jar

impl CookieJar {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.cookies.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cookies.is_empty()
    }

    pub fn clear(&mut self) {
        self.cookies.clear();
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    fn purge(&mut self, now: u64) {
        self.cookies
            .retain(|cookie| cookie.expires.is_none_or(|expires| expires > now));
    }

    /// Stores one `Set-Cookie` header received from `url`. `script` is true for `document.cookie`
    /// writes, which cannot create or replace `HttpOnly` cookies.
    pub fn store(
        &mut self,
        url: &str,
        header: &str,
        context: &Context<'_>,
        script: bool,
        now: u64,
    ) -> Result<(), Rejection> {
        let origin = parse_origin(url).ok_or(Rejection::Malformed)?;
        if !third_party_allowed(url, context) {
            return Err(Rejection::ThirdParty);
        }
        let parsed = parse(header)?;
        if script && parsed.http_only {
            return Err(Rejection::HttpOnlyFromScript);
        }
        let host = origin.host.as_str();

        // Domain: host-only unless a Domain attribute names the host or a parent of it.
        let (domain, host_only) = match &parsed.domain {
            None => (host.to_owned(), true),
            // A site may name itself as the Domain when it is a public suffix (a hosting
            // platform's own page) or an address; that is still a host-only cookie.
            Some(domain) if domain == host && (is_ip(host) || is_suffix(host)) => {
                (domain.clone(), true)
            }
            Some(domain) if is_suffix(domain) => return Err(Rejection::PublicSuffix),
            Some(domain) => {
                if is_ip(host) || !domain_matches(host, domain) {
                    return Err(Rejection::DomainMismatch);
                }
                (domain.clone(), false)
            }
        };
        let path = parsed
            .path
            .clone()
            .unwrap_or_else(|| default_path(&origin.path));

        if (parsed.secure || parsed.same_site == Some(SameSite::None)) && !origin.secure {
            return Err(Rejection::InsecureOrigin);
        }
        if parsed.same_site == Some(SameSite::None) && !parsed.secure {
            return Err(Rejection::SameSiteNoneNeedsSecure);
        }
        // Name prefixes. A cookie with no name takes the prefix from its value.
        let prefixed = if parsed.name.is_empty() {
            &parsed.value
        } else {
            &parsed.name
        };
        let lower = prefixed.to_ascii_lowercase();
        if lower.starts_with("__secure-") && !(parsed.secure && origin.secure) {
            return Err(Rejection::Prefix);
        }
        if lower.starts_with("__host-")
            && !(parsed.secure
                && origin.secure
                && parsed.domain.is_none()
                && parsed.path.as_deref() == Some("/"))
        {
            return Err(Rejection::Prefix);
        }
        // SameSite limits what is *sent*, not what a top-level response may set, so a sign-in or
        // consent redirect reached from another site can still plant its cookies.
        let same_site_value = parsed.same_site.unwrap_or(SameSite::Lax);

        let lifetime = match (parsed.max_age, parsed.expires) {
            (Some(seconds), _) => Some(seconds),
            (None, Some(date)) => Some(date.saturating_sub(now as i64)),
            (None, None) => None,
        };
        let expires = lifetime
            .map(|seconds| now.saturating_add((seconds.max(0) as u64).min(MAX_LIFETIME_SECONDS)));

        let existing = self.cookies.iter().position(|cookie| {
            cookie.name == parsed.name
                && cookie.domain == domain
                && cookie.path == path
                && cookie.host_only == host_only
        });
        if let Some(index) = existing {
            if script && self.cookies[index].http_only {
                return Err(Rejection::OverwritesHttpOnly);
            }
        }

        // An expired value deletes the cookie.
        if expires.is_some_and(|at| at <= now) || lifetime.is_some_and(|seconds| seconds <= 0) {
            if let Some(index) = existing {
                self.cookies.remove(index);
            }
            return Ok(());
        }

        let stamp = self.tick();
        let created = existing.map_or(stamp, |index| self.cookies[index].created);
        let cookie = Cookie {
            name: parsed.name,
            value: parsed.value,
            domain,
            host_only,
            path,
            secure: parsed.secure,
            http_only: parsed.http_only,
            same_site: same_site_value,
            expires,
            created,
            accessed: stamp,
        };
        match existing {
            Some(index) => self.cookies[index] = cookie,
            None => self.cookies.push(cookie),
        }
        self.purge(now);
        self.evict();
        Ok(())
    }

    /// Stores every cookie in a combined `Set-Cookie` header value. Returns how many were kept.
    pub fn store_all(
        &mut self,
        url: &str,
        combined: &str,
        context: &Context<'_>,
        now: u64,
    ) -> usize {
        split_set_cookie(combined)
            .into_iter()
            .filter(|header| self.store(url, header, context, false, now).is_ok())
            .count()
    }

    fn evict(&mut self) {
        let mut per_group: HashMap<String, usize> = HashMap::new();
        for cookie in &self.cookies {
            *per_group
                .entry(registrable_domain(&cookie.domain))
                .or_default() += 1;
        }
        for (group, count) in per_group {
            if count <= MAX_PER_GROUP {
                continue;
            }
            let mut members: Vec<(u64, usize)> = self
                .cookies
                .iter()
                .enumerate()
                .filter(|(_, cookie)| registrable_domain(&cookie.domain) == group)
                .map(|(index, cookie)| (cookie.accessed, index))
                .collect();
            members.sort_unstable();
            let mut doomed: Vec<usize> = members
                .into_iter()
                .take(count - MAX_PER_GROUP)
                .map(|(_, index)| index)
                .collect();
            doomed.sort_unstable_by(|a, b| b.cmp(a));
            for index in doomed {
                self.cookies.remove(index);
            }
        }
        if self.cookies.len() > MAX_TOTAL {
            self.cookies
                .sort_by_key(|cookie| std::cmp::Reverse(cookie.accessed));
            self.cookies.truncate(MAX_TOTAL);
        }
    }

    fn matching(
        &mut self,
        url: &str,
        context: &Context<'_>,
        include_http_only: bool,
        now: u64,
    ) -> Vec<usize> {
        let Some(origin) = parse_origin(url) else {
            return Vec::new();
        };
        if !third_party_allowed(url, context) {
            return Vec::new();
        }
        self.purge(now);
        let cross_site_navigation = context.chain_cross_site
            || context
                .initiator
                .is_some_and(|initiator| !same_site(initiator, url));
        let mut selected: Vec<usize> = self
            .cookies
            .iter()
            .enumerate()
            .filter(|(_, cookie)| {
                let domain_ok = if cookie.host_only {
                    origin.host == cookie.domain
                } else {
                    domain_matches(&origin.host, &cookie.domain)
                };
                domain_ok
                    && path_matches(&origin.path, &cookie.path)
                    && (!cookie.secure || origin.secure)
                    && (include_http_only || !cookie.http_only)
                    && same_site_allows(cookie.same_site, cross_site_navigation, context)
            })
            .map(|(index, _)| index)
            .collect();
        selected.sort_by(|&a, &b| {
            let (a, b) = (&self.cookies[a], &self.cookies[b]);
            b.path
                .len()
                .cmp(&a.path.len())
                .then(a.created.cmp(&b.created))
        });
        selected
    }

    /// The value of the `Cookie` request header for `url`, or `None` when no cookie applies.
    pub fn header_for(&mut self, url: &str, context: &Context<'_>, now: u64) -> Option<String> {
        let selected = self.matching(url, context, true, now);
        self.serialize(&selected, now)
    }

    /// What `document.cookie` returns for a document at `url`: no `HttpOnly` cookies.
    pub fn script_visible(&mut self, url: &str, now: u64) -> String {
        let context = Context {
            site_for_cookies: Some(url),
            ..Context::default()
        };
        let selected = self.matching(url, &context, false, now);
        self.serialize(&selected, now).unwrap_or_default()
    }

    fn serialize(&mut self, selected: &[usize], now: u64) -> Option<String> {
        if selected.is_empty() {
            return None;
        }
        let stamp = now.max(self.clock) + 1;
        let mut header = String::new();
        for &index in selected {
            let cookie = &mut self.cookies[index];
            cookie.accessed = stamp;
            let piece = if cookie.name.is_empty() {
                cookie.value.clone()
            } else {
                format!("{}={}", cookie.name, cookie.value)
            };
            if header.len() + piece.len() + 2 > MAX_HEADER_BYTES {
                break;
            }
            if !header.is_empty() {
                header.push_str("; ");
            }
            header.push_str(&piece);
        }
        self.clock = stamp;
        (!header.is_empty()).then_some(header)
    }

    /// A snapshot for tests and diagnostics.
    pub fn cookies(&self) -> &[Cookie] {
        &self.cookies
    }
}

/// Third-party requests neither send nor store cookies. A top-level navigation is first party.
fn third_party_allowed(url: &str, context: &Context<'_>) -> bool {
    if context.top_level_navigation {
        return true;
    }
    context
        .site_for_cookies
        .is_some_and(|site| same_site(site, url))
}

fn same_site_allows(
    same_site: SameSite,
    cross_site_navigation: bool,
    context: &Context<'_>,
) -> bool {
    if !cross_site_navigation {
        return true;
    }
    match same_site {
        SameSite::None => true,
        SameSite::Lax => context.top_level_navigation && context.safe_method,
        SameSite::Strict => false,
    }
}

// ---------------------------------------------------------------------------------------------
// A shared jar and the entry points the native loader calls

/// A jar behind a lock, with the wall clock. One per browsing session.
pub struct Jar(Mutex<CookieJar>);

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

impl Default for Jar {
    fn default() -> Self {
        Self(Mutex::new(CookieJar::new()))
    }
}

impl Jar {
    fn lock(&self) -> std::sync::MutexGuard<'_, CookieJar> {
        // A panic while holding the lock leaves a consistent Vec, so keep serving.
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn header_for(&self, url: &str, context: &Context<'_>) -> Option<String> {
        self.lock().header_for(url, context, now())
    }

    pub fn store_all(&self, url: &str, combined: &str, context: &Context<'_>) -> usize {
        self.lock().store_all(url, combined, context, now())
    }

    pub fn script_visible(&self, url: &str) -> String {
        self.lock().script_visible(url, now())
    }

    /// A `document.cookie = value` assignment from a page at `url`.
    pub fn set_from_script(&self, url: &str, value: &str) -> Result<(), Rejection> {
        let context = Context {
            site_for_cookies: Some(url),
            ..Context::default()
        };
        self.lock().store(url, value, &context, true, now())
    }

    pub fn clear(&self) {
        self.lock().clear();
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub mod ffi {
    //! The functions `platform/macos/net/net.m` calls for each request and redirect hop. The
    //! loader receives their addresses and the jar through `RustwebOptions`, so no symbol has to
    //! survive linking. All text arguments are UTF-8 byte ranges; a null range is empty.

    use super::{same_site, Context, Jar};
    use std::ffi::c_void;
    use std::slice;

    pub const SAFE_METHOD: u8 = 1;
    pub const TOP_LEVEL: u8 = 2;
    pub const CHAIN_CROSS_SITE: u8 = 4;

    fn text<'a>(data: *const u8, len: usize) -> &'a str {
        if data.is_null() || len == 0 {
            return "";
        }
        // SAFETY: The caller passes a live buffer of `len` bytes for the duration of the call.
        std::str::from_utf8(unsafe { slice::from_raw_parts(data, len) }).unwrap_or("")
    }

    fn context<'a>(site: &'a str, initiator: &'a str, flags: u8) -> Context<'a> {
        Context {
            site_for_cookies: (!site.is_empty()).then_some(site),
            initiator: (!initiator.is_empty()).then_some(initiator),
            top_level_navigation: flags & TOP_LEVEL != 0,
            safe_method: flags & SAFE_METHOD != 0,
            chain_cross_site: flags & CHAIN_CROSS_SITE != 0,
        }
    }

    /// Writes the `Cookie` header value for `url` into `buffer` and returns its length, which can
    /// exceed `capacity` (nothing is then written and the caller retries with a larger buffer).
    /// Returns 0 when no cookie applies.
    ///
    /// # Safety
    /// `jar` must point to a live `Jar`, and every pointer must be valid for its length.
    #[allow(clippy::too_many_arguments)]
    pub unsafe extern "C" fn cookie_header(
        jar: *const c_void,
        url: *const u8,
        url_len: usize,
        site: *const u8,
        site_len: usize,
        initiator: *const u8,
        initiator_len: usize,
        flags: u8,
        buffer: *mut u8,
        capacity: usize,
    ) -> usize {
        // SAFETY: The caller passes the `Jar` it was given, alive for the whole request.
        let Some(jar) = (unsafe { jar.cast::<Jar>().as_ref() }) else {
            return 0;
        };
        let context = context(text(site, site_len), text(initiator, initiator_len), flags);
        let Some(header) = jar.header_for(text(url, url_len), &context) else {
            return 0;
        };
        if header.len() <= capacity && !buffer.is_null() {
            // SAFETY: `buffer` has `capacity` writable bytes.
            unsafe { buffer.copy_from_nonoverlapping(header.as_ptr(), header.len()) };
        }
        header.len()
    }

    /// Stores the cookies of a combined `Set-Cookie` value received from `url`.
    ///
    /// # Safety
    /// As for [`cookie_header`].
    #[allow(clippy::too_many_arguments)]
    pub unsafe extern "C" fn cookie_store(
        jar: *const c_void,
        url: *const u8,
        url_len: usize,
        site: *const u8,
        site_len: usize,
        initiator: *const u8,
        initiator_len: usize,
        flags: u8,
        set_cookie: *const u8,
        set_cookie_len: usize,
    ) {
        // SAFETY: As in `cookie_header`.
        let Some(jar) = (unsafe { jar.cast::<Jar>().as_ref() }) else {
            return;
        };
        let context = context(text(site, site_len), text(initiator, initiator_len), flags);
        jar.store_all(
            text(url, url_len),
            text(set_cookie, set_cookie_len),
            &context,
        );
    }

    /// Whether two URLs are on the same site.
    ///
    /// # Safety
    /// Both pointers must be valid for their lengths.
    pub unsafe extern "C" fn cookie_same_site(
        first: *const u8,
        first_len: usize,
        second: *const u8,
        second_len: usize,
    ) -> bool {
        same_site(text(first, first_len), text(second, second_len))
    }
}

// ---------------------------------------------------------------------------------------------
// Public suffixes

/// Multi-label public suffixes. This is a curated subset of the Public
/// Suffix List: every country-code second-level registry common enough to matter, plus the hosting
/// platforms where unrelated people share one parent domain. A name not listed is treated as its
/// last label being the suffix (the PSL default rule), which errs towards treating a site's own
/// subdomains as one party; the omission can only make Gust *more* permissive for a sibling
/// subdomain of an unlisted multi-label registry, so keep the list growing rather than trusting it
/// as complete.
const PUBLIC_SUFFIXES: &[&str] = &[
    "ac.at",
    "ac.il",
    "ac.in",
    "ac.jp",
    "ac.kr",
    "ac.nz",
    "ac.th",
    "ac.uk",
    "ac.za",
    "appspot.com",
    "azurewebsites.net",
    "blogspot.ca",
    "blogspot.co.uk",
    "blogspot.com",
    "blogspot.de",
    "blogspot.fr",
    "blogspot.in",
    "blogspot.jp",
    "blogspot.mx",
    "blogspot.ru",
    "cdn.cloudflare.net",
    "cloudfront.net",
    "co.at",
    "co.id",
    "co.il",
    "co.in",
    "co.jp",
    "co.kr",
    "co.nz",
    "co.th",
    "co.uk",
    "co.za",
    "com.ar",
    "com.au",
    "com.br",
    "com.cn",
    "com.co",
    "com.eg",
    "com.hk",
    "com.mx",
    "com.my",
    "com.ng",
    "com.pe",
    "com.ph",
    "com.pk",
    "com.ru",
    "com.sa",
    "com.sg",
    "com.tr",
    "com.tw",
    "com.ua",
    "com.ve",
    "com.vn",
    "compute.amazonaws.com",
    "dev.azure.com",
    "edu.au",
    "edu.cn",
    "edu.hk",
    "edu.sg",
    "edu.tr",
    "fly.dev",
    "gov.au",
    "gov.br",
    "gov.cn",
    "gov.hk",
    "gov.in",
    "gov.sg",
    "gov.tr",
    "gov.uk",
    "gov.za",
    "web.app",
    "firebaseapp.com",
    "gitlab.io",
    "github.io",
    "githubusercontent.com",
    "glitch.me",
    "herokuapp.com",
    "id.au",
    "lg.jp",
    "me.uk",
    "mil.br",
    "myshopify.com",
    "ne.jp",
    "net.au",
    "net.br",
    "net.cn",
    "net.in",
    "net.nz",
    "net.ru",
    "net.uk",
    "netlify.app",
    "no-ip.org",
    "nom.co",
    "or.at",
    "or.jp",
    "or.kr",
    "org.au",
    "org.br",
    "org.cn",
    "org.hk",
    "org.il",
    "org.in",
    "org.nz",
    "org.ru",
    "org.sg",
    "org.tr",
    "org.tw",
    "org.uk",
    "org.za",
    "pages.dev",
    "pythonanywhere.com",
    "repl.co",
    "s3.amazonaws.com",
    "surge.sh",
    "vercel.app",
    "wixsite.com",
    "workers.dev",
    "wordpress.com",
    "onrender.com",
    "ngrok.io",
    "ngrok-free.app",
    "trycloudflare.com",
    "r2.dev",
    "web.val.run",
    "hf.space",
    "streamlit.app",
    "pages.github.io",
    "duckdns.org",
];

/// Names `x` for which `*.x` is a public suffix (PSL wildcard rules).
const WILDCARD_SUFFIXES: &[&str] = &["ck", "er", "fk", "jm", "kh", "mm", "np", "pg", "zw"];

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_700_000_000;

    fn top(url: &str) -> Context<'_> {
        Context {
            site_for_cookies: Some(url),
            top_level_navigation: true,
            safe_method: true,
            ..Context::default()
        }
    }

    fn page_requests<'a>(document: &'a str) -> Context<'a> {
        Context {
            site_for_cookies: Some(document),
            safe_method: true,
            ..Context::default()
        }
    }

    fn store(jar: &mut CookieJar, url: &str, header: &str) -> Result<(), Rejection> {
        jar.store(url, header, &top(url), false, NOW)
    }

    #[test]
    fn public_suffix_tables_have_no_duplicates_or_single_labels() {
        for table in [PUBLIC_SUFFIXES, WILDCARD_SUFFIXES] {
            let mut sorted = table.to_vec();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), table.len());
        }
        assert!(PUBLIC_SUFFIXES.iter().all(|suffix| suffix.contains('.')));
    }

    #[test]
    fn registrable_domains_use_the_public_suffix_table() {
        for (host, expected) in [
            ("www.youtube.com", "youtube.com"),
            ("m.youtube.com", "youtube.com"),
            ("youtube.com", "youtube.com"),
            ("a.b.example.co.uk", "example.co.uk"),
            ("example.co.uk", "example.co.uk"),
            ("co.uk", "co.uk"),
            ("user.github.io", "user.github.io"),
            ("a.user.github.io", "user.github.io"),
            ("github.io", "github.io"),
            ("com", "com"),
            ("localhost", "localhost"),
            ("127.0.0.1", "127.0.0.1"),
            ("foo.www.ck", "foo.www.ck"),
            ("EXAMPLE.com.", "example.com"),
        ] {
            assert_eq!(registrable_domain(host), expected, "{host}");
        }
        assert!(same_site(
            "https://m.youtube.com/a",
            "https://www.youtube.com/b"
        ));
        assert!(!same_site("https://youtube.com/", "https://ytimg.com/"));
        assert!(!same_site("https://a.github.io/", "https://b.github.io/"));
    }

    #[test]
    fn stores_and_sends_host_only_and_domain_cookies_with_path_rules() {
        let mut jar = CookieJar::new();
        let page = "https://www.example.com/app/index.html";
        store(&mut jar, page, "a=1").unwrap();
        store(&mut jar, page, "b=2; Domain=example.com; Path=/").unwrap();
        store(&mut jar, page, "c=3; Path=/app/sub").unwrap();
        store(&mut jar, page, "d=4; Path=/app").unwrap();
        let header = |jar: &mut CookieJar, url: &str| jar.header_for(url, &top(url), NOW);
        // Longer paths first, then creation order. "a" took the default path /app, "c" has a
        // deeper path than the request and is not sent.
        assert_eq!(header(&mut jar, page).as_deref(), Some("a=1; d=4; b=2"));
        // A sibling host receives only the Domain cookie.
        assert_eq!(
            header(&mut jar, "https://api.example.com/x").as_deref(),
            Some("b=2")
        );
        // The default path of /app/index.html is /app, so a request to /application misses.
        assert_eq!(
            header(&mut jar, "https://www.example.com/application").as_deref(),
            Some("b=2")
        );
        assert_eq!(header(&mut jar, "https://example.org/"), None);
    }

    #[test]
    fn domain_attribute_must_contain_the_host_and_not_be_a_public_suffix() {
        let mut jar = CookieJar::new();
        let page = "https://www.example.co.uk/";
        assert_eq!(
            store(&mut jar, page, "a=1; Domain=co.uk"),
            Err(Rejection::PublicSuffix)
        );
        assert_eq!(
            store(&mut jar, page, "a=1; Domain=uk"),
            Err(Rejection::PublicSuffix)
        );
        assert_eq!(
            store(&mut jar, page, "a=1; Domain=other.co.uk"),
            Err(Rejection::DomainMismatch)
        );
        assert_eq!(
            store(&mut jar, page, "a=1; Domain=www.example.co.uk"),
            Ok(())
        );
        assert_eq!(store(&mut jar, page, "a=1; Domain=.example.co.uk"), Ok(()));
        assert_eq!(
            store(&mut jar, "https://user.github.io/", "a=1; Domain=github.io"),
            Err(Rejection::PublicSuffix)
        );
        // An address can only set a host-only cookie.
        assert_eq!(
            store(&mut jar, "https://10.0.0.1/", "a=1; Domain=0.0.1"),
            Err(Rejection::DomainMismatch)
        );
        // Naming the host itself still makes a domain cookie, which subdomains receive, except
        // where the host is a public suffix or an address.
        assert!(jar
            .cookies()
            .iter()
            .any(|c| c.domain == "www.example.co.uk" && !c.host_only));
        assert_eq!(
            store(&mut jar, "https://github.io/", "g=1; Domain=github.io"),
            Ok(())
        );
        assert!(jar.cookies().iter().any(|c| c.name == "g" && c.host_only));
        assert_eq!(
            store(&mut jar, "https://10.0.0.1/", "i=1; Domain=10.0.0.1"),
            Ok(())
        );
        assert!(jar.cookies().iter().any(|c| c.name == "i" && c.host_only));
    }

    #[test]
    fn secure_and_host_prefixes_are_enforced() {
        let mut jar = CookieJar::new();
        let page = "https://example.com/dir/page";
        assert_eq!(
            store(&mut jar, page, "__Secure-a=1"),
            Err(Rejection::Prefix)
        );
        assert_eq!(store(&mut jar, page, "__Secure-a=1; Secure"), Ok(()));
        assert_eq!(
            store(&mut jar, page, "__Host-b=1; Secure"),
            Err(Rejection::Prefix)
        );
        assert_eq!(
            store(
                &mut jar,
                page,
                "__Host-b=1; Secure; Path=/; Domain=example.com"
            ),
            Err(Rejection::Prefix)
        );
        assert_eq!(
            store(&mut jar, page, "__Host-b=1; Secure; Path=/dir"),
            Err(Rejection::Prefix)
        );
        assert_eq!(store(&mut jar, page, "__Host-b=1; Secure; Path=/"), Ok(()));
        // The prefix check is case-insensitive and also applies to a nameless cookie's value.
        assert_eq!(
            store(&mut jar, page, "__SECURE-c=1"),
            Err(Rejection::Prefix)
        );
        assert_eq!(store(&mut jar, page, "=__Host-d"), Err(Rejection::Prefix));
        // Secure cookies cannot come from, or go to, an insecure origin.
        assert_eq!(
            store(&mut jar, "http://example.com/", "e=1; Secure"),
            Err(Rejection::InsecureOrigin)
        );
        let mut jar = CookieJar::new();
        store(&mut jar, "https://example.com/", "s=1; Secure").unwrap();
        assert_eq!(
            jar.header_for("http://example.com/", &top("http://example.com/"), NOW),
            None
        );
    }

    #[test]
    fn same_site_none_requires_secure_and_the_default_is_lax() {
        let mut jar = CookieJar::new();
        let page = "https://example.com/";
        assert_eq!(
            store(&mut jar, page, "a=1; SameSite=None"),
            Err(Rejection::SameSiteNoneNeedsSecure)
        );
        store(&mut jar, page, "n=1; SameSite=None; Secure").unwrap();
        store(&mut jar, page, "d=1").unwrap();
        store(&mut jar, page, "s=1; SameSite=Strict").unwrap();
        store(&mut jar, page, "l=1; SameSite=Lax").unwrap();
        store(&mut jar, page, "x=1; SameSite=bogus").unwrap();
        let find = |name: &str| {
            jar.cookies()
                .iter()
                .find(|c| c.name == name)
                .unwrap()
                .same_site
        };
        assert_eq!(find("n"), SameSite::None);
        assert_eq!(find("d"), SameSite::Lax);
        assert_eq!(find("s"), SameSite::Strict);
        assert_eq!(find("l"), SameSite::Lax);
        assert_eq!(find("x"), SameSite::Lax);
    }

    #[test]
    fn same_site_cookies_follow_the_initiator_of_a_navigation() {
        let mut jar = CookieJar::new();
        let site = "https://example.com/";
        for header in [
            "n=1; SameSite=None; Secure",
            "l=1; SameSite=Lax",
            "s=1; SameSite=Strict",
        ] {
            store(&mut jar, site, header).unwrap();
        }
        // Typed into the address bar: no initiator, every cookie travels.
        assert_eq!(
            jar.header_for(site, &top(site), NOW).as_deref(),
            Some("n=1; l=1; s=1")
        );
        // Followed from a page on the same site.
        let same = Context {
            initiator: Some("https://www.example.com/x"),
            ..top(site)
        };
        assert_eq!(
            jar.header_for(site, &same, NOW).as_deref(),
            Some("n=1; l=1; s=1")
        );
        // Followed from another site: Strict is withheld, Lax travels on a safe method only.
        let cross = Context {
            initiator: Some("https://evil.test/"),
            ..top(site)
        };
        assert_eq!(
            jar.header_for(site, &cross, NOW).as_deref(),
            Some("n=1; l=1")
        );
        let cross_post = Context {
            safe_method: false,
            ..cross
        };
        assert_eq!(
            jar.header_for(site, &cross_post, NOW).as_deref(),
            Some("n=1")
        );
        // A redirect chain that crossed sites keeps the restriction.
        let chain = Context {
            chain_cross_site: true,
            ..top(site)
        };
        assert_eq!(
            jar.header_for(site, &chain, NOW).as_deref(),
            Some("n=1; l=1")
        );
    }

    #[test]
    fn third_party_requests_send_and_store_no_cookies() {
        let mut jar = CookieJar::new();
        let tracker = "https://tracker.test/pixel";
        store(&mut jar, tracker, "id=42; SameSite=None; Secure").unwrap();
        let page = "https://news.example/";
        // An image on the news page asks the tracker for its cookie: nothing is sent.
        assert_eq!(jar.header_for(tracker, &page_requests(page), NOW), None);
        // And the tracker's response cannot set one while embedded.
        assert_eq!(
            jar.store(
                tracker,
                "x=1; SameSite=None; Secure",
                &page_requests(page),
                false,
                NOW
            ),
            Err(Rejection::ThirdParty)
        );
        // The same request from a page on the tracker's own site carries it.
        assert_eq!(
            jar.header_for(tracker, &page_requests("https://www.tracker.test/"), NOW)
                .as_deref(),
            Some("id=42")
        );
        // An unknown site for cookies counts as third party.
        assert_eq!(jar.header_for(tracker, &Context::default(), NOW), None);
    }

    #[test]
    fn http_only_cookies_are_hidden_from_and_protected_against_scripts() {
        let mut jar = CookieJar::new();
        let page = "https://example.com/";
        store(&mut jar, page, "session=s; HttpOnly").unwrap();
        store(&mut jar, page, "theme=dark").unwrap();
        assert_eq!(jar.script_visible(page, NOW), "theme=dark");
        assert_eq!(
            jar.header_for(page, &top(page), NOW).as_deref(),
            Some("session=s; theme=dark")
        );
        let script = |jar: &mut CookieJar, value: &str| {
            jar.store(page, value, &page_requests(page), true, NOW)
        };
        assert_eq!(
            script(&mut jar, "a=1; HttpOnly"),
            Err(Rejection::HttpOnlyFromScript)
        );
        assert_eq!(
            script(&mut jar, "session=hijacked"),
            Err(Rejection::OverwritesHttpOnly)
        );
        assert_eq!(script(&mut jar, "theme=light"), Ok(()));
        assert_eq!(jar.script_visible(page, NOW), "theme=light");
    }

    #[test]
    fn expiry_max_age_deletion_and_lifetime_cap() {
        let mut jar = CookieJar::new();
        let page = "https://example.com/";
        store(&mut jar, page, "keep=1; Max-Age=60").unwrap();
        store(
            &mut jar,
            page,
            "dated=1; Expires=Wed, 21 Oct 2037 07:28:00 GMT",
        )
        .unwrap();
        store(
            &mut jar,
            page,
            "gone=1; Expires=Wed, 21 Oct 2015 07:28:00 GMT",
        )
        .unwrap();
        store(&mut jar, page, "session=1").unwrap();
        // Max-Age wins over Expires.
        store(
            &mut jar,
            page,
            "both=1; Max-Age=10; Expires=Wed, 21 Oct 2037 07:28:00 GMT",
        )
        .unwrap();
        assert_eq!(jar.len(), 4);
        let at = |name: &str| {
            jar.cookies()
                .iter()
                .find(|c| c.name == name)
                .unwrap()
                .expires
        };
        assert_eq!(at("keep"), Some(NOW + 60));
        assert_eq!(at("both"), Some(NOW + 10));
        assert_eq!(at("session"), None);
        // The far-future date is capped at 400 days.
        assert_eq!(at("dated"), Some(NOW + MAX_LIFETIME_SECONDS));
        // Deleting with Max-Age=0 or a past date removes an existing cookie.
        store(&mut jar, page, "keep=; Max-Age=0").unwrap();
        store(
            &mut jar,
            page,
            "session=; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
        )
        .unwrap();
        assert!(jar
            .cookies()
            .iter()
            .all(|c| c.name != "keep" && c.name != "session"));
        // Expired entries are purged when the jar is read.
        assert_eq!(
            jar.header_for(page, &top(page), NOW + 20).as_deref(),
            Some("dated=1")
        );
    }

    #[test]
    fn cookie_dates_follow_the_lenient_algorithm() {
        for (text, expected) in [
            ("Wed, 21 Oct 2015 07:28:00 GMT", Some(1_445_412_480)),
            ("Wednesday, 21-Oct-15 07:28:00 GMT", Some(1_445_412_480)),
            ("Wed Oct 21 07:28:00 2015", Some(1_445_412_480)),
            ("21 Oct 2015 07:28:00", Some(1_445_412_480)),
            ("Thu, 01 Jan 1970 00:00:00 GMT", Some(0)),
            ("Thu, 32 Jan 2015 00:00:00 GMT", None),
            ("Thu, 01 Foo 2015 00:00:00 GMT", None),
            ("Thu, 01 Jan 2015 25:00:00 GMT", None),
            ("garbage", None),
        ] {
            assert_eq!(parse_cookie_date(text), expected, "{text}");
        }
    }

    #[test]
    fn oversized_and_malformed_cookies_are_rejected() {
        let mut jar = CookieJar::new();
        let page = "https://example.com/";
        let big = format!("a={}", "x".repeat(MAX_NAME_VALUE_BYTES));
        assert_eq!(store(&mut jar, page, &big), Err(Rejection::TooLarge));
        let fits = format!("a={}", "x".repeat(MAX_NAME_VALUE_BYTES - 1));
        assert_eq!(store(&mut jar, page, &fits), Ok(()));
        assert_eq!(store(&mut jar, page, ""), Err(Rejection::Malformed));
        assert_eq!(store(&mut jar, page, "=;"), Err(Rejection::Malformed));
        assert_eq!(store(&mut jar, page, "a=b\x01c"), Err(Rejection::Malformed));
        assert_eq!(
            store(&mut jar, page, "a=b\nSet-Cookie: c=d"),
            Err(Rejection::Malformed)
        );
        // An oversized attribute is ignored, not fatal.
        let long_path = format!("p=1; Path=/{}", "a".repeat(MAX_ATTRIBUTE_BYTES));
        assert_eq!(store(&mut jar, page, &long_path), Ok(()));
        // A nameless cookie is a value only.
        store(&mut jar, page, "flag").unwrap();
        assert!(jar
            .header_for(page, &top(page), NOW)
            .unwrap()
            .ends_with("flag"));
    }

    #[test]
    fn per_site_and_total_limits_evict_the_least_recently_used() {
        let mut jar = CookieJar::new();
        let page = "https://example.com/";
        for index in 0..(MAX_PER_GROUP + 5) {
            store(&mut jar, page, &format!("c{index}=1")).unwrap();
        }
        assert_eq!(jar.len(), MAX_PER_GROUP);
        // The oldest were evicted.
        assert!(jar.cookies().iter().all(|c| c.name != "c0"));
        assert!(jar.cookies().iter().any(|c| c.name == "c54"));
        // Other sites are unaffected.
        store(&mut jar, "https://other.test/", "x=1").unwrap();
        assert_eq!(jar.len(), MAX_PER_GROUP + 1);
    }

    #[test]
    fn replacing_a_cookie_keeps_its_creation_order() {
        let mut jar = CookieJar::new();
        let page = "https://example.com/";
        store(&mut jar, page, "a=1").unwrap();
        store(&mut jar, page, "b=1").unwrap();
        store(&mut jar, page, "a=2").unwrap();
        assert_eq!(
            jar.header_for(page, &top(page), NOW).as_deref(),
            Some("a=2; b=1")
        );
    }

    #[test]
    fn combined_set_cookie_headers_split_without_breaking_expires_dates() {
        let combined =
            "a=1; Path=/; Expires=Wed, 21 Oct 2037 07:28:00 GMT, b=2; Secure; HttpOnly, \
                        c=3; Max-Age=5";
        assert_eq!(
            split_set_cookie(combined),
            [
                "a=1; Path=/; Expires=Wed, 21 Oct 2037 07:28:00 GMT",
                "b=2; Secure; HttpOnly",
                "c=3; Max-Age=5"
            ]
        );
        assert_eq!(split_set_cookie("only=one"), ["only=one"]);
        assert_eq!(split_set_cookie("a=1,b=2"), ["a=1", "b=2"]);
        assert_eq!(split_set_cookie(""), Vec::<&str>::new());
        // A comma inside a value that is not followed by `name=` stays in the value.
        assert_eq!(split_set_cookie("a=1,2,3; Path=/"), ["a=1,2,3; Path=/"]);
        let mut jar = CookieJar::new();
        let page = "https://example.com/";
        assert_eq!(jar.store_all(page, combined, &top(page), NOW), 3);
        assert_eq!(jar.len(), 3);
    }

    #[test]
    fn consent_style_redirect_chains_keep_first_party_cookies() {
        // www.youtube.com -> consent.youtube.com -> back: all one site, started from the address
        // bar, so every cookie (including Strict) travels and every response may set cookies.
        let mut jar = CookieJar::new();
        let start = "https://www.youtube.com/";
        let consent = "https://consent.youtube.com/m?continue=x";
        store(
            &mut jar,
            start,
            "VISITOR=v1; Domain=youtube.com; Secure; SameSite=None; Path=/",
        )
        .unwrap();
        store(
            &mut jar,
            consent,
            "SOCS=abc; Domain=youtube.com; Secure; SameSite=Lax; Path=/",
        )
        .unwrap();
        let back = "https://www.youtube.com/watch?v=1";
        assert_eq!(
            jar.header_for(back, &top(back), NOW).as_deref(),
            Some("VISITOR=v1; SOCS=abc")
        );
        // Subresources of the watch page to the same site carry them, to another site do not.
        assert!(jar
            .header_for(
                "https://www.youtube.com/youtubei/v1/next",
                &page_requests(back),
                NOW
            )
            .is_some());
        assert!(jar
            .header_for("https://i.ytimg.com/vi/x.jpg", &page_requests(back), NOW)
            .is_none());
    }

    #[test]
    fn the_jar_is_shared_through_a_lock_and_script_writes_are_visible_to_requests() {
        let jar = Jar::default();
        let page = "https://example.com/";
        jar.store_all(page, "a=1, b=2; HttpOnly", &top(page));
        assert_eq!(jar.script_visible(page), "a=1");
        jar.set_from_script(page, "c=3; Path=/").unwrap();
        assert_eq!(
            jar.header_for(page, &top(page)).as_deref(),
            Some("a=1; b=2; c=3")
        );
        assert_eq!(jar.len(), 3);
        jar.clear();
        assert!(jar.is_empty());
    }
}
