//! Integration tests: the native manager against a local HTTPS fixture
//! (tests/support/download_fixture.py).

use super::*;
use std::ffi::c_void;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
    log: PathBuf,
}

impl Fixture {
    fn start() -> Self {
        let script =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/download_fixture.py");
        let mut process = FixtureProcess(
            Command::new("python3")
                .arg(script)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("start the downloads fixture with Python 3"),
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
                .expect("fixture did not print its directory")
                .expect("read fixture directory"),
        );
        Self {
            _process: process,
            port,
            ca_pem: directory.join("ca.pem"),
            ca_der: std::fs::read(directory.join("ca.der")).expect("read fixture root"),
            log: directory.join("requests.log"),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("https://localhost:{}{path}", self.port)
    }

    /// Fetches a fixture URL with system curl, trusting only the fixture root.
    fn curl(&self, path: &str) {
        let status = Command::new("/usr/bin/curl")
            .args(["--disable", "--silent", "--fail", "--noproxy", "*", "--cacert"])
            .arg(&self.ca_pem)
            .arg(self.url(path))
            .stdout(Stdio::null())
            .status()
            .expect("run curl");
        assert!(status.success(), "curl {path} failed");
    }

    /// Request lines the fixture saw, e.g. "/file/100 range=bytes=10- if-range=\"x\"".
    fn requests(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "gust-dl-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// Names of the files currently in the directory, sorted.
    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .expect("read temp dir")
            .map(|entry| entry.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The fixture's deterministic content for `/file/<size>` (version 0).
fn expected(size: usize) -> Vec<u8> {
    expected_version(size, 0)
}

fn expected_version(size: usize, version: usize) -> Vec<u8> {
    (0..size)
        .map(|i| ((i * 131 + 17 + 7 * version) & 0xFF) as u8)
        .collect()
}

fn percent(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn manager_for(fixture: &Fixture, directory: &TempDir) -> Manager {
    let manager = Manager::new(directory.path(), None, 4, 1 << 30);
    manager.set_fixture_root(&fixture.ca_der);
    manager
}

fn wait_for_state(manager: &Manager, id: &str, wanted: State) -> Info {
    let mut last = None;
    wait_until(&format!("{wanted:?}"), || {
        let info = manager.info(id).expect("download exists");
        let done = info.state == wanted;
        last = Some(info);
        done
    });
    last.expect("info")
}

fn quarantine_attribute(path: &str) -> Option<String> {
    let output = Command::new("/usr/bin/xattr")
        .args(["-p", "com.apple.quarantine", path])
        .output()
        .expect("run xattr");
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

#[test]
fn downloads_to_disk_with_atomic_rename_and_quarantine() {
    let fixture = Fixture::start();
    let directory = TempDir::new("basic");
    let manager = manager_for(&fixture, &directory);
    let size = 300_000;
    let id = manager
        .start(
            &fixture.url(&format!(
                "/file/{size}?cd={}",
                percent("attachment; filename=\"report.bin\"")
            )),
            None,
        )
        .expect("start");

    let info = wait_for_state(&manager, &id, State::Completed);
    assert_eq!(info.filename, "report.bin");
    assert_eq!(info.received, size as i64);
    assert_eq!(info.total, size as i64);
    assert_eq!(info.mime_type, "application/octet-stream");
    assert!(!info.dangerous);
    assert!(info.error.is_empty());
    assert_eq!(std::fs::read(&info.path).expect("read download"), expected(size));
    assert_eq!(info.path, directory.join("report.bin").to_string_lossy());

    // The .download file was renamed away, not copied.
    assert_eq!(directory.files(), ["report.bin"]);

    assert!(info.quarantined);
    let attribute = quarantine_attribute(&info.path).expect("com.apple.quarantine is set");
    // flags;hex timestamp;agent name (the system fills in the running app);uuid
    assert_eq!(attribute.split(';').count(), 4, "attribute {attribute:?}");
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(&info.path).expect("metadata").permissions(),
    );
    assert_eq!(mode & 0o777, 0o644);
}

#[test]
fn streams_into_a_partial_file_before_the_final_name_appears() {
    let fixture = Fixture::start();
    let directory = TempDir::new("stream");
    let manager = manager_for(&fixture, &directory);
    let size = 1_000_000;
    let id = manager
        .start(
            &fixture.url(&format!("/file/{size}?chunk=50000&delay=40&cd={}", percent("attachment; filename=\"big.bin\""))),
            None,
        )
        .expect("start");

    let partial = directory.join("big.bin.download");
    let mut saw_partial = false;
    wait_until("completion", || {
        let info = manager.info(&id).expect("info");
        if info.state == State::Downloading {
            if let Ok(metadata) = std::fs::metadata(&partial) {
                // Bytes land on disk as they arrive, and the final name does not exist yet.
                saw_partial |= metadata.len() > 0 && (metadata.len() as usize) < size;
                assert!(!directory.join("big.bin").exists());
            }
        }
        info.state == State::Completed
    });
    assert!(saw_partial, "never observed a growing .download file");
    assert!(!partial.exists());
    assert_eq!(std::fs::read(directory.join("big.bin")).expect("read"), expected(size));
}

#[test]
fn never_overwrites_and_numbers_duplicates() {
    let fixture = Fixture::start();
    let directory = TempDir::new("unique");
    std::fs::write(directory.join("existing.txt"), b"keep me").expect("seed file");
    // A stale partial from another program also blocks its name.
    std::fs::write(directory.join("blocked.bin.download"), b"stale").expect("seed partial");
    let manager = manager_for(&fixture, &directory);

    let url = |name: &str| {
        fixture.url(&format!("/file/1000?cd={}", percent(&format!("attachment; filename=\"{name}\""))))
    };
    let first = manager.start(&url("existing.txt"), None).expect("first");
    let second = manager.start(&url("existing.txt"), None).expect("second");
    let blocked = manager.start(&url("blocked.bin"), None).expect("blocked");
    let tarball = manager.start(&url("data.tar.gz"), None).expect("tarball");
    let tarball_again = manager.start(&url("data.tar.gz"), None).expect("tarball again");

    let mut names = Vec::new();
    for id in [&first, &second, &blocked, &tarball, &tarball_again] {
        names.push(wait_for_state(&manager, id, State::Completed).filename);
    }
    names.sort();
    assert_eq!(
        names,
        [
            "blocked (1).bin",
            "data (1).tar.gz",
            "data.tar.gz",
            "existing (1).txt",
            "existing (2).txt"
        ]
    );
    assert_eq!(std::fs::read(directory.join("existing.txt")).expect("read"), b"keep me");
    assert_eq!(std::fs::read(directory.join("blocked.bin.download")).expect("read"), b"stale");
}

#[test]
fn hostile_names_stay_inside_the_download_folder() {
    let fixture = Fixture::start();
    let parent = TempDir::new("hostile");
    let directory = parent.join("inner");
    std::fs::create_dir(&directory).expect("inner dir");
    let manager = Manager::new(&directory, None, 4, 1 << 30);
    manager.set_fixture_root(&fixture.ca_der);

    let start = |disposition: &str, suggested: Option<&str>| {
        let url = fixture.url(&format!("/file/100?cd={}", percent(disposition)));
        manager.start(&url, suggested).expect("start")
    };
    let a = start("attachment; filename=\"../../escape.txt\"", None);
    let b = start("attachment; filename=\"..\\\\..\\\\winescape.txt\"", None);
    let c = start("attachment; filename=\"/etc/passwd\"", None);
    let d = start("attachment; filename=\"..\"", None);
    let e = start("attachment", Some("../suggested.txt"));
    // Unicode right-to-left override, as in "invoice<RLO>fdp.exe".
    let f = start("attachment; filename*=UTF-8''invoice%E2%80%AEfdp.exe", None);

    let mut names = Vec::new();
    for id in [&a, &b, &c, &d, &e, &f] {
        let info = wait_for_state(&manager, id, State::Completed);
        assert!(info.path.starts_with(&format!("{}/", directory.to_string_lossy())));
        names.push(info.filename);
    }
    names.sort();
    assert_eq!(
        names,
        ["download", "escape.txt", "invoicefdp.exe", "passwd", "suggested.txt", "winescape.txt"]
    );
    // Nothing escaped into the parent.
    assert_eq!(parent.files(), ["inner"]);
}

#[test]
fn names_come_from_rfc5987_suggestions_and_the_url_in_that_order() {
    let fixture = Fixture::start();
    let directory = TempDir::new("names");
    let manager = manager_for(&fixture, &directory);

    let rfc = manager
        .start(
            &fixture.url(&format!(
                "/file/10?cd={}",
                percent("attachment; filename=\"fallback.txt\"; filename*=UTF-8''%E2%82%AC%20rates.txt")
            )),
            Some("suggested.txt"),
        )
        .expect("rfc5987");
    let suggested = manager.start(&fixture.url("/file/10"), Some("suggested.txt")).expect("suggested");
    let from_url = manager.start(&fixture.url("/file/10"), None).expect("url");
    let from_encoded_url = manager
        .start(&fixture.url("/file/10?x=1#frag"), None)
        .expect("url with query");

    assert_eq!(wait_for_state(&manager, &rfc, State::Completed).filename, "\u{20ac} rates.txt");
    assert_eq!(wait_for_state(&manager, &suggested, State::Completed).filename, "suggested.txt");
    let a = wait_for_state(&manager, &from_url, State::Completed).filename;
    let b = wait_for_state(&manager, &from_encoded_url, State::Completed).filename;
    let mut both = [a, b];
    both.sort();
    assert_eq!(both, ["10", "10 (1)"]);
}

#[test]
fn flags_dangerous_downloads_but_still_saves_and_quarantines_them() {
    let fixture = Fixture::start();
    let directory = TempDir::new("danger");
    let manager = manager_for(&fixture, &directory);
    let exe = manager
        .start(&fixture.url(&format!("/file/50?cd={}", percent("attachment; filename=\"setup.exe\""))), None)
        .expect("exe");
    let by_type = manager
        .start(&fixture.url("/file/50?type=application%2Fx-sh&cd=attachment"), Some("script"))
        .expect("typed");
    let safe = manager
        .start(&fixture.url(&format!("/file/50?cd={}", percent("attachment; filename=\"photo.png\""))), None)
        .expect("safe");

    let exe = wait_for_state(&manager, &exe, State::Completed);
    assert!(exe.dangerous && exe.quarantined);
    assert!(quarantine_attribute(&exe.path).is_some());
    assert!(wait_for_state(&manager, &by_type, State::Completed).dangerous);
    assert!(!wait_for_state(&manager, &safe, State::Completed).dangerous);
}

#[test]
fn accepts_only_https_urls_and_never_follows_a_downgrade() {
    let fixture = Fixture::start();
    let directory = TempDir::new("https");
    let manager = manager_for(&fixture, &directory);

    for url in [
        "",
        "not a url",
        "http://localhost/file",
        "ftp://localhost/file",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "https://user:secret@localhost/file",
        "https:///nohost",
        "//localhost/file",
        "https://localhost/a b",
    ] {
        let error = manager.start(url, None).expect_err(url);
        assert!(!error.is_empty(), "{url} gave an empty error");
    }
    assert_eq!(manager.list_json(), "[]");

    let downgrade = manager
        .start(&fixture.url(&format!("/redirect?to={}", percent("http://127.0.0.1:1/file"))), None)
        .expect("start");
    let info = wait_for_state(&manager, &downgrade, State::Failed);
    assert!(info.error.contains("HTTPS"), "error {:?}", info.error);
    assert!(directory.files().is_empty());

    // A redirect that stays on HTTPS is followed and names the file from its final URL.
    let same = manager
        .start(&fixture.url(&format!("/redirect?to={}", percent(&fixture.url("/file/20?cd=attachment%3B%20filename%3Dmoved.bin")))), None)
        .expect("start");
    assert_eq!(wait_for_state(&manager, &same, State::Completed).filename, "moved.bin");
}

#[test]
fn reports_http_errors_without_leaving_files() {
    let fixture = Fixture::start();
    let directory = TempDir::new("errors");
    let manager = manager_for(&fixture, &directory);
    for code in [404, 500, 403] {
        let id = manager.start(&fixture.url(&format!("/status/{code}")), None).expect("start");
        let info = wait_for_state(&manager, &id, State::Failed);
        assert!(info.error.contains(&code.to_string()), "error {:?}", info.error);
        assert!(info.filename.is_empty());
    }
    assert!(directory.files().is_empty());

    // An untrusted certificate (no fixture root) must fail, not download.
    let strict = Manager::new(directory.path(), None, 4, 1 << 30);
    let id = strict.start(&fixture.url("/file/10"), None).expect("start");
    let info = wait_for_state(&strict, &id, State::Failed);
    assert!(!info.error.is_empty());
    assert!(directory.files().is_empty());
}

#[test]
fn detects_a_truncated_body_and_keeps_the_partial_file() {
    let fixture = Fixture::start();
    let directory = TempDir::new("truncated");
    let manager = manager_for(&fixture, &directory);
    let id = manager
        .start(&fixture.url("/file/200000?break=70000&cd=attachment%3B%20filename%3Dcut.bin"), None)
        .expect("start");
    let info = wait_for_state(&manager, &id, State::Failed);
    assert!(!info.error.is_empty());
    // The truncated file never gets its final name.
    assert!(!directory.join("cut.bin").exists());
    assert_eq!(directory.files(), ["cut.bin.download"]);
    assert!(info.resumable, "a strong ETag makes the partial file resumable");
}

#[test]
fn reports_speed_and_eta_while_downloading() {
    let fixture = Fixture::start();
    let directory = TempDir::new("speed");
    let manager = manager_for(&fixture, &directory);
    let size = 2_000_000;
    let id = manager
        .start(&fixture.url(&format!("/file/{size}?chunk=50000&delay=50")), None)
        .expect("start");

    let mut best_speed = 0.0f64;
    let mut eta = None;
    wait_until("completion", || {
        let info = manager.info(&id).expect("info");
        if info.state == State::Downloading && info.total == size as i64 {
            best_speed = best_speed.max(info.bytes_per_second);
            if info.bytes_per_second > 0.0 && info.eta_seconds >= 0.0 {
                eta = Some((info.bytes_per_second, info.eta_seconds, size as i64 - info.received));
            }
        }
        info.state == State::Completed
    });
    // About 50 KB per 50 ms is roughly 1 MB/s; allow a wide band for a busy machine.
    assert!(best_speed > 100_000.0 && best_speed < 20_000_000.0, "speed {best_speed}");
    let (speed, eta, remaining) = eta.expect("saw an ETA");
    assert!(eta > 0.0 && eta < 60.0, "eta {eta}");
    assert!((eta - remaining as f64 / speed).abs() < 1.5, "eta {eta} remaining {remaining} speed {speed}");
    let done = manager.info(&id).expect("info");
    assert_eq!(done.bytes_per_second, 0.0);
    assert_eq!(done.eta_seconds, -1.0);
}

static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

extern "C" fn collect_event(json: *const std::ffi::c_char, context: *mut c_void) {
    // SAFETY: the native side passes a valid NUL terminated string for this call.
    let text = unsafe { CStr::from_ptr(json) }.to_string_lossy().into_owned();
    // SAFETY: `context` is the Arc raw pointer leaked by the test, valid for the whole test.
    let sink = unsafe { &*(context as *const Mutex<Vec<String>>) };
    sink.lock().expect("events").push(text);
}

#[test]
fn delivers_progress_and_state_events_as_json() {
    let fixture = Fixture::start();
    let directory = TempDir::new("events");
    let manager = manager_for(&fixture, &directory);
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    let context = Arc::as_ptr(&sink) as *mut c_void;
    // SAFETY: `sink` outlives the manager's callbacks because the callback is cleared below.
    unsafe { manager.set_event_callback(Some(collect_event), context) };

    let id = manager
        .start(&fixture.url("/file/600000?chunk=50000&delay=30&cd=attachment%3B%20filename%3Devents.bin"), None)
        .expect("start");
    wait_for_state(&manager, &id, State::Completed);
    wait_until("final event", || {
        sink.lock().expect("events").iter().any(|event| event.contains("\"state\":\"completed\""))
    });
    // SAFETY: clearing the callback makes the context unused.
    unsafe { manager.set_event_callback(None, std::ptr::null_mut()) };

    let events = sink.lock().expect("events").clone();
    assert!(events.iter().any(|event| event.contains("\"event\":\"added\"")));
    assert!(events.iter().any(|event| event.contains("\"event\":\"progress\"")));
    assert!(events.iter().any(|event| event.contains("\"state\":\"downloading\"")));
    let last = events.last().expect("last event");
    assert!(last.contains("\"state\":\"completed\""), "last event {last}");
    assert!(last.contains("\"filename\":\"events.bin\""), "last event {last}");
    assert!(last.contains(&format!("\"id\":\"{id}\"")));

    // The JSON list agrees with the last event.
    let list = manager.list_json();
    assert!(list.starts_with('[') && list.contains("\"filename\":\"events.bin\""), "{list}");
}
