# Security notes

This file records the networking, security and sandboxing audit of the transport layer
(`crates/gust-net/src/net.rs`, `platform/macos/net/net.m`, `crates/gust-net/src/socket.rs`, `platform/macos/net/socket.m`, `platform/macos/net/page-socket.*`,
`platform/macos/net/modules.*`, `crates/gust/src/apple.rs`) and the risks that remain. Each fixed issue has a
regression test under `tests/support/`.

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
- Every `extern "C"` function in `crates/gust/src/apple.rs` refuses null pointers, non-UTF-8 text and
  oversized lengths, and the ones that run renderer code are wrapped in `catch_unwind`.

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
- **Fixture trust is compiled into release builds.** The test-anchor path exists only for
  requests that pass a fixture root, which only tests do, and it refuses non-loopback
  hosts. Removing it from release builds would need a build flag.
- **The cache is process-wide, not partitioned by top-level site.** Two documents on
  different sites that load the same subresource share one cache entry. This is
  detectable timing, as in browsers before cache partitioning.
- **Live-network behavior was not tested.** DNS failure, offline, captive portals, proxy
  settings and real certificate chains are covered only by the typed-error mapping and the
  local fixture. The WebSocket verifier needs internet access and a signed bundle, so the
  origin check added to `page-socket.m` was compiled but not run.
- **Punycode and IDN display.** Hosts are compared in the form `NSURL` normalizes them to.
  The address bar shows what the user typed, so a look-alike IDN host is not flagged.
