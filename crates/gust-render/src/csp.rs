//! Content Security Policy Level 3, the script-related parts.
//!
//! The browser process forwards the response's `Content-Security-Policy` header text (and the
//! document's `<meta http-equiv>` policies are read from the DOM). This module parses them
//! and answers the questions the renderer has to ask before it runs code:
//!
//! * may this inline `<script>` run (nonce, hash, `'unsafe-inline'`, `'strict-dynamic'`)?
//! * may this external script be requested and executed (nonce, integrity hash, host and
//!   scheme sources, `'self'`, `'strict-dynamic'` with parser-inserted tracking)?
//! * may an inline event handler attribute run (`script-src-attr`, `'unsafe-hashes'`)?
//! * may `eval` and `new Function` compile a string (`'unsafe-eval'`)?
//! * is `trustedTypes.createPolicy(name)` allowed (`trusted-types`) and are injection sinks
//!   restricted (`require-trusted-types-for 'script'`)?
//!
//! `Content-Security-Policy-Report-Only` is never passed in: a report-only policy must not
//! change what runs. Directives that the renderer cannot act on (`frame-ancestors`,
//! `report-uri`, ...) are parsed and ignored. Specification:
//! <https://www.w3.org/TR/CSP3/>.

use crate::sri::{base64_decode, Algorithm, IntegrityMetadata};
use crate::url::{Origin, Url};
use std::fmt;

/// One parsed source expression of a source list.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    SelfOrigin,
    UnsafeInline,
    UnsafeEval,
    StrictDynamic,
    UnsafeHashes,
    TrustedTypesEval,
    Nonce(String),
    Hash(Algorithm, Vec<u8>),
    /// `https:`. The stored text has no trailing colon.
    Scheme(String),
    Host(HostSource),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Port {
    /// No port in the expression: only the scheme's default port matches.
    Default,
    Any,
    Number(u16),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HostSource {
    scheme: Option<String>,
    /// Lower-case. `*` for any host, `*.example.com` for subdomains only.
    host: String,
    port: Port,
    /// `None` matches every path. A trailing `/` means a prefix, otherwise exact.
    path: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SourceList {
    sources: Vec<Source>,
    /// The tokens as written, for messages.
    text: String,
}

impl SourceList {
    fn parse(tokens: &[String]) -> Self {
        let mut sources = Vec::new();
        for token in tokens {
            if let Some(source) = parse_source(token) {
                sources.push(source);
            }
        }
        Self {
            sources,
            text: tokens.join(" "),
        }
    }

    fn contains(&self, wanted: &Source) -> bool {
        self.sources.contains(wanted)
    }

    fn has_nonce_or_hash(&self) -> bool {
        self.sources
            .iter()
            .any(|source| matches!(source, Source::Nonce(_) | Source::Hash(..)))
    }

    fn has_hash(&self) -> bool {
        self.sources
            .iter()
            .any(|source| matches!(source, Source::Hash(..)))
    }

    fn matches_nonce(&self, nonce: Option<&str>) -> bool {
        let Some(nonce) = nonce.filter(|nonce| !nonce.is_empty()) else {
            return false;
        };
        self.sources
            .iter()
            .any(|source| matches!(source, Source::Nonce(value) if value == nonce))
    }

    fn matches_hash(&self, algorithm: Algorithm, digest: &[u8]) -> bool {
        self.sources.iter().any(|source| {
            matches!(source, Source::Hash(candidate, value)
                if *candidate == algorithm && value == digest)
        })
    }

    /// CSP3 "Does a source list allow all inline behavior": `'unsafe-inline'` is void as soon
    /// as a nonce or hash is present, and for scripts also next to `'strict-dynamic'`.
    fn allows_all_inline(&self, script: bool) -> bool {
        if !self.contains(&Source::UnsafeInline) {
            return false;
        }
        !(self.has_nonce_or_hash() || (script && self.contains(&Source::StrictDynamic)))
    }

    /// CSP3 "Does url match source list".
    fn matches_url(&self, url: &Url, origin: Option<&Origin>, after_redirect: bool) -> bool {
        self.sources.iter().any(|source| match source {
            Source::SelfOrigin => origin.is_some_and(|origin| matches_self(url, origin)),
            Source::Scheme(scheme) => scheme_matches(scheme, &url.scheme),
            Source::Host(host) => matches_host(host, url, origin, after_redirect),
            _ => false,
        })
    }
}

fn parse_source(token: &str) -> Option<Source> {
    if let Some(keyword) = token
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
    {
        let lower = keyword.to_ascii_lowercase();
        return match lower.as_str() {
            "self" => Some(Source::SelfOrigin),
            "unsafe-inline" => Some(Source::UnsafeInline),
            "unsafe-eval" => Some(Source::UnsafeEval),
            "strict-dynamic" => Some(Source::StrictDynamic),
            "unsafe-hashes" => Some(Source::UnsafeHashes),
            "trusted-types-eval" => Some(Source::TrustedTypesEval),
            _ => {
                let (kind, _) = lower.split_once('-')?;
                // Nonces and digests are case-sensitive base64.
                let original = &keyword[kind.len() + 1..];
                if kind == "nonce" {
                    return is_base64_value(original).then(|| Source::Nonce(original.to_owned()));
                }
                let algorithm = Algorithm::parse(kind)?;
                let digest = base64_decode(original)?;
                (digest.len() == algorithm.digest(&[]).len())
                    .then_some(Source::Hash(algorithm, digest))
            }
        };
    }
    if token == "*" {
        return Some(Source::Host(HostSource {
            scheme: None,
            host: "*".into(),
            port: Port::Any,
            path: None,
        }));
    }
    if let Some(scheme) = token.strip_suffix(':') {
        if !scheme.is_empty()
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            return Some(Source::Scheme(scheme.to_ascii_lowercase()));
        }
        return None;
    }
    parse_host_source(token)
}

fn is_base64_value(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'-' | b'_' | b'='))
}

fn parse_host_source(token: &str) -> Option<Source> {
    if token.contains(['\'', '"', ',', ';']) {
        return None;
    }
    let (scheme, rest) = match token.split_once("://") {
        Some((scheme, rest)) => (Some(scheme.to_ascii_lowercase()), rest),
        None => (None, token),
    };
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], Some(rest[index..].to_owned())),
        None => (rest, None),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, "*")) => (host, Port::Any),
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => {
            (host, Port::Number(port.parse().ok()?))
        }
        Some(_) => return None,
        None => (authority, Port::Default),
    };
    let valid_host = !host.is_empty()
        && (host == "*"
            || host
                .strip_prefix("*.")
                .unwrap_or(host)
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_')));
    if !valid_host || host.ends_with('.') && host != "." {
        return None;
    }
    Some(Source::Host(HostSource {
        scheme,
        host: host.to_ascii_lowercase(),
        port,
        path,
    }))
}

/// A scheme expression matches the same scheme, with the allowed upgrades
/// `http` -> `https`, `ws` -> `wss` and the secure variants of each.
fn scheme_matches(expression: &str, actual: &str) -> bool {
    expression == actual
        || (expression == "http" && actual == "https")
        || (expression == "ws" && matches!(actual, "wss" | "http" | "https"))
        || (expression == "wss" && actual == "https")
}

fn matches_self(url: &Url, origin: &Origin) -> bool {
    if url.host != origin.host {
        return false;
    }
    let same_port = url.effective_port() == origin.port;
    let upgrade = origin.scheme == "http"
        && url.scheme == "https"
        && url.effective_port() == 443
        && origin.port == 80;
    (url.scheme == origin.scheme && same_port) || upgrade
}

fn matches_host(
    expression: &HostSource,
    url: &Url,
    origin: Option<&Origin>,
    after_redirect: bool,
) -> bool {
    match &expression.scheme {
        Some(scheme) => {
            if !scheme_matches(scheme, &url.scheme) {
                return false;
            }
        }
        None => {
            let allowed = if expression.host == "*" && expression.path.is_none() {
                // The bare `*` admits network schemes and the document's own scheme.
                matches!(url.scheme.as_str(), "http" | "https" | "ws" | "wss" | "ftp")
                    || origin.is_some_and(|origin| origin.scheme == url.scheme)
            } else {
                // Without a scheme the document's scheme must match (with upgrades).
                origin.is_some_and(|origin| scheme_matches(&origin.scheme, &url.scheme))
            };
            if !allowed {
                return false;
            }
        }
    }
    if expression.host != "*" {
        if let Some(suffix) = expression.host.strip_prefix("*.") {
            if !(url.host.len() > suffix.len() + 1
                && url.host.ends_with(suffix)
                && url.host.as_bytes()[url.host.len() - suffix.len() - 1] == b'.')
            {
                return false;
            }
        } else if expression.host != url.host {
            return false;
        }
    }
    match expression.port {
        Port::Any => {}
        Port::Number(port) => {
            if url.effective_port() != port {
                return false;
            }
        }
        Port::Default => {
            let default = match url.scheme.as_str() {
                "https" | "wss" => 443,
                "http" | "ws" => 80,
                "ftp" => 21,
                _ => 0,
            };
            // `http://a` in an https document may also name the secure default port.
            if url.effective_port() != default {
                return false;
            }
        }
    }
    if let Some(path) = &expression.path {
        if after_redirect {
            return true;
        }
        let wanted = percent_decode(path);
        let actual = percent_decode(&url.path);
        if wanted.ends_with('/') {
            return actual.starts_with(&wanted);
        }
        return actual == wanted;
    }
    true
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let value = std::str::from_utf8(&bytes[index + 1..index + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
            if let Some(value) = value {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One serialized policy (one comma-separated member of the header).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Policy {
    default_src: Option<SourceList>,
    script_src: Option<SourceList>,
    script_src_elem: Option<SourceList>,
    script_src_attr: Option<SourceList>,
    /// `Some(tokens)` when the policy has a `trusted-types` directive.
    trusted_types: Option<Vec<String>>,
    require_trusted_types_for_script: bool,
    /// The position of the `<meta>` element in document order, or `None` for a header policy.
    /// A meta policy only governs content that is parsed after it.
    meta_position: Option<usize>,
}

impl Policy {
    fn parse(text: &str, meta_position: Option<usize>) -> Self {
        let mut policy = Self {
            meta_position,
            ..Self::default()
        };
        let mut seen: Vec<String> = Vec::new();
        for directive in text.split(';') {
            let mut tokens = directive.split_ascii_whitespace();
            let Some(name) = tokens.next() else {
                continue;
            };
            let name = name.to_ascii_lowercase();
            // Only the first occurrence of a directive counts.
            if seen.contains(&name) {
                continue;
            }
            seen.push(name.clone());
            let tokens: Vec<String> = tokens.map(str::to_owned).collect();
            match name.as_str() {
                "default-src" => policy.default_src = Some(SourceList::parse(&tokens)),
                "script-src" => policy.script_src = Some(SourceList::parse(&tokens)),
                "script-src-elem" => policy.script_src_elem = Some(SourceList::parse(&tokens)),
                "script-src-attr" => policy.script_src_attr = Some(SourceList::parse(&tokens)),
                "trusted-types" => policy.trusted_types = Some(tokens),
                "require-trusted-types-for" => {
                    policy.require_trusted_types_for_script = tokens
                        .iter()
                        .any(|token| token.eq_ignore_ascii_case("'script'"));
                }
                _ => {}
            }
        }
        policy
    }

    fn applies_at(&self, position: Option<usize>) -> bool {
        match (self.meta_position, position) {
            (None, _) => true,
            // Unknown position (script created at runtime): the meta is already in the DOM.
            (Some(_), None) => true,
            (Some(meta), Some(at)) => meta < at,
        }
    }

    fn elem_list(&self) -> Option<&SourceList> {
        self.script_src_elem
            .as_ref()
            .or(self.script_src.as_ref())
            .or(self.default_src.as_ref())
    }

    #[allow(dead_code)] // enforced once inline event handlers are compiled
    fn attr_list(&self) -> Option<&SourceList> {
        self.script_src_attr
            .as_ref()
            .or(self.script_src.as_ref())
            .or(self.default_src.as_ref())
    }

    fn eval_list(&self) -> Option<&SourceList> {
        self.script_src.as_ref().or(self.default_src.as_ref())
    }
}

/// Why a script, handler or string compilation was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    pub directive: &'static str,
    pub what: &'static str,
    pub policy: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "Refused to {} because it violates the Content Security Policy directive: \"{} {}\"",
            self.what, self.directive, self.policy
        )
    }
}

/// How a script reaches the document, for the CSP request checks.
pub struct ScriptRequest<'a> {
    pub url: &'a Url,
    pub nonce: Option<&'a str>,
    pub integrity: &'a IntegrityMetadata,
    /// True for a `<script>` the HTML parser created, false for one inserted by script.
    pub parser_inserted: bool,
    /// True when the URL is where a redirect ended. Path components are then ignored.
    pub after_redirect: bool,
}

/// The enforced policies of one document.
#[derive(Clone, Debug, Default)]
pub struct Policies {
    policies: Vec<Policy>,
    origin: Option<Origin>,
}

impl Policies {
    /// Parses the (possibly comma-joined) `Content-Security-Policy` response header of the
    /// document at `document_url`. An empty header gives an empty set that allows everything.
    pub fn from_header(header: &str, document_url: &str) -> Self {
        let mut policies = Self {
            policies: Vec::new(),
            origin: Url::parse(document_url).map(|url| url.origin()),
        };
        for text in header.split(',') {
            if !text.trim().is_empty() {
                policies.policies.push(Policy::parse(text, None));
            }
        }
        policies
    }

    /// Adds a `<meta http-equiv="Content-Security-Policy">` policy found at `position`
    /// (document order). The spec ignores `frame-ancestors`, `report-uri` and `sandbox`
    /// there, and this module never acts on them.
    pub fn add_meta(&mut self, content: &str, position: usize) {
        for text in content.split(',') {
            if !text.trim().is_empty() {
                self.policies.push(Policy::parse(text, Some(position)));
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.policies.is_empty()
    }

    fn violation(
        &self,
        directive: &'static str,
        what: &'static str,
        list: &SourceList,
    ) -> Violation {
        Violation {
            directive,
            what,
            policy: list.text.clone(),
        }
    }

    /// May this inline `<script>` (text content `text`, `nonce` attribute) run? `position`
    /// is its place in document order, or `None` for a script created at runtime.
    pub fn check_inline_script(
        &self,
        nonce: Option<&str>,
        text: &str,
        position: Option<usize>,
    ) -> Result<(), Violation> {
        for policy in self.policies.iter().filter(|p| p.applies_at(position)) {
            let Some(list) = policy.elem_list() else {
                continue;
            };
            if list.matches_nonce(nonce) {
                continue;
            }
            if list.has_hash() {
                let matched = [Algorithm::Sha256, Algorithm::Sha384, Algorithm::Sha512]
                    .into_iter()
                    .any(|algorithm| {
                        list.matches_hash(algorithm, &algorithm.digest(text.as_bytes()))
                    });
                if matched {
                    continue;
                }
            }
            if list.allows_all_inline(true) {
                continue;
            }
            return Err(self.violation("script-src-elem", "execute inline script", list));
        }
        Ok(())
    }

    /// May this external script be loaded and run?
    pub fn check_script_request(
        &self,
        request: &ScriptRequest<'_>,
        position: Option<usize>,
    ) -> Result<(), Violation> {
        for policy in self.policies.iter().filter(|p| p.applies_at(position)) {
            let Some(list) = policy.elem_list() else {
                continue;
            };
            if list.matches_nonce(request.nonce) {
                continue;
            }
            // CSP3: a hash source allow-lists a script whose integrity metadata is entirely
            // covered by the policy's hashes.
            if list.has_hash() && !request.integrity.is_empty() {
                let covered = request
                    .integrity
                    .hashes()
                    .iter()
                    .all(|(algorithm, digest)| list.matches_hash(*algorithm, digest));
                if covered {
                    continue;
                }
            }
            if list.contains(&Source::StrictDynamic) {
                if request.parser_inserted {
                    return Err(self.violation("script-src-elem", "load the script", list));
                }
                continue;
            }
            if list.matches_url(request.url, self.origin.as_ref(), request.after_redirect) {
                continue;
            }
            return Err(self.violation("script-src-elem", "load the script", list));
        }
        Ok(())
    }

    /// May an inline event handler attribute (`onclick="..."`) with this text run?
    #[allow(dead_code)] // enforced once inline event handlers are compiled
    pub fn check_event_handler(
        &self,
        text: &str,
        position: Option<usize>,
    ) -> Result<(), Violation> {
        for policy in self.policies.iter().filter(|p| p.applies_at(position)) {
            let Some(list) = policy.attr_list() else {
                continue;
            };
            // Attributes need `'unsafe-hashes'` plus a matching hash, or an unrestricted
            // `'unsafe-inline'`.
            if list.contains(&Source::UnsafeHashes)
                && [Algorithm::Sha256, Algorithm::Sha384, Algorithm::Sha512]
                    .into_iter()
                    .any(|algorithm| {
                        list.matches_hash(algorithm, &algorithm.digest(text.as_bytes()))
                    })
            {
                continue;
            }
            if list.allows_all_inline(true) {
                continue;
            }
            return Err(self.violation("script-src-attr", "execute inline event handler", list));
        }
        Ok(())
    }

    /// May `eval` and `new Function` compile a string?
    pub fn check_eval(&self) -> Result<(), Violation> {
        for policy in &self.policies {
            let Some(list) = policy.eval_list() else {
                continue;
            };
            if list.contains(&Source::UnsafeEval) {
                continue;
            }
            return Err(self.violation(
                "script-src",
                "evaluate a string as JavaScript ('unsafe-eval' is not an allowed source of script)",
                list,
            ));
        }
        Ok(())
    }

    /// True when some policy has `require-trusted-types-for 'script'`.
    pub fn requires_trusted_types(&self) -> bool {
        self.policies
            .iter()
            .any(|policy| policy.require_trusted_types_for_script)
    }

    /// May `trustedTypes.createPolicy(name)` create a policy? `duplicate` says the name was
    /// already used.
    pub fn allows_trusted_policy(&self, name: &str, duplicate: bool) -> bool {
        self.policies.iter().all(|policy| {
            let Some(tokens) = &policy.trusted_types else {
                return true;
            };
            let allow_duplicates = tokens
                .iter()
                .any(|token| token.eq_ignore_ascii_case("'allow-duplicates'"));
            if duplicate && !allow_duplicates {
                return false;
            }
            tokens.iter().any(|token| token == "*" || token == name)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sri::{base64_encode, sha256, sha384};

    const DOC: &str = "https://app.example/page";

    fn policies(header: &str) -> Policies {
        Policies::from_header(header, DOC)
    }

    fn request<'a>(
        url: &'a Url,
        nonce: Option<&'a str>,
        parser: bool,
        integrity: &'a IntegrityMetadata,
    ) -> ScriptRequest<'a> {
        ScriptRequest {
            url,
            nonce,
            integrity,
            parser_inserted: parser,
            after_redirect: false,
        }
    }

    fn external(header: &str, src: &str, nonce: Option<&str>, parser: bool) -> bool {
        let url = Url::parse(DOC).unwrap().resolve(src).unwrap();
        let integrity = IntegrityMetadata::default();
        policies(header)
            .check_script_request(&request(&url, nonce, parser, &integrity), None)
            .is_ok()
    }

    #[test]
    fn no_policy_allows_everything() {
        let none = policies("");
        assert!(none.is_empty());
        assert!(none.check_inline_script(None, "1", None).is_ok());
        assert!(none.check_eval().is_ok());
        assert!(!none.requires_trusted_types());
        assert!(none.allows_trusted_policy("anything", true));
    }

    #[test]
    fn inline_scripts_need_nonce_hash_or_unsafe_inline() {
        let blocked = policies("script-src 'self'");
        assert!(blocked.check_inline_script(None, "x", None).is_err());
        assert!(blocked.check_inline_script(Some("abc"), "x", None).is_err());

        let nonce = policies("script-src 'nonce-AbC123'");
        assert!(nonce.check_inline_script(Some("AbC123"), "x", None).is_ok());
        // Nonces are case-sensitive.
        assert!(nonce
            .check_inline_script(Some("abc123"), "x", None)
            .is_err());
        assert!(nonce.check_inline_script(None, "x", None).is_err());

        let body = "console.log('hi')";
        let hash = format!("'sha256-{}'", base64_encode(&sha256(body.as_bytes())));
        let hashed = policies(&format!("script-src {hash}"));
        assert!(hashed.check_inline_script(None, body, None).is_ok());
        assert!(hashed.check_inline_script(None, "other()", None).is_err());
        let hash384 = format!("'sha384-{}'", base64_encode(&sha384(body.as_bytes())));
        assert!(policies(&format!("script-src {hash384}"))
            .check_inline_script(None, body, None)
            .is_ok());

        let unsafe_inline = policies("script-src 'unsafe-inline'");
        assert!(unsafe_inline.check_inline_script(None, "x", None).is_ok());
        // `'unsafe-inline'` is ignored when a nonce or hash is present, or with strict-dynamic.
        let ignored = policies("script-src 'unsafe-inline' 'nonce-n1'");
        assert!(ignored.check_inline_script(None, "x", None).is_err());
        assert!(ignored.check_inline_script(Some("n1"), "x", None).is_ok());
        assert!(policies("script-src 'unsafe-inline' 'strict-dynamic'")
            .check_inline_script(None, "x", None)
            .is_err());
    }

    #[test]
    fn fallback_chain_default_src_script_src_script_src_elem() {
        assert!(policies("default-src 'self'")
            .check_inline_script(None, "x", None)
            .is_err());
        // script-src overrides default-src.
        assert!(policies("default-src 'none'; script-src 'unsafe-inline'")
            .check_inline_script(None, "x", None)
            .is_ok());
        // script-src-elem overrides script-src for elements.
        let policy = policies("script-src 'none'; script-src-elem 'unsafe-inline'");
        assert!(policy.check_inline_script(None, "x", None).is_ok());
        assert!(policy.check_eval().is_err());
        // A policy without any script directive allows scripts.
        assert!(policies("img-src *")
            .check_inline_script(None, "x", None)
            .is_ok());
        // Only the first occurrence of a directive counts.
        assert!(policies("script-src 'unsafe-inline'; script-src 'none'")
            .check_inline_script(None, "x", None)
            .is_ok());
    }

    #[test]
    fn external_scripts_match_self_hosts_and_schemes() {
        let header = "script-src 'self' https://cdn.example https://*.static.example:8443/js/ https://one.example/a.js";
        assert!(external(header, "/app.js", None, true));
        assert!(external(header, "https://cdn.example/lib.js", None, true));
        assert!(!external(
            header,
            "https://cdn.example:8443/lib.js",
            None,
            true
        ));
        assert!(external(
            header,
            "https://x.static.example:8443/js/a.js",
            None,
            true
        ));
        assert!(!external(
            header,
            "https://static.example:8443/js/a.js",
            None,
            true
        ));
        assert!(!external(
            header,
            "https://x.static.example:8443/other/a.js",
            None,
            true
        ));
        assert!(external(header, "https://one.example/a.js", None, true));
        assert!(!external(header, "https://one.example/b.js", None, true));
        assert!(!external(header, "https://evil.example/x.js", None, true));

        let scheme = "script-src https:";
        assert!(external(
            scheme,
            "https://anything.example/x.js",
            None,
            true
        ));
        assert!(!external(
            scheme,
            "http://anything.example/x.js",
            None,
            true
        ));
        assert!(external(
            "script-src *",
            "https://a.example/x.js",
            None,
            true
        ));
        assert!(!external("script-src 'none'", "/app.js", None, true));
        assert!(!external("script-src", "/app.js", None, true));
        // `default-src` applies when script-src is absent.
        assert!(!external(
            "default-src 'self'",
            "https://cdn.example/x.js",
            None,
            true
        ));
        assert!(external("default-src 'self'", "/x.js", None, true));
    }

    #[test]
    fn nonce_allows_external_scripts_and_strict_dynamic_trusts_non_parser_inserted() {
        let header = "script-src 'nonce-N0nce' 'strict-dynamic' https: 'unsafe-inline'";
        assert!(external(
            header,
            "https://a.example/x.js",
            Some("N0nce"),
            true
        ));
        // No nonce: a parser-inserted script is refused even though https: would match.
        assert!(!external(header, "https://a.example/x.js", None, true));
        assert!(!external(
            header,
            "https://a.example/x.js",
            Some("wrong"),
            true
        ));
        // A script inserted by an already-trusted script is allowed without a nonce.
        assert!(external(header, "https://a.example/x.js", None, false));
        // Without strict-dynamic, host sources decide for dynamically inserted scripts too.
        assert!(!external(
            "script-src 'nonce-N0nce'",
            "https://a.example/x.js",
            None,
            false
        ));
    }

    #[test]
    fn integrity_hash_sources_allow_covered_external_scripts() {
        let body = b"alert(1)";
        let digest = base64_encode(&sha256(body));
        let header = format!("script-src 'sha256-{digest}'");
        let url = Url::parse("https://cdn.example/x.js").unwrap();
        let integrity = IntegrityMetadata::parse(&format!("sha256-{digest}"));
        let policy = policies(&header);
        assert!(policy
            .check_script_request(&request(&url, None, true, &integrity), None)
            .is_ok());
        let other = IntegrityMetadata::parse(&format!("sha256-{}", base64_encode(&sha256(b"x"))));
        assert!(policy
            .check_script_request(&request(&url, None, true, &other), None)
            .is_err());
        let none = IntegrityMetadata::default();
        assert!(policy
            .check_script_request(&request(&url, None, true, &none), None)
            .is_err());
    }

    #[test]
    fn redirect_targets_ignore_the_path() {
        let policy = policies("script-src https://cdn.example/js/");
        let url = Url::parse("https://cdn.example/elsewhere/x.js").unwrap();
        let integrity = IntegrityMetadata::default();
        let mut redirected = request(&url, None, true, &integrity);
        assert!(policy.check_script_request(&redirected, None).is_err());
        redirected.after_redirect = true;
        assert!(policy.check_script_request(&redirected, None).is_ok());
    }

    #[test]
    fn event_handlers_need_unsafe_hashes_or_unsafe_inline() {
        let handler = "doThing()";
        let hash = base64_encode(&sha256(handler.as_bytes()));
        let strict = policies(&format!("script-src 'sha256-{hash}'"));
        // A plain hash does not cover attributes without 'unsafe-hashes'.
        assert!(strict.check_event_handler(handler, None).is_err());
        let hashes = policies(&format!("script-src 'unsafe-hashes' 'sha256-{hash}'"));
        assert!(hashes.check_event_handler(handler, None).is_ok());
        assert!(hashes.check_event_handler("other()", None).is_err());
        assert!(policies("script-src 'unsafe-inline'")
            .check_event_handler(handler, None)
            .is_ok());
        assert!(policies("script-src 'self'")
            .check_event_handler(handler, None)
            .is_err());
        // script-src-attr wins for attributes.
        assert!(
            policies("script-src 'none'; script-src-attr 'unsafe-inline'")
                .check_event_handler(handler, None)
                .is_ok()
        );
    }

    #[test]
    fn eval_needs_unsafe_eval() {
        assert!(policies("script-src 'self'").check_eval().is_err());
        assert!(policies("script-src 'self' 'unsafe-eval'")
            .check_eval()
            .is_ok());
        assert!(policies("default-src 'self'").check_eval().is_err());
        assert!(policies("default-src 'self'; script-src 'unsafe-eval'")
            .check_eval()
            .is_ok());
        assert!(policies("img-src 'self'").check_eval().is_ok());
        let message = policies("script-src 'self'")
            .check_eval()
            .unwrap_err()
            .to_string();
        assert!(message.contains("unsafe-eval"), "{message}");
    }

    #[test]
    fn multiple_policies_must_all_allow() {
        let both = policies("script-src 'unsafe-inline', script-src 'self'");
        assert!(both.check_inline_script(None, "x", None).is_err());
        assert!(external(
            "script-src https:, script-src 'self'",
            "/x.js",
            None,
            true
        ));
        assert!(!external(
            "script-src https:, script-src 'self'",
            "https://other.example/x.js",
            None,
            true
        ));
    }

    #[test]
    fn meta_policies_apply_only_after_their_position() {
        let mut policy = policies("");
        policy.add_meta("script-src 'none'", 10);
        assert!(policy.check_inline_script(None, "x", Some(5)).is_ok());
        assert!(policy.check_inline_script(None, "x", Some(11)).is_err());
        assert!(policy.check_inline_script(None, "x", None).is_err());
    }

    #[test]
    fn trusted_types_directives() {
        let require = policies("require-trusted-types-for 'script'");
        assert!(require.requires_trusted_types());
        assert!(require.allows_trusted_policy("any", false));
        assert!(!policies("require-trusted-types-for 'style'").requires_trusted_types());

        let list = policies("trusted-types goog#html youtube 'allow-duplicates'");
        assert!(list.allows_trusted_policy("goog#html", false));
        assert!(list.allows_trusted_policy("youtube", true));
        assert!(!list.allows_trusted_policy("other", false));
        assert!(!list.allows_trusted_policy("default", false));
        let strict = policies("trusted-types youtube");
        assert!(strict.allows_trusted_policy("youtube", false));
        assert!(!strict.allows_trusted_policy("youtube", true));
        assert!(policies("trusted-types *").allows_trusted_policy("whatever", false));
        assert!(!policies("trusted-types 'none'").allows_trusted_policy("a", false));
        assert!(!policies("trusted-types").allows_trusted_policy("a", false));
        // Every enforced policy must agree.
        let two = policies("trusted-types a b, trusted-types b c");
        assert!(two.allows_trusted_policy("b", false));
        assert!(!two.allows_trusted_policy("a", false));
    }

    #[test]
    fn youtube_style_policy() {
        // The shape of m.youtube.com's policy: nonce + strict-dynamic with legacy fallbacks.
        let header = "script-src 'report-sample' 'nonce-abc_DEF-123' 'unsafe-inline' \
                      'strict-dynamic' https: http: 'unsafe-eval'; object-src 'none'; \
                      base-uri 'self'; report-uri /cspreport; require-trusted-types-for 'script'; \
                      trusted-types youtube-desktop youtube-mobile";
        let policy = policies(header);
        assert!(policy
            .check_inline_script(Some("abc_DEF-123"), "ytcfg.set({})", Some(3))
            .is_ok());
        assert!(policy.check_inline_script(None, "evil()", Some(3)).is_err());
        assert!(external(
            header,
            "https://www.youtube.com/s/player/base.js",
            Some("abc_DEF-123"),
            true
        ));
        assert!(!external(header, "https://evil.example/x.js", None, true));
        assert!(external(
            header,
            "https://www.gstatic.com/x.js",
            None,
            false
        ));
        assert!(policy.check_eval().is_ok());
        assert!(policy.requires_trusted_types());
        assert!(policy.allows_trusted_policy("youtube-mobile", false));
        assert!(!policy.allows_trusted_policy("rogue", false));
    }

    #[test]
    fn hosts_are_case_insensitive_and_ports_default() {
        assert!(external(
            "script-src HTTPS://CDN.Example",
            "https://cdn.example/x.js",
            None,
            true
        ));
        assert!(external(
            "script-src cdn.example",
            "https://cdn.example/x.js",
            None,
            true
        ));
        assert!(!external(
            "script-src cdn.example",
            "https://cdn.example:444/x.js",
            None,
            true
        ));
        assert!(external(
            "script-src cdn.example:*",
            "https://cdn.example:444/x.js",
            None,
            true
        ));
        assert!(external(
            "script-src cdn.example:444",
            "https://cdn.example:444/x.js",
            None,
            true
        ));
        // Garbage tokens are ignored without disabling the rest of the list.
        assert!(external(
            "script-src %%% 'bogus' cdn.example",
            "https://cdn.example/x.js",
            None,
            true
        ));
    }
}
