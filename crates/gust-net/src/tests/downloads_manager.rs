//! Integration tests: the native manager against a local HTTPS fixture
//! (tests/support/download_fixture.py at the repository root).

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
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/support/download_fixture.py");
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
            .args([
                "--disable",
                "--silent",
                "--fail",
                "--noproxy",
                "*",
                "--cacert",
            ])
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
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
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
    assert_eq!(
        std::fs::read(&info.path).expect("read download"),
        expected(size)
    );
    assert_eq!(info.path, directory.join("report.bin").to_string_lossy());

    // The .download file was renamed away, not copied.
    assert_eq!(directory.files(), ["report.bin"]);

    assert!(info.quarantined);
    let attribute = quarantine_attribute(&info.path).expect("com.apple.quarantine is set");
    // flags;hex timestamp;agent name (the system fills in the running app);uuid
    assert_eq!(attribute.split(';').count(), 4, "attribute {attribute:?}");
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(&info.path)
            .expect("metadata")
            .permissions(),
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
            &fixture.url(&format!(
                "/file/{size}?chunk=50000&delay=40&cd={}",
                percent("attachment; filename=\"big.bin\"")
            )),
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
    assert_eq!(
        std::fs::read(directory.join("big.bin")).expect("read"),
        expected(size)
    );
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
        fixture.url(&format!(
            "/file/1000?cd={}",
            percent(&format!("attachment; filename=\"{name}\""))
        ))
    };
    let first = manager.start(&url("existing.txt"), None).expect("first");
    let second = manager.start(&url("existing.txt"), None).expect("second");
    let blocked = manager.start(&url("blocked.bin"), None).expect("blocked");
    let tarball = manager.start(&url("data.tar.gz"), None).expect("tarball");
    let tarball_again = manager
        .start(&url("data.tar.gz"), None)
        .expect("tarball again");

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
    assert_eq!(
        std::fs::read(directory.join("existing.txt")).expect("read"),
        b"keep me"
    );
    assert_eq!(
        std::fs::read(directory.join("blocked.bin.download")).expect("read"),
        b"stale"
    );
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
        assert!(info
            .path
            .starts_with(&format!("{}/", directory.to_string_lossy())));
        names.push(info.filename);
    }
    names.sort();
    assert_eq!(
        names,
        [
            "download",
            "escape.txt",
            "invoicefdp.exe",
            "passwd",
            "suggested.txt",
            "winescape.txt"
        ]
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
                percent(
                    "attachment; filename=\"fallback.txt\"; filename*=UTF-8''%E2%82%AC%20rates.txt"
                )
            )),
            Some("suggested.txt"),
        )
        .expect("rfc5987");
    let suggested = manager
        .start(&fixture.url("/file/10"), Some("suggested.txt"))
        .expect("suggested");
    let from_url = manager.start(&fixture.url("/file/10"), None).expect("url");
    let from_encoded_url = manager
        .start(&fixture.url("/file/10?x=1#frag"), None)
        .expect("url with query");

    assert_eq!(
        wait_for_state(&manager, &rfc, State::Completed).filename,
        "\u{20ac} rates.txt"
    );
    assert_eq!(
        wait_for_state(&manager, &suggested, State::Completed).filename,
        "suggested.txt"
    );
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
        .start(
            &fixture.url(&format!(
                "/file/50?cd={}",
                percent("attachment; filename=\"setup.exe\"")
            )),
            None,
        )
        .expect("exe");
    let by_type = manager
        .start(
            &fixture.url("/file/50?type=application%2Fx-sh&cd=attachment"),
            Some("script"),
        )
        .expect("typed");
    let safe = manager
        .start(
            &fixture.url(&format!(
                "/file/50?cd={}",
                percent("attachment; filename=\"photo.png\"")
            )),
            None,
        )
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
        .start(
            &fixture.url(&format!(
                "/redirect?to={}",
                percent("http://127.0.0.1:1/file")
            )),
            None,
        )
        .expect("start");
    let info = wait_for_state(&manager, &downgrade, State::Failed);
    assert!(info.error.contains("HTTPS"), "error {:?}", info.error);
    assert!(directory.files().is_empty());

    // A redirect that stays on HTTPS is followed and names the file from its final URL.
    let same = manager
        .start(
            &fixture.url(&format!(
                "/redirect?to={}",
                percent(&fixture.url("/file/20?cd=attachment%3B%20filename%3Dmoved.bin"))
            )),
            None,
        )
        .expect("start");
    assert_eq!(
        wait_for_state(&manager, &same, State::Completed).filename,
        "moved.bin"
    );
}

#[test]
fn reports_http_errors_without_leaving_files() {
    let fixture = Fixture::start();
    let directory = TempDir::new("errors");
    let manager = manager_for(&fixture, &directory);
    for code in [404, 500, 403] {
        let id = manager
            .start(&fixture.url(&format!("/status/{code}")), None)
            .expect("start");
        let info = wait_for_state(&manager, &id, State::Failed);
        assert!(
            info.error.contains(&code.to_string()),
            "error {:?}",
            info.error
        );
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
        .start(
            &fixture.url("/file/200000?break=70000&cd=attachment%3B%20filename%3Dcut.bin"),
            None,
        )
        .expect("start");
    let info = wait_for_state(&manager, &id, State::Failed);
    assert!(!info.error.is_empty());
    // The truncated file never gets its final name.
    assert!(!directory.join("cut.bin").exists());
    assert_eq!(directory.files(), ["cut.bin.download"]);
    assert!(
        info.resumable,
        "a strong ETag makes the partial file resumable"
    );
}

#[test]
fn reports_speed_and_eta_while_downloading() {
    let fixture = Fixture::start();
    let directory = TempDir::new("speed");
    let manager = manager_for(&fixture, &directory);
    let size = 2_000_000;
    let id = manager
        .start(
            &fixture.url(&format!("/file/{size}?chunk=50000&delay=50")),
            None,
        )
        .expect("start");

    let mut best_speed = 0.0f64;
    let mut eta = None;
    wait_until("completion", || {
        let info = manager.info(&id).expect("info");
        if info.state == State::Downloading && info.total == size as i64 {
            best_speed = best_speed.max(info.bytes_per_second);
            if info.bytes_per_second > 0.0 && info.eta_seconds >= 0.0 {
                eta = Some((
                    info.bytes_per_second,
                    info.eta_seconds,
                    size as i64 - info.received,
                ));
            }
        }
        info.state == State::Completed
    });
    // About 50 KB per 50 ms is roughly 1 MB/s; allow a wide band for a busy machine.
    assert!(
        best_speed > 100_000.0 && best_speed < 20_000_000.0,
        "speed {best_speed}"
    );
    let (speed, eta, remaining) = eta.expect("saw an ETA");
    assert!((0.0..60.0).contains(&eta), "eta {eta}");
    assert!(
        (eta - remaining as f64 / speed).abs() < 1.5,
        "eta {eta} remaining {remaining} speed {speed}"
    );
    let done = manager.info(&id).expect("info");
    assert_eq!(done.bytes_per_second, 0.0);
    assert_eq!(done.eta_seconds, -1.0);
}

static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

extern "C" fn collect_event(json: *const std::ffi::c_char, context: *mut c_void) {
    // SAFETY: the native side passes a valid NUL terminated string for this call.
    let text = unsafe { CStr::from_ptr(json) }
        .to_string_lossy()
        .into_owned();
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
        .start(
            &fixture
                .url("/file/1200000?chunk=50000&delay=30&cd=attachment%3B%20filename%3Devents.bin"),
            None,
        )
        .expect("start");
    wait_for_state(&manager, &id, State::Completed);
    wait_until("final event", || {
        sink.lock()
            .expect("events")
            .iter()
            .any(|event| event.contains("\"state\":\"completed\""))
    });
    // SAFETY: clearing the callback makes the context unused.
    unsafe { manager.set_event_callback(None, std::ptr::null_mut()) };

    let events = sink.lock().expect("events").clone();
    assert!(events
        .iter()
        .any(|event| event.contains("\"event\":\"added\"")));
    assert!(events
        .iter()
        .any(|event| event.contains("\"event\":\"progress\"")));
    assert!(events
        .iter()
        .any(|event| event.contains("\"state\":\"downloading\"")));
    let last = events.last().expect("last event");
    assert!(
        last.contains("\"state\":\"completed\""),
        "last event {last}"
    );
    assert!(
        last.contains("\"filename\":\"events.bin\""),
        "last event {last}"
    );
    assert!(last.contains(&format!("\"id\":\"{id}\"")));

    // The JSON list agrees with the last event.
    let list = manager.list_json();
    assert!(
        list.starts_with('[') && list.contains("\"filename\":\"events.bin\""),
        "{list}"
    );
}

fn partial_size(path: &Path) -> u64 {
    std::fs::metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

/// Waits until at least `bytes` have been received while the download is running.
fn wait_for_bytes(manager: &Manager, id: &str, bytes: i64) {
    wait_until(&format!("{bytes} bytes"), || {
        let info = manager.info(id).expect("info");
        assert_ne!(info.state, State::Failed, "failed: {}", info.error);
        info.received >= bytes
    });
}

#[test]
fn pause_keeps_the_partial_file_and_resume_continues_with_a_range_request() {
    let fixture = Fixture::start();
    let directory = TempDir::new("pause");
    let manager = manager_for(&fixture, &directory);
    let size = 2_000_000;
    let path =
        format!("/file/{size}?chunk=50000&delay=40&lm=1&cd=attachment%3B%20filename%3Dpause.bin");
    let id = manager.start(&fixture.url(&path), None).expect("start");

    wait_for_bytes(&manager, &id, 300_000);
    assert!(manager.pause(&id));
    let paused = manager.info(&id).expect("info");
    assert_eq!(paused.state, State::Paused);
    assert!(paused.resumable);
    // The file on disk holds exactly the bytes counted, and nothing more arrives.
    let partial = directory.join("pause.bin.download");
    assert_eq!(partial_size(&partial), paused.received as u64);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(partial_size(&partial), paused.received as u64);
    assert_eq!(manager.info(&id).expect("info").state, State::Paused);
    assert!(!manager.pause(&id), "pausing twice is refused");

    assert!(manager.resume(&id));
    let done = wait_for_state(&manager, &id, State::Completed);
    assert_eq!(done.received, size as i64);
    assert_eq!(
        std::fs::read(directory.join("pause.bin")).expect("read"),
        expected(size)
    );
    assert_eq!(directory.files(), ["pause.bin"]);
    assert!(done.quarantined);

    // The second request asked for the rest, guarded by the strong validator.
    let requests = fixture.requests();
    let resumed = requests
        .iter()
        .find(|line| line.contains(&format!("range=bytes={}-", paused.received)))
        .unwrap_or_else(|| panic!("no Range request for {} in {requests:?}", paused.received));
    assert!(
        resumed.contains(&format!("if-range=\"fixture-{size}-0\"")),
        "{resumed}"
    );
}

#[test]
fn retry_resumes_a_dropped_connection_from_where_it_stopped() {
    let fixture = Fixture::start();
    let directory = TempDir::new("retry");
    let manager = manager_for(&fixture, &directory);
    let size = 300_000;
    let id = manager
        .start(
            &fixture.url(&format!(
                "/file/{size}?break=120000&cd=attachment%3B%20filename%3Dretry.bin"
            )),
            None,
        )
        .expect("start");
    let failed = wait_for_state(&manager, &id, State::Failed);
    // The reset can discard bytes still in flight, so only bound what arrived.
    assert!(
        failed.received > 0 && failed.received <= 120_000,
        "received {}",
        failed.received
    );
    assert_eq!(
        partial_size(&directory.join("retry.bin.download")),
        failed.received as u64
    );
    assert!(failed.resumable);
    assert!(directory.join("retry.bin.download").exists());

    assert!(manager.retry(&id));
    let done = wait_for_state(&manager, &id, State::Completed);
    assert_eq!(done.filename, "retry.bin");
    assert_eq!(
        std::fs::read(directory.join("retry.bin")).expect("read"),
        expected(size)
    );
    assert!(fixture
        .requests()
        .iter()
        .any(|line| line.contains(&format!("range=bytes={}-", failed.received))));
    assert!(done.error.is_empty());
}

#[test]
fn resume_starts_over_when_the_server_ignores_range() {
    let fixture = Fixture::start();
    let directory = TempDir::new("noranges");
    let manager = manager_for(&fixture, &directory);
    let size = 1_500_000;
    let id = manager
        .start(
            &fixture.url(&format!(
                "/file/{size}?ranges=0&chunk=50000&delay=30&cd=attachment%3B%20filename%3Dfull.bin"
            )),
            None,
        )
        .expect("start");
    wait_for_bytes(&manager, &id, 200_000);
    assert!(manager.pause(&id));
    assert!(manager.resume(&id));
    let done = wait_for_state(&manager, &id, State::Completed);
    // Restarted from byte zero: no duplicated or missing bytes.
    assert_eq!(done.received, size as i64);
    assert_eq!(
        std::fs::read(directory.join("full.bin")).expect("read"),
        expected(size)
    );
}

#[test]
fn resume_downloads_the_new_content_when_the_file_changed() {
    let fixture = Fixture::start();
    let directory = TempDir::new("changed");
    let manager = manager_for(&fixture, &directory);
    let size = 1_500_000;
    let id = manager
        .start(&fixture.url(&format!("/file/{size}?versioned=1&chunk=50000&delay=30&cd=attachment%3B%20filename%3Dchanged.bin")), None)
        .expect("start");
    wait_for_bytes(&manager, &id, 200_000);
    assert!(manager.pause(&id));
    fixture.curl("/__bump");
    assert!(manager.resume(&id));
    let done = wait_for_state(&manager, &id, State::Completed);
    assert_eq!(done.received, size as i64);
    // If-Range no longer matched, so the server sent version 1 from the start.
    assert_eq!(
        std::fs::read(directory.join("changed.bin")).expect("read"),
        expected_version(size, 1)
    );
}

#[test]
fn resume_without_a_validator_restarts_instead_of_guessing() {
    let fixture = Fixture::start();
    let directory = TempDir::new("novalidator");
    let manager = manager_for(&fixture, &directory);
    let size = 1_500_000;
    let id = manager
        .start(
            &fixture.url(&format!(
                "/file/{size}?etag=0&chunk=50000&delay=30&cd=attachment%3B%20filename%3Dplain.bin"
            )),
            None,
        )
        .expect("start");
    wait_for_bytes(&manager, &id, 200_000);
    assert!(manager.pause(&id));
    assert!(!manager.info(&id).expect("info").resumable);
    assert!(manager.resume(&id));
    wait_for_state(&manager, &id, State::Completed);
    assert_eq!(
        std::fs::read(directory.join("plain.bin")).expect("read"),
        expected(size)
    );
    assert!(
        fixture
            .requests()
            .iter()
            .all(|line| line.contains("range=-")),
        "a Range header was sent without a validator: {:?}",
        fixture.requests()
    );
}

#[test]
fn cancel_deletes_the_partial_file_and_retry_downloads_again() {
    let fixture = Fixture::start();
    let directory = TempDir::new("cancel");
    let manager = manager_for(&fixture, &directory);
    let size = 1_000_000;
    let id = manager
        .start(
            &fixture.url(&format!(
                "/file/{size}?chunk=50000&delay=30&cd=attachment%3B%20filename%3Dcancel.bin"
            )),
            None,
        )
        .expect("start");
    wait_for_bytes(&manager, &id, 100_000);
    assert!(manager.cancel(&id));
    let cancelled = manager.info(&id).expect("info");
    assert_eq!(cancelled.state, State::Cancelled);
    assert!(
        directory.files().is_empty(),
        "files left: {:?}",
        directory.files()
    );
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        directory.files().is_empty(),
        "late bytes were written: {:?}",
        directory.files()
    );
    assert!(!manager.cancel(&id), "cancelling twice is refused");
    assert!(!manager.pause(&id));

    assert!(manager.retry(&id));
    let done = wait_for_state(&manager, &id, State::Completed);
    assert_eq!(done.received, size as i64);
    assert_eq!(
        std::fs::read(directory.join("cancel.bin")).expect("read"),
        expected(size)
    );
    assert!(!manager.retry(&id), "a finished download cannot be retried");
    assert!(!manager.cancel(&id));
    assert!(!manager.resume(&id));
}

#[test]
fn remove_forgets_entries_and_only_trashes_files_when_asked() {
    let fixture = Fixture::start();
    let directory = TempDir::new("remove");
    let manager = manager_for(&fixture, &directory);
    let url = |name: &str, extra: &str| {
        fixture.url(&format!(
            "/file/200000?{extra}cd=attachment%3B%20filename%3D{name}"
        ))
    };

    let kept = manager.start(&url("kept.bin", ""), None).expect("kept");
    wait_for_state(&manager, &kept, State::Completed);
    assert!(manager.remove(&kept, false));
    assert!(manager.info(&kept).is_none());
    assert!(
        directory.join("kept.bin").exists(),
        "removing an entry must not delete the file"
    );

    let trashed = manager
        .start(&url("trashed.bin", ""), None)
        .expect("trashed");
    wait_for_state(&manager, &trashed, State::Completed);
    assert!(manager.remove(&trashed, true));
    assert!(!directory.join("trashed.bin").exists());

    let running = manager
        .start(&url("running.bin", "chunk=20000&delay=30&"), None)
        .expect("running");
    wait_for_bytes(&manager, &running, 40_000);
    assert!(manager.remove(&running, false));
    assert!(manager.info(&running).is_none());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        directory.files(),
        ["kept.bin"],
        "a removed download leaves no partial file"
    );

    assert!(!manager.remove("no-such-id", false));
    assert!(manager.info("no-such-id").is_none());

    let failed = manager
        .start(&fixture.url("/status/500"), None)
        .expect("failed");
    wait_for_state(&manager, &failed, State::Failed);
    let other = manager.start(&url("other.bin", ""), None).expect("other");
    wait_for_state(&manager, &other, State::Completed);
    manager.clear_finished();
    assert_eq!(manager.list_json(), "[]");
    assert_eq!(directory.files(), ["kept.bin", "other.bin"]);
}

extern "C" fn collect_reveal(path: *const std::ffi::c_char, context: *mut c_void) {
    // SAFETY: the native side passes a valid NUL terminated string for this call.
    let text = unsafe { CStr::from_ptr(path) }
        .to_string_lossy()
        .into_owned();
    // SAFETY: `context` is the Arc raw pointer owned by the test.
    let sink = unsafe { &*(context as *const Mutex<Vec<String>>) };
    sink.lock().expect("reveals").push(text);
}

#[test]
fn reveal_in_finder_targets_the_file_the_partial_file_or_the_folder() {
    let fixture = Fixture::start();
    let directory = TempDir::new("reveal");
    let manager = manager_for(&fixture, &directory);
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    // SAFETY: `sink` outlives every callback; the callback is cleared before it drops.
    unsafe { manager.set_reveal_callback(Some(collect_reveal), Arc::as_ptr(&sink) as *mut c_void) };

    let slow = manager
        .start(
            &fixture
                .url("/file/1000000?chunk=20000&delay=30&cd=attachment%3B%20filename%3Dshow.bin"),
            None,
        )
        .expect("start");
    wait_for_bytes(&manager, &slow, 20_000);
    assert!(manager.reveal(&slow));
    let partial = directory
        .join("show.bin.download")
        .to_string_lossy()
        .into_owned();
    wait_until("partial reveal", || {
        sink.lock().expect("reveals").len() == 1
    });
    assert_eq!(sink.lock().expect("reveals")[0], partial);

    assert!(manager.cancel(&slow));
    assert!(
        !manager.reveal(&slow),
        "no file left: only the folder is shown"
    );
    wait_until("folder reveal", || sink.lock().expect("reveals").len() == 2);
    assert_eq!(
        sink.lock().expect("reveals")[1],
        directory.path().to_string_lossy()
    );

    let done = manager
        .start(
            &fixture.url("/file/100?cd=attachment%3B%20filename%3Ddone.bin"),
            None,
        )
        .expect("start");
    let info = wait_for_state(&manager, &done, State::Completed);
    assert!(manager.reveal(&done));
    wait_until("file reveal", || sink.lock().expect("reveals").len() == 3);
    assert_eq!(sink.lock().expect("reveals")[2], info.path);

    assert!(!manager.reveal("no-such-id"));
    // SAFETY: clearing the callback makes the context unused.
    unsafe { manager.set_reveal_callback(None, std::ptr::null_mut()) };
}

fn persistent_manager(fixture: &Fixture, directory: &TempDir, state: &Path) -> Manager {
    let manager = Manager::new(directory.path(), Some(state), 4, 1 << 30);
    manager.set_fixture_root(&fixture.ca_der);
    manager
}

#[test]
fn the_list_survives_a_relaunch_and_interrupted_downloads_resume() {
    let fixture = Fixture::start();
    let directory = TempDir::new("persist");
    let support = TempDir::new("persist-state");
    let state = support.join("Gust/downloads.json");
    let size = 1_500_000;

    let (done_id, paused_id, failed_id, cancelled_id, running_id);
    let (done_before, paused_before);
    {
        let manager = persistent_manager(&fixture, &directory, &state);
        done_id = manager
            .start(
                &fixture.url("/file/5000?cd=attachment%3B%20filename%3Dsetup.exe"),
                None,
            )
            .expect("done");
        done_before = wait_for_state(&manager, &done_id, State::Completed);

        paused_id = manager
            .start(&fixture.url(&format!("/file/{size}?lm=1&chunk=50000&delay=30&cd=attachment%3B%20filename%3Dpaused.bin")), None)
            .expect("paused");
        wait_for_bytes(&manager, &paused_id, 200_000);
        assert!(manager.pause(&paused_id));
        paused_before = manager.info(&paused_id).expect("info");

        failed_id = manager
            .start(&fixture.url("/status/404"), None)
            .expect("failed");
        wait_for_state(&manager, &failed_id, State::Failed);

        cancelled_id = manager
            .start(&fixture.url("/file/1000000?chunk=20000&delay=30"), None)
            .expect("cancelled");
        wait_for_bytes(&manager, &cancelled_id, 20_000);
        assert!(manager.cancel(&cancelled_id));

        // Still transferring when the app quits.
        running_id = manager
            .start(
                &fixture.url(&format!(
                    "/file/{size}?chunk=50000&delay=30&cd=attachment%3B%20filename%3Drunning.bin"
                )),
                None,
            )
            .expect("running");
        wait_for_bytes(&manager, &running_id, 150_000);
    } // dropping the manager is the app quitting: it stops transfers and saves the list

    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(&state).expect("state file").permissions(),
    );
    assert_eq!(
        mode & 0o777,
        0o600,
        "the list contains URLs, so it is private"
    );
    assert!(std::fs::read_to_string(&state)
        .expect("state")
        .contains("\"version\""));

    let manager = persistent_manager(&fixture, &directory, &state);
    let done = manager.info(&done_id).expect("completed entry survives");
    assert_eq!(done.state, State::Completed);
    assert_eq!(done.filename, "setup.exe");
    assert_eq!(done.path, done_before.path);
    assert!(done.dangerous && done.quarantined);
    assert_eq!(done.received, 5000);

    let paused = manager.info(&paused_id).expect("paused entry survives");
    assert_eq!(paused.state, State::Paused);
    assert_eq!(paused.received, paused_before.received);
    assert!(paused.resumable);

    let failed = manager.info(&failed_id).expect("failed entry survives");
    assert_eq!(failed.state, State::Failed);
    assert!(failed.error.contains("404"));

    assert_eq!(
        manager
            .info(&cancelled_id)
            .expect("cancelled entry survives")
            .state,
        State::Cancelled
    );

    let running = manager
        .info(&running_id)
        .expect("interrupted entry survives");
    assert_eq!(
        running.state,
        State::Paused,
        "an interrupted transfer comes back paused"
    );
    assert!(running.received >= 150_000);
    assert_eq!(
        partial_size(&directory.join("running.bin.download")),
        running.received as u64,
        "the counter comes from the file on disk"
    );

    // Order is preserved and ids are stable.
    let list = manager.list_json();
    let positions: Vec<usize> = [&done_id, &paused_id, &failed_id, &cancelled_id, &running_id]
        .iter()
        .map(|id| list.find(id.as_str()).expect("id in list"))
        .collect();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "{list}");

    // Both unfinished downloads continue with Range requests and finish byte for byte.
    assert!(manager.resume(&paused_id));
    assert!(manager.resume(&running_id));
    wait_for_state(&manager, &paused_id, State::Completed);
    wait_for_state(&manager, &running_id, State::Completed);
    assert_eq!(
        std::fs::read(directory.join("paused.bin")).expect("read"),
        expected(size)
    );
    assert_eq!(
        std::fs::read(directory.join("running.bin")).expect("read"),
        expected(size)
    );
    let requests = fixture.requests();
    assert!(
        requests
            .iter()
            .any(|line| line.contains(&format!("range=bytes={}-", paused_before.received))),
        "{requests:?}"
    );
    assert!(
        requests
            .iter()
            .any(|line| line.contains(&format!("range=bytes={}-", running.received))),
        "{requests:?}"
    );
    assert!(!directory
        .files()
        .iter()
        .any(|name| name.ends_with(".download")));
}

#[test]
fn a_missing_partial_file_means_the_download_starts_again() {
    let fixture = Fixture::start();
    let directory = TempDir::new("lostpartial");
    let support = TempDir::new("lostpartial-state");
    let state = support.join("downloads.json");
    let size = 1_000_000;
    let id;
    {
        let manager = persistent_manager(&fixture, &directory, &state);
        id = manager
            .start(
                &fixture.url(&format!(
                    "/file/{size}?chunk=50000&delay=30&cd=attachment%3B%20filename%3Dlost.bin"
                )),
                None,
            )
            .expect("start");
        wait_for_bytes(&manager, &id, 100_000);
        assert!(manager.pause(&id));
    }
    std::fs::remove_file(directory.join("lost.bin.download"))
        .expect("user deleted the partial file");

    let manager = persistent_manager(&fixture, &directory, &state);
    let info = manager.info(&id).expect("entry");
    assert_eq!(info.state, State::Paused);
    assert_eq!(info.received, 0);
    assert!(!info.resumable);
    let before = fixture.requests().len();
    assert!(manager.resume(&id));
    wait_for_state(&manager, &id, State::Completed);
    assert_eq!(
        std::fs::read(directory.join("lost.bin")).expect("read"),
        expected(size)
    );
    assert!(fixture.requests()[before..]
        .iter()
        .all(|line| line.contains("range=-")));
}

#[test]
fn a_damaged_or_forged_list_cannot_inject_downloads() {
    let fixture = Fixture::start();
    let directory = TempDir::new("forged");
    let support = TempDir::new("forged-state");
    let state = support.join("downloads.json");

    for garbage in [
        "",
        "not json",
        "[]",
        "{\"downloads\": 7}",
        "{\"downloads\": [1, \"two\", null]}",
    ] {
        std::fs::write(&state, garbage).expect("write list");
        let manager = persistent_manager(&fixture, &directory, &state);
        assert_eq!(manager.list_json(), "[]", "{garbage:?}");
    }

    let entry = |id: &str, url: &str, directory: &str, filename: &str, state: u32| {
        format!(
            "{{\"id\":\"{id}\",\"url\":\"{url}\",\"directory\":\"{directory}\",\"filename\":\"{filename}\",\"state\":{state},\"received\":5,\"total\":10}}"
        )
    };
    let dir = directory.path().to_string_lossy().into_owned();
    let list = [
        entry("good", "https://example.com/a.bin", &dir, "a.bin", 3),
        entry("downgraded", "http://example.com/a.bin", &dir, "a.bin", 3),
        entry(
            "credentials",
            "https://user:pw@example.com/a.bin",
            &dir,
            "a.bin",
            3,
        ),
        entry(
            "traversal",
            "https://example.com/a.bin",
            &dir,
            "../../etc/passwd",
            2,
        ),
        entry("slash", "https://example.com/a.bin", &dir, "sub/a.bin", 2),
        entry("hidden", "https://example.com/a.bin", &dir, ".ssh", 2),
        entry(
            "relative",
            "https://example.com/a.bin",
            "relative/dir",
            "a.bin",
            3,
        ),
        entry("badstate", "https://example.com/a.bin", &dir, "a.bin", 99),
        entry("good", "https://example.com/dup.bin", &dir, "dup.bin", 3),
    ]
    .join(",");
    std::fs::write(&state, format!("{{\"version\":1,\"downloads\":[{list}]}}"))
        .expect("write list");

    let manager = persistent_manager(&fixture, &directory, &state);
    let json = manager.list_json();
    assert_eq!(json.matches("\"id\":").count(), 1, "{json}");
    let good = manager.info("good").expect("the valid entry loads");
    assert_eq!(good.state, State::Completed);
    assert!(manager.info("traversal").is_none() && manager.info("downgraded").is_none());
}

/// States of every download, oldest first, from one atomic snapshot of the list. Reading
/// them one by one would race with downloads that finish and start in between.
fn states(manager: &Manager, ids: &[String]) -> Vec<State> {
    let list = manager.list_json();
    let states: Vec<State> = list
        .split("\"state\":\"")
        .skip(1)
        .map(|rest| match rest.split('"').next().expect("state name") {
            "queued" => State::Queued,
            "downloading" => State::Downloading,
            "paused" => State::Paused,
            "completed" => State::Completed,
            "failed" => State::Failed,
            _ => State::Cancelled,
        })
        .collect();
    assert_eq!(states.len(), ids.len(), "{list}");
    states
}

#[test]
fn concurrent_downloads_are_capped_and_queued_ones_start_as_slots_free_up() {
    let fixture = Fixture::start();
    let directory = TempDir::new("cap");
    let manager = Manager::new(directory.path(), None, 2, 1 << 30);
    manager.set_fixture_root(&fixture.ca_der);
    let ids: Vec<String> = (0..5)
        .map(|n| {
            manager
                .start(
                    &fixture.url(&format!(
                        "/file/600000?chunk=50000&delay=30&cd=attachment%3B%20filename%3Dq{n}.bin"
                    )),
                    None,
                )
                .expect("start")
        })
        .collect();

    let mut peak = 0;
    let mut saw_queued = false;
    wait_until("all complete", || {
        let current = states(&manager, &ids);
        let active = current
            .iter()
            .filter(|state| **state == State::Downloading)
            .count();
        peak = peak.max(active);
        assert!(active <= 2, "{active} active: {current:?}");
        saw_queued |= current.contains(&State::Queued);
        // Queued downloads start in the order they were added.
        let first_queued = current.iter().position(|state| *state == State::Queued);
        if let Some(index) = first_queued {
            assert!(
                !current[index..]
                    .iter()
                    .any(|state| matches!(state, State::Downloading | State::Completed)),
                "{current:?}"
            );
        }
        current.iter().all(|state| *state == State::Completed)
    });
    assert_eq!(peak, 2);
    assert!(saw_queued);
    for n in 0..5 {
        assert_eq!(
            std::fs::read(directory.join(&format!("q{n}.bin"))).expect("read"),
            expected(600_000)
        );
    }
}

#[test]
fn pausing_an_active_download_hands_its_slot_to_the_next_queued_one() {
    let fixture = Fixture::start();
    let directory = TempDir::new("slots");
    let manager = Manager::new(directory.path(), None, 1, 1 << 30);
    manager.set_fixture_root(&fixture.ca_der);
    let url = |name: &str| {
        fixture.url(&format!(
            "/file/800000?chunk=20000&delay=30&cd=attachment%3B%20filename%3D{name}"
        ))
    };
    let first = manager.start(&url("one.bin"), None).expect("one");
    let second = manager.start(&url("two.bin"), None).expect("two");
    assert_eq!(manager.info(&second).expect("info").state, State::Queued);
    wait_for_bytes(&manager, &first, 100_000);

    assert!(manager.pause(&first));
    wait_for_bytes(&manager, &second, 50_000);
    assert_eq!(manager.info(&first).expect("info").state, State::Paused);
    assert_eq!(
        manager.info(&second).expect("info").state,
        State::Downloading
    );

    // A queued download can itself be paused, and resumed into the queue.
    let third = manager.start(&url("three.bin"), None).expect("three");
    assert!(manager.pause(&third));
    assert_eq!(manager.info(&third).expect("info").state, State::Paused);
    assert!(manager.resume(&first));
    assert_eq!(manager.info(&first).expect("info").state, State::Queued);

    wait_for_state(&manager, &second, State::Completed);
    // Now `first` gets the slot; `third` stays paused until asked.
    wait_for_state(&manager, &first, State::Completed);
    assert_eq!(manager.info(&third).expect("info").state, State::Paused);
    assert!(manager.resume(&third));
    wait_for_state(&manager, &third, State::Completed);
    for name in ["one.bin", "two.bin", "three.bin"] {
        assert_eq!(
            std::fs::read(directory.join(name)).expect("read"),
            expected(800_000)
        );
    }
}

#[test]
fn the_concurrency_limit_defaults_to_four_when_unset() {
    let fixture = Fixture::start();
    let directory = TempDir::new("defaultcap");
    let manager = Manager::new(directory.path(), None, 0, 0);
    manager.set_fixture_root(&fixture.ca_der);
    let ids: Vec<String> = (0..7)
        .map(|_| {
            manager
                .start(&fixture.url("/file/400000?chunk=50000&delay=30"), None)
                .expect("start")
        })
        .collect();
    let mut peak = 0;
    wait_until("all complete", || {
        let current = states(&manager, &ids);
        peak = peak.max(
            current
                .iter()
                .filter(|state| **state == State::Downloading)
                .count(),
        );
        current.iter().all(|state| *state == State::Completed)
    });
    assert_eq!(peak, 4);
}

#[test]
fn files_over_the_size_limit_are_refused_before_and_while_streaming() {
    let fixture = Fixture::start();
    let directory = TempDir::new("sizecap");
    let limit = 100_000;
    let manager = Manager::new(directory.path(), None, 4, limit);
    manager.set_fixture_root(&fixture.ca_der);

    // Announced up front: refused from the headers alone, nothing is created.
    let announced = manager
        .start(&fixture.url("/file/200000"), None)
        .expect("announced");
    let info = wait_for_state(&manager, &announced, State::Failed);
    assert!(info.error.contains("larger"), "error {:?}", info.error);
    assert_eq!(info.received, 0);
    let absurd = manager
        .start(&fixture.url("/file/10?declared=999999999999999"), None)
        .expect("absurd");
    assert!(wait_for_state(&manager, &absurd, State::Failed)
        .error
        .contains("larger"));
    assert!(
        directory.files().is_empty(),
        "files: {:?}",
        directory.files()
    );

    // No Content-Length: the limit is enforced as bytes arrive and the file is removed.
    let streamed = manager
        .start(
            &fixture.url("/file/400000?chunked=1&chunk=20000&delay=10"),
            None,
        )
        .expect("streamed");
    let info = wait_for_state(&manager, &streamed, State::Failed);
    assert!(info.error.contains("larger"), "error {:?}", info.error);
    assert!(info.received <= (limit + 20_000) as i64 * 2);
    assert!(
        directory.files().is_empty(),
        "files: {:?}",
        directory.files()
    );

    // Exactly at the limit is fine, with or without a Content-Length.
    let exact = manager
        .start(
            &fixture.url("/file/100000?cd=attachment%3B%20filename%3Dexact.bin"),
            None,
        )
        .expect("exact");
    wait_for_state(&manager, &exact, State::Completed);
    let chunked = manager
        .start(
            &fixture.url("/file/100000?chunked=1&cd=attachment%3B%20filename%3Dchunked.bin"),
            None,
        )
        .expect("chunked");
    wait_for_state(&manager, &chunked, State::Completed);
    assert_eq!(
        std::fs::read(directory.join("exact.bin")).expect("read"),
        expected(100_000)
    );
    assert_eq!(
        std::fs::read(directory.join("chunked.bin")).expect("read"),
        expected(100_000)
    );
}

#[test]
fn too_many_unfinished_downloads_are_refused_but_finished_ones_do_not_count() {
    let fixture = Fixture::start();
    let directory = TempDir::new("openlimit");
    let manager = Manager::new(directory.path(), None, 1, 1 << 30);
    manager.set_fixture_root(&fixture.ca_der);
    let slow = fixture.url("/file/50000000?chunk=1000&delay=100");
    let mut ids = Vec::new();
    for _ in 0..100 {
        ids.push(manager.start(&slow, None).expect("within the limit"));
    }
    let error = manager
        .start(&slow, None)
        .expect_err("the 101st unfinished download");
    assert!(error.contains("Too many"), "error {error:?}");

    // Cancelled entries no longer count as open.
    assert!(manager.cancel(&ids[50]));
    let again = manager.start(&slow, None).expect("a slot opened up");
    assert!(manager.remove(&again, false));
    assert!(manager.start(&slow, None).is_ok());
}

#[test]
fn a_huge_saved_list_is_trimmed_to_the_listing_limit() {
    let fixture = Fixture::start();
    let directory = TempDir::new("hugelist");
    let support = TempDir::new("hugelist-state");
    let state = support.join("downloads.json");
    let dir = directory.path().to_string_lossy().into_owned();
    let entries: Vec<String> = (0..1300)
        .map(|n| {
            format!(
                "{{\"id\":\"id-{n}\",\"url\":\"https://example.com/{n}\",\"directory\":\"{dir}\",\"filename\":\"f{n}.bin\",\"state\":3,\"received\":1,\"total\":1}}"
            )
        })
        .collect();
    std::fs::write(
        &state,
        format!("{{\"version\":1,\"downloads\":[{}]}}", entries.join(",")),
    )
    .expect("write");
    let manager = persistent_manager(&fixture, &directory, &state);
    assert_eq!(manager.list_json().matches("\"id\":").count(), 1000);
    assert!(manager.info("id-0").is_some() && manager.info("id-999").is_some());
    assert!(manager.info("id-1000").is_none());

    // A state file past the size limit is ignored rather than parsed.
    let oversized = TempDir::new("oversized-state");
    let big = oversized.join("downloads.json");
    std::fs::write(&big, vec![b' '; 9 * 1024 * 1024]).expect("write");
    assert_eq!(
        persistent_manager(&fixture, &directory, &big).list_json(),
        "[]"
    );
}

#[test]
fn navigation_responses_are_claimed_only_when_they_should_be_saved() {
    let fixture = Fixture::start();
    let directory = TempDir::new("claim");
    let manager = manager_for(&fixture, &directory);
    let url = fixture.url("/file/3000?cd=attachment%3B%20filename%3Dclaimed.bin");

    // Pages, errors and empty responses stay in the browser.
    assert!(!manager.claim_response(&url, 200, "text/html; charset=utf-8", ""));
    assert!(!manager.claim_response(&url, 200, "", ""));
    assert!(!manager.claim_response(&url, 404, "application/zip", ""));
    assert!(!manager.claim_response(&url, 204, "application/zip", ""));
    assert!(!manager.claim_response(&url, 200, "text/html", "inline"));
    assert!(!manager.claim_response("http://localhost/x", 200, "application/zip", ""));
    assert_eq!(manager.list_json(), "[]");

    // A type the engine cannot show, or an explicit attachment, becomes a download.
    assert!(manager.claim_response(&url, 200, "application/zip", ""));
    assert!(manager.claim_response(&url, 200, "text/html", "attachment"));
    let list = manager.list_json();
    assert_eq!(list.matches("\"id\":").count(), 2, "{list}");
    wait_until("both downloads", || {
        manager
            .list_json()
            .matches("\"state\":\"completed\"")
            .count()
            == 2
    });
    let mut names = directory.files();
    names.sort();
    assert_eq!(names, ["claimed (1).bin", "claimed.bin"]);
}

#[test]
fn the_shared_manager_claims_nothing_until_the_browser_window_opts_in() {
    // `gust fetch` must keep printing bodies. A null manager means the shared one, which
    // stays untouched (no ~/Downloads writes) while claims are disabled.
    let url = c_string("https://localhost/archive.zip");
    let content_type = c_string("application/zip");
    let disposition = c_string("attachment");
    // SAFETY: all arguments are valid NUL terminated strings for the call.
    let claimed = unsafe {
        gust_downloads_claim_response(
            std::ptr::null_mut(),
            url.as_ptr(),
            200,
            content_type.as_ptr(),
            disposition.as_ptr(),
        )
    };
    assert_eq!(claimed, 0);
}

#[path = "downloads_segments.rs"]
mod segments;
