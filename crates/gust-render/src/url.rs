//! A small URL parser and resolver for the renderer.
//!
//! The renderer is sandboxed and never fetches anything, but it must decide whether a script
//! may load (Content-Security-Policy) before it asks the browser process for the bytes. That
//! decision needs the same absolute URL the browser will fetch, so the renderer resolves
//! references itself and hands the browser an already-absolute URL. Only the special schemes
//! Gust deals with are understood; anything else fails to parse.

/// The scheme, host and port that define an origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub scheme: String,
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    pub scheme: String,
    pub host: String,
    pub port: Option<u16>,
    /// Always starts with `/`.
    pub path: String,
    pub query: Option<String>,
}

fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "https" | "wss" => Some(443),
        "http" | "ws" => Some(80),
        "ftp" => Some(21),
        _ => None,
    }
}

impl Url {
    /// Parses an absolute `http`, `https`, `ws`, `wss` or `ftp` URL. URLs with user
    /// information, an empty host, a bad port or control characters are refused.
    pub fn parse(input: &str) -> Option<Self> {
        let input = input.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c'));
        if input.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return None;
        }
        let (scheme, rest) = input.split_once(':')?;
        if scheme.is_empty()
            || !scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            || !scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            return None;
        }
        let scheme = scheme.to_ascii_lowercase();
        default_port(&scheme)?;
        let rest = rest.strip_prefix("//")?;
        let rest = rest.split('#').next().unwrap_or(rest);
        let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(authority_end);
        if authority.contains('@') {
            return None;
        }
        let (host, port) = split_host_port(authority)?;
        if host.is_empty() {
            return None;
        }
        let (path, query) = match tail.split_once('?') {
            Some((path, query)) => (path, Some(query.to_owned())),
            None => (tail, None),
        };
        let port = port.filter(|&port| Some(port) != default_port(&scheme));
        Some(Self {
            scheme,
            host: host.to_ascii_lowercase(),
            port,
            path: normalize_path(if path.is_empty() { "/" } else { path }),
            query,
        })
    }

    pub fn effective_port(&self) -> u16 {
        self.port.or(default_port(&self.scheme)).unwrap_or(0)
    }

    pub fn origin(&self) -> Origin {
        Origin {
            scheme: self.scheme.clone(),
            host: self.host.clone(),
            port: self.effective_port(),
        }
    }

    /// Resolves `reference` (an `href` or `src` value) against this URL.
    pub fn resolve(&self, reference: &str) -> Option<Self> {
        let reference =
            reference.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c'));
        if reference.chars().any(char::is_control) {
            return None;
        }
        if has_scheme(reference) {
            return Self::parse(reference);
        }
        if let Some(rest) = reference.strip_prefix("//") {
            return Self::parse(&format!("{}://{rest}", self.scheme));
        }
        let reference = reference.split('#').next().unwrap_or(reference);
        let mut resolved = self.clone();
        if reference.is_empty() {
            return Some(resolved);
        }
        let (path, query) = match reference.split_once('?') {
            Some((path, query)) => (path, Some(query.to_owned())),
            None => (reference, None),
        };
        if path.is_empty() {
            resolved.query = query;
            return Some(resolved);
        }
        resolved.query = query;
        resolved.path = if path.starts_with('/') {
            normalize_path(path)
        } else {
            let directory = &self.path[..self.path.rfind('/').map_or(0, |index| index + 1)];
            normalize_path(&format!("{directory}{path}"))
        };
        Some(resolved)
    }

    /// The URL as text, without a fragment.
    pub fn serialize(&self) -> String {
        let mut text = format!("{}://{}", self.scheme, self.host);
        if let Some(port) = self.port {
            text.push_str(&format!(":{port}"));
        }
        text.push_str(&self.path);
        if let Some(query) = &self.query {
            text.push('?');
            text.push_str(query);
        }
        text
    }
}

fn has_scheme(reference: &str) -> bool {
    let Some((scheme, _)) = reference.split_once(':') else {
        return false;
    };
    !scheme.is_empty()
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn split_host_port(authority: &str) -> Option<(&str, Option<u16>)> {
    if let Some(bracketed) = authority.strip_prefix('[') {
        let (address, after) = bracketed.split_once(']')?;
        return match after.strip_prefix(':') {
            Some(port) => Some((address, Some(parse_port(port)?))),
            None if after.is_empty() => Some((address, None)),
            None => None,
        };
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => Some((host, Some(parse_port(port)?))),
        None => Some((authority, None)),
    }
}

fn parse_port(port: &str) -> Option<u16> {
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    port.parse::<u16>().ok().filter(|&port| port != 0)
}

/// Removes `.` and `..` segments (RFC 3986 section 5.2.4).
fn normalize_path(path: &str) -> String {
    let mut output: Vec<&str> = Vec::new();
    let mut segments = path.split('/').peekable();
    segments.next();
    while let Some(segment) = segments.next() {
        let last = segments.peek().is_none();
        match segment {
            "." => {
                if last {
                    output.push("");
                }
            }
            ".." => {
                output.pop();
                if last {
                    output.push("");
                }
            }
            other => output.push(other),
        }
    }
    format!("/{}", output.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolved(base: &str, reference: &str) -> String {
        Url::parse(base)
            .unwrap()
            .resolve(reference)
            .unwrap()
            .serialize()
    }

    #[test]
    fn parses_and_normalizes_absolute_urls() {
        let url = Url::parse("HTTPS://Example.COM:443/a/./b/../c?x=1#frag").unwrap();
        assert_eq!(url.serialize(), "https://example.com/a/c?x=1");
        assert_eq!(url.origin().port, 443);
        assert_eq!(
            Url::parse("https://example.com:8443").unwrap().serialize(),
            "https://example.com:8443/"
        );
        assert_eq!(Url::parse("https://[::1]:9/").unwrap().host, "::1");
        for bad in [
            "https://user:pw@example.com/",
            "https:///path",
            "https://example.com:0/",
            "https://example.com:99999/",
            "javascript:alert(1)",
            "data:text/javascript,1",
            "example.com/x",
            "https://exa mple.com/",
        ] {
            assert!(Url::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn resolves_references() {
        let base = "https://a.example/dir/page.html?q=1";
        assert_eq!(resolved(base, "x.js"), "https://a.example/dir/x.js");
        assert_eq!(resolved(base, "../x.js"), "https://a.example/x.js");
        assert_eq!(resolved(base, "/x.js?v=2"), "https://a.example/x.js?v=2");
        assert_eq!(
            resolved(base, "//cdn.example/x.js"),
            "https://cdn.example/x.js"
        );
        assert_eq!(
            resolved(base, "https://other.example/y.js#h"),
            "https://other.example/y.js"
        );
        assert_eq!(
            resolved(base, "?z=3"),
            "https://a.example/dir/page.html?z=3"
        );
        assert_eq!(resolved(base, "#top"), base);
        assert_eq!(resolved(base, "./"), "https://a.example/dir/");
        assert!(Url::parse(base)
            .unwrap()
            .resolve("javascript:alert(1)")
            .is_none());
    }
}
