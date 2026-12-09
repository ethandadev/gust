//! Segmented (parallel) downloading against the loopback fixture: the speedup it must deliver,
//! work stealing, retries, per-host politeness, relaunch in the middle of a piece, and every way
//! a server can misbehave (ranges ignored, an ETag that changes, a wrong Content-Range).

use super::*;

const MIB: u64 = 1024 * 1024;

impl Fixture {
    /// Fetches a fixture URL with curl and returns the body.
    fn curl_text(&self, path: &str) -> String {
        let output = Command::new("/usr/bin/curl")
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
            .output()
            .expect("run curl");
        assert!(output.status.success(), "curl {path} failed");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// The most file responses the server had in flight at once since the last reset.
    fn max_active(&self) -> u32 {
        let stats = self.curl_text("/__stats");
        let digits: String = stats
            .split("\"max_active\":")
            .nth(1)
            .expect("max_active in stats")
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(char::is_ascii_digit)
            .collect();
        digits.parse().expect("number")
    }

    fn reset_stats(&self) {
        self.curl("/__reset");
    }

    /// Byte ranges requested for URLs containing `needle`, in order. `None` marks a request
    /// without a Range header.
    fn ranges(&self, needle: &str) -> Vec<Option<(u64, u64)>> {
        self.requests()
            .iter()
            .filter(|line| line.contains(needle))
            .map(|line| {
                let value = line.split(" range=").nth(1)?.split_whitespace().next()?;
                let value = value.strip_prefix("bytes=")?;
                let (first, last) = value.split_once('-')?;
                Some((first.parse().ok()?, last.parse().ok()?))
            })
            .collect()
    }
}

/// A manager whose segmenting thresholds suit the small, throttled files used here.
fn manager_with(
    fixture: &Fixture,
    directory: &TempDir,
    state: Option<&Path>,
    max_connections: u32,
    max_per_host: u32,
    min_segment: u64,
) -> Manager {
    let manager = Manager::new(directory.path(), state, 4, 1 << 30);
    manager.set_fixture_root(&fixture.ca_der);
    manager.set_segment_options(MIB, min_segment, max_connections, max_per_host);
    manager
}

fn quick_manager(fixture: &Fixture, directory: &TempDir, max_connections: u32) -> Manager {
    manager_with(fixture, directory, None, max_connections, 6, 256 * 1024)
}

/// Downloads `path` and returns how long it took from start to completion.
fn timed(manager: &Manager, fixture: &Fixture, path: &str) -> (Duration, Info) {
    let began = Instant::now();
    let id = manager.start(&fixture.url(path), None).expect("start");
    let info = wait_for_state(manager, &id, State::Completed);
    (began.elapsed(), info)
}

/// Numbers of one saved `"segments"` entry in the list file: [(start, pos, end), ...].
fn saved_segments(state: &Path) -> Vec<(i64, i64, i64)> {
    let text = std::fs::read_to_string(state).expect("state");
    let after = text
        .split("\"segments\"")
        .nth(1)
        .expect("segments in the saved list");
    let list = &after[after.find('[').expect("[")..];
    let mut depth = 0;
    let mut end = list.len();
    for (index, character) in list.char_indices() {
        match character {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    end = index + 1;
                    break;
                }
            }
            _ => {}
        }
    }
    let numbers: Vec<i64> = list[..end]
        .split(|c: char| !c.is_ascii_digit())
        .filter(|piece| !piece.is_empty())
        .map(|piece| piece.parse().expect("number"))
        .collect();
    numbers
        .chunks(3)
        .map(|piece| (piece[0], piece[1], piece[2]))
        .collect()
}

#[test]
fn four_connections_download_about_three_times_faster_than_one() {
    let fixture = Fixture::start();
    let size = 4_000_000;
    // Every connection is held to 1 MB/s, like a server that limits each stream.
    let path =
        |name: &str| format!("/file/{size}?rate=1000000&cd=attachment%3B%20filename%3D{name}");

    let single_directory = TempDir::new("one-connection");
    let single = quick_manager(&fixture, &single_directory, 1);
    let (one, info) = timed(&single, &fixture, &path("single.bin"));
    assert_eq!(info.received, size as i64);
    assert_eq!(
        std::fs::read(single_directory.join("single.bin")).expect("read"),
        expected(size)
    );
    assert!(
        fixture.ranges("/file/").iter().all(Option::is_none),
        "one connection sends no Range"
    );

    fixture.reset_stats();
    let directory = TempDir::new("four-connections");
    let manager = quick_manager(&fixture, &directory, 4);
    let (four, info) = timed(&manager, &fixture, &path("segmented.bin"));
    assert_eq!(info.received, size as i64);
    assert_eq!(
        std::fs::read(directory.join("segmented.bin")).expect("read"),
        expected(size)
    );
    assert_eq!(
        directory.files(),
        ["segmented.bin"],
        "no partial file is left behind"
    );
    assert!(info.quarantined);

    let speedup = one.as_secs_f64() / four.as_secs_f64();
    eprintln!(
        "1 connection: {:.2}s ({:.2} MB/s), 4 connections: {:.2}s ({:.2} MB/s), speedup {speedup:.2}x",
        one.as_secs_f64(),
        size as f64 / one.as_secs_f64() / 1e6,
        four.as_secs_f64(),
        size as f64 / four.as_secs_f64() / 1e6,
    );
    assert!(
        speedup >= 2.5,
        "4 connections at 1 MB/s each took {four:?} against {one:?} for one"
    );
    assert!(
        one.as_secs_f64() >= 3.5,
        "the throttle did not hold the single stream to 1 MB/s: {one:?}"
    );
    assert!(
        fixture.max_active() >= 3,
        "the server never saw parallel connections"
    );
    let ranged: Vec<_> = fixture
        .ranges("segmented.bin")
        .into_iter()
        .flatten()
        .collect();
    assert!(
        ranged.len() >= 3,
        "the other pieces were not requested with Range: {ranged:?}"
    );
}

#[test]
fn reports_aggregate_speed_eta_and_connections_while_segmented() {
    let fixture = Fixture::start();
    let directory = TempDir::new("aggregate");
    let manager = quick_manager(&fixture, &directory, 4);
    let size = 6_000_000;
    let id = manager
        .start(
            &fixture.url(&format!(
                "/file/{size}?rate=1000000&cd=attachment%3B%20filename%3Dagg.bin"
            )),
            None,
        )
        .expect("start");

    let began = Instant::now();
    let mut middle: Option<(Duration, Info)> = None;
    let (mut peak_speed, mut peak_connections, mut peak_segments) = (0.0f64, 0u32, 0u32);
    wait_until("completion", || {
        let info = manager.info(&id).expect("info");
        assert_ne!(info.state, State::Failed, "{}", info.error);
        peak_speed = peak_speed.max(info.bytes_per_second);
        peak_connections = peak_connections.max(info.connections);
        peak_segments = peak_segments.max(info.segments);
        if info.state == State::Downloading
            && info.received > size / 3
            && info.received < size * 2 / 3
            && info.bytes_per_second > 0.0
            && middle.is_none()
        {
            middle = Some((began.elapsed(), info.clone()));
        }
        info.state == State::Completed
    });
    let finished = began.elapsed();

    assert!(
        peak_connections >= 3,
        "connections never reached 3: {peak_connections}"
    );
    assert!(
        peak_segments >= 3,
        "segments never reached 3: {peak_segments}"
    );
    // The meter adds up every connection: about 4 MB/s, not the 1 MB/s of one of them.
    assert!(peak_speed > 2.5e6, "aggregate speed was only {peak_speed}");
    assert!(
        peak_speed < 5.5e6,
        "aggregate speed is too high: {peak_speed}"
    );
    let (at, sample) = middle.expect("a sample from the middle of the transfer");
    let remaining = (size - sample.received) as f64;
    assert!(
        sample.eta_seconds > 0.0,
        "no ETA in the middle of a transfer"
    );
    // ETA is the remaining bytes over the aggregate speed...
    let implied = remaining / sample.bytes_per_second;
    assert!(
        (sample.eta_seconds - implied).abs() / implied < 0.2,
        "{} vs {implied}",
        sample.eta_seconds
    );
    // ... and it lands close to what really remained.
    let real = (finished - at).as_secs_f64();
    assert!(
        sample.eta_seconds > real * 0.4 && sample.eta_seconds < real * 2.5,
        "ETA {:.2}s against {real:.2}s that really remained",
        sample.eta_seconds
    );
    let done = manager.info(&id).expect("info");
    assert_eq!(
        (done.connections, done.segments),
        (0, 0),
        "a finished download holds no connections"
    );
}

#[test]
fn an_idle_connection_steals_from_a_slow_piece() {
    let fixture = Fixture::start();
    let directory = TempDir::new("steal");
    let manager = manager_with(&fixture, &directory, None, 4, 6, 64 * 1024);
    let size = 4_000_000;
    // The first piece arrives at 250 kB/s, the others at 2 MB/s: alone it would need 4 seconds.
    let (took, info) = timed(
        &manager,
        &fixture,
        &format!("/file/{size}?rate=2000000&rate0=250000&cd=attachment%3B%20filename%3Dsteal.bin"),
    );
    assert_eq!(info.received, size as i64);
    assert_eq!(
        std::fs::read(directory.join("steal.bin")).expect("read"),
        expected(size)
    );
    assert!(
        took.as_secs_f64() < 2.8,
        "the slow piece was not shared: {took:?}"
    );

    // Three other pieces plus at least one piece cut out of the slow first one.
    let starts: std::collections::BTreeSet<u64> = fixture
        .ranges("steal.bin")
        .into_iter()
        .flatten()
        .map(|(first, _)| first)
        .collect();
    assert!(starts.len() >= 4, "no piece was stolen: {starts:?}");
    assert!(
        starts
            .iter()
            .any(|start| *start > 0 && *start < size as u64 / 4),
        "nothing was taken from inside the first piece: {starts:?}"
    );
}

#[test]
fn dropped_connections_are_retried_piece_by_piece() {
    let fixture = Fixture::start();
    let directory = TempDir::new("dropped");
    let manager = quick_manager(&fixture, &directory, 4);
    let size = 3_000_000;
    // The first two ranged requests die after 100 kB.
    let (_, info) = timed(
        &manager,
        &fixture,
        &format!(
            "/file/{size}?rate=2000000&dropranged=2:100000&cd=attachment%3B%20filename%3Ddrop.bin"
        ),
    );
    assert_eq!(info.state, State::Completed);
    assert_eq!(
        std::fs::read(directory.join("drop.bin")).expect("read"),
        expected(size)
    );
    let ranged: Vec<_> = fixture.ranges("drop.bin").into_iter().flatten().collect();
    // Three other pieces, plus a request that resumes each dropped piece where it stopped.
    assert!(
        ranged.len() >= 5,
        "dropped pieces were not asked for again: {ranged:?}"
    );
    // Pieces start on 4 KiB boundaries; a request that continues a dropped piece does not.
    assert!(
        ranged.iter().any(|(first, _)| first % 4096 != 0),
        "no request continued a dropped piece in the middle: {ranged:?}"
    );
}

#[test]
fn a_server_that_pushes_back_with_503_is_asked_again_later() {
    let fixture = Fixture::start();
    let directory = TempDir::new("busy");
    let manager = quick_manager(&fixture, &directory, 4);
    let size = 3_000_000;
    let began = Instant::now();
    let (_, info) = timed(
        &manager,
        &fixture,
        &format!("/file/{size}?rate=2000000&fail503=2&cd=attachment%3B%20filename%3Dbusy.bin"),
    );
    assert_eq!(info.state, State::Completed);
    assert_eq!(
        std::fs::read(directory.join("busy.bin")).expect("read"),
        expected(size)
    );
    // Retry-After: 1 second was honoured before the pieces were requested again.
    assert!(
        began.elapsed() >= Duration::from_millis(900),
        "{:?}",
        began.elapsed()
    );
    let ranged: Vec<_> = fixture.ranges("busy.bin").into_iter().flatten().collect();
    assert!(ranged.len() >= 3, "{ranged:?}");
}

/// Downloads a file that a misbehaving server serves, and checks the result is the honest file.
fn expect_single_stream_fallback(query: &str, name: &str) {
    let fixture = Fixture::start();
    let directory = TempDir::new(name);
    let manager = quick_manager(&fixture, &directory, 4);
    let size = 3_000_000;
    let (_, info) = timed(
        &manager,
        &fixture,
        &format!("/file/{size}?{query}&cd=attachment%3B%20filename%3D{name}.bin"),
    );
    assert_eq!(info.state, State::Completed, "{}", info.error);
    assert_eq!(info.received, size as i64);
    // Not one byte of the doctored ranges may end up in the file.
    assert_eq!(
        std::fs::read(directory.join(&format!("{name}.bin"))).expect("read"),
        expected(size),
        "{query}"
    );
    assert_eq!(directory.files(), [format!("{name}.bin")]);
    let ranges = fixture.ranges(&format!("{name}.bin"));
    assert!(
        ranges.iter().any(Option::is_some),
        "segmenting was never tried: {ranges:?}"
    );
    assert_eq!(
        ranges.first(),
        Some(&None),
        "the first request carries no Range"
    );
    assert_eq!(
        ranges.last(),
        Some(&None),
        "the file was fetched again on one stream: {ranges:?}"
    );
    assert_eq!(
        ranges.iter().filter(|range| range.is_none()).count(),
        2,
        "{ranges:?}"
    );
}

#[test]
fn an_etag_that_changes_between_requests_restarts_on_a_single_stream() {
    // Honours If-Range: answers 200 with the other file.
    expect_single_stream_fallback("rate=2000000&flip=1", "flip200");
    // Ignores If-Range: answers 206 with the other file's ETag and bytes.
    expect_single_stream_fallback("rate=2000000&flip=2", "flip206");
}

#[test]
fn a_server_that_ignores_range_requests_restarts_on_a_single_stream() {
    expect_single_stream_fallback("rate=2000000&lie=1", "lies");
}

#[test]
fn a_wrong_content_range_restarts_on_a_single_stream() {
    expect_single_stream_fallback("rate=2000000&badrange=1", "shifted");
    expect_single_stream_fallback("rate=2000000&badrange=2", "badtotal");
}

#[test]
fn only_servers_that_can_prove_the_file_is_the_same_get_segmented() {
    let fixture = Fixture::start();
    let directory = TempDir::new("conservative");
    let manager = quick_manager(&fixture, &directory, 4);
    let size = 3_000_000;
    for (name, query) in [
        ("noranges", "ranges=0"),  // no Accept-Ranges
        ("weak", "weak=1"),        // a weak ETag proves nothing about bytes
        ("lmonly", "etag=0&lm=1"), // Last-Modified only
        ("chunked", "chunked=1"),  // no Content-Length
        ("small", "x=1"),          // below the threshold, see below
    ] {
        let length = if name == "small" { 500_000 } else { size };
        let path = format!("/file/{length}?{query}&cd=attachment%3B%20filename%3D{name}.bin");
        let (_, info) = timed(&manager, &fixture, &path);
        assert_eq!(info.state, State::Completed, "{name}");
        assert_eq!(
            std::fs::read(directory.join(&format!("{name}.bin"))).expect("read"),
            expected(length),
            "{name}"
        );
        assert!(
            fixture
                .ranges(&format!("{name}.bin"))
                .iter()
                .all(Option::is_none),
            "{name} must stay on one stream: {:?}",
            fixture.ranges(&format!("{name}.bin"))
        );
    }
}

#[test]
fn the_per_host_limit_caps_connections_across_the_download() {
    let fixture = Fixture::start();
    let directory = TempDir::new("perhost");
    let manager = manager_with(&fixture, &directory, None, 8, 3, 128 * 1024);
    let size = 6_000_000;
    let id = manager
        .start(
            &fixture.url(&format!(
                "/file/{size}?rate=1000000&cd=attachment%3B%20filename%3Dhost.bin"
            )),
            None,
        )
        .expect("start");
    let mut peak = 0;
    wait_until("completion", || {
        let info = manager.info(&id).expect("info");
        assert_ne!(info.state, State::Failed, "{}", info.error);
        peak = peak.max(info.connections);
        info.state == State::Completed
    });
    assert_eq!(peak, 3, "three connections were allowed and wanted");
    // A cancelled connection can still be winding down on the server for a few milliseconds.
    assert!(
        fixture.max_active() <= 4,
        "server saw {} at once",
        fixture.max_active()
    );
    assert_eq!(
        std::fs::read(directory.join("host.bin")).expect("read"),
        expected(size)
    );
}

#[test]
fn pausing_and_resuming_a_segmented_download_continues_every_piece() {
    let fixture = Fixture::start();
    let directory = TempDir::new("segpause");
    let manager = quick_manager(&fixture, &directory, 4);
    let size = 4_000_000;
    let id = manager
        .start(
            &fixture.url(&format!(
                "/file/{size}?rate=1000000&cd=attachment%3B%20filename%3Dseg.bin"
            )),
            None,
        )
        .expect("start");
    wait_for_bytes(&manager, &id, 1_200_000);
    assert!(manager.pause(&id));
    let paused = manager.info(&id).expect("info");
    assert_eq!(paused.state, State::Paused);
    assert!(paused.resumable);
    assert_eq!(paused.connections, 0);
    // The file already has its full size (sparse); progress is counted from the pieces.
    assert_eq!(
        partial_size(&directory.join("seg.bin.download")),
        size as u64
    );
    assert!(paused.received >= 1_200_000 && paused.received < size as i64);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(
        manager.info(&id).expect("info").received,
        paused.received,
        "nothing arrives while paused"
    );

    let before = fixture.requests().len();
    assert!(manager.resume(&id));
    let done = wait_for_state(&manager, &id, State::Completed);
    assert_eq!(done.received, size as i64);
    assert_eq!(
        std::fs::read(directory.join("seg.bin")).expect("read"),
        expected(size)
    );
    // Resuming asked only for what was missing, each piece from where it stopped, guarded by If-Range.
    let after: Vec<String> = fixture.requests().into_iter().skip(before).collect();
    assert!(
        !after.is_empty() && after.iter().all(|line| line.contains("range=bytes=")),
        "{after:?}"
    );
    assert!(
        after
            .iter()
            .all(|line| line.contains("if-range=\"fixture-")),
        "{after:?}"
    );
    let refetched: u64 = after
        .iter()
        .filter_map(|line| {
            let range = line
                .split("range=bytes=")
                .nth(1)?
                .split_whitespace()
                .next()?;
            let (first, last) = range.split_once('-')?;
            Some(last.parse::<u64>().ok()? + 1 - first.parse::<u64>().ok()?)
        })
        .sum();
    assert!(
        refetched <= size as u64 - paused.received as u64 + 4 * 4096,
        "resuming requested {refetched} bytes for {} missing",
        size as u64 - paused.received as u64
    );
}

#[test]
fn resumes_in_the_middle_of_each_piece_after_a_relaunch() {
    let fixture = Fixture::start();
    let directory = TempDir::new("relaunch");
    let support = TempDir::new("relaunch-state");
    let state = support.join("Gust/downloads.json");
    let size = 4_000_000;
    let path = format!("/file/{size}?rate=1000000&cd=attachment%3B%20filename%3Drelaunch.bin");

    let id;
    let received_before;
    {
        let manager = manager_with(&fixture, &directory, Some(&state), 4, 6, 256 * 1024);
        id = manager.start(&fixture.url(&path), None).expect("start");
        wait_for_bytes(&manager, &id, 1_600_000);
        received_before = manager.info(&id).expect("info").received;
    } // the app quits mid-transfer

    let pieces = saved_segments(&state);
    assert!(pieces.len() >= 4, "{pieces:?}");
    assert_eq!(pieces.first().map(|piece| piece.0), Some(0));
    assert_eq!(pieces.last().map(|piece| piece.2), Some(size as i64));
    assert!(
        pieces.windows(2).all(|pair| pair[0].2 == pair[1].0),
        "pieces must tile the file: {pieces:?}"
    );
    let saved: i64 = pieces.iter().map(|(start, pos, _)| pos - start).sum();
    assert!(
        pieces
            .iter()
            .filter(|(_, pos, end)| pos < end && *pos > 0)
            .count()
            >= 2,
        "{pieces:?}"
    );
    assert!(saved >= 1_600_000, "saved {saved}");
    assert!(
        received_before <= saved,
        "positions were saved after the last byte counted"
    );
    assert_eq!(
        partial_size(&directory.join("relaunch.bin.download")),
        size as u64
    );

    let requests_before = fixture.requests().len();
    let manager = manager_with(&fixture, &directory, Some(&state), 4, 6, 256 * 1024);
    let restored = manager.info(&id).expect("the entry survives");
    assert_eq!(
        restored.state,
        State::Paused,
        "an interrupted transfer comes back paused"
    );
    assert_eq!(
        restored.received, saved,
        "progress is the sum of the pieces, not the file size"
    );
    assert!(restored.resumable);
    assert_eq!(restored.total, size as i64);

    assert!(manager.resume(&id));
    let done = wait_for_state(&manager, &id, State::Completed);
    assert_eq!(done.received, size as i64);
    assert_eq!(
        std::fs::read(directory.join("relaunch.bin")).expect("read"),
        expected(size)
    );
    assert_eq!(directory.files(), ["relaunch.bin"]);

    // After the relaunch every request starts inside a piece at or beyond what that piece had.
    let after: Vec<(u64, u64)> = fixture
        .ranges("relaunch.bin")
        .into_iter()
        .skip(requests_before)
        .map(|range| range.expect("every request after a relaunch is ranged"))
        .collect();
    assert!(!after.is_empty());
    for (first, _) in &after {
        let piece = pieces
            .iter()
            .find(|(start, _, end)| (*start as u64) <= *first && *first < *end as u64)
            .unwrap_or_else(|| panic!("{first} is outside every piece {pieces:?}"));
        assert!(
            *first >= piece.1 as u64,
            "re-downloaded bytes {first} already saved at {}",
            piece.1
        );
    }
    // Pieces that had work left were asked for at exactly the saved position.
    for (_, pos, end) in pieces.iter().filter(|(_, pos, end)| pos < end) {
        assert!(
            after
                .iter()
                .any(|(first, last)| *first == *pos as u64 && *last == *end as u64 - 1)
                || after
                    .iter()
                    .any(|(first, _)| *first >= *pos as u64 && *first < *end as u64),
            "piece at {pos} was not continued: {after:?}"
        );
    }
}

#[test]
fn a_damaged_piece_list_starts_the_download_again_instead_of_trusting_it() {
    let fixture = Fixture::start();
    let directory = TempDir::new("damaged");
    let support = TempDir::new("damaged-state");
    let state = support.join("Gust/downloads.json");
    let size = 3_000_000;
    let id;
    {
        let manager = manager_with(&fixture, &directory, Some(&state), 4, 6, 256 * 1024);
        id = manager
            .start(
                &fixture.url(&format!(
                    "/file/{size}?rate=1000000&cd=attachment%3B%20filename%3Ddamaged.bin"
                )),
                None,
            )
            .expect("start");
        wait_for_bytes(&manager, &id, 900_000);
    }
    // Make the pieces stop short of the announced length, as a truncated or forged list would.
    let text = std::fs::read_to_string(&state).expect("state");
    let forged = text.replacen(
        &format!("\"total\" : {size}"),
        &format!("\"total\" : {}", size + 4096),
        1,
    );
    assert_ne!(
        text, forged,
        "the saved list has the total in the format the test expects"
    );
    std::fs::write(&state, forged).expect("write");

    let manager = manager_with(&fixture, &directory, Some(&state), 4, 6, 256 * 1024);
    let restored = manager.info(&id).expect("entry");
    assert_eq!(restored.state, State::Paused);
    assert_eq!(restored.received, 0, "forged pieces are not believed");
    assert!(!restored.resumable);
    assert!(manager.resume(&id));
    let done = wait_for_state(&manager, &id, State::Completed);
    assert_eq!(done.received, size as i64);
    assert_eq!(
        std::fs::read(directory.join("damaged.bin")).expect("read"),
        expected(size)
    );
}

#[test]
fn cancel_stops_every_connection_and_deletes_the_partial_file() {
    let fixture = Fixture::start();
    let directory = TempDir::new("segcancel");
    let manager = quick_manager(&fixture, &directory, 4);
    let size = 4_000_000;
    let id = manager
        .start(
            &fixture.url(&format!(
                "/file/{size}?rate=1000000&cd=attachment%3B%20filename%3Dgone.bin"
            )),
            None,
        )
        .expect("start");
    wait_for_bytes(&manager, &id, 600_000);
    assert!(manager.cancel(&id));
    assert_eq!(manager.info(&id).expect("info").state, State::Cancelled);
    assert!(directory.files().is_empty(), "{:?}", directory.files());
    // No connection may linger and no retry may fire after the cancel.
    let requests = fixture.requests().len();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(fixture.requests().len(), requests);
    assert!(directory.files().is_empty());
}

#[test]
fn the_size_limit_applies_before_any_piece_is_requested() {
    let fixture = Fixture::start();
    let directory = TempDir::new("segcap");
    let manager = Manager::new(directory.path(), None, 4, MIB);
    manager.set_fixture_root(&fixture.ca_der);
    manager.set_segment_options(MIB, 256 * 1024, 4, 6);
    let id = manager
        .start(
            &fixture.url("/file/4000000?cd=attachment%3B%20filename%3Dbig.bin"),
            None,
        )
        .expect("start");
    let failed = wait_for_state(&manager, &id, State::Failed);
    assert!(failed.error.contains("larger"), "{}", failed.error);
    assert!(directory.files().is_empty());
    assert!(fixture.ranges("big.bin").iter().all(Option::is_none));
}

#[test]
fn a_piece_that_never_succeeds_fails_the_download_but_keeps_the_pieces_for_a_resume() {
    let fixture = Fixture::start();
    let directory = TempDir::new("exhausted");
    let manager = quick_manager(&fixture, &directory, 4);
    manager.set_retry_scale(0.02); // the real pauses grow to 8 seconds
    let size = 3_000_000;
    // Every ranged request is refused with 503: only the original connection can deliver.
    let id = manager
        .start(
            &fixture.url(&format!(
                "/file/{size}?rate=2000000&fail503=100000&cd=attachment%3B%20filename%3Dgiveup.bin"
            )),
            None,
        )
        .expect("start");
    let failed = wait_for_state(&manager, &id, State::Failed);
    assert!(failed.error.contains("503"), "{}", failed.error);
    assert!(
        failed.received > 0 && failed.received < size as i64,
        "{}",
        failed.received
    );
    assert!(failed.resumable);
    assert_eq!(failed.connections, 0);
    // The partial file is kept for a resume, at full length.
    assert_eq!(
        partial_size(&directory.join("giveup.bin.download")),
        size as u64
    );
    // Asked again a bounded number of times, not forever: the pieces gave up.
    let attempts = fixture.ranges("giveup.bin").into_iter().flatten().count();
    assert!(attempts <= 6 * 12, "{attempts} ranged requests");
    let quiet = fixture.requests().len();
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(
        fixture.requests().len(),
        quiet,
        "nothing may retry after the download failed"
    );

    // Once the server recovers, a resume continues the same pieces and finishes the file.
    fixture.curl("/__heal");
    assert!(manager.resume(&id));
    let done = wait_for_state(&manager, &id, State::Completed);
    assert_eq!(done.received, size as i64);
    assert_eq!(
        std::fs::read(directory.join("giveup.bin")).expect("read"),
        expected(size)
    );
}

#[test]
fn a_file_that_changed_while_paused_is_fetched_again_from_the_start() {
    let fixture = Fixture::start();
    let directory = TempDir::new("changed");
    let manager = quick_manager(&fixture, &directory, 4);
    let size = 3_000_000;
    let id = manager
        .start(
            &fixture.url(&format!(
                "/file/{size}?rate=1000000&versioned=1&cd=attachment%3B%20filename%3Dchanged.bin"
            )),
            None,
        )
        .expect("start");
    wait_for_bytes(&manager, &id, 900_000);
    assert!(manager.pause(&id));
    fixture.curl("/__bump"); // the server now has a new version: other bytes, another ETag
    assert!(manager.resume(&id));
    let done = wait_for_state(&manager, &id, State::Completed);
    assert_eq!(done.received, size as i64);
    // Not one byte of the old version may be left in the file.
    assert_eq!(
        std::fs::read(directory.join("changed.bin")).expect("read"),
        expected_version(size, 1)
    );
    let ranges = fixture.ranges("changed.bin");
    assert!(ranges.iter().any(Option::is_some));
    assert_eq!(
        ranges.last(),
        Some(&None),
        "the new version was fetched on one stream: {ranges:?}"
    );
}

#[test]
fn default_settings_segment_files_of_eight_mebibytes_and_more() {
    let fixture = Fixture::start();
    let directory = TempDir::new("defaults");
    let manager = manager_for(&fixture, &directory);
    let big = 9 * MIB as usize;
    let (_, info) = timed(
        &manager,
        &fixture,
        &format!("/file/{big}?cd=attachment%3B%20filename%3Dbig.bin"),
    );
    assert_eq!(info.received, big as i64);
    assert_eq!(
        std::fs::read(directory.join("big.bin")).expect("read"),
        expected(big)
    );
    assert!(
        fixture.ranges("big.bin").iter().any(Option::is_some),
        "9 MiB should be split"
    );

    let small = 7 * MIB as usize;
    let (_, info) = timed(
        &manager,
        &fixture,
        &format!("/file/{small}?cd=attachment%3B%20filename%3Dsmall.bin"),
    );
    assert_eq!(info.received, small as i64);
    assert_eq!(
        std::fs::read(directory.join("small.bin")).expect("read"),
        expected(small)
    );
    assert!(
        fixture.ranges("small.bin").iter().all(Option::is_none),
        "7 MiB stays on one stream"
    );
}

#[test]
fn later_downloads_reuse_the_connection_to_the_same_host() {
    let fixture = Fixture::start();
    let directory = TempDir::new("reuse");
    let manager = manager_for(&fixture, &directory);
    for index in 0..3 {
        let (_, info) = timed(
            &manager,
            &fixture,
            &format!("/file/20000?cd=attachment%3B%20filename%3Dreuse{index}.bin"),
        );
        assert_eq!(info.received, 20_000);
    }
    let stats = manager.connection_stats();
    assert!(stats.requests >= 3, "{stats:?}");
    assert!(stats.reused >= 1, "keep-alive was not used: {stats:?}");
    assert!(!stats.protocol.is_empty(), "{stats:?}");
}

/// Benchmark driven by tools/bench/bench_download.py (`cargo test ... -- --ignored --nocapture`).
/// Prints one `BENCH` line per run: connections allowed, the per-connection throttle, bytes and
/// seconds. Settings come from the environment so the script can choose them.
#[test]
#[ignore = "benchmark: run it through tools/bench/bench_download.py"]
fn bench_single_versus_segmented_throughput() {
    fn list(name: &str, default: &str) -> Vec<u64> {
        std::env::var(name)
            .unwrap_or_else(|_| default.to_owned())
            .split(',')
            .filter(|piece| !piece.trim().is_empty())
            .map(|piece| piece.trim().parse().expect("number"))
            .collect()
    }
    let size = list("GUST_BENCH_BYTES", "16777216")[0] as usize;
    let rates = list("GUST_BENCH_RATES", "0");
    let connections = list("GUST_BENCH_CONNECTIONS", "1,2,4,8");
    let runs = list("GUST_BENCH_RUNS", "1")[0];

    let fixture = Fixture::start();
    for rate in rates {
        for &conns in &connections {
            for run in 0..runs {
                let directory = TempDir::new("bench");
                // Production defaults (8 MiB threshold, 1 MiB pieces, 6 per host), except for the
                // connection limit under test.
                let manager = Manager::new(directory.path(), None, 4, 1 << 34);
                manager.set_fixture_root(&fixture.ca_der);
                manager.set_segment_options(8 * MIB, MIB, conns as u32, 6);
                let throttle = if rate > 0 {
                    format!("&rate={rate}")
                } else {
                    String::new()
                };
                let (took, info) = timed(
                    &manager,
                    &fixture,
                    &format!("/file/{size}?cd=attachment%3B%20filename%3Dbench{conns}-{run}.bin{throttle}"),
                );
                assert_eq!(info.received, size as i64);
                println!(
                    "BENCH rate={rate} connections={conns} run={run} bytes={size} seconds={:.4}",
                    took.as_secs_f64()
                );
            }
        }
    }
}
