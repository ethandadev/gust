# Security

## Reporting a vulnerability

Please report security problems privately through GitHub private vulnerability reporting:
open the repository's **Security** tab and choose **Report a vulnerability**. Do not open a
public issue or pull request for a suspected vulnerability.

Include the commit or version, the macOS version, what you did, what you expected and what
happened. A page, URL or file that reproduces the problem is the most useful thing you can send.
Gust is a young project with no release process or support window, so there is no fixed response
time. Reports are read and handled as soon as practical, and please give a confirmed issue time to
be fixed before describing it in public.

In scope: the browser and renderer processes, the transport and cache, the downloads manager,
the sandbox and entitlements, and the packaging script. Out of scope: anything that needs a
modified build (including a build made with the `test-hooks` feature, see below), local access to
the user's account, or a flaw in macOS itself.

## Security notes

This part records the networking, security and sandboxing audit of the transport layer
(`crates/gust-net/src/net.rs`, `platform/macos/net/net.m`, `crates/gust-net/src/socket.rs`,
`platform/macos/net/socket.m`, `platform/macos/net/page-socket.*`, `platform/macos/net/modules.*`,
`crates/gust/src/apple.rs`) and the risks that remain. Each fixed issue has a regression test under
`crates/gust-net/src/tests/`. `docs/ARCHITECTURE.md` describes the process and trust boundaries.

## What the transport guarantees

- Only `https` URLs without userinfo, with a port from 1 to 65535, a plain ASCII-or-IDN host
  (no `%XX` escape of an ASCII byte) and at most 32 KiB are loaded. Everything else fails
  before a connection is made.
- Server trust uses the system policy, including hostname evaluation. The only trust
  override is a test anchor that Rust tests pass in, and it applies to loopback hosts only.
- TLS 1.2 or newer, for fetches, browser sessions, and both WebSocket transports.
- Redirects: at most 10, `https` only, none carries credentials, a form POST may not
  redirect to another origin, and script, stylesheet and module requests must stay on the
  document's origin. Conditional-request validators are dropped on a redirect.
- Authentication challenges other than server trust (Basic, Digest, NTLM, Negotiate,
  client certificates) are declined, so the user's saved credentials are never used.
- Cookies: plain fetches keep no jar and send none. The browsing session keeps an
  in-memory jar that accepts cookies only from the main document domain.
- Bodies: 32 MiB for pages, 256 KiB for scripts, stylesheets and modules, measured after
  gzip, deflate or brotli decoding, so a decompression bomb stops at the limit.
- Timeouts: 10 s idle, 30 s total for pages, 10 s total for subresources.
- Errors carry a stable kind (`ErrorKind`) and a short title and hint for the interface.
- The in-memory HTTP cache stores only complete 200 GET responses to `https` URLs, up to
  8 MiB each, 256 entries and 64 MiB in all. It honors `no-store`, `no-cache`, `max-age`,
  `Expires`, `Age` and heuristic freshness, refuses any `Vary` other than
  `Accept-Encoding`, revalidates with `ETag` and `Last-Modified`, drops the entry for a
  URL that receives a form POST and never stores the POST result, and re-applies every
  policy (origin, MIME type, size, CSP flags) to a cached response.
- Test-only trust hooks are compiled out of release builds (next section).
- Every `extern "C"` function in `crates/gust/src/apple.rs` refuses null pointers, non-UTF-8 text and
  oversized lengths, and the ones that run renderer code are wrapped in `catch_unwind`.

## Test hooks

Scripted tests need to drive the real window and the loaders against a local HTTPS server whose
certificate authority is not in the system trust store. For that the native code has a few
test-only hooks: the `GUST_TEST_FIXTURE_ROOT` environment variable read by the app,
`gust_set_test_fixture_root` in `net.m`, `GustDownloadManager.fixtureRootCertificate` and
`gust_downloads_set_fixture_root` in `downloads.m`, and the per-request fixture anchor that the
Rust loaders pass to `net.m`, `socket.m` and `downloads.m`. Each adds one extra root, for loopback
hosts only, and keeps the normal TLS policy including hostname checks.

They are controlled by the compile-time switch `GUST_TEST_HOOKS` (`platform/macos/test-hooks.h`):

- It is 1 in debug and test builds, so `cargo test` and `cargo build` keep working with the
  fixtures.
- It is 0 in a release build, unless the `test-hooks` cargo feature is on. A release app ignores
  `GUST_TEST_FIXTURE_ROOT`, the setters do nothing, the downloads manager does not implement its
  certificate challenge handler, and the loaders drop any anchor a caller passes. The strings
  `GUST_TEST_FIXTURE_ROOT` and `fixtureRootCertificate` are absent from the release binary.
- `tools/package/package.sh --test-hooks` builds a hooks app into a separate directory
  (`target/test-hooks/release/Gust.app`) for the app-driving scripts in `tools/`
  (`verify_downloads_app.py`, `perf_scroll.py`, `perf_modules.py`). Never distribute that bundle.
- `cargo test --release` fails the fixture tests unless it is given `--features test-hooks`
  (`cargo test --release -p gust-net --features test-hooks`). That failure is the check that a
  release build really does ignore the hooks.

## Risks that remain

### Medium

- **The main app is not sandboxed.** The renderer XPC service has only
  `com.apple.security.app-sandbox` (a test asserts this), but the browser process that does
  all networking runs unsandboxed. A bug in the transport, in `AVKit` media handling or in
  the AppKit shell therefore has full user privileges. Sandboxing the main app would break
  the documented `verify-renderer` workflow that reads a file from outside the sandbox, so
  this needs a design decision rather than a quiet entitlement change.
- **Certificate revocation is soft-fail, and Certificate Transparency is not enforced.**
  This is the system's default for `NSURLSession`, and the transport does not expose a
  stricter mode. A stolen but unexpired certificate for a site keeps working until the
  system learns of it.
- **`SameSite` cookies cannot distinguish a cross-site link click from a typed address.**
  The loader cannot learn what initiated a top-level navigation, so it sets
  `mainDocumentURL` to the navigated URL. A `SameSite=Strict` cookie is then sent when a
  page on another site links to the site. Subresource and form requests use the
  document's URL and are correct. Fixing this needs the initiator passed down from
  `platform/macos/window/app.m`.
- **Origin checks in `platform/macos/window/app.m` are weaker than the ones in the loader.**
  `sameHTTPSOrigin` in `app.m` does not check the port range or userinfo itself; the
  loaders do, so a bad URL still fails, but only after the check passes. It is outside
  this audit's files, and the page WebSocket now enforces the document origin on its own.
- **Module graphs can block for a long time.** A graph may make 32 requests, each with a
  10 s budget, and they run synchronously. A hostile same-origin server can hold a load
  for a while. The limits bound the work but not the wall-clock time. Imports are now
  requested in parallel (speculatively, as each module arrives), which shortens an honest
  load a lot but keeps the same limits: same-origin only, depth 12, at most 32 requests
  started, and the sequential walk still decides what is accepted and which error is
  reported. A hostile server that answers each request after nearly the full budget now
  costs about one budget per graph level rather than per module.

### Low

- **HTTP/2 is automatic and unverified.** `NSURLSession` negotiates `h2` with ALPN and the
  `GUST_NET` timing line reports the protocol, but no HTTP/2 server was available to test
  against, so the negotiated protocol is only observed, not asserted.
- **The cache is process-wide, not partitioned by top-level site.** Two documents on
  different sites that load the same subresource share one cache entry. This is
  detectable timing, as in browsers before cache partitioning.
- **Live-network behavior was not tested.** DNS failure, offline, captive portals, proxy
  settings and real certificate chains are covered only by the typed-error mapping and the
  local fixture. The WebSocket verifier needs internet access and a signed bundle, so the
  origin check added to `page-socket.m` was compiled but not run.
- **Punycode and IDN display.** Hosts are compared in the form `NSURL` normalizes them to.
  The address bar shows what the user typed, so a look-alike IDN host is not flagged.
