//! The page's side of `document.cookie`.
//!
//! The cookie jar lives in the browser process (`gust-net`), because the renderer is sandboxed and
//! never touches the network. A document starts with a snapshot of the cookies a script may see
//! (everything for its URL except `HttpOnly`), reads and writes go to this small overlay, and each
//! write is also queued so the browser can apply it to the real jar with the full RFC 6265bis
//! rules. The overlay only has to be good enough for the page to read back what it wrote:
//!
//! * it is keyed by name alone, so `Path` and `Domain` variants of one name collapse;
//! * it does not see cookies that servers set after the document began loading;
//! * it never rejects what the jar would (size and prefix checks are repeated, the rest is not).
//!
//! The browser remains the authority for what requests carry; the page can never gain anything
//! through the overlay that the jar would refuse.

use std::time::{SystemTime, UNIX_EPOCH};

const MAX_COOKIE_BYTES: usize = 4096;
const MAX_ASSIGNMENT_BYTES: usize = MAX_COOKIE_BYTES + 1024;
const MAX_PAIRS: usize = 180;
const MAX_PENDING_WRITES: usize = 64;

#[derive(Clone, Debug, Default)]
pub(crate) struct PageCookies {
    enabled: bool,
    pairs: Vec<(String, String)>,
    writes: Vec<String>,
}

impl PageCookies {
    /// A document that came from the network gets cookies; a local file or string does not.
    pub fn new(snapshot: &str, enabled: bool) -> Self {
        let mut cookies = Self {
            enabled,
            ..Self::default()
        };
        if enabled {
            for pair in snapshot.split("; ").filter(|pair| !pair.is_empty()) {
                let (name, value) = pair.split_once('=').unwrap_or(("", pair));
                cookies.put(name, value);
            }
        }
        cookies
    }

    /// The value of `document.cookie`.
    pub fn get(&self) -> String {
        let mut text = String::new();
        for (name, value) in &self.pairs {
            if !text.is_empty() {
                text.push_str("; ");
            }
            if !name.is_empty() {
                text.push_str(name);
                text.push('=');
            }
            text.push_str(value);
        }
        text
    }

    /// A `document.cookie = assignment` write.
    pub fn set(&mut self, assignment: &str) {
        if !self.enabled
            || assignment.len() > MAX_ASSIGNMENT_BYTES
            || assignment
                .bytes()
                .any(|b| (b < 0x20 && b != b'\t') || b == 0x7f)
        {
            return;
        }
        let mut parts = assignment.split(';');
        let head = parts.next().unwrap_or("");
        let (name, value) = head
            .split_once('=')
            .map_or(("", head.trim()), |(name, value)| {
                (name.trim(), value.trim())
            });
        if (name.is_empty() && value.is_empty()) || name.len() + value.len() > MAX_COOKIE_BYTES {
            return;
        }
        let (mut secure, mut max_age, mut expires) = (false, None, None);
        for attribute in parts {
            let (key, argument) = attribute
                .split_once('=')
                .map_or((attribute.trim(), ""), |(key, value)| {
                    (key.trim(), value.trim())
                });
            match key.to_ascii_lowercase().as_str() {
                // Scripts cannot create HttpOnly cookies.
                "httponly" => return,
                "secure" => secure = true,
                "max-age" => max_age = argument.parse::<i64>().ok(),
                "expires" => expires = Some(argument.to_owned()),
                _ => {}
            }
        }
        let lower = if name.is_empty() { value } else { name }.to_ascii_lowercase();
        if (lower.starts_with("__secure-") || lower.starts_with("__host-")) && !secure {
            return;
        }
        if self.writes.len() < MAX_PENDING_WRITES {
            self.writes.push(assignment.to_owned());
        }
        let expired = match (max_age, expires) {
            (Some(seconds), _) => seconds <= 0,
            (None, Some(date)) => year_has_passed(&date),
            (None, None) => false,
        };
        if expired {
            self.pairs.retain(|(existing, _)| existing != name);
        } else {
            self.put(name, value);
        }
    }

    /// The writes the browser has not applied to the jar yet.
    pub fn take_writes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.writes)
    }

    fn put(&mut self, name: &str, value: &str) {
        if let Some(existing) = self.pairs.iter_mut().find(|(known, _)| known == name) {
            existing.1 = value.to_owned();
        } else if self.pairs.len() < MAX_PAIRS {
            self.pairs.push((name.to_owned(), value.to_owned()));
        }
    }
}

/// Whether an `Expires` date is certainly in the past, judged by its year alone. The browser's jar
/// applies the exact date; this only decides whether the page sees a deleted cookie as gone.
fn year_has_passed(date: &str) -> bool {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1970, |elapsed| {
            1970 + (elapsed.as_secs() / 31_556_952) as i64
        });
    let tokens = || {
        date.split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|token| !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit()))
    };
    let year = tokens()
        .find(|token| token.len() == 4)
        .and_then(|token| token.parse::<i64>().ok())
        .or_else(|| {
            tokens()
                .filter(|token| token.len() == 2)
                .next_back()
                .and_then(|token| token.parse::<i64>().ok())
                .map(|short| {
                    if short >= 70 {
                        1900 + short
                    } else {
                        2000 + short
                    }
                })
        });
    year.is_some_and(|year| year < now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_reads_its_snapshot_and_what_it_writes() {
        let mut cookies = PageCookies::new("a=1; b=2", true);
        assert_eq!(cookies.get(), "a=1; b=2");
        cookies.set("c=3; Path=/; Max-Age=60");
        cookies.set("a=10");
        assert_eq!(cookies.get(), "a=10; b=2; c=3");
        // Deleting by Max-Age or by a date in the past.
        cookies.set("b=; Max-Age=0");
        cookies.set("c=; Expires=Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(cookies.get(), "a=10");
        // A far-future date keeps it.
        cookies.set("d=4; Expires=Wed, 21 Oct 2099 07:28:00 GMT");
        assert_eq!(cookies.get(), "a=10; d=4");
        // Every accepted write is queued for the browser, once.
        assert_eq!(cookies.take_writes().len(), 5);
        assert!(cookies.take_writes().is_empty());
    }

    #[test]
    fn writes_the_jar_would_refuse_are_not_shown_or_queued() {
        let mut cookies = PageCookies::new("", true);
        cookies.set("secret=1; HttpOnly");
        cookies.set("__Secure-id=1");
        cookies.set("__Host-id=1; Path=/");
        cookies.set("bad=a\nb");
        cookies.set(&format!("big={}", "x".repeat(MAX_COOKIE_BYTES)));
        cookies.set("");
        cookies.set("=");
        assert_eq!(cookies.get(), "");
        assert!(cookies.take_writes().is_empty());
        cookies.set("__Secure-id=1; Secure");
        assert_eq!(cookies.get(), "__Secure-id=1");
        // A value with no name is kept as a bare value.
        cookies.set("flag");
        assert_eq!(cookies.get(), "__Secure-id=1; flag");
    }

    #[test]
    fn documents_without_a_network_origin_have_no_cookies() {
        let mut cookies = PageCookies::new("a=1", false);
        cookies.set("b=2");
        assert_eq!(cookies.get(), "");
        assert!(cookies.take_writes().is_empty());
    }

    #[test]
    fn the_overlay_and_the_queue_are_bounded() {
        let mut cookies = PageCookies::new("", true);
        for index in 0..(MAX_PAIRS + 20) {
            cookies.set(&format!("c{index}=1"));
        }
        assert_eq!(cookies.get().split("; ").count(), MAX_PAIRS);
        assert_eq!(cookies.take_writes().len(), MAX_PENDING_WRITES);
    }
}
