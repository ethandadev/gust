# Downloads manager

`platform/macos/net/downloads.m` and `platform/macos/net/downloads.h` hold a self-contained downloads
backend. It has no UI. `app.m` and `chrome.m` call it, and `net.m` hands it
responses that should be saved rather than shown. `crates/gust-net/src/downloads.rs` binds the
same C API for Rust callers and the tests.

## What it does

| Area | Behavior |
| --- | --- |
| Transport | HTTPS only. Redirects must stay on HTTPS and carry no credentials, with at most 10 hops. URLs with `user:pass@`, whitespace or control characters are refused. The system trust store decides certificate validity. |
| Streaming | Bytes are written to disk as they arrive. Only the current network chunk is in memory. |
| Parallel transfer | Large files from servers that can prove they serve one consistent file are fetched over 2 to 8 connections. See "Segmented downloads" below. |
| Partial files | The body goes to `<name>.download` (created `0600` with `O_EXCL`). When the transfer is whole, the file is flushed, set to `0644`, quarantined and renamed to its final name. |
| Final name | Taken from `Content-Disposition` (`filename*` per RFC 5987 first, then `filename`, including RFC 2047 words and raw UTF-8), then the caller's suggested name, then the last URL path component. The name is reduced to one safe component. See "Names" below. |
| No overwrite | A name is claimed atomically. If `name` or `name.download` exists, the manager uses `name (1)`, `name (2)`, and so on (`data (1).tar.gz` for tarballs). The final rename uses `renamex_np(RENAME_EXCL)`, so a file that appears at the last moment is still not replaced. |
| Resume | Pause, failure and relaunch all keep the partial file. Resume sends `Range: bytes=N-` plus `If-Range: <strong ETag or Last-Modified>`. A `206` must start at N. A `200` (range ignored, or the file changed) restarts at byte 0. A `416` completes the file if N equals the length and restarts otherwise. With no strong validator the manager restarts instead of guessing. |
| Quarantine | `com.apple.quarantine` is set before the rename, so the final name never exists unmarked. `item.quarantined` reports whether it stuck. A failure to quarantine does not discard the file. |
| Danger flag | `item.dangerous` is set for executable and script-like extensions (`app`, `pkg`, `dmg`, `command`, `sh`, `exe`, `jar`, `js`, macro Office files and more) and MIME types. It is a hint for the UI. The manager never opens files. |
| Speed and ETA | Averaged over a 5 second window, decimated to 10 samples per second, over the bytes of **all** connections together. A stalled transfer decays to 0 B/s, and ETA is `-1` (unknown). |
| Persistence | The list is written as JSON to `~/Library/Application Support/Gust/downloads.json` (`0600`, written through a temporary file and renamed, off the manager's queue). It is read back on launch as untrusted input, and sizes are re-read from the partial files. A segmented download also saves the position of every piece (see below). A download that was running at quit comes back **paused**. The manager never restarts it by itself. |
| Caps | 4 concurrent transfers by default (1 to 16). Extra downloads wait as `queued` and start in order. At most 100 unfinished downloads, 1000 listed entries, and 16 GiB per file by default. The size limit is checked from `Content-Length`, from `Content-Range`, and as bytes arrive when there is no length. The free-space check runs when the length is known. State files over 8 MiB are ignored. |

### Segmented downloads

Many servers and CDNs cap the rate of each connection, and one TCP connection rarely fills a
fast link. The manager therefore splits a large download over several connections, and still
looks like one download to the UI (one row, one speed, one ETA, the same events).

**When.** After the first response is accepted, the download is split if all of these hold:

- the length is known (`Content-Length`) and at least 8 MiB, with at least 2 MiB still to fetch;
- the server says it takes ranges (`Accept-Ranges: bytes`, or the answer to a resume was a `206`);
- the response carries a **strong `ETag`** (not `W/`; `Last-Modified` alone is not enough,
  because it cannot prove two requests see the same bytes), and no `Content-Encoding`.

Otherwise the download stays on one stream, exactly as before.

**How many.** `remaining / 2 MiB` connections, from 2 to 8, and never more than the host allows:
at most **6 connections to one host** across all downloads. A download's first connection is never
held back by that limit, so a new download is not starved by a big one. When another download
frees a connection, a segmented one grows into it.

**How.** The first request keeps going: it becomes piece 0 and is cut short at its share. Each
other piece is a `Range: bytes=a-b` request with `If-Range: <ETag>` to the post-redirect URL. The
`.download` file is sized to the full length at once (sparse on APFS, so a full disk fails at the
start, not at 99%) and every piece writes straight to its own offset with `pwrite`. Nothing but the
current network chunk is in memory (two 512 MiB downloads peaked at about 113 MB resident for the
whole test process).

**Work stealing.** When a connection runs out of work and nothing is waiting, it takes the far
half of the largest unfinished piece (at least 1 MiB on each side). The piece it came from is cut
short and stops when it reaches the new end. Finished neighbours are merged, and at most 64 pieces
exist at once.

**Retries.** A piece whose connection drops, times out or ends early is requested again from where
it stopped, after 0.4 s doubling to 8 s (with jitter). `429` and `5xx` answers do the same and
honour `Retry-After` (up to 30 s); each one also lowers the download's connection count by one. A
piece that moved forward since its last attempt starts counting from one again, so a flaky server
that keeps delivering is never given up on. After 6 attempts in a row without a byte, the download
**fails with its pieces kept**, and Resume continues them.

**Fallback to one stream.** The pieces are abandoned and the file is fetched again from byte 0 on
a single stream, with segmenting turned off for that download, when a range request:

- is answered `200` (Range ignored, or the file changed and `If-Range` failed),
- is answered `206` with another `Content-Range` than the one asked for, another total, another
  length, or a `Content-Encoding`,
- is answered `206` with an `ETag` that differs from the first response's,
- or gets any other status (for example `403`, `404` or `416`).

A redirect away from HTTPS, or one that carries credentials, still fails the download.

**Done.** When every piece is whole, the pieces must tile `[0, total)` exactly and the file must
have the announced length, otherwise the download fails and the partial is deleted. Then the normal
finish runs: fsync, `0644`, quarantine, atomic no-overwrite rename.

**Pause, resume, relaunch.** Pause stops every connection and keeps the file. The list saves each
piece as `[start, position, end]`; the saved positions are written after an fsync of the file (on a
background queue), and they are refreshed every 2 seconds while a segmented download runs, so a
crash loses seconds, not the download. On launch the pieces are validated as untrusted input: they
must be a gapless, ordered tiling of the announced length (at most 64), with every position inside
its piece, a strong validator on record, and a partial file of exactly that length. Anything else
resets the download (and removes that partial) instead of resuming from a guess. Resume then asks
for each unfinished piece from its saved position. Progress is the sum of the pieces, not the file
size (which is the full length from the start).

**Settings.** The manager defaults are 8 MiB (threshold), 1 MiB (smallest piece), 8 connections
and 6 per host. `-configureSegmentsWithThreshold:minSegmentBytes:maxConnections:maxPerHost:`
(`gust_downloads_set_segment_options`, `Manager::set_segment_options`) changes them for downloads
started afterwards; one connection turns segmenting off. `GustDownloadItem.connections` and
`.segmentCount` (also `connections` and `segments` in event JSON) report how many connections
carry the download and how many pieces it has.

**Session.** One ephemeral `NSURLSession` serves every download, with `waitsForConnectivity`
(offline at launch or mid-transfer waits instead of failing; the 30 second idle timeout only runs
while a connection exists) and `HTTPMaximumConnectionsPerHost` raised so the manager's own
6-per-host accounting is the limit, not a hidden queue inside the session.
`-connectionStatistics` reports how many requests reused a connection and the protocol of the
latest one (`h2`, `http/1.1`). On HTTP/2 hosts the system multiplexes the pieces onto one
connection, which helps with per-stream limits but not with per-connection ones.

**What it costs and when it does not help.** If one connection already fills the link, more
connections only add handshakes and a little overhead (unthrottled loopback: 0.33 s single against
0.61 s with 8 connections for 512 MiB). The speedup is for servers that limit each connection.
Extra pieces start about one round trip after the first response, and the first connection may
receive some bytes beyond its share before it is cancelled (bounded by the receive buffer).

Measured with `python3 tools/bench/bench_download.py` (16 MiB, loopback HTTPS, median of 3 runs):

| Per-connection limit | 1 conn | 2 conns | 4 conns | 8 conns allowed (6 per host) |
| --- | --- | --- | --- | --- |
| 2 MB/s | 8.39 s | 4.21 s (1.99x) | 2.11 s (3.97x) | 1.42 s (5.9x) |
| 8 MB/s | 2.11 s | 1.07 s (1.97x) | 0.55 s (3.85x) | 0.38 s (5.55x) |
| none | 0.04 s | 0.04 s | 0.05 s (0.69x) | 0.05 s (0.68x) |

The tests assert at least 2.5x for 4 connections at 1 MB/s each (they measure about 3.5x to 3.9x).

### Names

`GustDownloadSanitizeFilename` keeps the last path component under both `/` and
`\`. It removes control characters and the invisible bidirectional and
zero-width characters that spoof extensions. It maps `: * ? " < > |` to `_`,
strips leading dots and trailing dots and spaces, normalizes to NFC and limits
the name to 200 UTF-8 bytes while keeping the extension. It never returns an
empty string (the fallback is `download`).

### Not handled yet

- Cookies and `Authorization` are not sent. The session is ephemeral, so
  downloads behind a login do not work yet.
- Only `GET`. A form `POST` that answers with an attachment cannot be repeated.
- The manager asks for `Accept-Encoding: identity` so Range offsets match the
  bytes on disk.
- A segmented partial file (full length, holes where pieces have not arrived) is only
  understood by this version. An older build reading the same list would take the file size
  for progress. Downgrading with a download paused in the middle is not supported.
- Segmenting was measured on loopback HTTPS against the fixture only. It has not been
  tried against HTTP/2 servers, real CDNs or slow links.
- The first request that net.m cancels is made a second time by the manager.

## Objective-C interface (summary)

```objc
#import "downloads.h"

GustDownloadManager *downloads = [GustDownloadManager sharedManager];  // ~/Downloads
NSError *error = nil;
GustDownloadItem *item = [downloads startDownloadWithURL:@"https://example.com/a.zip"
                                           suggestedName:nil   // fallback name, optional
                                                   error:&error];
[downloads pauseDownload:item.identifier];
[downloads resumeDownload:item.identifier];    // paused or failed
[downloads cancelDownload:item.identifier];    // deletes the partial file
[downloads retryDownload:item.identifier];     // failed or cancelled
[downloads revealDownloadInFinder:item.identifier];
[downloads removeDownload:item.identifier trashFile:NO];
[downloads clearFinished];
NSArray<GustDownloadItem *> *all = downloads.downloads;  // oldest first
```

`GustDownloadItem` is an immutable snapshot with `identifier`, `URLString`,
`filename`, `destinationPath`, `partialPath`, `state` (`queued`, `downloading`,
`paused`, `completed`, `failed`, `cancelled`), `receivedBytes`, `totalBytes`
(-1 if unknown), `bytesPerSecond`, `etaSeconds` (-1 if unknown), `dangerous`,
`quarantined`, `resumable`, `error`, `mimeType`, `createdAt` and `completedAt`.

Events arrive as `(item, kind)` where `kind` is `Added`, `Progress` (at most
four per second per download, plus a one second tick that keeps speed and ETA
fresh), `StateChanged` or `Removed`. They arrive through `manager.eventHandler`
(a block) and, if set, `manager.delegate`. For the shared manager they run on
the main queue. A manager made with `initWithDirectory:stateFile:maxConcurrent:maxFileBytes:callbackQueue:`
uses the queue you give it.

Every method is thread-safe. Call `-invalidate` before dropping a manager that
you created, because its `NSURLSession` retains it. The shared manager needs
`-invalidate` at quit so the final list is saved.

## How it is wired

The manager and the window are connected. Nothing below needs to be added by hand.

- **`crates/gust-net/build.rs` / `crates/gust-net/src/lib.rs`**: `platform/macos/net/downloads.m` is compiled and `pub mod downloads;` is declared.
- **`platform/macos/net/net.m`**: in `acceptResponse:`, before the `maxBodyBytes` check, a main-document
  response (`formOrigin == nil`) is offered to `GustDownloadsClaimResponse(http, nil)`. When the
  manager claims it, the buffered fetch is cancelled with `GustDownloadHandedOffMessage`. Nothing in
  `crates/gust-net/src/net.rs` changed. `GustDownloadsClaimResponse` does nothing until the browser window opts in,
  so `gust fetch` and the other headless commands still print bodies.
- **`platform/macos/window/app.m`**:
  - `connectDownloads` (called from `applicationDidFinishLaunching` after `installMenu`) sets
    `GustBrowser` as the controller's delegate, sets the manager's `eventHandler`, lists downloads
    that were interrupted at the last quit (they come back paused, popover closed) and calls
    `GustDownloadsEnableNavigationClaims()`.
  - `downloadsChanged:kind:` maps manager events to `GustDownloadsController`
    add / update / finish / fail / cancel / remove.
  - Delegate callbacks (pause, resume, cancel, retry, open, reveal, remove, clear finished) go to
    the manager. "Open" on a file the manager marks `dangerous` first shows a confirmation whose
    default answer is Cancel.
  - `navigate:` remembers the page it came from. If the response was handed to the manager
    (`page.error` contains `GustDownloadHandedOffMessage`) the tab returns to that page and its
    history, instead of showing an error.
  - Option-click on a link, and "Download Linked File" in the link's context menu, call
    `startDownloadWithURL:suggestedName:error:`.
  - `applicationWillTerminate:` calls `-invalidate` so the list and partial files are saved.
- **`platform/macos/window/chrome.m`**: `GustDownloadsController` and its popover. The button appears with the
  first download and the popover opens by itself when one starts. Rows show the file's icon
  (`iconForFile:` once it exists, `iconForFileType:` before), `X of Y, speed, time left`, and the
  buttons from the table below. Dangerous files get an orange row and a warning badge. A toast
  ("Download complete" or the failure) appears at the lower right for 5 or 7 seconds, with a
  Show in Finder button. Newest downloads are at the top.
- **Keyboard and menu**: Cmd-Shift-J (Window > Downloads, also in the toolbar menu) and Cmd-J
  toggle the popover. Cmd-J is handled in `GustChromeView -performKeyEquivalent:` and in the
  popover's root view, because the popover is its own key window while open.
- **`platform/macos/resources/Info.plist`** has `NSDownloadsFolderUsageDescription`.

Button mapping used by the popover:

| State | Buttons |
| --- | --- |
| `downloading`, `queued` | Pause, Cancel |
| `paused` | Resume, Cancel |
| `failed` | Retry, Remove (shows `item.error`) |
| `cancelled` | Retry, Remove |
| `completed` | Show in Finder, Remove (click the row to open) |

### Not wired

- A link's `download` attribute is not honoured. The click path in `app.m` only gets a URL from
  the page, not the anchor's attributes, and `crates/gust-render/src/**` and `crates/gust-js/src/**` are not part of this
  wiring. Option-click and the context menu cover the same need.
- A `POST` response that is an attachment is not repeated by the manager (see above).

### Testing hooks

These environment variables exist for scripted runs. Do not set them in normal use.

| Variable | Effect |
| --- | --- |
| `GUST_DOWNLOAD_DIR` | Absolute path. The shared manager saves here instead of `~/Downloads`. |
| `GUST_DOWNLOAD_STATE` | Absolute path of the saved list. Default is `<dir>/.gust-downloads.json` when `GUST_DOWNLOAD_DIR` is set. |
| `GUST_TEST_FIXTURE_ROOT` | Path to a DER root certificate. The browser window and the manager trust it, **for loopback hosts only**. Honored only by debug builds and by apps built with the `test-hooks` feature (`tools/package/package.sh --test-hooks`); a release app ignores it. |

### Checking it in the real app

```
./tools/package/package.sh --test-hooks
python3 tools/test/verify_downloads_app.py
```

The script drives the app built with the test hooks (`target/test-hooks/release/Gust.app`),
because an ordinary release app ignores `GUST_TEST_FIXTURE_ROOT`. `--package` builds it first.

The script starts `tests/support/download_fixture.py`, launches the packaged app against it, and
drives it with real key and mouse events (it needs Screen Recording and permission to post events,
like `tools/test/capture_window.py`). It checks the saved bytes, the quarantine attribute, pause and
resume, Cmd-Shift-J and Cmd-J, Option-click, cancel / retry, the dangerous-file confirmation, quit
and relaunch with a Range resume, and writes screenshots to `target/downloads-app/`.

## C and Rust interface

`GustDownloadManagerRef` is an opaque handle. `NULL` means the shared manager.
`gust_downloads_create/destroy`, `_start`, `_info` (a plain struct), `_list_json`,
`_pause`, `_resume`, `_cancel`, `_retry`, `_remove`, `_clear_finished`, `_reveal`,
`_set_segment_options`, `_connection_stats` and `_set_event_callback` (one JSON object per event)
are declared in `platform/macos/net/downloads.h`. `GustDownloadInfo` ends with `connections` and
`segment_count`. `crates/gust-net/src/downloads.rs` wraps them as `downloads::Manager`, and
also exposes `sanitize_filename`, `parse_content_disposition`, `is_dangerous`,
`should_handle_response` and `SpeedMeter`.

Managers made through the C API deliver events on a private serial queue, not the
main queue, so no run loop is needed.

## Tests

```sh
cargo test --locked -p gust-net downloads
```

`crates/gust-net/src/tests/downloads.rs` covers the pure helpers and the speed meter.
`crates/gust-net/src/tests/downloads_segments.rs` covers segmented downloads: the speedup (4 connections
at 1 MB/s against 1), aggregate speed, ETA and connection counts, work stealing from a slow
piece, dropped and `503` pieces, retry exhaustion, the per-host limit, pause and relaunch in the
middle of a piece (each piece must be requested again from its saved position and never from
before it), forged piece lists, cancel, the size cap, and every misbehaving server in the
fallback list above (ETag changes, ignored Range, wrong Content-Range) plus servers that
must not be segmented (no ranges, weak ETag, Last-Modified only, chunked, small).
`tools/bench/bench_download.py` prints single against segmented throughput.
`crates/gust-net/src/tests/downloads_manager.rs` runs the manager against
`tests/support/download_fixture.py`, a loopback HTTPS server (Python 3 and the
macOS OpenSSL command, with a temporary certificate). The server supports Range and
If-Range, chunked bodies, dropped connections, a changing ETag, redirects and
`Content-Disposition` headers. It can throttle each connection (`rate`, and `rate0` for
a slow first piece) and misbehave on request (`breakeach`, `dropranged`, `flip`, `badrange`,
`lie`, `fail503`, `weak`, with `/__stats`, `/__reset` and `/__heal` for the tests). It logs
each request so the tests can check that resume sent the right `Range`. The manager trusts the fixture root for
loopback hosts only, through a test-only setter (`fixtureRootCertificate`) like
the one `net.m` uses. Both are compiled out of release builds (see `SECURITY.md`).
