#[path = "hardening.rs"]
mod hardening;

use super::{
    fetch, fetch_inner, fetch_script, fetch_script_with_fixture_root, fetch_stylesheet,
    fetch_subresource, fetch_with_fixture_root, BrowserSession, NetError, Request, Response,
};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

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
    ca_pem: PathBuf,
    ca_der: Vec<u8>,
}

impl Fixture {
    fn start() -> Self {
        let script =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/support/https_fixture.py");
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
        let port = lines
            .next()
            .expect("fixture did not print its port")
            .expect("read fixture port")
            .parse()
            .expect("parse fixture port");
        let directory = PathBuf::from(
            lines
                .next()
                .expect("fixture did not print its certificate directory")
                .expect("read fixture certificate directory"),
        );
        let ca_der = std::fs::read(directory.join("ca.der")).expect("read fixture root");
        Self {
            _process: process,
            port,
            ca_pem: directory.join("ca.pem"),
            ca_der,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("https://localhost:{}{path}", self.port)
    }

    fn fetch(&self, path: &str) -> Result<Response, NetError> {
        fetch_with_fixture_root(&self.url(path), &self.ca_der)
    }
}

fn expect_error(result: Result<Response, NetError>, detail: &str) {
    match result {
        Err(error) => assert!(
            error.to_string().contains(detail),
            "expected error including {detail:?}, got {error:?}"
        ),
        Ok(response) => panic!(
            "expected error including {detail:?}, got HTTP {}",
            response.status
        ),
    }
}

#[test]
fn browser_posts_a_form_and_keeps_an_ephemeral_session() {
    let fixture = Fixture::start();
    let Some(browser) = BrowserSession::new(&fixture.ca_der) else {
        return;
    };
    let start = fixture.url("/form-start");
    let browser_fetch = |url: &str| {
        fetch_inner(
            url,
            Request {
                browser: Some(&browser),
                ..Request::default()
            },
        )
    };
    assert_eq!(browser_fetch(&start).unwrap().status, 200);
    let post = |url: &str| {
        fetch_inner(
            url,
            Request {
                document_url: &start,
                browser: Some(&browser),
                form_body: Some("email=test%40example.com&password=not-a-real-secret"),
                ..Request::default()
            },
        )
    };
    let signed_in_url = fixture.url("/form-session");
    let login = post(&fixture.url("/form-post")).unwrap();
    assert_eq!(login.url, signed_in_url);
    assert_eq!(login.body, b"Signed in");
    assert_eq!(browser_fetch(&signed_in_url).unwrap().body, b"Signed in");

    assert_eq!(fixture.fetch("/form-session").unwrap().status, 401);
    let independent = BrowserSession::new(&fixture.ca_der).unwrap();
    assert_eq!(
        fetch_inner(
            &signed_in_url,
            Request {
                browser: Some(&independent),
                ..Request::default()
            }
        )
        .unwrap()
        .status,
        401
    );
    expect_error(
        post(&fixture.url("/form-cross-origin")),
        "request body to another origin",
    );
}

#[test]
fn form_policy_is_independent_of_script_policy() {
    let fixture = Fixture::start();
    for (name, restricts_forms, restricts_scripts) in [
        ("form-script-only", false, false),
        ("form-action", true, false),
        ("form-sandbox", true, true),
        ("form-sandbox-opaque", true, true),
        ("form-sandbox-allowed", false, true),
        ("sandbox-scripts-allowed", true, false),
        ("report-only", false, false),
    ] {
        let response = fixture.fetch(&format!("/csp/{name}")).unwrap();
        assert_eq!(response.restricts_scripts, restricts_scripts, "{name}");
        assert_eq!(response.restricts_forms, restricts_forms, "{name}");
    }
}

#[test]
fn rejects_invalid_urls() {
    for url in [
        "",
        "not-a-url",
        "http://localhost",
        "https://u:p@localhost/",
    ] {
        expect_error(fetch_inner(url, Request::default()), "absolute HTTPS URL");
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

    assert!(fetch(&fixture.url("/content")).is_err());
    expect_error(
        fetch_with_fixture_root(
            &format!("https://127.0.0.1:{}/content", fixture.port),
            &fixture.ca_der,
        ),
        "certificate verification",
    );
    expect_error(fixture.fetch("/loop"), "too many redirects");
    expect_error(fixture.fetch("/outside"), "loopback host");
    expect_error(fixture.fetch("/downgrade"), "redirect does not point");
    expect_error(fixture.fetch("/oversized"), "32 MiB");
    assert!(fixture.fetch("/truncated").is_err());
}

#[test]
fn scripts_require_valid_same_origin_https_before_connecting() {
    let document = "https://localhost:9977/assets/document.html";
    for src in [
        "",
        "http://localhost:9977/script.js",
        "https://user@localhost:9977/script.js",
        "javascript:print(0)",
    ] {
        let error = fetch_script(document, src)
            .expect_err("invalid script URL")
            .to_string();
        assert!(error.contains("absolute HTTPS URL"), "{src}: {error}");
    }

    for document in ["", "http://localhost/", "https://user@localhost/"] {
        let error = fetch_script(document, "/script.js")
            .expect_err("invalid document URL")
            .to_string();
        assert!(error.contains("HTTPS document URL"), "{document}: {error}");
    }
}

#[test]
fn scripts_follow_same_origin_redirects_and_require_success_mime_utf8_and_size() {
    let fixture = Fixture::start();
    let document = fixture.url("/assets/document.html");
    let script = |src: &str| fetch_script_with_fixture_root(&document, src, &fixture.ca_der);
    let expected = "print('Crossing 港');\n";
    for src in [
        "main.js",
        "  main.js  ",
        "/script-redirect",
        // A script may come from another origin, directly or by redirect.
        "/script-other-port",
        &format!("https://alt.localhost:{}/assets/main.js", fixture.port),
        "/assets/small-compressed.js",
        "/assets/quoted-mime.js",
        &format!("//LOCALHOST:{}/assets/main.js", fixture.port),
    ] {
        assert_eq!(
            script(src).unwrap_or_else(|error| panic!("{src}: {error}")),
            expected
        );
    }
    assert_eq!(script("max-compressed.js").unwrap().len(), 16 * 1024 * 1024);

    for (src, detail) in [
        ("/downgrade", "redirect does not point"),
        ("missing.js", "script returned HTTP 404"),
        ("plain.js", "JavaScript Content-Type"),
        ("no-mime.js", "JavaScript Content-Type"),
        ("combined-mime.js", "JavaScript Content-Type"),
        ("bad-utf8.js", "valid UTF-8"),
        ("oversized.js", "16 MiB"),
        ("large-compressed.js", "16 MiB"),
    ] {
        let error = script(src)
            .expect_err("script must be rejected")
            .to_string();
        assert!(
            error.contains(detail),
            "{src}: expected {detail:?}, got {error:?}"
        );
    }
}

#[test]
fn stylesheets_follow_same_origin_redirects_and_require_success_mime_utf8_and_size() {
    let fixture = Fixture::start();
    let document = fixture.url("/assets/document.html");
    let stylesheet = |href| {
        fetch_subresource(
            href,
            Request {
                document_url: &document,
                fixture_root: &fixture.ca_der,
                loads_stylesheet: true,
                ..Request::default()
            },
        )
    };
    let expected = "body::before { content: '港'; }\n";
    for href in [
        "main.css",
        "  main.css  ",
        "/stylesheet-redirect",
        "/stylesheet-other-port",
        "small-compressed.css",
        "quoted-mime.css",
    ] {
        assert_eq!(stylesheet(href).unwrap(), expected, "{href}");
    }
    assert_eq!(
        stylesheet("max-compressed.css").unwrap().len(),
        2 * 1024 * 1024
    );

    for (href, detail) in [
        ("main.js", "text/css Content-Type"),
        ("plain.css", "text/css Content-Type"),
        ("no-mime.css", "text/css Content-Type"),
        ("combined-mime.css", "text/css Content-Type"),
        ("missing.css", "stylesheet returned HTTP 404"),
        ("bad-utf8.css", "valid UTF-8"),
        ("oversized.css", "2 MiB"),
        ("large-compressed.css", "2 MiB"),
        ("/downgrade", "redirect does not point"),
        ("http://localhost/main.css", "absolute HTTPS URL"),
        ("https://user@localhost/main.css", "absolute HTTPS URL"),
    ] {
        let error = stylesheet(href)
            .expect_err("stylesheet must be rejected")
            .to_string();
        assert!(
            error.contains(detail),
            "{href}: expected {detail:?}, got {error:?}"
        );
    }
    assert!(fetch_stylesheet("", "main.css")
        .unwrap_err()
        .to_string()
        .contains("HTTPS document URL"));
}

#[test]
fn linked_stylesheets_respect_each_enforcing_document_policy() {
    let fixture = Fixture::start();
    for (name, restricts_scripts, restricts_styles) in [
        ("none", false, false),
        ("report-only", false, false),
        ("self", false, false),
        ("elem", false, false),
        ("elem-deny", false, true),
        ("default", false, false),
        ("default-deny", false, true),
        ("ungoverned", false, false),
        ("wildcard", false, true),
        ("empty", false, true),
        ("first", false, false),
        ("first-deny", false, true),
        ("multiple", false, false),
        ("multiple-deny", false, true),
        ("repeated-deny", false, true),
        ("sandbox", true, false),
        ("sandbox-deny", true, true),
        ("malformed", true, true),
        ("malformed-separator", true, true),
        ("malformed-source", false, true),
    ] {
        let response = fixture.fetch(&format!("/csp/{name}")).unwrap();
        assert_eq!(response.restricts_scripts, restricts_scripts, "{name}");
        assert_eq!(response.restricts_styles, restricts_styles, "{name}");
    }
}

#[test]
fn script_socket_and_media_policy_apply_independently() {
    let fixture = Fixture::start();
    for (name, restricts_scripts, restricts_sockets, restricts_media) in [
        ("none", false, false, false),
        ("report-only", false, false, false),
        ("frame-only", false, false, true),
        ("connect-only", false, false, true),
        ("connect-deny", false, true, true),
        ("connect-override", false, false, true),
        ("connect-empty", false, true, true),
        ("connect-wildcard", false, true, true),
        ("connect-host", false, true, true),
        ("connect-first", false, false, true),
        ("connect-multiple", false, false, true),
        ("connect-repeated-deny", false, true, true),
        ("connect-malformed-source", false, true, true),
        ("default", false, false, true),
        ("default-deny", false, true, true),
        ("malformed-separator", true, true, true),
        ("media-only", false, false, true),
        ("script-attr", false, false, true),
        ("trusted-types", false, false, true),
        ("script-elem", false, false, true),
        ("sandbox-scripts-allowed", false, false, true),
        ("sandbox-deny", true, true, true),
    ] {
        let response = fixture.fetch(&format!("/csp/{name}")).unwrap();
        assert_eq!(response.restricts_scripts, restricts_scripts, "{name}");
        assert_eq!(response.restricts_sockets, restricts_sockets, "{name}");
        assert_eq!(response.restricts_media, restricts_media, "{name}");
    }
}

/// Live-network measurement of connection reuse and the in-memory cache.
/// Run with `cargo test --release live_script_cache -- --ignored --nocapture`.
#[test]
#[ignore = "uses the public network"]
fn live_script_cache() {
    use std::time::Instant;
    let document = "https://www.python.org/";
    let src = "/static/js/libs/modernizr.js";
    let mut times = Vec::new();
    let mut first = None;
    for _ in 0..4 {
        let started = Instant::now();
        let script = fetch_script(document, src).expect("fetch script");
        times.push(started.elapsed());
        match &first {
            None => first = Some(script),
            Some(first) => assert_eq!(first, &script),
        }
    }
    eprintln!("live_script_cache fetch times: {times:?}");
}

/// The renderer enforces script policy, so the transport hands it the enforced header text
/// and nothing else: a report-only policy is never passed along and so cannot block a script.
#[test]
fn the_enforced_content_security_policy_header_is_forwarded_verbatim() {
    let fixture = Fixture::start();
    for (name, expected) in [
        ("none", ""),
        ("report-only", ""),
        ("trusted-types", "require-trusted-types-for 'script'"),
        ("default", "default-src 'self'"),
        ("repeated-deny", "style-src 'self', style-src 'none'"),
        (
            "script-elem",
            "frame-ancestors 'none', SCRIPT-SRC-ELEM 'none'",
        ),
    ] {
        let response = fixture.fetch(&format!("/csp/{name}")).unwrap();
        assert_eq!(response.csp, expected, "{name}");
    }
}

/// A page on the public internet may not aim the browser at the user's own machine or network,
/// while a page that is itself local may. The check is on the literal host and runs before any
/// connection, so none of these needs a server.
#[test]
fn public_pages_cannot_load_scripts_or_stylesheets_from_private_network_addresses() {
    let public = "https://example.com/watch";
    for target in [
        "https://127.0.0.1/a.js",
        "https://localhost/a.js",
        "https://10.1.2.3/a.js",
        "https://172.16.0.1/a.js",
        "https://192.168.1.1/a.js",
        "https://169.254.169.254/a.js",
        "https://[::1]/a.js",
        "https://[fd00::1]/a.js",
        "https://[::ffff:192.168.0.1]/a.js",
        "https://printer.local/a.js",
        "https://intranet/a.js",
        "https://app.internal/a.js",
    ] {
        let error = fetch_script(public, target)
            .expect_err("private network targets must be refused")
            .to_string();
        assert!(error.contains("private network"), "{target}: {error}");
        let error = fetch_stylesheet(public, target)
            .expect_err("private network targets must be refused")
            .to_string();
        assert!(error.contains("private network"), "{target}: {error}");
    }
}

#[test]
fn requests_carry_an_explicit_user_agent_and_language_and_no_client_hints() {
    let fixture = Fixture::start();
    let response = fixture.fetch("/echo-headers").unwrap();
    let headers = String::from_utf8_lossy(&response.body).into_owned();
    let value = |name: &str| {
        headers
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{name}: ")))
            .map(str::to_owned)
    };
    let agent = value("User-Agent").expect("a User-Agent header");
    assert_eq!(agent, crate::useragent::user_agent_for(&fixture.url("/")));
    assert!(
        agent.starts_with("Mozilla/5.0 (iPhone;") && agent.ends_with(crate::useragent::PRODUCT)
    );
    assert!(!agent.contains("CFNetwork"), "{agent}");
    assert_eq!(
        value("Accept-Language").as_deref(),
        Some(crate::useragent::ACCEPT_LANGUAGE)
    );
    assert!(headers.lines().all(|line| {
        let name = line.split(':').next().unwrap_or("").to_ascii_lowercase();
        !name.starts_with("sec-ch-ua") && !name.starts_with("sec-fetch")
    }));
}

/// The cookie header the fixture saw for a document load.
fn cookie_echo(browser: &BrowserSession, url: &str, initiator: &str) -> String {
    let response = fetch_inner(
        url,
        Request {
            browser: Some(browser),
            initiator,
            ..Request::default()
        },
    )
    .unwrap();
    String::from_utf8(response.body).unwrap()
}

#[test]
fn browsing_sessions_keep_cookies_in_the_rust_jar_with_the_documented_rules() {
    let fixture = Fixture::start();
    let Some(browser) = BrowserSession::new(&fixture.ca_der) else {
        return;
    };
    let echo = fixture.url("/cookie-echo");
    assert_eq!(cookie_echo(&browser, &echo, ""), "");
    cookie_echo(&browser, &fixture.url("/cookie-set"), "");

    // Everything valid was stored; the prefix and public suffix violations were not.
    let names: Vec<String> = browser
        .jar
        .script_visible(&echo)
        .split("; ")
        .map(|pair| pair.split('=').next().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["plain", "strict", "open", "dated", "__Host-pinned"]);
    assert_eq!(
        browser.jar.len(),
        6,
        "the HttpOnly cookie is stored but hidden from scripts"
    );
    // The page sees the cookies without HttpOnly; the request carries all of them.
    let sent = cookie_echo(&browser, &echo, "");
    assert!(
        sent.contains("hidden=4") && sent.contains("__Host-pinned=6"),
        "{sent}"
    );
    assert!(!sent.contains("bad") && !sent.contains("wide"), "{sent}");

    // Followed from a page on another site: Strict stays home, Lax travels on a plain GET.
    let alt = format!("https://alt.localhost:{}/", fixture.port);
    let from_elsewhere = cookie_echo(&browser, &echo, &alt);
    assert!(from_elsewhere.contains("plain=1") && from_elsewhere.contains("open=3"));
    assert!(!from_elsewhere.contains("strict"), "{from_elsewhere}");
    // From the same site everything goes.
    let own = fixture.url("/other");
    assert!(cookie_echo(&browser, &echo, &own).contains("strict=2"));

    // A different browsing session has its own jar, and a plain fetch has none.
    let other = BrowserSession::new(&fixture.ca_der).unwrap();
    assert_eq!(cookie_echo(&other, &echo, ""), "");
    assert_eq!(fixture.fetch("/cookie-echo").unwrap().body, b"");
}

#[test]
fn redirect_hops_set_and_send_cookies_one_hop_at_a_time() {
    let fixture = Fixture::start();
    let Some(browser) = BrowserSession::new(&fixture.ca_der) else {
        return;
    };
    // The 302 itself sets `hop`, and the follow-up request already carries it.
    assert_eq!(
        cookie_echo(&browser, &fixture.url("/cookie-redirect"), ""),
        "hop=1"
    );
    // The same chain crossing to another site: the destination never sees this site's cookie.
    assert_eq!(cookie_echo(&browser, &fixture.url("/cookie-cross"), ""), "");
    // ...but its own first-party cookie set by the first hop of a chain started there is kept.
    let alt_set = format!("https://alt.localhost:{}/cookie-set", fixture.port);
    cookie_echo(&browser, &alt_set, "");
    let alt_echo = format!("https://alt.localhost:{}/cookie-echo", fixture.port);
    assert!(cookie_echo(&browser, &alt_echo, "").contains("plain=1"));
    assert!(!cookie_echo(&browser, &fixture.url("/cookie-echo"), "").contains("open=3"));
}

#[test]
fn subresources_send_cookies_only_to_their_own_site() {
    let fixture = Fixture::start();
    let Some(browser) = BrowserSession::new(&fixture.ca_der) else {
        return;
    };
    cookie_echo(&browser, &fixture.url("/cookie-set"), "");
    let script = fixture.url("/assets/echo-cookie.js");
    let fetch_script = |document: &str| {
        fetch_subresource(
            &script,
            Request {
                document_url: document,
                browser: Some(&browser),
                ..Request::default()
            },
        )
        .unwrap()
    };
    // The page is on the same site as the script: first-party cookies travel.
    let own = fixture.url("/page");
    let first_party = fetch_script(&own);
    assert!(
        first_party.contains("plain=1") && first_party.contains("strict=2"),
        "{first_party}"
    );
    // A page on another site embedding the script: a third-party request, no cookies at all,
    // even for the SameSite=None one.
    let embedder = format!("https://alt.localhost:{}/page", fixture.port);
    assert_eq!(fetch_script(&embedder), "// cookie: \n");
}

#[test]
fn document_cookie_api_shares_the_session_jar_and_refuses_http_only_and_insecure_origins() {
    use crate::net::{document_cookie, set_document_cookie};
    // A host nothing else in the suite uses, because the global session is shared.
    let url = "https://document-cookie-api.example/app/page";
    assert_eq!(document_cookie(url), "");
    assert!(set_document_cookie(url, "theme=dark; Path=/"));
    assert!(set_document_cookie(url, "lang=en"));
    assert!(!set_document_cookie(url, "secret=1; HttpOnly"));
    assert!(!set_document_cookie(url, "wide=1; Domain=example"));
    // The longer default path (/app) sorts first, as RFC 6265 asks.
    assert_eq!(document_cookie(url), "lang=en; theme=dark");
    // Only this site's cookies, only over HTTPS.
    assert_eq!(
        document_cookie("https://other-document-cookie-api.example/"),
        ""
    );
    assert!(!set_document_cookie(
        "http://document-cookie-api.example/",
        "a=1"
    ));
    assert_eq!(document_cookie("http://document-cookie-api.example/"), "");
}

/// The Fetch API against the loopback fixture's /cors routes. The page lives on `alt.localhost`
/// and the server on `localhost`, so those requests are cross-origin and cross-site.
mod cors {
    use super::*;
    use crate::fetch::{
        fetch_in, Credentials, FetchRequest, FetchResponse, Mode, Redirect, ReferrerPolicy,
        ResponseType,
    };
    use crate::net::ErrorKind;

    struct Setup {
        fixture: Fixture,
        session: BrowserSession,
    }

    impl Setup {
        fn start() -> Option<Self> {
            let fixture = Fixture::start();
            let session = BrowserSession::new(&fixture.ca_der)?;
            Some(Self { fixture, session })
        }

        /// A page on another origin and site than the server.
        fn page(&self) -> String {
            format!(
                "https://alt.localhost:{}/app/page?x=1#frag",
                self.fixture.port
            )
        }

        /// A page on the server's own origin.
        fn own_page(&self) -> String {
            self.fixture.url("/app/page?x=1")
        }

        fn request(&self, document: &str, path: &str) -> FetchRequest {
            FetchRequest::new(document, &self.fixture.url(path))
        }

        fn send(&self, request: &FetchRequest) -> Result<FetchResponse, NetError> {
            fetch_in(&self.session, &[], request)
        }

        fn log(&self) -> Vec<String> {
            let text = String::from_utf8(self.fixture.fetch("/cors-log").unwrap().body).unwrap();
            text.lines().map(str::to_owned).collect()
        }

        fn reset(&self) {
            self.fixture.fetch("/cors-reset").unwrap();
        }
    }

    fn text(response: &FetchResponse) -> String {
        String::from_utf8(response.body.clone()).unwrap()
    }

    fn blocked(result: Result<FetchResponse, NetError>, detail: &str) {
        match result {
            Err(error) => {
                assert_eq!(error.kind, ErrorKind::Blocked, "{error}");
                assert!(error.detail.contains(detail), "{error}");
            }
            Ok(response) => panic!("expected {detail:?}, got HTTP {}", response.status),
        }
    }

    fn urlencode(text: &str) -> String {
        text.bytes()
            .map(|byte| match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                    (byte as char).to_string()
                }
                other => format!("%{other:02X}"),
            })
            .collect()
    }

    #[test]
    fn a_simple_cross_origin_get_needs_allow_origin_and_sends_origin_and_a_trimmed_referrer() {
        let Some(setup) = Setup::start() else { return };
        let page = setup.page();
        blocked(
            setup.send(&setup.request(&page, "/cors/plain")),
            "no Access-Control-Allow-Origin",
        );
        blocked(
            setup.send(&setup.request(&page, "/cors/plain?acao=https://other.test")),
            "expected",
        );

        let response = setup
            .send(&setup.request(&page, "/cors/plain?acao=origin"))
            .unwrap();
        assert_eq!(response.response_type, ResponseType::Cors);
        let body = text(&response);
        let origin = format!("https://alt.localhost:{}", setup.fixture.port);
        assert!(body.contains(&format!("origin={origin} ")), "{body}");
        // strict-origin-when-cross-origin: the origin, never the path, query or fragment.
        assert!(body.contains(&format!("referer={origin}/ ")), "{body}");

        let wildcard = setup
            .send(&setup.request(&page, "/cors/plain?acao=*"))
            .unwrap();
        assert_eq!(wildcard.status, 200);

        let mut none = setup.request(&page, "/cors/plain?acao=origin");
        none.referrer_policy = ReferrerPolicy::NoReferrer;
        assert!(text(&setup.send(&none).unwrap()).contains("referer= "));
        let mut full = setup.request(&page, "/cors/plain?acao=origin");
        full.referrer_policy = ReferrerPolicy::UnsafeUrl;
        let body = text(&setup.send(&full).unwrap());
        assert!(
            body.contains("/app/page?x=1 ") && !body.contains("#frag"),
            "{body}"
        );
    }

    #[test]
    fn only_safelisted_and_exposed_response_headers_are_readable_and_set_cookie_never() {
        let Some(setup) = Setup::start() else { return };
        let page = setup.page();
        let response = setup
            .send(&setup.request(&page, "/cors/h?acao=origin&expose=X-Open&setcookie=a%3D1"))
            .unwrap();
        assert_eq!(response.header("x-open"), Some("open"));
        assert_eq!(response.header("x-secret"), None);
        assert_eq!(response.header("set-cookie"), None);
        assert!(response.header("content-type").is_some());
        let star = setup
            .send(&setup.request(&page, "/cors/h?acao=origin&expose=*"))
            .unwrap();
        assert_eq!(star.header("x-secret"), Some("secret"));
        // Credentialed requests never get the wildcard.
        let mut credentialed = setup.request(&page, "/cors/h?acao=origin&acac=true&expose=*");
        credentialed.credentials = Credentials::Include;
        assert_eq!(setup.send(&credentialed).unwrap().header("x-secret"), None);
    }

    #[test]
    fn credentialed_requests_need_a_specific_origin_and_allow_credentials() {
        let Some(setup) = Setup::start() else { return };
        let page = setup.page();
        let mut request = setup.request(&page, "/cors/c?acao=*");
        request.credentials = Credentials::Include;
        blocked(setup.send(&request), "expected");
        let mut request = setup.request(&page, "/cors/c?acao=origin");
        request.credentials = Credentials::Include;
        blocked(setup.send(&request), "Access-Control-Allow-Credentials");
        let mut request = setup.request(&page, "/cors/c?acao=origin&acac=true");
        request.credentials = Credentials::Include;
        assert_eq!(setup.send(&request).unwrap().status, 200);
    }

    #[test]
    fn no_cookie_crosses_to_another_site_even_with_credentials_include() {
        let Some(setup) = Setup::start() else { return };
        // The server's own site has cookies (set by a top-level visit).
        cookie_echo(&setup.session, &setup.fixture.url("/cookie-set"), "");
        let page = setup.page();
        let mut request = setup.request(&page, "/cors/c?acao=origin&acac=true");
        request.credentials = Credentials::Include;
        let body = text(&setup.send(&request).unwrap());
        assert!(
            body.contains("cookie= "),
            "a cross-site request carried cookies: {body}"
        );
        // And what a cross-site response sets is not stored.
        let mut set = setup.request(&page, "/cors/c?acao=origin&acac=true&setcookie=leak%3D1");
        set.credentials = Credentials::Include;
        setup.send(&set).unwrap();
        let echoed = cookie_echo(&setup.session, &setup.fixture.url("/cookie-echo"), "");
        assert!(!echoed.contains("leak"), "{echoed}");
        // From a page on the server's own site the same request does carry them.
        let own = setup.own_page();
        let mut same_site = setup.request(&own, "/cors/c");
        same_site.credentials = Credentials::Include;
        let body = text(&setup.send(&same_site).unwrap());
        assert!(
            body.contains("plain=1") && body.contains("strict=2"),
            "{body}"
        );
        // `omit` sends none even there, and the default sends them to the same origin.
        let mut omit = setup.request(&own, "/cors/c");
        omit.credentials = Credentials::Omit;
        assert!(text(&setup.send(&omit).unwrap()).contains("cookie= "));
        assert!(text(&setup.send(&setup.request(&own, "/cors/c")).unwrap()).contains("plain=1"));
    }

    #[test]
    fn unsafe_methods_and_headers_trigger_a_preflight_that_is_checked_and_cached() {
        let Some(setup) = Setup::start() else { return };
        let page = setup.page();
        let put = |path: &str| {
            let mut request = setup.request(&page, path);
            request.method = "PUT".into();
            request.headers = vec![
                ("X-Custom".into(), "1".into()),
                ("Content-Type".into(), "application/json".into()),
                ("Cookie".into(), "evil=1".into()),
            ];
            request.body = b"{}".to_vec();
            request
        };
        setup.reset();
        let allowed = "acao=origin&acam=PUT&acah=x-custom,content-type&maxage=60";
        let response = setup.send(&put(&format!("/cors/p1?{allowed}"))).unwrap();
        let body = text(&response);
        assert!(
            body.contains("body={}") && body.contains("ct=application/json"),
            "{body}"
        );
        assert!(
            !body.contains("evil"),
            "a forbidden header was sent: {body}"
        );
        let log = setup.log();
        assert_eq!(log.len(), 2, "{log:?}");
        assert!(
            log[0].starts_with("OPTIONS /cors/p1") && log[0].contains("cookie= "),
            "{log:?}"
        );
        assert!(
            log[0].contains("acrm=PUT") && log[0].contains("acrh=content-type,x-custom"),
            "{log:?}"
        );
        assert!(log[1].starts_with("PUT /cors/p1"), "{log:?}");
        // The preflight is cached for max-age, so the second request skips it.
        setup.send(&put(&format!("/cors/p1?{allowed}"))).unwrap();
        assert_eq!(setup.log().len(), 3);
        assert_eq!(setup.session.preflight.len(), 1);

        // Failures: method, header, status, missing origin, wildcard with credentials.
        blocked(
            setup.send(&put(
                "/cors/p2?acao=origin&acam=POST&acah=x-custom,content-type",
            )),
            "method PUT",
        );
        blocked(
            setup.send(&put("/cors/p3?acao=origin&acam=PUT&acah=x-custom")),
            "content-type",
        );
        blocked(
            setup.send(&put("/cors/p4?acao=origin&acam=PUT&acah=*&pstatus=403")),
            "HTTP 403",
        );
        blocked(
            setup.send(&put("/cors/p5?acam=PUT&acah=*")),
            "no Access-Control-Allow-Origin",
        );
        let mut credentialed = put("/cors/p6?acao=origin&acac=true&acam=*&acah=*");
        credentialed.credentials = Credentials::Include;
        blocked(setup.send(&credentialed), "method PUT");
        // Wildcards do work without credentials.
        assert!(setup.send(&put("/cors/p7?acao=*&acam=*&acah=*")).is_ok());
        // A failed preflight means the actual request was never sent.
        assert!(setup
            .log()
            .iter()
            .all(|line| !line.starts_with("PUT /cors/p2")));
    }

    #[test]
    fn redirects_are_rechecked_per_hop_and_the_modes_apply() {
        let Some(setup) = Setup::start() else { return };
        let page = setup.page();
        let ok = format!(
            "/cors/a?acao=origin&redirect={}",
            urlencode(&setup.fixture.url("/cors/b?acao=origin"))
        );
        let followed = setup.send(&setup.request(&page, &ok)).unwrap();
        assert!(
            followed.redirected && followed.url.contains("/cors/b"),
            "{followed:?}"
        );
        // The second hop has no Access-Control-Allow-Origin: refused.
        let bad = format!(
            "/cors/a?acao=origin&redirect={}",
            urlencode(&setup.fixture.url("/cors/b"))
        );
        blocked(
            setup.send(&setup.request(&page, &bad)),
            "no Access-Control-Allow-Origin",
        );

        let mut manual = setup.request(&page, &ok);
        manual.redirect = Redirect::Manual;
        let opaque = setup.send(&manual).unwrap();
        assert_eq!(
            (opaque.response_type, opaque.status),
            (ResponseType::OpaqueRedirect, 0)
        );
        let mut error = setup.request(&page, &ok);
        error.redirect = Redirect::Error;
        assert_eq!(
            setup.send(&error).unwrap_err().kind,
            ErrorKind::RedirectBlocked
        );
        // A redirect that keeps pointing at itself ends after the hop limit.
        let own = setup.own_page();
        assert_eq!(
            setup.send(&setup.request(&own, "/loop")).unwrap_err().kind,
            ErrorKind::TooManyRedirects
        );

        // same-origin mode refuses a cross-origin URL; no-cors returns an opaque response.
        let mut same = setup.request(&page, "/cors/m?acao=origin");
        same.mode = Mode::SameOrigin;
        blocked(setup.send(&same), "same-origin mode");
        let mut no_cors = setup.request(&page, "/cors/m");
        no_cors.mode = Mode::NoCors;
        let response = setup.send(&no_cors).unwrap();
        assert_eq!(
            (response.response_type, response.status),
            (ResponseType::Opaque, 0)
        );
        assert!(response.body.is_empty() && response.headers.is_empty());
        no_cors.method = "PUT".into();
        blocked(setup.send(&no_cors), "no-cors mode");
    }

    #[test]
    fn same_origin_requests_are_plain_and_post_redirects_become_get() {
        let Some(setup) = Setup::start() else { return };
        let own = setup.own_page();
        // No CORS headers needed, no Origin header on a same-origin GET, the full referrer.
        let response = setup.send(&setup.request(&own, "/cors/s")).unwrap();
        assert_eq!(response.response_type, ResponseType::Basic);
        let body = text(&response);
        assert!(
            body.contains("origin= ") && body.contains("/app/page?x=1 "),
            "{body}"
        );
        assert_eq!(response.header("x-secret"), Some("secret"));
        assert_eq!(response.header("set-cookie"), None);

        // Cookies are kept for same-origin requests by default and not at all for `omit`.
        let mut omit = setup.request(&own, "/cors/s?setcookie=omitted%3D1");
        omit.credentials = Credentials::Omit;
        setup.send(&omit).unwrap();
        setup
            .send(&setup.request(&own, "/cors/s?setcookie=kept%3D1"))
            .unwrap();
        let echoed = text(&setup.send(&setup.request(&own, "/cors/s")).unwrap());
        assert!(
            echoed.contains("kept=1") && !echoed.contains("omitted"),
            "{echoed}"
        );

        // A 302 after POST is retried as GET without the body; a 307 keeps both.
        let landing = urlencode("/cors/landing");
        let mut post = setup.request(&own, &format!("/cors/post?redirect={landing}"));
        post.method = "POST".into();
        post.headers = vec![("Content-Type".into(), "text/plain".into())];
        post.body = b"payload".to_vec();
        let followed = text(&setup.send(&post).unwrap());
        assert!(
            followed.starts_with("GET ") && followed.ends_with("body="),
            "{followed}"
        );
        post.url = setup
            .fixture
            .url(&format!("/cors/post?redirect={landing}&rstatus=307"));
        let kept = text(&setup.send(&post).unwrap());
        assert!(
            kept.starts_with("POST ") && kept.ends_with("body=payload"),
            "{kept}"
        );

        // Bad requests never reach the network.
        let mut trace = setup.request(&own, "/cors/s");
        trace.method = "TRACE".into();
        blocked(setup.send(&trace), "forbidden request method");
        let mut body = setup.request(&own, "/cors/s");
        body.body = b"x".to_vec();
        blocked(setup.send(&body), "cannot have a body");
        let mut header = setup.request(&own, "/cors/s");
        header.headers = vec![("X-A".into(), "1\r\nSet-Cookie: a=b".into())];
        blocked(setup.send(&header), "invalid request header");
        let insecure = FetchRequest::new(&own, "http://localhost/");
        assert_eq!(
            setup.send(&insecure).unwrap_err().kind,
            ErrorKind::InsecureScheme
        );
    }

    #[test]
    fn crossorigin_scripts_are_fetched_with_a_cors_check_and_javascript_type() {
        use crate::fetch::{script_request, script_result};
        let Some(setup) = Setup::start() else { return };
        let page = setup.page();
        let load = |path: &str, credentials: bool| {
            let url = setup.fixture.url(path);
            script_result(fetch_in(
                &setup.session,
                &[],
                &script_request(&page, &url, credentials),
            )?)
        };
        // Without Access-Control-Allow-Origin the bytes (and so their digest) stay hidden.
        blocked_error(
            load("/cors/s.js?js=1", false),
            "no Access-Control-Allow-Origin",
        );
        let (url, source) = load("/cors/s.js?js=1&acao=origin", false).unwrap();
        assert!(url.ends_with("/cors/s.js?js=1&acao=origin") && source == "// cors script\n");
        assert!(load("/cors/s.js?js=1&acao=*", false).is_ok());
        // use-credentials needs the credentialed form of the answer.
        blocked_error(load("/cors/s.js?js=1&acao=*", true), "expected");
        assert!(load("/cors/s.js?js=1&acao=origin&acac=true", true).is_ok());
        blocked_error(
            load("/cors/s.js?js=1&acao=origin&ctype=text/plain", false),
            "JavaScript Content-Type",
        );
    }

    fn blocked_error(result: Result<(String, String), NetError>, detail: &str) {
        let error = result.expect_err("expected the load to be refused");
        assert_eq!(error.kind, ErrorKind::Blocked, "{error}");
        assert!(error.detail.contains(detail), "{error}");
    }
}
