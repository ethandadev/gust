//! URL parsing for extension purposes, WebExtensions match patterns and globs.
//!
//! Match pattern grammar (Chrome "Match patterns", MDN "Match patterns"):
//!
//! ```text
//! <all_urls> | <scheme>://<host>[:<port>]<path>
//! scheme = "*" | "http" | "https" | "ws" | "wss" | "ftp" | "file"
//! host   = "*" | "*." <hostname> | <hostname>      (empty for file:)
//! path   = "/" followed by anything; "*" matches any run of characters
//! ```
//!
//! Decisions that differ between engines are listed in `docs/EXTENSIONS.md`.
//! In short: `*` as a scheme matches only http and https; `<all_urls>` matches
//! http, https, ws, wss, ftp and file; a pattern without a port matches every
//! port; the path is matched against path plus query, never the fragment.

use std::fmt;

pub const MAX_PATTERN_LEN: usize = 2048;
pub const MAX_URL_LEN: usize = 32 * 1024;
const SCHEMES_FOR_ALL_URLS: [&str; 6] = ["http", "https", "ws", "wss", "ftp", "file"];

// ---------------------------------------------------------------------------
// URL parsing
// ---------------------------------------------------------------------------

/// A page URL reduced to what matching needs. Scheme and host are lower-cased,
/// default ports are dropped, dot segments are resolved, userinfo is removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrlParts {
    /// Normalised full URL including the fragment; what globs are matched against.
    pub spec: String,
    pub scheme: String,
    /// Empty for non-hierarchical URLs (`about:blank`, `data:`) and for `file:///`.
    pub host: String,
    pub port: Option<u16>,
    /// Path and query, never empty for hierarchical URLs (`/` at minimum).
    pub path_and_query: String,
    pub fragment: Option<String>,
}

impl UrlParts {
    pub fn is_hierarchical(&self) -> bool {
        matches!(
            self.scheme.as_str(),
            "http" | "https" | "ws" | "wss" | "ftp" | "file"
        )
    }

    /// `scheme://host[:port]`, the string used as an origin key.
    pub fn origin(&self) -> String {
        match self.port {
            Some(port) => format!("{}://{}:{}", self.scheme, self.host, port),
            None => format!("{}://{}", self.scheme, self.host),
        }
    }

    pub fn effective_port(&self) -> Option<u16> {
        self.port.or_else(|| default_port(&self.scheme))
    }
}

fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        "ftp" => Some(21),
        _ => None,
    }
}

fn is_special(scheme: &str) -> bool {
    matches!(scheme, "http" | "https" | "ws" | "wss" | "ftp" | "file")
}

/// Parse an absolute URL. Returns `None` for anything malformed, over-long, or
/// containing control characters.
pub fn parse_url(input: &str) -> Option<UrlParts> {
    let input = input.trim_matches(|c: char| c.is_ascii_whitespace());
    if input.is_empty() || input.len() > MAX_URL_LEN || input.chars().any(|c| c.is_control()) {
        return None;
    }
    let colon = input.find(':')?;
    let scheme = &input[..colon];
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic()
        || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }
    let scheme = scheme.to_ascii_lowercase();
    let rest = &input[colon + 1..];
    let (rest, fragment) = match rest.find('#') {
        Some(i) => (&rest[..i], Some(rest[i + 1..].to_string())),
        None => (rest, None),
    };

    let special = is_special(&scheme);
    let rest_owned;
    let rest = if special {
        // The URL standard treats backslash as a slash for special schemes.
        let end = rest.find('?').unwrap_or(rest.len());
        rest_owned = format!("{}{}", rest[..end].replace('\\', "/"), &rest[end..]);
        rest_owned.as_str()
    } else {
        rest
    };

    if !special && !rest.starts_with("//") {
        // about:blank, data:..., javascript:..., blob:...
        let spec = match &fragment {
            Some(f) => format!("{scheme}:{rest}#{f}"),
            None => format!("{scheme}:{rest}"),
        };
        return Some(UrlParts {
            spec,
            scheme,
            host: String::new(),
            port: None,
            path_and_query: rest.to_string(),
            fragment,
        });
    }

    let after = if let Some(stripped) = rest.strip_prefix("//") {
        stripped
    } else if special && scheme != "file" {
        // "http:example.com" style; the standard tolerates extra slashes only.
        rest.trim_start_matches('/')
    } else {
        rest
    };
    let after = if scheme != "file" {
        after.trim_start_matches('/')
    } else {
        after
    };

    let auth_end = after.find(['/', '?']).unwrap_or(after.len());
    let (authority, tail) = after.split_at(auth_end);
    let authority = authority.rsplit('@').next().unwrap_or("");
    let (host, port) = split_host_port(authority)?;
    let host = host.to_ascii_lowercase();
    if scheme != "file" && host.is_empty() {
        return None;
    }
    if host
        .chars()
        .any(|c| matches!(c, ' ' | '<' | '>' | '^' | '|' | '%' | '\\'))
    {
        return None;
    }
    let port = match port {
        Some(p) if Some(p) == default_port(&scheme) => None,
        other => other,
    };

    let (path_part, query_part) = match tail.find('?') {
        Some(i) => (&tail[..i], &tail[i..]),
        None => (tail, ""),
    };
    let path = normalize_path(path_part);
    let path_and_query = format!("{path}{query_part}");
    let mut spec = format!("{scheme}://{host}");
    if let Some(p) = port {
        spec.push_str(&format!(":{p}"));
    }
    spec.push_str(&path_and_query);
    if let Some(f) = &fragment {
        spec.push('#');
        spec.push_str(f);
    }
    Some(UrlParts {
        spec,
        scheme,
        host,
        port,
        path_and_query,
        fragment,
    })
}

fn split_host_port(authority: &str) -> Option<(&str, Option<u16>)> {
    if let Some(stripped) = authority.strip_prefix('[') {
        let close = stripped.find(']')?;
        let host = &authority[..close + 2];
        let rest = &stripped[close + 1..];
        return match rest {
            "" => Some((host, None)),
            _ => Some((host, parse_port(rest.strip_prefix(':')?)?)),
        };
    }
    match authority.rfind(':') {
        Some(i) => Some((&authority[..i], parse_port(&authority[i + 1..])?)),
        None => Some((authority, None)),
    }
}

/// `Some(None)` is an empty port (`http://a:/`), `None` is invalid.
fn parse_port(text: &str) -> Option<Option<u16>> {
    if text.is_empty() {
        return Some(None);
    }
    if !text.bytes().all(|b| b.is_ascii_digit()) || text.len() > 5 {
        return None;
    }
    text.parse::<u16>().ok().map(Some)
}

fn normalize_path(path: &str) -> String {
    if path.is_empty() {
        return "/".to_string();
    }
    let mut out: Vec<&str> = Vec::new();
    let segments: Vec<&str> = path.split('/').skip(1).collect();
    let last = segments.len().saturating_sub(1);
    for (i, segment) in segments.iter().enumerate() {
        let lower = segment.to_ascii_lowercase();
        match lower.as_str() {
            "." | "%2e" => {
                if i == last {
                    out.push("");
                }
            }
            ".." | ".%2e" | "%2e." | "%2e%2e" => {
                out.pop();
                if i == last {
                    out.push("");
                }
            }
            _ => out.push(segment),
        }
    }
    format!("/{}", out.join("/"))
}

// ---------------------------------------------------------------------------
// Globs
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Lit(char),
    AnyChar,
    AnyRun,
}

/// A compiled glob: `*` matches any run of characters, `?` (optional) matches
/// exactly one, and `\` escapes the next character. Matching is iterative with
/// single-star backtracking, so it is O(pattern * text) in the worst case and
/// never recurses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glob {
    source: String,
    tokens: Vec<Token>,
}

impl Glob {
    /// `question_mark`: treat `?` as a single-character wildcard (content script
    /// globs) rather than a literal (match pattern paths).
    pub fn new(pattern: &str, question_mark: bool) -> Glob {
        let mut tokens = Vec::new();
        let mut chars = pattern.chars();
        while let Some(c) = chars.next() {
            match c {
                '*' => {
                    if tokens.last() != Some(&Token::AnyRun) {
                        tokens.push(Token::AnyRun);
                    }
                }
                '?' if question_mark => tokens.push(Token::AnyChar),
                '\\' if question_mark => tokens.push(Token::Lit(chars.next().unwrap_or('\\'))),
                c => tokens.push(Token::Lit(c)),
            }
        }
        Glob {
            source: pattern.to_string(),
            tokens,
        }
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn matches(&self, text: &str) -> bool {
        let text: Vec<char> = text.chars().collect();
        let (mut p, mut t) = (0usize, 0usize);
        let (mut star, mut mark) = (None::<usize>, 0usize);
        while t < text.len() {
            match self.tokens.get(p) {
                Some(Token::AnyRun) => {
                    star = Some(p);
                    mark = t;
                    p += 1;
                }
                Some(Token::AnyChar) => {
                    p += 1;
                    t += 1;
                }
                Some(Token::Lit(c)) if *c == text[t] => {
                    p += 1;
                    t += 1;
                }
                _ => match star {
                    Some(s) => {
                        p = s + 1;
                        mark += 1;
                        t = mark;
                    }
                    None => return false,
                },
            }
        }
        while self.tokens.get(p) == Some(&Token::AnyRun) {
            p += 1;
        }
        p == self.tokens.len()
    }

    /// True when the glob has no wildcard at all.
    pub fn is_literal(&self) -> bool {
        self.tokens.iter().all(|t| matches!(t, Token::Lit(_)))
    }
}

/// A list of globs; an empty list matches nothing (callers decide what empty means).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GlobSet(Vec<Glob>);

impl GlobSet {
    pub fn new(patterns: &[String]) -> GlobSet {
        GlobSet(patterns.iter().map(|p| Glob::new(p, true)).collect())
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn any_match(&self, text: &str) -> bool {
        self.0.iter().any(|g| g.matches(text))
    }
}

// ---------------------------------------------------------------------------
// Match patterns
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatternError {
    Empty,
    TooLong,
    MissingScheme,
    UnsupportedScheme(String),
    MissingPath,
    InvalidHost(String),
    InvalidPort(String),
    FileHost,
}

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PatternError::Empty => write!(f, "empty match pattern"),
            PatternError::TooLong => write!(f, "match pattern longer than {MAX_PATTERN_LEN} bytes"),
            PatternError::MissingScheme => write!(f, "missing scheme separator \"://\""),
            PatternError::UnsupportedScheme(s) => write!(
                f,
                "unsupported scheme \"{s}\" (expected *, http, https, ws, wss, ftp or file)"
            ),
            PatternError::MissingPath => write!(f, "missing path (a pattern needs at least \"/\")"),
            PatternError::InvalidHost(h) => write!(f, "invalid host \"{h}\""),
            PatternError::InvalidPort(p) => write!(f, "invalid port \"{p}\""),
            PatternError::FileHost => write!(f, "file: patterns must have an empty host"),
        }
    }
}

impl std::error::Error for PatternError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchemeSpec {
    /// `<all_urls>`
    AllUrls,
    /// `*`: http and https.
    Web,
    Exact(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostSpec {
    Any,
    Exact(String),
    /// `*.example.com`: the domain itself and every subdomain.
    Subdomains(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchPattern {
    source: String,
    pub scheme: SchemeSpec,
    pub host: HostSpec,
    pub port: Option<u16>,
    path: Glob,
}

impl MatchPattern {
    pub fn parse(input: &str) -> Result<MatchPattern, PatternError> {
        if input.is_empty() {
            return Err(PatternError::Empty);
        }
        if input.len() > MAX_PATTERN_LEN {
            return Err(PatternError::TooLong);
        }
        if input == "<all_urls>" {
            return Ok(MatchPattern {
                source: input.to_string(),
                scheme: SchemeSpec::AllUrls,
                host: HostSpec::Any,
                port: None,
                path: Glob::new("/*", false),
            });
        }
        let (scheme_text, rest) = input.split_once("://").ok_or(PatternError::MissingScheme)?;
        let scheme = match scheme_text {
            "*" => SchemeSpec::Web,
            "http" | "https" | "ws" | "wss" | "ftp" | "file" => {
                SchemeSpec::Exact(scheme_text.to_string())
            }
            other => return Err(PatternError::UnsupportedScheme(other.to_string())),
        };
        let slash = rest.find('/').ok_or(PatternError::MissingPath)?;
        let (host_and_port, path) = rest.split_at(slash);
        let is_file = scheme == SchemeSpec::Exact("file".into());

        if is_file {
            if !host_and_port.is_empty() {
                return Err(PatternError::FileHost);
            }
            return Ok(MatchPattern {
                source: input.to_string(),
                scheme,
                host: HostSpec::Any,
                port: None,
                path: Glob::new(path, false),
            });
        }
        if host_and_port.is_empty() {
            return Err(PatternError::InvalidHost(String::new()));
        }
        let (host_text, port) = split_pattern_port(host_and_port)?;
        let host = parse_pattern_host(host_text)?;
        Ok(MatchPattern {
            source: input.to_string(),
            scheme,
            host,
            port,
            path: Glob::new(path, false),
        })
    }

    pub fn as_str(&self) -> &str {
        &self.source
    }

    pub fn path_glob(&self) -> &str {
        self.path.source()
    }

    fn scheme_matches(&self, scheme: &str) -> bool {
        match &self.scheme {
            SchemeSpec::AllUrls => SCHEMES_FOR_ALL_URLS.contains(&scheme),
            SchemeSpec::Web => scheme == "http" || scheme == "https",
            SchemeSpec::Exact(s) => s == scheme,
        }
    }

    pub fn matches(&self, url: &UrlParts) -> bool {
        if !self.scheme_matches(&url.scheme) {
            return false;
        }
        if url.scheme != "file" {
            let host_ok = match &self.host {
                HostSpec::Any => true,
                HostSpec::Exact(h) => url.host == *h,
                HostSpec::Subdomains(base) => {
                    url.host == *base
                        || (url.host.len() > base.len() + 1
                            && url.host.ends_with(base.as_str())
                            && url.host.as_bytes()[url.host.len() - base.len() - 1] == b'.')
                }
            };
            if !host_ok {
                return false;
            }
            if let Some(port) = self.port {
                if url.effective_port() != Some(port) {
                    return false;
                }
            }
        }
        self.path.matches(&url.path_and_query)
    }

    pub fn matches_str(&self, url: &str) -> bool {
        parse_url(url).is_some_and(|u| self.matches(&u))
    }

    /// Does the pattern cover every http(s) host on every path?
    pub fn is_all_hosts(&self) -> bool {
        matches!(self.scheme, SchemeSpec::AllUrls | SchemeSpec::Web)
            && self.host == HostSpec::Any
            && self.port.is_none()
            && self.path.source() == "/*"
    }

    /// Conservative: true only when every URL matched by `other` is certainly
    /// matched by `self`.
    pub fn subsumes(&self, other: &MatchPattern) -> bool {
        let scheme_ok = match (&self.scheme, &other.scheme) {
            (SchemeSpec::AllUrls, _) => true,
            (SchemeSpec::Web, SchemeSpec::Web) => true,
            (SchemeSpec::Web, SchemeSpec::Exact(s)) => s == "http" || s == "https",
            (SchemeSpec::Exact(a), SchemeSpec::Exact(b)) => a == b,
            _ => false,
        };
        if !scheme_ok {
            return false;
        }
        let host_ok = match (&self.host, &other.host) {
            (HostSpec::Any, _) => true,
            (HostSpec::Exact(a), HostSpec::Exact(b)) => a == b,
            (HostSpec::Subdomains(base), HostSpec::Exact(h)) => {
                h == base || h.ends_with(&format!(".{base}"))
            }
            (HostSpec::Subdomains(a), HostSpec::Subdomains(b)) => {
                b == a || b.ends_with(&format!(".{a}"))
            }
            _ => false,
        };
        if !host_ok {
            return false;
        }
        if self.port.is_some() && self.port != other.port {
            return false;
        }
        let mine = self.path.source();
        let theirs = other.path.source();
        mine == "/*" || mine == theirs || {
            // "/foo*" covers any pattern whose literal prefix starts with "/foo".
            match mine.strip_suffix('*') {
                Some(prefix) if !prefix.contains('*') => {
                    let literal_end = theirs.find('*').unwrap_or(theirs.len());
                    theirs[..literal_end].starts_with(prefix)
                }
                _ => false,
            }
        }
    }
}

fn split_pattern_port(host_and_port: &str) -> Result<(&str, Option<u16>), PatternError> {
    let (host, port_text) = if host_and_port.starts_with('[') {
        match host_and_port.find(']') {
            Some(i) => match host_and_port[i + 1..].strip_prefix(':') {
                Some(p) => (&host_and_port[..=i], Some(p)),
                None if host_and_port.len() == i + 1 => (host_and_port, None),
                None => return Err(PatternError::InvalidHost(host_and_port.to_string())),
            },
            None => return Err(PatternError::InvalidHost(host_and_port.to_string())),
        }
    } else {
        match host_and_port.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (host_and_port, None),
        }
    };
    let port = match port_text {
        None | Some("*") => None,
        Some(p) => {
            let valid = !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit());
            match p.parse::<u16>() {
                Ok(n) if valid && n != 0 => Some(n),
                _ => return Err(PatternError::InvalidPort(p.to_string())),
            }
        }
    };
    Ok((host, port))
}

fn parse_pattern_host(host: &str) -> Result<HostSpec, PatternError> {
    let invalid = || PatternError::InvalidHost(host.to_string());
    if host == "*" {
        return Ok(HostSpec::Any);
    }
    let (wild, name) = match host.strip_prefix("*.") {
        Some(rest) => (true, rest),
        None => (false, host),
    };
    if name.is_empty()
        || name.contains('*')
        || name.starts_with('.')
        || name.contains("..")
        || name
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "/\\?#@%<>\"'^|".contains(c))
    {
        return Err(invalid());
    }
    let name = name.to_ascii_lowercase();
    Ok(if wild {
        HostSpec::Subdomains(name)
    } else {
        HostSpec::Exact(name)
    })
}

// ---------------------------------------------------------------------------
// Sets
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MatchPatternSet {
    patterns: Vec<MatchPattern>,
}

impl MatchPatternSet {
    pub fn new(patterns: Vec<MatchPattern>) -> Self {
        MatchPatternSet { patterns }
    }

    pub fn parse_all<S: AsRef<str>>(items: &[S]) -> Result<Self, (usize, PatternError)> {
        let mut patterns = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            patterns.push(MatchPattern::parse(item.as_ref()).map_err(|e| (i, e))?);
        }
        Ok(MatchPatternSet { patterns })
    }

    pub fn patterns(&self) -> &[MatchPattern] {
        &self.patterns
    }

    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    pub fn len(&self) -> usize {
        self.patterns.len()
    }

    pub fn push(&mut self, pattern: MatchPattern) {
        if !self.patterns.contains(&pattern) {
            self.patterns.push(pattern);
        }
    }

    pub fn matches(&self, url: &UrlParts) -> bool {
        self.patterns.iter().any(|p| p.matches(url))
    }

    pub fn matches_str(&self, url: &str) -> bool {
        parse_url(url).is_some_and(|u| self.matches(&u))
    }

    pub fn has_all_hosts(&self) -> bool {
        self.patterns.iter().any(MatchPattern::is_all_hosts)
    }

    /// Every pattern of `other` is covered by some pattern of `self`.
    pub fn subsumes_set(&self, other: &MatchPatternSet) -> bool {
        other
            .patterns
            .iter()
            .all(|o| self.patterns.iter().any(|p| p.subsumes(o)))
    }

    pub fn union(&self, other: &MatchPatternSet) -> MatchPatternSet {
        let mut out = self.clone();
        for p in &other.patterns {
            out.push(p.clone());
        }
        out
    }

    pub fn sources(&self) -> Vec<String> {
        self.patterns.iter().map(|p| p.source.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pat(s: &str) -> MatchPattern {
        MatchPattern::parse(s).unwrap_or_else(|e| panic!("{s}: {e}"))
    }

    fn yes(pattern: &str, url: &str) {
        assert!(
            pat(pattern).matches_str(url),
            "{pattern} should match {url}"
        );
    }

    fn no(pattern: &str, url: &str) {
        assert!(
            !pat(pattern).matches_str(url),
            "{pattern} should not match {url}"
        );
    }

    // ---- URL parsing -----------------------------------------------------

    #[test]
    fn parses_basic_urls() {
        let u = parse_url("HTTPS://User:pw@Example.COM:443/a/b?c=1#frag").unwrap();
        assert_eq!(u.scheme, "https");
        assert_eq!(u.host, "example.com");
        assert_eq!(u.port, None);
        assert_eq!(u.path_and_query, "/a/b?c=1");
        assert_eq!(u.fragment.as_deref(), Some("frag"));
        assert_eq!(u.spec, "https://example.com/a/b?c=1#frag");
        assert_eq!(u.origin(), "https://example.com");
    }

    #[test]
    fn keeps_non_default_ports() {
        let u = parse_url("http://localhost:8080").unwrap();
        assert_eq!(u.port, Some(8080));
        assert_eq!(u.path_and_query, "/");
        assert_eq!(u.origin(), "http://localhost:8080");
        assert_eq!(parse_url("http://a:80/").unwrap().port, None);
        assert_eq!(parse_url("ws://a:80/").unwrap().port, None);
        assert_eq!(parse_url("https://a:80/").unwrap().port, Some(80));
    }

    #[test]
    fn parses_ipv6_hosts() {
        let u = parse_url("http://[::1]:3000/x").unwrap();
        assert_eq!(u.host, "[::1]");
        assert_eq!(u.port, Some(3000));
        assert!(parse_url("http://[::1/x").is_none());
    }

    #[test]
    fn resolves_dot_segments() {
        assert_eq!(
            parse_url("http://a.com/x/../y").unwrap().path_and_query,
            "/y"
        );
        assert_eq!(
            parse_url("http://a.com/x/./y/").unwrap().path_and_query,
            "/x/y/"
        );
        assert_eq!(
            parse_url("http://a.com/../../y").unwrap().path_and_query,
            "/y"
        );
        assert_eq!(
            parse_url("http://a.com/x/%2e%2e/y").unwrap().path_and_query,
            "/y"
        );
        assert_eq!(
            parse_url("http://a.com/a/b/..").unwrap().path_and_query,
            "/a/"
        );
    }

    #[test]
    fn backslashes_are_slashes_for_special_schemes() {
        let u = parse_url("http://a.com\\foo\\bar?x=\\y").unwrap();
        assert_eq!(u.host, "a.com");
        assert_eq!(u.path_and_query, "/foo/bar?x=\\y");
    }

    #[test]
    fn userinfo_cannot_spoof_host() {
        let u = parse_url("https://good.com@evil.com/").unwrap();
        assert_eq!(u.host, "evil.com");
        let u = parse_url("https://evil.com\\@good.com/").unwrap();
        assert_eq!(u.host, "evil.com");
    }

    #[test]
    fn file_and_opaque_urls() {
        let u = parse_url("file:///Users/me/a.html").unwrap();
        assert_eq!((u.scheme.as_str(), u.host.as_str()), ("file", ""));
        assert_eq!(u.path_and_query, "/Users/me/a.html");
        let b = parse_url("about:blank").unwrap();
        assert!(!b.is_hierarchical());
        assert_eq!(b.spec, "about:blank");
        assert_eq!(
            parse_url("data:text/html,hi#x")
                .unwrap()
                .fragment
                .as_deref(),
            Some("x")
        );
    }

    #[test]
    fn rejects_bad_urls() {
        for bad in [
            "",
            "example.com",
            "://x",
            "1http://a",
            "http://",
            "http://a:99999/",
            "http://a:b/",
            "http://a b/",
            "http://a.com/\u{1}",
            "http://%41/",
        ] {
            assert!(parse_url(bad).is_none(), "{bad:?}");
        }
        assert!(parse_url(&format!("http://a.com/{}", "x".repeat(MAX_URL_LEN))).is_none());
    }

    // ---- Documented examples --------------------------------------------

    #[test]
    fn chrome_documentation_examples() {
        yes("https://*/*", "https://www.google.com/");
        yes("https://*/*", "https://example.org/foo/bar.html");
        no("https://*/*", "http://www.google.com/");
        yes("https://*/foo*", "https://example.com/foo/bar.html");
        yes("https://*/foo*", "https://www.google.com/foo");
        no("https://*/foo*", "https://www.google.com/bar");
        yes(
            "https://*.google.com/foo*bar",
            "https://www.google.com/foo/baz/bar",
        );
        yes(
            "https://*.google.com/foo*bar",
            "https://docs.google.com/foobar",
        );
        no(
            "https://*.google.com/foo*bar",
            "https://docs.google.com/foobaz",
        );
        yes(
            "https://example.org/foo/bar.html",
            "https://example.org/foo/bar.html",
        );
        no(
            "https://example.org/foo/bar.html",
            "https://example.org/foo/bar.htmlx",
        );
        yes("file:///foo*", "file:///foo/bar.html");
        yes("file:///foo*", "file:///foo");
        yes("http://127.0.0.1/*", "http://127.0.0.1/");
        yes("http://127.0.0.1/*", "http://127.0.0.1/foo/bar.html");
        yes(
            "*://mail.google.com/*",
            "http://mail.google.com/foo/baz/bar",
        );
        yes("*://mail.google.com/*", "https://mail.google.com/foobar");
        yes("<all_urls>", "http://example.org/foo/bar.html");
        yes("<all_urls>", "file:///bar/baz.html");
    }

    #[test]
    fn invalid_patterns_from_documentation() {
        for bad in [
            "https://www.google.com", // no path
            "https://*foo/bar",       // wildcard not followed by '.'
            "https://foo.*.bar/baz",  // wildcard in the middle
            "http:/bar",              // missing //
            "foo://*",                // unsupported scheme
            "",
            "example.com/*",
            "http:///*",
            "*://*.example.*/*",
            "http://*./*",
            "http://.example.com/*",
            "http://a..b/*",
            "http://a b/*",
            "file://host/*",
            "http://a:0/*",
            "http://a:99999/*",
            "http://a:x/*",
            "http://[::1/*",
            "<ALL_URLS>",
            "<all_urls>/*",
            "data:text/html,*",
        ] {
            assert!(MatchPattern::parse(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn error_messages_are_specific() {
        assert_eq!(MatchPattern::parse("").unwrap_err(), PatternError::Empty);
        assert_eq!(
            MatchPattern::parse("a.com/*").unwrap_err(),
            PatternError::MissingScheme
        );
        assert_eq!(
            MatchPattern::parse("http://a.com").unwrap_err(),
            PatternError::MissingPath
        );
        assert!(MatchPattern::parse("foo://a/*")
            .unwrap_err()
            .to_string()
            .contains("unsupported scheme \"foo\""));
        assert!(matches!(
            MatchPattern::parse("http://*foo/*"),
            Err(PatternError::InvalidHost(_))
        ));
        assert!(matches!(
            MatchPattern::parse("http://a:1x/*"),
            Err(PatternError::InvalidPort(_))
        ));
        assert_eq!(
            MatchPattern::parse("file://h/*").unwrap_err(),
            PatternError::FileHost
        );
        let long = format!("http://a.com/{}", "x".repeat(MAX_PATTERN_LEN));
        assert_eq!(
            MatchPattern::parse(&long).unwrap_err(),
            PatternError::TooLong
        );
    }

    // ---- Scheme semantics -------------------------------------------------

    #[test]
    fn wildcard_scheme_is_http_and_https_only() {
        yes("*://example.com/*", "http://example.com/");
        yes("*://example.com/*", "https://example.com/");
        no("*://example.com/*", "ftp://example.com/");
        no("*://example.com/*", "ws://example.com/");
        no("*://example.com/*", "file:///example.com/");
        no("*://*/*", "ws://example.com/");
    }

    #[test]
    fn all_urls_covers_supported_schemes_only() {
        for url in [
            "http://a.com/",
            "https://a.com/x",
            "ws://a.com/",
            "wss://a.com/",
            "ftp://a.com/",
            "file:///x",
        ] {
            yes("<all_urls>", url);
        }
        for url in [
            "about:blank",
            "data:text/html,x",
            "javascript:alert(1)",
            "blob:https://a.com/1",
            "chrome://settings/",
        ] {
            no("<all_urls>", url);
        }
    }

    #[test]
    fn explicit_websocket_schemes() {
        yes("ws://example.com/*", "ws://example.com/socket");
        yes("wss://*.example.com/*", "wss://a.example.com/socket");
        no("ws://example.com/*", "wss://example.com/socket");
        no("http://example.com/*", "ws://example.com/");
    }

    // ---- Host semantics ---------------------------------------------------

    #[test]
    fn subdomain_wildcard_matches_apex_and_subdomains_only() {
        let p = "*://*.example.com/*";
        yes(p, "https://example.com/");
        yes(p, "https://www.example.com/");
        yes(p, "http://a.b.example.com/x");
        no(p, "https://notexample.com/");
        no(p, "https://example.com.evil.com/");
        no(p, "https://evilexample.com/");
        no(p, "https://example.org/");
    }

    #[test]
    fn exact_host_is_case_insensitive_via_url_normalisation() {
        yes("https://Example.COM/*", "https://example.com/");
        yes("https://example.com/*", "https://EXAMPLE.com/");
        no("https://example.com/*", "https://www.example.com/");
        no("https://example.com/*", "https://example.com.evil.com/");
    }

    #[test]
    fn userinfo_does_not_confuse_host_matching() {
        no("https://good.com/*", "https://good.com@evil.com/");
        yes("https://evil.com/*", "https://good.com@evil.com/");
    }

    #[test]
    fn ip_hosts() {
        yes("http://127.0.0.1/*", "http://127.0.0.1/x");
        no("http://127.0.0.1/*", "http://127.0.0.2/x");
        yes("http://[::1]/*", "http://[::1]/x");
        yes("*://localhost/*", "http://localhost:3000/");
    }

    // ---- Ports -------------------------------------------------------------

    #[test]
    fn ports() {
        yes("http://localhost/*", "http://localhost:8080/");
        yes("http://localhost:*/*", "http://localhost:8080/");
        yes("http://localhost:8080/*", "http://localhost:8080/x");
        no("http://localhost:8080/*", "http://localhost:8081/x");
        no("http://localhost:8080/*", "http://localhost/x");
        yes("http://localhost:80/*", "http://localhost/x");
        yes("https://a.com:443/*", "https://a.com/");
        no("https://a.com:80/*", "https://a.com/");
        yes("*://[::1]:3000/*", "http://[::1]:3000/");
    }

    // ---- Paths ---------------------------------------------------------------

    #[test]
    fn path_matches_include_the_query_but_not_the_fragment() {
        yes("https://a.com/*", "https://a.com/?q=1");
        yes(
            "https://a.com/search?q=*",
            "https://a.com/search?q=rust&x=1",
        );
        no("https://a.com/", "https://a.com/?q=1");
        yes("https://a.com/", "https://a.com/#top");
        yes("https://a.com/", "https://a.com");
        yes("https://a.com/page", "https://a.com/page#frag");
    }

    #[test]
    fn path_is_case_sensitive() {
        yes("https://a.com/Foo", "https://a.com/Foo");
        no("https://a.com/Foo", "https://a.com/foo");
    }

    #[test]
    fn path_wildcards() {
        yes("https://a.com/a*c", "https://a.com/abc");
        yes("https://a.com/a*c", "https://a.com/ac");
        yes("https://a.com/a*c", "https://a.com/a/b/c");
        no("https://a.com/a*c", "https://a.com/a/b/d");
        yes("https://a.com/*/b/*", "https://a.com/x/b/y");
        yes("https://a.com/**", "https://a.com/anything");
        no("https://a.com/*.js", "https://a.com/x.jsx");
        yes("https://a.com/*.js", "https://a.com/x/y.js");
    }

    #[test]
    fn question_mark_is_literal_in_match_patterns() {
        yes("https://a.com/a?b", "https://a.com/a?b");
        no("https://a.com/a?b", "https://a.com/axb");
    }

    #[test]
    fn dot_segments_cannot_bypass_path_patterns() {
        no("https://a.com/public/*", "https://a.com/public/../secret");
        yes("https://a.com/secret", "https://a.com/public/../secret");
    }

    #[test]
    fn file_patterns() {
        yes("file:///*", "file:///a/b.html");
        yes("file:///Users/me/*", "file:///Users/me/doc.html");
        no("file:///Users/me/*", "file:///Users/you/doc.html");
        no("file:///*", "http://a.com/");
        yes("*://*/*", "https://a.com/");
        no("*://*/*", "file:///x");
    }

    // ---- Sets ------------------------------------------------------------------

    #[test]
    fn pattern_sets() {
        let set = MatchPatternSet::parse_all(&["https://a.com/*", "*://*.b.com/x"]).unwrap();
        assert!(set.matches_str("https://a.com/z"));
        assert!(set.matches_str("http://q.b.com/x"));
        assert!(!set.matches_str("http://q.b.com/y"));
        assert!(!set.matches_str("not a url"));
        assert_eq!(set.sources(), vec!["https://a.com/*", "*://*.b.com/x"]);
        let err = MatchPatternSet::parse_all(&["https://a.com/*", "bad"]).unwrap_err();
        assert_eq!(err.0, 1);
        assert!(!MatchPatternSet::default().matches_str("https://a.com/"));
    }

    #[test]
    fn all_hosts_detection() {
        assert!(pat("<all_urls>").is_all_hosts());
        assert!(pat("*://*/*").is_all_hosts());
        assert!(!pat("https://*/*").is_all_hosts()); // https only
        assert!(!pat("https://*/foo*").is_all_hosts());
        assert!(!pat("https://*.com/*").is_all_hosts());
        assert!(!pat("https://*:8080/*").is_all_hosts());
        assert!(
            MatchPatternSet::parse_all(&["https://a.com/*", "<all_urls>"])
                .unwrap()
                .has_all_hosts()
        );
    }

    #[test]
    fn subsumption_is_conservative() {
        let s = |a: &str, b: &str| pat(a).subsumes(&pat(b));
        assert!(s("<all_urls>", "https://a.com/x"));
        assert!(s("*://*/*", "https://a.com/x"));
        assert!(s("*://*/*", "http://*.a.com/*"));
        assert!(!s("*://*/*", "ftp://a.com/*"));
        assert!(!s("*://*/*", "<all_urls>"));
        assert!(s("https://*.a.com/*", "https://b.a.com/*"));
        assert!(s("https://*.a.com/*", "https://a.com/x"));
        assert!(s("https://*.a.com/*", "https://*.b.a.com/*"));
        assert!(!s("https://*.a.com/*", "https://*.com/*"));
        assert!(!s("https://b.a.com/*", "https://*.a.com/*"));
        assert!(s("https://a.com/foo*", "https://a.com/foobar/*"));
        assert!(s("https://a.com/foo*", "https://a.com/foo"));
        assert!(!s("https://a.com/foo*", "https://a.com/fo*"));
        assert!(!s("https://a.com/foo*", "https://a.com/*"));
        assert!(s("https://a.com/x", "https://a.com/x"));
        assert!(!s("https://a.com:8080/*", "https://a.com/*"));
        assert!(s("https://a.com/*", "https://a.com:8080/*"));
        assert!(!s("http://a.com/*", "https://a.com/*"));
    }

    #[test]
    fn set_union_and_subsumption() {
        let a = MatchPatternSet::parse_all(&["https://a.com/*"]).unwrap();
        let b = MatchPatternSet::parse_all(&["https://a.com/*", "https://b.com/*"]).unwrap();
        assert!(b.subsumes_set(&a));
        assert!(!a.subsumes_set(&b));
        assert_eq!(a.union(&b).len(), 2);
    }

    // ---- Globs -----------------------------------------------------------------

    #[test]
    fn globs() {
        let g = |p: &str, t: &str| Glob::new(p, true).matches(t);
        assert!(g("*", ""));
        assert!(g("*", "anything"));
        assert!(g("a*b*c", "aXXbYYc"));
        assert!(!g("a*b*c", "aXXbYY"));
        assert!(g("a?c", "abc"));
        assert!(!g("a?c", "ac"));
        assert!(g("a?c", "a\u{1F600}c"));
        assert!(g("*.example.com/*", "https://www.example.com/x"));
        assert!(g(r"a\*b", "a*b"));
        assert!(!g(r"a\*b", "aXb"));
        assert!(g("", ""));
        assert!(!g("", "x"));
        assert!(g("**a**", "bab"));
        assert!(!g("abc", "abcd"));
    }

    #[test]
    fn glob_matching_does_not_blow_up() {
        let pattern = "*a".repeat(40) + "b";
        let text = "a".repeat(2000);
        assert!(!Glob::new(&pattern, true).matches(&text));
    }

    #[test]
    fn glob_sets() {
        let set = GlobSet::new(&["*://*/*foo*".to_string(), "https://a.com/?".to_string()]);
        assert!(set.any_match("http://x.com/a/foo/b"));
        assert!(set.any_match("https://a.com/z"));
        assert!(!set.any_match("https://a.com/zz"));
        assert!(GlobSet::default().is_empty());
        assert!(!GlobSet::default().any_match("x"));
    }
}
