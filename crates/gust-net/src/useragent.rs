//! The `User-Agent` and `Accept-Language` Gust sends, and the `navigator.userAgent` it reports.
//!
//! Sites pick their whole app from the user agent, so Gust sets it deliberately instead of
//! sending the system networking library's default (`Gust/1 CFNetwork/... Darwin/...`), which
//! the big sites treat as an unknown bot. The default is a mobile Safari-compatible string with
//! a `Gust/x.y` product token appended:
//!
//! * "Mobile Safari" keeps Gust on the lightweight mobile apps, which are what its small script
//!   engine can reasonably run. For example `www.youtube.com` answers a desktop user agent with
//!   a roughly 2.5x larger page and a 10 MiB player script, but redirects an iPhone one to
//!   `m.youtube.com` (docs/YOUTUBE-BLOCKERS.md, B01).
//! * The trailing `Gust/x.y` token is honest and lets a site recognise (and, if it must, special
//!   case) the browser, as every WebKit-based browser does with its own token.
//!
//! The value is explicit and configurable:
//!
//! * `GUST_USER_AGENT` replaces it everywhere. Only printable ASCII is accepted.
//! * [`SITE_PROFILES`] and the `GUST_UA_SITES` variable (`suffix=mobile|desktop,...`) pick
//!   a profile for one site and everything under it.
//!
//! Gust sends no `Sec-CH-UA*` client hints and no `Sec-Fetch-*` headers: those are Chromium
//! features, a site that requires them is detecting Chromium rather than capability, and a hint
//! set that disagrees with the user agent string is a worse fingerprint than none. The
//! `navigator.userAgent` a page reads comes from the same function, so the two never disagree.

use std::sync::OnceLock;

/// The product token, from the crate version.
pub const PRODUCT: &str = concat!("Gust/", env!("CARGO_PKG_VERSION"));

/// The default: an iPhone Safari-compatible string plus the product token.
pub const MOBILE: &str = concat!(
    "Mozilla/5.0 (iPhone; CPU iPhone OS 17_5 like Mac OS X) AppleWebKit/605.1.15 ",
    "(KHTML, like Gecko) Version/17.5 Mobile/15E148 Safari/604.1 Gust/",
    env!("CARGO_PKG_VERSION")
);

/// A desktop Safari-compatible string plus the product token, for sites that serve a broken or
/// absent mobile experience.
pub const DESKTOP: &str = concat!(
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 ",
    "(KHTML, like Gecko) Version/17.5 Safari/605.1.15 Gust/",
    env!("CARGO_PKG_VERSION")
);

/// What Gust asks for, matching `navigator.language`.
pub const ACCEPT_LANGUAGE: &str = "en-US,en;q=0.9";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Mobile,
    Desktop,
}

impl Profile {
    pub fn user_agent(self) -> &'static str {
        match self {
            Self::Mobile => MOBILE,
            Self::Desktop => DESKTOP,
        }
    }

    fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "mobile" => Some(Self::Mobile),
            "desktop" => Some(Self::Desktop),
            _ => None,
        }
    }
}

/// Per-site profiles: a host matches an entry when it equals the entry or is a subdomain of it.
/// The first match wins, so list the most specific entries first. Keep this table small and
/// justified; every entry is a place where Gust looks different from the rest of the web.
pub const SITE_PROFILES: &[(&str, Profile)] = &[];

fn is_user_agent(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && value.bytes().all(|byte| (0x20..0x7f).contains(&byte))
}

fn environment_override() -> Option<&'static str> {
    static OVERRIDE: OnceLock<Option<String>> = OnceLock::new();
    OVERRIDE
        .get_or_init(|| {
            std::env::var("GUST_USER_AGENT")
                .ok()
                .filter(|value| is_user_agent(value))
        })
        .as_deref()
}

fn environment_sites() -> &'static [(String, Profile)] {
    static SITES: OnceLock<Vec<(String, Profile)>> = OnceLock::new();
    SITES.get_or_init(|| {
        std::env::var("GUST_UA_SITES")
            .map(|value| parse_sites(&value))
            .unwrap_or_default()
    })
}

/// Parses `example.com=desktop,m.example.org=mobile`. Malformed entries are skipped.
pub fn parse_sites(value: &str) -> Vec<(String, Profile)> {
    value
        .split(',')
        .filter_map(|entry| {
            let (suffix, profile) = entry.split_once('=')?;
            let suffix = suffix.trim().trim_start_matches('.').to_ascii_lowercase();
            (!suffix.is_empty()).then_some(())?;
            Some((suffix, Profile::parse(profile)?))
        })
        .collect()
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit('@').next()?;
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next()?
    } else {
        authority.split(':').next()?
    };
    (!host.is_empty()).then(|| host.trim_end_matches('.').to_ascii_lowercase())
}

fn matches(host: &str, suffix: &str) -> bool {
    host == suffix
        || host
            .strip_suffix(suffix)
            .is_some_and(|rest| rest.ends_with('.'))
}

/// The profile for a host, from the environment table first and then [`SITE_PROFILES`].
pub fn profile_for_host(host: &str) -> Profile {
    profile_in(host, environment_sites())
}

fn profile_in(host: &str, extra: &[(String, Profile)]) -> Profile {
    extra
        .iter()
        .map(|(suffix, profile)| (suffix.as_str(), *profile))
        .chain(SITE_PROFILES.iter().copied())
        .find(|(suffix, _)| matches(host, suffix))
        .map_or(Profile::Mobile, |(_, profile)| profile)
}

/// The user agent for requests made on behalf of the document at `url`, and for
/// `navigator.userAgent` in that document.
pub fn user_agent_for(url: &str) -> String {
    if let Some(value) = environment_override() {
        return value.to_owned();
    }
    let profile = host_of(url).map_or(Profile::Mobile, |host| profile_for_host(&host));
    profile.user_agent().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_mobile_safari_compatible_with_a_gust_token() {
        let agent = user_agent_for("https://m.youtube.com/watch?v=1");
        assert!(agent.starts_with("Mozilla/5.0 (iPhone;"), "{agent}");
        assert!(agent.contains("Safari/604.1"), "{agent}");
        assert!(agent.ends_with(PRODUCT), "{agent}");
        assert!(is_user_agent(&agent));
        assert_eq!(user_agent_for(""), agent);
    }

    #[test]
    fn site_tables_match_hosts_on_label_boundaries_and_first_entry_wins() {
        let table =
            parse_sites("example.com=desktop, .deep.example.com = mobile ,bad,x=oops,=mobile");
        assert_eq!(table.len(), 2);
        assert_eq!(profile_in("example.com", &table), Profile::Desktop);
        assert_eq!(profile_in("www.example.com", &table), Profile::Desktop);
        assert_eq!(profile_in("notexample.com", &table), Profile::Mobile);
        assert_eq!(profile_in("example.com.evil.net", &table), Profile::Mobile);
        // The first matching entry wins, not the most specific one.
        assert_eq!(profile_in("a.deep.example.com", &table), Profile::Desktop);
    }

    #[test]
    fn hosts_are_read_from_urls() {
        assert_eq!(
            host_of("https://User@Example.COM:8443/a?b#c").as_deref(),
            Some("example.com")
        );
        assert_eq!(host_of("https://[::1]:1/").as_deref(), Some("::1"));
        assert_eq!(
            host_of("https://example.com./").as_deref(),
            Some("example.com")
        );
        assert_eq!(host_of("not a url"), None);
    }

    #[test]
    fn user_agent_values_are_printable_ascii_only() {
        assert!(is_user_agent("Custom/1.0"));
        assert!(!is_user_agent(""));
        assert!(!is_user_agent("bad\r\nInjected: header"));
        assert!(!is_user_agent("naïve"));
    }
}
