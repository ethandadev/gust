# Downloads manager

`native/downloads.m` and `native/downloads.h` hold a self-contained downloads
backend. It has no UI. `app.m` and `chrome.m` call it, and `net.m` hands it
responses that should be saved rather than shown. `src/downloads.rs` binds the
same C API for Rust callers and the tests.

## What it does

| Area | Behavior |
| --- | --- |
| Transport | HTTPS only. Redirects must stay on HTTPS and carry no credentials, with at most 10 hops. URLs with `user:pass@`, whitespace or control characters are refused. The system trust store decides certificate validity. |
| Streaming | Bytes are written to disk as they arrive. Only the current network chunk is in memory. |
| Partial files | The body goes to `<name>.download` (created `0600` with `O_EXCL`). When the transfer is whole, the file is flushed, set to `0644`, quarantined and renamed to its final name. |
| Final name | Taken from `Content-Disposition` (`filename*` per RFC 5987 first, then `filename`, including RFC 2047 words and raw UTF-8), then the caller's suggested name, then the last URL path component. The name is reduced to one safe component. See "Names" below. |
| No overwrite | A name is claimed atomically. If `name` or `name.download` exists, the manager uses `name (1)`, `name (2)`, and so on (`data (1).tar.gz` for tarballs). The final rename uses `renamex_np(RENAME_EXCL)`, so a file that appears at the last moment is still not replaced. |
| Resume | Pause, failure and relaunch all keep the partial file. Resume sends `Range: bytes=N-` plus `If-Range: <strong ETag or Last-Modified>`. A `206` must start at N. A `200` (range ignored, or the file changed) restarts at byte 0. A `416` completes the file if N equals the length and restarts otherwise. With no strong validator the manager restarts instead of guessing. |
| Quarantine | `com.apple.quarantine` is set before the rename, so the final name never exists unmarked. `item.quarantined` reports whether it stuck. A failure to quarantine does not discard the file. |
| Danger flag | `item.dangerous` is set for executable and script-like extensions (`app`, `pkg`, `dmg`, `command`, `sh`, `exe`, `jar`, `js`, macro Office files and more) and MIME types. It is a hint for the UI. The manager never opens files. |
| Speed and ETA | Averaged over a 5 second window, decimated to 10 samples per second. A stalled transfer decays to 0 B/s, and ETA is `-1` (unknown). |
| Persistence | The list is written as JSON to `~/Library/Application Support/Gust/downloads.json` (`0600`, written through a temporary file and renamed). It is read back on launch as untrusted input, and sizes are re-read from the partial files. A download that was running at quit comes back **paused**. The manager never restarts it by itself. |
| Caps | 4 concurrent transfers by default (1 to 16). Extra downloads wait as `queued` and start in order. At most 100 unfinished downloads, 1000 listed entries, and 16 GiB per file by default. The size limit is checked from `Content-Length`, from `Content-Range`, and as bytes arrive when there is no length. The free-space check runs when the length is known. State files over 8 MiB are ignored. |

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

- **`build.rs` / `src/main.rs`**: `native/downloads.m` is compiled and `mod downloads;` is declared.
- **`native/net.m`**: in `acceptResponse:`, before the `maxBodyBytes` check, a main-document
  response (`formOrigin == nil`) is offered to `GustDownloadsClaimResponse(http, nil)`. When the
  manager claims it, the buffered fetch is cancelled with `GustDownloadHandedOffMessage`. Nothing in
  `src/net.rs` changed. `GustDownloadsClaimResponse` does nothing until the browser window opts in,
  so `gust fetch` and the other headless commands still print bodies.
- **`native/app.m`**:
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
- **`native/chrome.m`**: `GustDownloadsController` and its popover. The button appears with the
  first download and the popover opens by itself when one starts. Rows show the file's icon
  (`iconForFile:` once it exists, `iconForFileType:` before), `X of Y, speed, time left`, and the
  buttons from the table below. Dangerous files get an orange row and a warning badge. A toast
  ("Download complete" or the failure) appears at the lower right for 5 or 7 seconds, with a
  Show in Finder button. Newest downloads are at the top.
- **Keyboard and menu**: Cmd-Shift-J (Window > Downloads, also in the toolbar menu) and Cmd-J
  toggle the popover. Cmd-J is handled in `GustChromeView -performKeyEquivalent:` and in the
  popover's root view, because the popover is its own key window while open.
- **`native/Info.plist`** has `NSDownloadsFolderUsageDescription`.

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
  the page, not the anchor's attributes, and `src/render/**` and `src/js/**` are not part of this
  wiring. Option-click and the context menu cover the same need.
- A `POST` response that is an attachment is not repeated by the manager (see above).

### Testing hooks

These environment variables exist for scripted runs. Do not set them in normal use.

| Variable | Effect |
| --- | --- |
| `GUST_DOWNLOAD_DIR` | Absolute path. The shared manager saves here instead of `~/Downloads`. |
| `GUST_DOWNLOAD_STATE` | Absolute path of the saved list. Default is `<dir>/.gust-downloads.json` when `GUST_DOWNLOAD_DIR` is set. |
| `GUST_TEST_FIXTURE_ROOT` | Path to a DER root certificate. The browser window and the manager trust it, **for loopback hosts only**. |

### Checking it in the real app

```
./scripts/package.sh
python3 scripts/verify_downloads_app.py
```

The script starts `tests/support/download_fixture.py`, launches the packaged app against it, and
drives it with real key and mouse events (it needs Screen Recording and permission to post events,
like `scripts/capture_window.py`). It checks the saved bytes, the quarantine attribute, pause and
resume, Cmd-Shift-J and Cmd-J, Option-click, cancel / retry, the dangerous-file confirmation, quit
and relaunch with a Range resume, and writes screenshots to `target/downloads-app/`.

## C and Rust interface

`GustDownloadManagerRef` is an opaque handle. `NULL` means the shared manager.
`gust_downloads_create/destroy`, `_start`, `_info` (a plain struct), `_list_json`,
`_pause`, `_resume`, `_cancel`, `_retry`, `_remove`, `_clear_finished`, `_reveal`
and `_set_event_callback` (one JSON object per event) are declared in
`native/downloads.h`. `src/downloads.rs` wraps them as `downloads::Manager`, and
also exposes `sanitize_filename`, `parse_content_disposition`, `is_dangerous`,
`should_handle_response` and `SpeedMeter`.

Managers made through the C API deliver events on a private serial queue, not the
main queue, so no run loop is needed.

## Tests

```sh
cargo test --locked downloads
```

`tests/support/downloads.rs` covers the pure helpers and the speed meter.
`tests/support/downloads_manager.rs` runs the manager against
`tests/support/download_fixture.py`, a loopback HTTPS server (Python 3 and the
macOS OpenSSL command, with a temporary certificate). The server supports Range and
If-Range, chunked bodies, dropped connections, a changing ETag, redirects and
`Content-Disposition` headers. It logs each request so the tests can check
that resume sent the right `Range`. The manager trusts the fixture root for
loopback hosts only, through a test-only setter (`fixtureRootCertificate`) like
the one `net.m` uses.
