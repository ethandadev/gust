use super::{
    clear_cache, declares_content_security_policy, fetch, fetch_script, fetch_script_with_fixture_root,
    fetch_typed, fetch_with_fixture_root, CacheState, ErrorKind, NetError, Response,
};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const BODY: &[u8] = b"gust fixture\x00\xff\r\n";

struct FixtureProcess(Child);

impl Drop for FixtureProcess {
    fn drop(&mut self) {
        // Closing the pipe asks the fixture to shut down and delete its certificates.
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

struct Fixture {
    _process: FixtureProcess,
    port: u16,
    wrong_name_port: u16,
    expired_port: u16,
    self_signed_port: u16,
    ca_pem: PathBuf,
    ca_der: Vec<u8>,
    nonce: String,
}

impl Fixture {
    fn start() -> Self {
        static SERIAL: AtomicU32 = AtomicU32::new(0);
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/https_fixture.py");
        let mut process = FixtureProcess(
            Command::new("python3")
                .arg(script)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("start the HTTPS fixture with Python 3"),
        );
        let output = BufReader::new(process.0.stdout.take().expect("fixture stdout"));
        let mut lines = output.lines();
        let mut next = |what: &str| {
            lines
                .next()
                .unwrap_or_else(|| panic!("fixture did not print {what}"))
                .unwrap_or_else(|error| panic!("read {what}: {error}"))
        };
        let port = next("its port").parse().expect("parse fixture port");
        let directory = PathBuf::from(next("its certificate directory"));
        let wrong_name_port = next("the wrong-name port").parse().expect("parse port");
        let expired_port = next("the expired port").parse().expect("parse port");
        let self_signed_port = next("the self-signed port").parse().expect("parse port");
        let ca_der = std::fs::read(directory.join("ca.der")).expect("read fixture root");
        Self {
            _process: process,
            port,
            wrong_name_port,
            expired_port,
            self_signed_port,
            ca_pem: directory.join("ca.pem"),
            ca_der,
            // Ports can be reused by a later fixture, and the response cache outlives one.
            nonce: format!(
                "{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("https://localhost:{}{path}", self.port)
    }

    fn cache_url(&self, name: &str) -> String {
        self.url(&format!("/cache/{name}?nonce={}", self.nonce))
    }

    fn fetch(&self, path: &str) -> Result<Response, NetError> {
        fetch_with_fixture_root(&self.url(path), &self.ca_der)
    }

    fn fetch_url(&self, url: &str) -> Result<Response, NetError> {
        fetch_with_fixture_root(url, &self.ca_der)
    }

    fn script(&self, src: &str) -> Result<String, NetError> {
        fetch_script_with_fixture_root(&self.url("/assets/document.html"), src, &self.ca_der)
    }

    /// The number of requests the server saw for a path, and how many were conditional.
    fn stats(&self, path: &str) -> (u32, u32) {
        let response = self
            .fetch(&format!("/stats?p={path}"))
            .expect("fetch fixture stats");
        let text = String::from_utf8(response.body).expect("stats are JSON text");
        let number = |key: &str| -> u32 {
            let start = text.find(key).unwrap_or_else(|| panic!("{key} in {text}")) + key.len();
            text[start..]
                .trim_start_matches([':', ' '])
                .chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .unwrap_or_else(|_| panic!("number after {key} in {text}"))
        };
        (number("\"count\""), number("\"conditional\""))
    }
}

fn expect_error(result: Result<Response, NetError>, kind: ErrorKind, detail: &str) {
    match result {
        Err(error) => {
            assert_eq!(error.kind, kind, "{error}");
            assert!(
                error.detail.contains(detail),
                "expected error including {detail:?}, got {error:?}"
            );
            // The display form is what the interface shows.
            assert!(error.to_string().starts_with(kind.title()), "{error}");
        }
        Ok(response) => panic!(
            "expected error including {detail:?}, got HTTP {}",
            response.status
        ),
    }
}

fn error_kind(result: Result<Response, NetError>) -> ErrorKind {
    match result {
        Err(error) => error.kind,
        Ok(response) => panic!("expected an error, got HTTP {}", response.status),
    }
}

#[test]
fn rejects_invalid_urls() {
    let long_path = format!("https://localhost/{}", "a".repeat(40 * 1024));
    let invalid = [
        "",
        "not-a-url",
        "https://u:p@localhost/",
        "https://@localhost/",
        "https://:@localhost/",
        "https://localhost:0/",
        "https://localhost:65536/",
        "https://localhost:99999/",
        "https:///path",
        "https:/localhost/",
        "https:localhost/",
        "https://exa mple.com/",
        "https://localhost/\r\nX-Injected: 1",
        "https://localhost/\nX-Injected: 1",
        " https://localhost/",
        "https://localhost/\0",
        // Percent escapes of ASCII in a host could hide what a check saw.
        "https://%6cocalhost/",
        "https://localhost%00/",
        "https://localhost%2f@evil.example/",
        "https://[fe80::1%25en0]/",
        long_path.as_str(),
    ];
    for url in invalid {
        let error = fetch_typed(url).expect_err(&format!("{url:?} must be refused"));
        assert_eq!(error.kind, ErrorKind::InvalidUrl, "{url:?}: {error}");
        assert!(error.detail.contains("absolute HTTPS URL"), "{url:?}: {error}");
    }

    for url in [
        "http://localhost",
        "ftp://localhost/",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,hi",
    ] {
        expect_error(
            fetch_typed(url),
            ErrorKind::InsecureScheme,
            "absolute HTTPS URL",
        );
    }
}

#[test]
fn fetches_verified_https_and_matches_curl() {
    let fixture = Fixture::start();
    let redirect = fixture.url("/redirect");
    let result = fixture.fetch("/redirect").expect("fetch redirected body");
    assert_eq!(result.url, fixture.url("/content"));
    assert_eq!(result.status, 200);
    assert_eq!(result.content_type, "application/octet-stream");
    assert_eq!(result.body, BODY);
    assert!(result.headers_elapsed.is_some());
    assert!(result.protocol.starts_with("http/"), "{:?}", result.protocol);
    assert_eq!(result.cache, CacheState::Network);

    let curl = Command::new("/usr/bin/curl")
        .args([
            "--disable",
            "--silent",
            "--show-error",
            "--fail",
            "--location",
            "--max-time",
            "10",
            "--noproxy",
            "*",
            "--cacert",
        ])
        .arg(&fixture.ca_pem)
        .arg(redirect)
        .output()
        .expect("run /usr/bin/curl");
    assert!(
        curl.status.success(),
        "curl failed: {}",
        String::from_utf8_lossy(&curl.stderr)
    );
    assert_eq!(result.body, curl.stdout);

    let missing = fixture.fetch("/missing").expect("fetch HTTP 404 response");
    assert_eq!(missing.status, 404);
    assert_eq!(missing.body, BODY);

    // Without the fixture anchor, the system trust store rejects the throwaway CA.
    assert_eq!(
        error_kind(fetch_typed(&fixture.url("/content"))),
        ErrorKind::Certificate
    );
    expect_error(
        fetch_with_fixture_root(
            &format!("https://127.0.0.1:{}/content", fixture.port),
            &fixture.ca_der,
        ),
        ErrorKind::Certificate,
        "certificate verification",
    );
    expect_error(fixture.fetch("/loop"), ErrorKind::TooManyRedirects, "too many redirects");
    expect_error(fixture.fetch("/outside"), ErrorKind::RedirectBlocked, "loopback host");
    expect_error(fixture.fetch("/downgrade"), ErrorKind::RedirectBlocked, "redirect does not point");
    expect_error(fixture.fetch("/oversized"), ErrorKind::TooLarge, "32 MiB");
    assert!(fixture.fetch("/truncated").is_err());
}

#[test]
fn rejects_wrong_name_expired_and_untrusted_certificates() {
    let fixture = Fixture::start();
    // The control: the same CA signs a leaf that is valid, so the fixture path can succeed.
    fixture.fetch("/content").expect("trusted leaf is accepted");

    for (kind, port) in [
        ("wrong name", fixture.wrong_name_port),
        ("expired", fixture.expired_port),
        ("self-signed", fixture.self_signed_port),
    ] {
        let url = format!("https://localhost:{port}/content");
        // With the fixture anchor, the chain or the name is invalid.
        let error = fetch_with_fixture_root(&url, &fixture.ca_der)
            .err()
            .unwrap_or_else(|| panic!("{kind} certificate was accepted"));
        assert_eq!(error.kind, ErrorKind::Certificate, "{kind}: {error}");
        assert!(error.detail.contains("certificate verification"), "{kind}: {error}");

        // With only the system trust store, none of them chain to a real root.
        assert_eq!(error_kind(fetch_typed(&url)), ErrorKind::Certificate, "{kind}");
    }
}

#[test]
fn reports_connection_and_name_failures_by_kind() {
    // Nothing listens on port 1.
    assert_eq!(
        error_kind(fetch_typed("https://localhost:1/")),
        ErrorKind::Connection
    );
    // The .invalid top-level domain never resolves.
    let kind = error_kind(fetch_typed("https://gust-test.invalid/"));
    assert!(
        matches!(kind, ErrorKind::Dns | ErrorKind::Offline | ErrorKind::Timeout),
        "{kind:?}"
    );
}

#[test]
fn error_kinds_have_stable_text_for_the_interface() {
    let kinds = [
        ErrorKind::InvalidUrl,
        ErrorKind::InsecureScheme,
        ErrorKind::Certificate,
        ErrorKind::Tls,
        ErrorKind::Dns,
        ErrorKind::Connection,
        ErrorKind::Offline,
        ErrorKind::Timeout,
        ErrorKind::TooManyRedirects,
        ErrorKind::RedirectBlocked,
        ErrorKind::TooLarge,
        ErrorKind::BadResponse,
        ErrorKind::Blocked,
        ErrorKind::Cancelled,
        ErrorKind::Internal,
    ];
    let mut names = std::collections::HashSet::new();
    for kind in kinds {
        assert!(names.insert(kind.as_str()), "duplicate name {kind:?}");
        assert!(!kind.title().is_empty() && !kind.help().is_empty());
        assert!(kind.as_str().bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'-'));
    }
    let error = NetError {
        kind: ErrorKind::Certificate,
        detail: "bad".into(),
    };
    assert_eq!(error.to_string(), "Certificate not trusted: bad");
    // The string API shows the same text.
    assert!(fetch("http://localhost/")
        .unwrap_err()
        .starts_with("HTTPS required: "));
}

#[test]
fn follows_at_most_ten_redirects_and_refuses_unsafe_targets() {
    let fixture = Fixture::start();
    let last = fixture.fetch("/chain/10").expect("ten redirects are allowed");
    assert_eq!(last.url, fixture.url("/chain/0"));
    expect_error(fixture.fetch("/chain/11"), ErrorKind::TooManyRedirects, "too many redirects");
    expect_error(fixture.fetch("/userinfo-redirect"), ErrorKind::RedirectBlocked, "redirect does not point");
    expect_error(fixture.fetch("/port0-redirect"), ErrorKind::RedirectBlocked, "redirect does not point");
    for path in ["/scheme-redirect", "/file-redirect"] {
        let error = fixture.fetch(path).expect_err("unsafe redirect target");
        assert!(
            matches!(
                error.kind,
                ErrorKind::RedirectBlocked | ErrorKind::InvalidUrl | ErrorKind::Blocked
            ),
            "{path}: {error:?}"
        );
    }
}

#[test]
fn sends_no_cookies_credentials_or_referrer_and_ignores_set_cookie() {
    let fixture = Fixture::start();
    let cookie = fixture.fetch("/set-cookie").expect("fetch Set-Cookie response");
    assert_eq!(cookie.body, b"ok");
    let echo = fixture.fetch("/headers").expect("echo request headers");
    let headers = String::from_utf8(echo.body).unwrap();
    for name in ["cookie", "referer", "authorization", "origin", "proxy-authorization"] {
        assert!(
            !headers.contains(&format!("\"{name}\"")),
            "unexpected {name} header in {headers}"
        );
    }
    assert!(headers.contains("\"host\": \"localhost:"), "{headers}");
    // The system decodes these, so the transport sees plain bytes.
    assert!(headers.contains("gzip"), "{headers}");
}

#[test]
fn declines_http_authentication_challenges() {
    let fixture = Fixture::start();
    for path in ["/auth-basic", "/auth-negotiate"] {
        let started = Instant::now();
        let response = fixture.fetch(path).expect("challenge response is delivered");
        assert_eq!(response.status, 401, "{path}");
        assert_eq!(response.body, b"denied");
        assert!(started.elapsed() < Duration::from_secs(2), "{path} hung");
    }
}

#[test]
fn decodes_gzip_deflate_and_brotli_and_bounds_decoded_size() {
    let fixture = Fixture::start();
    for path in ["/gzip", "/deflate", "/br"] {
        let response = fixture.fetch(path).unwrap_or_else(|error| panic!("{path}: {error}"));
        assert_eq!(response.body, BODY, "{path}");
    }
    assert!(fixture.fetch("/bad-gzip").is_err());
    // A 32 KiB download inflates past the 32 MiB limit, so the decoded size is what counts.
    expect_error(fixture.fetch("/bomb"), ErrorKind::TooLarge, "32 MiB");
}

#[test]
fn stalled_and_trickling_servers_time_out() {
    let fixture = Fixture::start();
    let started = Instant::now();
    expect_error(
        fixture.fetch("/stall"),
        ErrorKind::Timeout,
        "timed out",
    );
    assert!(started.elapsed() < Duration::from_secs(8), "idle timeout ignored");

    // One byte every half second never goes idle, so the resource timeout ends it.
    let started = Instant::now();
    assert_eq!(error_kind(fixture.fetch("/trickle")), ErrorKind::Timeout);
    assert!(started.elapsed() < Duration::from_secs(12), "resource timeout ignored");
}

#[test]
fn content_security_policy_stops_scripts_in_headers_and_meta_tags() {
    let fixture = Fixture::start();
    assert!(fixture.fetch("/csp").unwrap().restricts_scripts);
    assert!(fixture.fetch("/meta-csp").unwrap().restricts_scripts);
    // Report-only policies enforce nothing, and a plain page has none.
    assert!(!fixture.fetch("/csp-report-only").unwrap().restricts_scripts);
    assert!(!fixture.fetch("/html").unwrap().restricts_scripts);
}

#[test]
fn finds_meta_content_security_policy_conservatively() {
    for html in [
        &b"<meta http-equiv=\"Content-Security-Policy\" content=\"script-src 'none'\">"[..],
        b"<META HTTP-EQUIV=content-security-policy content=x>",
        b"<meta content=\"a>b\" http-equiv='content-security-policy'>",
        b"<meta http-equiv=\"Content&#45;Security&#45;Policy\" content=x>",
        b"<p>hi<meta\nhttp-equiv=content-security-policy>",
    ] {
        assert!(declares_content_security_policy(html), "{}", String::from_utf8_lossy(html));
    }
    for html in [
        &b"<p>Content-Security-Policy is a header</p>"[..],
        b"<meta charset=utf-8><meta name=viewport content=width>",
        b"<meta http-equiv=refresh content=5>",
        b"",
        b"<meta",
    ] {
        assert!(!declares_content_security_policy(html), "{}", String::from_utf8_lossy(html));
    }
}

#[test]
fn scripts_require_valid_same_origin_https_before_connecting() {
    let document = "https://localhost:9977/assets/document.html";
    for src in [
        "",
        "http://localhost:9977/script.js",
        "https://user@localhost:9977/script.js",
        "https://127.0.0.1:9977/script.js",
        "https://localhost:9988/script.js",
        "https://localhost/script.js",
        "javascript:print(0)",
        "//127.0.0.1:9977/script.js",
        // A trailing dot and escaped letters are different origins from the document.
        "https://localhost.:9977/script.js",
        "https://%6cocalhost:9977/script.js",
        "https://localhost%2e:9977/script.js",
        "https://localhost:09977x/script.js",
        "https://localhost:0/script.js",
        "https://localhost:65536/script.js",
        "data:text/javascript,print(0)",
        "file:///etc/passwd",
    ] {
        let error = fetch_script(document, src).expect_err("off-origin or invalid script URL");
        assert!(error.contains("script URL must share"), "{src}: {error}");
    }

    for document in [
        "",
        "http://localhost/",
        "https://user@localhost/",
        "https://localhost:99999/",
        "https://%6cocalhost/",
    ] {
        let error = fetch_script(document, "/script.js").expect_err("invalid document URL");
        assert!(error.contains("HTTPS document URL"), "{document}: {error}");
    }
}

#[test]
fn scripts_follow_same_origin_redirects_and_require_success_mime_utf8_and_size() {
    let fixture = Fixture::start();
    let script = |src: &str| fixture.script(src);
    let expected = "print('Crossing 港');\n";
    for src in [
        "main.js",
        "  main.js  ",
        "/script-redirect",
        "/assets/small-compressed.js",
        "/assets/quoted-mime.js",
        &format!("//LOCALHOST:{}/assets/main.js", fixture.port),
    ] {
        assert_eq!(
            script(src).unwrap_or_else(|error| panic!("{src}: {error}")),
            expected
        );
    }
    assert_eq!(script("max-compressed.js").unwrap().len(), 256 * 1024);

    for (src, kind, detail) in [
        ("/script-other-port", ErrorKind::Blocked, "script redirect must stay"),
        ("/outside", ErrorKind::Blocked, "script redirect must stay"),
        ("/downgrade", ErrorKind::RedirectBlocked, "redirect does not point"),
        ("missing.js", ErrorKind::BadResponse, "script returned HTTP 404"),
        ("plain.js", ErrorKind::Blocked, "JavaScript Content-Type"),
        ("no-mime.js", ErrorKind::Blocked, "JavaScript Content-Type"),
        ("combined-mime.js", ErrorKind::Blocked, "JavaScript Content-Type"),
        ("bad-utf8.js", ErrorKind::BadResponse, "valid UTF-8"),
        ("oversized.js", ErrorKind::TooLarge, "256 KiB"),
        ("large-compressed.js", ErrorKind::TooLarge, "256 KiB"),
    ] {
        let error = script(src).expect_err("script must be rejected");
        assert_eq!(error.kind, kind, "{src}: {error}");
        assert!(
            error.detail.contains(detail),
            "{src}: expected {detail:?}, got {error:?}"
        );
    }
}

fn body_text(response: &Response) -> String {
    String::from_utf8_lossy(&response.body).into_owned()
}

#[test]
fn serves_fresh_responses_from_the_cache_without_asking_the_server() {
    let fixture = Fixture::start();
    let url = fixture.cache_url("max-age");
    let first = fixture.fetch_url(&url).unwrap();
    assert_eq!(first.cache, CacheState::Network);
    assert_eq!(body_text(&first), "max-age #1");

    let second = fixture.fetch_url(&url).unwrap();
    assert_eq!(second.cache, CacheState::Fresh);
    assert_eq!(second.body, first.body);
    assert_eq!(second.status, 200);
    assert_eq!(second.url, first.url);
    assert_eq!(second.content_type, "text/plain");
    assert_eq!(fixture.stats("/cache/max-age"), (1, 0));

    // A fragment is not part of the request, so it shares the entry.
    let fragment = fixture.fetch_url(&format!("{url}#section")).unwrap();
    assert_eq!(fragment.cache, CacheState::Fresh);
    assert_eq!(fixture.stats("/cache/max-age"), (1, 0));

    // The fixture's trust is not the system's, so the entry must not serve a normal fetch.
    assert_eq!(error_kind(fetch_typed(&url)), ErrorKind::Certificate);

    let url = fixture.cache_url("heuristic");
    assert_eq!(fixture.fetch_url(&url).unwrap().cache, CacheState::Network);
    assert_eq!(fixture.fetch_url(&url).unwrap().cache, CacheState::Fresh);
    let url = fixture.cache_url("vary-encoding");
    assert_eq!(fixture.fetch_url(&url).unwrap().cache, CacheState::Network);
    assert_eq!(fixture.fetch_url(&url).unwrap().cache, CacheState::Fresh);
}

#[test]
fn revalidates_with_etag_and_last_modified() {
    let fixture = Fixture::start();
    for (name, body) in [("etag", "etag-body"), ("last-modified", "lm-body")] {
        let url = fixture.cache_url(name);
        let first = fixture.fetch_url(&url).unwrap();
        assert_eq!((first.cache, body_text(&first).as_str()), (CacheState::Network, body));
        // no-cache and max-age=0 are stored but must be confirmed every time.
        for _ in 0..2 {
            let again = fixture.fetch_url(&url).unwrap();
            assert_eq!(again.cache, CacheState::Revalidated, "{name}");
            assert_eq!(again.status, 200);
            assert_eq!(body_text(&again), body);
        }
        assert_eq!(fixture.stats(&format!("/cache/{name}")), (3, 2), "{name}");
    }
}

#[test]
fn replaces_an_entry_when_the_validator_no_longer_matches() {
    let fixture = Fixture::start();
    let url = fixture.cache_url("changes");
    assert_eq!(body_text(&fixture.fetch_url(&url).unwrap()), "A");
    let second = fixture.fetch_url(&url).unwrap();
    assert_eq!((second.cache, body_text(&second).as_str()), (CacheState::Network, "B"));
    let third = fixture.fetch_url(&url).unwrap();
    assert_eq!((third.cache, body_text(&third).as_str()), (CacheState::Revalidated, "B"));
    assert_eq!(fixture.stats("/cache/changes"), (3, 2));
}

#[test]
fn never_stores_what_the_server_forbids_or_cannot_be_reused() {
    let fixture = Fixture::start();
    for name in [
        "no-store",
        "vary",
        "stale-age",
        "unvalidated",
        "no-cache-no-validator",
        "huge",
        "not-found",
    ] {
        let url = fixture.cache_url(name);
        for attempt in 1..=2 {
            let response = fixture.fetch_url(&url).unwrap();
            assert_eq!(response.cache, CacheState::Network, "{name} #{attempt}");
        }
        // A forbidden or unrevalidatable response is also never confirmed.
        assert_eq!(fixture.stats(&format!("/cache/{name}")), (2, 0), "{name}");
    }
}

#[test]
fn cached_pages_keep_their_security_headers_and_scripts_are_checked_again() {
    let fixture = Fixture::start();
    let url = fixture.cache_url("csp");
    assert!(fixture.fetch_url(&url).unwrap().restricts_scripts);
    let cached = fixture.fetch_url(&url).unwrap();
    assert_eq!(cached.cache, CacheState::Fresh);
    assert!(cached.restricts_scripts);

    // A cacheable script is downloaded once.
    for _ in 0..3 {
        assert_eq!(fixture.script("cached.js").unwrap(), "print('Crossing 港');\n");
    }
    assert_eq!(fixture.stats("/assets/cached.js"), (1, 0));

    // A response that fails the script rules is not stored by a script load...
    for _ in 0..2 {
        let error = fixture.script("cached-plain.js").unwrap_err();
        assert_eq!(error.kind, ErrorKind::Blocked, "{error}");
    }
    assert_eq!(fixture.stats("/assets/cached-plain.js"), (2, 0));
    // ...but one stored by an ordinary load is checked again before a script may use it.
    fixture.fetch("/assets/cached-plain.js").unwrap();
    for _ in 0..2 {
        let error = fixture.script("cached-plain.js").unwrap_err();
        assert_eq!(error.kind, ErrorKind::Blocked, "{error}");
        assert!(error.detail.contains("JavaScript Content-Type"), "{error}");
    }
    assert_eq!(fixture.stats("/assets/cached-plain.js"), (3, 0));
}

#[test]
fn cache_can_be_cleared() {
    let fixture = Fixture::start();
    let url = fixture.cache_url("max-age");
    fixture.fetch_url(&url).unwrap();
    assert_eq!(fixture.fetch_url(&url).unwrap().cache, CacheState::Fresh);
    clear_cache();
    let refetched = fixture.fetch_url(&url).unwrap();
    assert_eq!(refetched.cache, CacheState::Network);
    assert_eq!(body_text(&refetched), "max-age #2");
}

#[test]
fn renderer_entitlements_stay_minimal() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let entitlements = std::fs::read_to_string(root.join("native/renderer.entitlements")).unwrap();
    let keys: Vec<&str> = entitlements
        .split("<key>")
        .skip(1)
        .map(|part| part.split("</key>").next().unwrap())
        .collect();
    // The renderer parses untrusted pages. It may have the sandbox and nothing else: no
    // network, no files, no JIT or unsigned memory, no disabled library validation.
    assert_eq!(keys, ["com.apple.security.app-sandbox"]);
    assert_eq!(entitlements.matches("<true/>").count(), 1);
    assert!(!entitlements.contains("<false/>"));

    // Only the renderer gets entitlements, and the signing flags keep the hardened runtime.
    let script = std::fs::read_to_string(root.join("scripts/package.sh")).unwrap();
    let signs: Vec<&str> = script.lines().filter(|line| line.contains("codesign --force")).collect();
    assert_eq!(signs.len(), 2, "{signs:?}");
    assert!(signs.iter().all(|line| line.contains("--options runtime")));
    assert_eq!(
        signs.iter().filter(|line| line.contains("--entitlements")).count(),
        1
    );
    assert!(signs[0].contains("renderer.entitlements") && signs[0].contains("$helper"));
    let renderer_info = std::fs::read_to_string(root.join("native/Renderer-Info.plist")).unwrap();
    assert!(!renderer_info.contains("NSAppTransportSecurity"));
    let app_info = std::fs::read_to_string(root.join("native/Info.plist")).unwrap();
    assert!(!app_info.contains("NSAppTransportSecurity"), "ATS must not be relaxed");
}
