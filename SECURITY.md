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
  redirect to another origin, and module requests must stay on the document's origin. Scripts
  and stylesheets may come from any HTTPS origin, directly or by redirect, but a public page
  may not load from, or be redirected to, a private-network address (see "Subresources").
  Conditional-request validators are dropped on a redirect.
- Authentication challenges other than server trust (Basic, Digest, NTLM, Negotiate,
  client certificates) are declined, so the user's saved credentials are never used.
- Cookies: see "Cookies" below. Plain fetches keep no jar and send none; the browsing session
  keeps an in-memory jar with its own rules. The system cookie store is never used.
- Bodies: 32 MiB for pages, 16 MiB per script, 2 MiB per stylesheet, 256 KiB per module, and
  48 MiB of external resources per page, measured after gzip, deflate or brotli decoding, so a
  decompression bomb stops at the limit. Request bodies are at most 1 MiB.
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

## Script policy

The browser process fetches; the sandboxed renderer decides what runs. The response's enforced
`Content-Security-Policy` header (`Report-Only` is never read) is forwarded to the renderer with
the document URL, and `crates/gust-render/src/csp.rs` evaluates it for every script:
`script-src`, `script-src-elem` and `script-src-attr` with the `default-src` fallback, `'self'`,
`'none'`, host and scheme sources with paths and wildcards, `'nonce-...'`,
`'sha256/384/512-...'`, `'unsafe-inline'`, `'unsafe-eval'`, `'strict-dynamic'` (a trusted script's
descendants are trusted and host lists are ignored), `'unsafe-hashes'` for attributes, several
policies (all must allow), `<meta>` policies from their position onwards, and a re-check of the
final URL after a redirect. A sandbox without `allow-scripts` and `allow-same-origin`, or a header
that cannot be parsed, still disables scripts outright (fail closed). Subresource Integrity
(`sha256/384/512`, several digests, the `crossorigin` requirement for cross-origin integrity) is
checked on the bytes the renderer will run.

Threat analysis of the change from "any CSP means no scripts" to "enforce the CSP":

- The browser process only forwards a string and a URL, so it gained no parsing surface. A
  compromised renderer has no network and no files, so evaluating the policy there gives it
  nothing, and it could already run any script it wanted inside its own sandbox.
- The old behaviour was safe but made every site with a CSP script-free. The new one is only as
  safe as the evaluator. It fails closed: an unparsable policy or a request it cannot classify
  blocks the script. Tests cover each source kind, the `strict-dynamic` and nonce rules and the
  fail-closed cases.
- Trusted Types: `csp.rs` answers the two questions the engine asks (may
  `trustedTypes.createPolicy(name)` create this policy under `trusted-types`, and does a policy
  have `require-trusted-types-for 'script'`), and `eval` and `Function` need `'unsafe-eval'`. The
  sink checks themselves live in the engine (`crates/gust-js/src/runtime/trusted_types.rs`),
  outside this work's files.
- Not enforced: `connect-src`, `img-src`, `frame-ancestors`, `report-uri` and `report-to`
  (nothing is ever reported to a site), and `Report-Only`. A page therefore gets fewer
  restrictions than a real browser applies for those directives. `form-action`, the page
  WebSocket origin rule and the stylesheet and media flags are unchanged.

## Subresources

- Scripts and stylesheets may be cross-origin (CDNs, and every large site), loaded **without
  credentials** unless the element says `crossorigin="use-credentials"`, and without a
  `Referer`. A `crossorigin` script is fetched with a CORS check (`gust_net::fetch::fetch_script`),
  so a page cannot read the bytes of a cross-origin script that did not opt in by guessing its
  `integrity` digest.
- A public page may not load from, or be redirected to, loopback, RFC 1918, link-local,
  unique-local or `.local`/`.internal` addresses (stops a hosted page probing the user's network
  and router). A page that is itself on a private address may. A public name that resolves to a
  private address (DNS rebinding) is not caught; see the risks below.
- Budgets: at most 64 external and 512 inline scripts, 16 MiB per script, 48 MiB of external
  resources per page. The earlier hard cap of 8 scripts is gone; the renderer's budget replaces
  it. Modules stay same-origin, depth 12, 32 requests, 256 KiB each, until the module loader
  gets credentials rules of its own.
- Scripts that script inserts at run time (`createElement('script')` appended to the document;
  never HTML-parsed or `innerHTML` ones) run under the same policy: an inline one needs a nonce
  or hash, an external one is checked as a non-parser-inserted request (so `'strict-dynamic'`
  trusts it), the browser fetches it with the rules above and the renderer re-checks integrity,
  size budget and, after a redirect, the final URL (an unparsable final URL is refused). At most
  256 per document and 64 per reply; modules are not supported this way.
- Scripts the policy refuses are reported as `Refused to ...` errors. `gust report <url>` prints
  how many scripts a page's policy refused (`scripts_blocked_by_policy`) separately from errors
  thrown by scripts that ran. `gust screenshot` and `gust measure` take a saved HTML file, which
  has no response headers, so they cannot apply a header policy or send cookies; use `gust
  report` for that, and `tools/compat/compat_corpus.py` does.

## Cookies

There is one in-memory cookie jar per browsing session (`crates/gust-net/src/cookies.rs`), owned
by the Rust `BrowserSession` and dropped when the process exits. Foundation cookie storage is off
everywhere. The browser process calls the jar through function pointers once per hop of a
request, so every redirect hop gets the right `Cookie` header and every `Set-Cookie` is captured.

- Rules: `Domain` (host-only unless given; a public suffix cannot be a cookie domain), `Path`,
  `Secure`, `HttpOnly`, `Max-Age` before `Expires`, `SameSite` with **Lax as the default**, the
  `__Secure-` and `__Host-` prefixes, a 400-day lifetime cap, and limits of 4096 bytes per cookie,
  1024 bytes of name plus attributes, 50 cookies per registrable domain and 3000 in all, with
  oldest-first eviction.
- Third-party requests (subresources and fetches whose top-level site differs from the URL's
  registrable domain, using a curated public suffix table) send **no** cookies and store
  **none**. This is stricter than browsers that still allow third-party cookies: it removes
  cross-site tracking and subresource CSRF, and `SameSite=None` has no effect on them.
- Navigations: `Lax` cookies are sent on top-level GET navigations; `Strict` cookies are withheld
  when the navigation was initiated from another site (the initiator is passed down from the
  browser's link click; a redirect chain that left the site counts as cross-site). Top-level
  responses may always set cookies, so consent redirects (`consent.youtube.com`) keep working.
- `document.cookie`: the browser hands the renderer a snapshot of the cookies a script may read
  (no `HttpOnly`); writes are queued and returned with the renderer's reply, and the browser
  applies each one through the jar for the document's own URL, so a compromised renderer can do
  no more than the page's script. At most 64 writes per reply, 64 KiB each.
- Plain `gust_net::net::fetch` calls keep no jar and send no cookies.

## Fetch and CORS

`gust_net::fetch::fetch(&FetchRequest) -> FetchResponse` is the network-layer implementation of
`fetch()` and `XMLHttpRequest`: modes `cors` (default), `no-cors` (opaque response, simple methods
only) and `same-origin`; credentials `omit`, `same-origin` (default) and `include`; redirects
`follow` (at most 10, each hop re-checked), `manual` and `error`; the eight referrer policies
(default `strict-origin-when-cross-origin`, fragments and credentials always stripped); `Origin`
on every cross-origin or non-GET request, `null` after a cross-origin redirect.

- The browser process makes one native exchange per hop (`rustweb_request`) and Rust follows the
  redirects, so CORS is checked on every hop. `Authorization` is dropped when a redirect changes
  origin; 301/302 after POST and 303 become GET without a body.
- Non-simple requests send an `OPTIONS` preflight (`Access-Control-Request-Method` and
  `-Headers`) that must return 2xx and permit the method and each header; results are cached per
  (origin, URL, credentials) for `Access-Control-Max-Age` (default 5 s, cap 600 s). `*` is never
  accepted for credentialed requests.
- Forbidden request headers (`Cookie`, `Host`, `Origin`, `Referer`, `Sec-*`, ...) and methods
  (`CONNECT`, `TRACE`, `TRACK`) are refused or dropped; a script cannot set a `Cookie` header.
- A cross-origin response is readable only if `Access-Control-Allow-Origin` names the document's
  origin (or `*` without credentials), and only the CORS-safelisted response headers plus
  `Access-Control-Expose-Headers` are visible; `Set-Cookie` is never visible.
- Cookie credentials follow the cookie rules above: no cookie travels to another *site*, even with
  `credentials: "include"` and a permissive server. This is deliberately stricter than the web
  platform.
- The same private-network, size (1 MiB request, 32 MiB response) and TLS rules as every other
  request apply, because the native exchange is the same code.
- Not implemented: streaming bodies, `keepalive`, `cache` modes, cancellation mid-flight and
  service workers. The renderer-to-browser round trip that a script-initiated `fetch()` needs is
  not wired up here; it would reuse the module-import pattern in `platform/macos/window/app.m`
  (see `docs/ARCHITECTURE.md`) and belongs with the Web API work.

## User-Agent

`useragent.rs` builds an explicit mobile-Safari-compatible `User-Agent` with a `Gust/x.y` token.
`GUST_USER_AGENT` overrides it everywhere; a built-in per-site table and `GUST_UA_SITES`
(`suffix=mobile|desktop,...`) pick a profile for one site and its subdomains. `navigator.userAgent`
reports the same string. `Accept-Language` is fixed, and no `Sec-CH-UA*` or `Sec-Fetch-*` header
is sent, so the browser exposes no more fingerprint than the one string. Overriding it is a user
choice and weakens no check.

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
- **`document.cookie` is a snapshot.** A script sees the cookies from when the document opened
  plus its own writes (keyed by name only); a cookie the server sets later in the document's
  life is not visible until the next navigation.
- **The public suffix table is curated, not complete.** `cookies.rs` carries the common suffixes
  (ccTLD second levels, hosting platforms) rather than the whole list, so an uncommon suffix may
  be treated as a registrable domain. That can only make third-party detection too loose between
  two sites under one unlisted suffix.
- **A DNS name that resolves to a private address is not caught** by the private-network check
  (it matches the host text, not the resolved address), so DNS rebinding can still reach a local
  service with an unauthenticated GET.
- **CSP coverage is partial** (see "Script policy"): directives other than the script ones are
  not enforced and violations are not reported to the site.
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
