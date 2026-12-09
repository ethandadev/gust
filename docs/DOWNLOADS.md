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

## Hooking it in

The build change is already in this branch: `build.rs` lists `native/downloads.m`
and `src/main.rs` has `mod downloads;`.

### `native/net.m` (about 5 lines)

At the top:

```objc
#import "downloads.h"
```

In `-URLSession:dataTask:didReceiveResponse:completionHandler:`, add one branch to
the existing `if / else if` chain, directly before the
`else if (http.expectedContentLength > (int64_t)maxBodyBytes)` branch. The
script branch before it already excludes script fetches, so this only sees main
documents:

```objc
    } else if (http != nil && GustDownloadsClaimResponse(http, nil)) {
        // An attachment or a type Gust cannot display: the downloads manager now owns it.
        self.failure = GustDownloadHandedOffMessage;
    } else if (http.expectedContentLength > (int64_t)maxBodyBytes) {
```

The existing `if (self.failure != nil) { completionHandler(...Cancel); return; }`
then stops the buffered fetch. The Rust loader reports the failure text through
`gust_set_error`, and `app.m` already shows `page.error` in the status bar, so
the user sees "This file is being downloaded." instead of a page. Nothing in
`src/net.rs` has to change.

`GustDownloadsClaimResponse(response, nil)` does nothing until the browser
window opts in (next section). This keeps `gust fetch` and the other headless
commands printing bodies instead of writing to `~/Downloads`. It only claims `2xx`
responses (not `204`), so error pages still show.

### `native/app.m` (about 10 lines)

```objc
#import "downloads.h"
```

In `gust_run_browser`, before `[NSApp run]`:

```objc
        GustDownloadsEnableNavigationClaims();
        [GustDownloadManager sharedManager].eventHandler = ^(GustDownloadItem *item, GustDownloadEventKind kind) {
            [browser downloadsChanged:item kind:kind];   // main queue; chrome.m updates its list
        };
```

On `GustBrowser`, so the final list is saved at quit:

```objc
- (void)applicationWillTerminate:(NSNotification *)notification {
    (void)notification;
    [[GustDownloadManager sharedManager] invalidate];
}
```

For a link with a `download` attribute or a "Save Link As" menu item, call
`startDownloadWithURL:suggestedName:error:` directly. It accepts only `https`
URLs, and `error.localizedDescription` is suitable for the status bar.

The first save into `~/Downloads` can raise a macOS privacy prompt. Adding
`NSDownloadsFolderUsageDescription` to `native/Info.plist` sets its wording.

### `native/chrome.m` (the downloads list)

Build rows from `[[GustDownloadManager sharedManager] downloads]` and redraw
from `downloadsChanged:kind:`. Use `item.stateName` and the fields above:

```objc
NSString *line = [NSString stringWithFormat:@"%@  %@ of %@  %@/s  %@",
    item.filename.length ? item.filename : item.URLString,
    [NSByteCountFormatter stringFromByteCount:item.receivedBytes countStyle:NSByteCountFormatterCountStyleFile],
    item.totalBytes >= 0 ? [NSByteCountFormatter stringFromByteCount:item.totalBytes countStyle:NSByteCountFormatterCountStyleFile] : @"unknown size",
    [NSByteCountFormatter stringFromByteCount:(int64_t)item.bytesPerSecond countStyle:NSByteCountFormatterCountStyleFile],
    item.etaSeconds >= 0 ? [NSString stringWithFormat:@"%.0f s left", item.etaSeconds] : @""];
```

Button mapping:

| State | Buttons |
| --- | --- |
| `downloading`, `queued` | Pause, Cancel |
| `paused` | Resume, Cancel |
| `failed` | Retry (or Resume, same call), Remove (show `item.error`) |
| `cancelled` | Retry, Remove |
| `completed` | Show in Finder (`revealDownloadInFinder:`), Remove |

When `item.dangerous` is set, show a warning on the row. Ask before any "Open"
action that you add. The manager does not open files. "Clear" calls `-clearFinished`.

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
