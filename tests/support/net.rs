use super::{
    fetch, fetch_script, fetch_script_with_fixture_root, fetch_with_fixture_root, Response,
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

    fn fetch(&self, path: &str) -> Result<Response, String> {
        fetch_with_fixture_root(&self.url(path), &self.ca_der)
    }
}

fn expect_error(result: Result<Response, String>, detail: &str) {
    match result {
        Err(error) => assert!(
            error.contains(detail),
            "expected error including {detail:?}, got {error:?}"
        ),
        Ok(response) => panic!(
            "expected error including {detail:?}, got HTTP {}",
            response.status
        ),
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
        expect_error(fetch(url), "absolute HTTPS URL");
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
        "https://127.0.0.1:9977/script.js",
        "https://localhost:9988/script.js",
        "https://localhost/script.js",
        "javascript:print(0)",
        "//127.0.0.1:9977/script.js",
    ] {
        let error = fetch_script(document, src).expect_err("off-origin or invalid script URL");
        assert!(error.contains("script URL must share"), "{src}: {error}");
    }

    for document in ["", "http://localhost/", "https://user@localhost/"] {
        let error = fetch_script(document, "/script.js").expect_err("invalid document URL");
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

    for (src, detail) in [
        ("/script-other-port", "script redirect must stay"),
        ("/outside", "script redirect must stay"),
        ("/downgrade", "redirect does not point"),
        ("missing.js", "script returned HTTP 404"),
        ("plain.js", "JavaScript Content-Type"),
        ("no-mime.js", "JavaScript Content-Type"),
        ("combined-mime.js", "JavaScript Content-Type"),
        ("bad-utf8.js", "valid UTF-8"),
        ("oversized.js", "256 KiB"),
        ("large-compressed.js", "256 KiB"),
    ] {
        let error = script(src).expect_err("script must be rejected");
        assert!(
            error.contains(detail),
            "{src}: expected {detail:?}, got {error:?}"
        );
    }
}

/// Live-network measurement of the shared session's memory cache and connection reuse.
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
