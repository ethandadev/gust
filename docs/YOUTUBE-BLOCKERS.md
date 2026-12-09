# YouTube blockers

Investigation of everything that stops `https://www.youtube.com/` (home) and
`https://www.youtube.com/watch?v=dQw4w9WgXcQ` from working in Gust. Nothing in
`src/`, `native/`, `scripts/` or the build was changed; this file is the only
deliverable. Measured on 2026-12-09, macOS 26.6.2, Apple M3 Max, repo at e55d58d
(`cargo build --release --locked`), logged out, no cookies, IP in Brazil (no
consent redirect observed).

## Headline findings

1. **Today Gust runs zero YouTube JavaScript in the window.** The response CSP
   (`script-src ... 'nonce-...' 'strict-dynamic'` plus `require-trusted-types-for
   'script'`) makes `RestrictsScripts()` return YES, so `scriptsAllowed` is NO. What
   you see is YouTube's server-rendered skeleton: grey boxes on home, a black player
   rectangle plus spinner on the watch page. Layout and CSS of that skeleton already
   render fine, so CSS is not the first problem.
2. **Even with the policy fixed, the app cannot load.** The base script is 1.93 MB
   (mobile `c3_base.js`) against a 256 KiB subresource cap, and 9.9 MB on the desktop
   site against a 4 MiB engine source cap. Raising the limits only moves you to a
   lexer bug (`a?.5:c`), a parser nesting cap of 64, then a missing-API chain.
3. **The user agent decides which YouTube you get.** Gust's native CFNetwork-style UA
   is redirected `www.youtube.com` -> `m.youtube.com` (302). That is the ES5 "c3"
   mobile web app (1.9 MB). A Safari UA gets the 957 KB desktop page with a 9.9 MB
   Polymer/"kevlar" app that needs Shadow DOM, custom elements, BigInt and more. The
   mobile app is the only realistic target.
4. **With limits raised and 9 batches of stubs in a scratch copy, the mobile base
   script boots without an uncaught exception**, but the app then stalls silently: it
   registers `DOMContentLoaded`/`load` listeners, they run, and nothing renders and
   the initial data is never consumed. That final stall (B31) is an unknown-size
   async debugging job and the largest schedule risk.
5. **The logged-out home feed has no videos.** `ytInitialData` for `FEwhat_to_watch`
   contains zero `videoRenderer`s, only a "Try searching to get started" nudge. The
   "real thumbnails and titles" milestone therefore has to target search results
   (`/results?search_query=`: 21 `videoWithContextRenderer`s and 123 `i.ytimg.com`
   thumbnails in the HTML Gust receives), not the home page.
6. **Playback is gated by YouTube's server protocol, not just by Gust.** On the watch
   page only one format has a URL: itag 18 (360p, `avc1.42001E` + `mp4a.40.2`, muxed
   progressive MP4) and its URL is behind a `signatureCipher` plus an `n` parameter,
   both computed by the player JavaScript (2.98 MB `base.js`). All 26+ adaptive
   formats (H.264 / VP9 / AV1 / Opus) have **no URL at all**; they are only reachable
   through `serverAbrStreamingUrl` (SABR, protobuf over HTTP) which needs a PO token
   for real use. So the only plausible first playback is itag 18 through the native
   player, not MSE.
7. **The Mac can decode the codecs, Gust's pipeline cannot feed them.** H.264, HEVC
   and AV1 have hardware decode on this M3 Max (AV1 only on M3 and later); VP9 needs
   `VTRegisterSupplementalVideoDecoderIfAvailable`. AVFoundation cannot open WebM at
   all (`video/webm`, `audio/webm`, `opus` all report unplayable), so VP9/Opus
   requires Gust's own WebM demux. Gust's MSE supports one SourceBuffer, MP4 only.

## Evidence legend

* **[R]** reproduced running the real YouTube script in a scratch copy of the engine
  (limits raised, instrumentation added, API stubs prepended; scratch only, never in
  the repo).
* **[P]** reproduced on the stock release binary with the probes below.
* **[C]** established by reading the source (file named).
* **[N]** observed on the network with `curl` / `gust fetch`.

Sizes are focused engineering days: S <= 2, M 3-5, L 6-12, XL 13+.

## Repro kit

```sh
cargo build --release --locked            # -> ./target/release/gust
GUST=./target/release/gust
UA_GUST='gust/1 CFNetwork/3860.200.71 Darwin/25.6.0'   # what native/net.m sends
UA_SAFARI='Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15'
W=${TMPDIR:-/tmp}/ytrecon; mkdir -p $W

# Pages exactly as Gust receives them (note: `gust fetch` follows the UA redirect)
$GUST fetch https://www.youtube.com/ > $W/home.html
$GUST fetch 'https://www.youtube.com/watch?v=dQw4w9WgXcQ' > $W/watch.html
$GUST fetch 'https://www.youtube.com/results?search_query=rust' > $W/results.html

# Engine probe: evaluates an expression and prints it through an uncaught error
probe() { python3 -I - "$1" > $W/p.js <<'EOF'
import json, sys
print('var __r; try { __r = eval(%s); } catch (e) { __r = "THROW " + e; } throw new Error("R:" + __r);' % json.dumps(sys.argv[1]))
EOF
$GUST js $W/p.js 2>&1 | sed 's/.*R://'; }

# Page-environment probe: same idea inside the page; `gust measure` prints "page script: ..."
pageprobe() { printf '<!doctype html><body><script>var __r; try { __r = (function(){ return %s })(); } catch (e) { __r = "THROW " + e; } throw new Error("R:" + __r);</script></body>' "$1" > $W/p.html; $GUST measure $W/p.html 2>&1 | grep -o 'R:.*' ; }

# Extract the external scripts of a fetched page and download them
BASEJS=$(grep -o 'id="base-js"[^>]*src="[^"]*"' $W/home.html | sed 's/.*src="//; s/"$//')
curl -sS --compressed -A "$UA_SAFARI" -o $W/c3_base.js "$BASEJS"
```

Examples: `probe 'typeof DataView'` prints `undefined`; `pageprobe 'typeof location'`
prints `R:undefined`.

## The blocker chain, in the order the page hits them

"First failing symptom" is what you see at that step. B01-B06 are policy and
pipeline; B07-B17 are the JS engine; B18-B31 are the web platform the app needs
before it can boot; B32-B35 are content and rendering; B36-B43 are media and
anti-bot. A dependency chain, not a priority list: later items are only reachable
after the earlier ones are removed.

### Pipeline and policy

| # | Blocker | Class | Size | Evidence and repro |
|---|---------|-------|------|--------------------|
| B01 | **UA redirect.** The default NSURLSession UA gets `www.youtube.com` -> 302 `m.youtube.com`. Gust gets the 357 KB mobile (ES5 "ytmweb c3") page. Desktop (Safari UA) is a different, far heavier app. Decide the UA deliberately (an iPhone Safari UA keeps you on mobile) and expose it. | networking / anti-bot | S | [N] `curl -sS -o /dev/null -D - -A "$UA_GUST" https://www.youtube.com/ \| grep -i -E '^(HTTP\|location)'` -> `302` / `location: https://m.youtube.com/`. `wc -c $W/home.html` -> 357,895 B vs `curl -A "$UA_SAFARI" --compressed https://www.youtube.com/ \| wc -c` -> ~957 KB. |
| B02 | **CSP disables every script.** `Content-Security-Policy: ... script-src 'report-sample' 'nonce-X' 'unsafe-inline' 'strict-dynamic' https: http: 'unsafe-eval'` plus `require-trusted-types-for 'script'`. `RestrictsScripts()` returns YES for any `script-src`/`default-src`/`require-trusted-types-for`, so the window sets `scriptsAllowed = NO`. Needed: nonce matching (and `strict-dynamic` propagation to scripts inserted by trusted scripts), and either implement or knowingly ignore Trusted Types enforcement. | engine feature (security policy) | M | [C] `native/net.m` `RestrictsScripts`, `src/render.rs` `has_meta_csp`. [N] `curl -sI -A "$UA_GUST" https://m.youtube.com/ \| grep -i content-security-policy`. [P] lab-only `browsemeta` command (not in repo) printed `restricts_scripts=true restricts_media=true` for `/`, `/watch?v=...`, `/results?...` and `false` for example.com. `gust screenshot`/`measure` ignore headers, which is why `docs/COMPAT-REPORT.md` calls youtube "pass". |
| B03 | **`async` and `integrity` scripts are dropped entirely; only `defer` is ordered.** YouTube mixes plain, `defer` (watch-page `base-js`) and dynamically inserted scripts. Needs real async/defer scheduling and (at least) tolerating integrity. | DOM / engine | S | [C] `src/render/dom.rs::scripts()`. [N] `grep -o '<script[^>]*>' $W/watch.html \| grep -c defer` -> 1. |
| B04 | **Script count and size caps.** Only the first 8 external scripts / 4 modules are collected (`src/apple.rs`); 64 scripts total; each subresource body <= 256 KiB (`native/net.m maxSubresourceBodyBytes`, `src/render.rs provide_script`); 10 s per-subresource deadline. Mobile base.js is ~1.93 MB (1,931,002 B when first measured, 1,931,529 B later; it changes per deploy), player base.js 2,983,893 B, desktop `kevlar_base.js` 9,875,047 B. | networking / pipeline | M | [P] lab `subres` command (not in repo) on the live URLs: `scheduler.js` OK 9,519 B, `fetch_polyfill.js` OK 19,400 B, mobile base.js `ERR Response too large: script response body exceeds 256 KiB`. [N] sizes: `wc -c $W/c3_base.js`. Remove the per-script cap for trusted script origins and stream the body to the renderer rather than through a 256 KiB path. |
| B05 | **Same-origin-only subresources.** Redirects must stay on the document's HTTPS origin; content-type must be JS/CSS; status 2xx. Desktop pulls scripts from `www.youtube.com` (fine) but the player, `i.ytimg.com` thumbnails, `fonts.gstatic.com`, `googlevideo.com` media and `/youtubei/v1/*` XHR are cross-origin or need CORS. | networking | M | [C] `native/net.m`. [P] lab `subres https://m.youtube.com/ https://www.youtube.com/s/desktop/.../scheduler.js` -> `ERR Blocked by security policy: script URL must share the document's HTTPS origin`. |
| B06 | **Cookie/session policy.** Plain `fetch` keeps no cookies; the browser session uses an ephemeral store with `OnlyFromMainDocumentDomain`. YouTube sets `YSC`, `VISITOR_INFO1_LIVE`, `__Secure-*` cookies with `Secure; SameSite=none; Partitioned`, and `/youtubei/v1/*` requests need `visitorData` and (for non-trivial use) `SOCS`/consent cookies. | networking | M | [C] `native/net.m`; [N] `curl -D - -A "$UA_SAFARI" https://www.youtube.com/ \| grep -i set-cookie`. |

### JavaScript engine

| # | Blocker | Class | Size | Evidence and repro |
|---|---------|-------|------|--------------------|
| B07 | **Engine hard limits.** Source 4 MiB, 131,072 tokens, nesting 64, 3,000,000 steps per eval, 262,144 objects, 65,536 properties, 16 MiB storage, call depth 400, 1 MiB strings. The mobile base.js hits "token count" first, the desktop one "source size". | engine | M | [P] `$GUST js $W/c3_base.js` -> `JavaScript resource limit exceeded: token count`; `probe` of 70 nested parens -> `parser nesting`. [R] after raising limits in the scratch copy the script runs in 0.1-0.7 s, so the headroom costs little; the limits need to become budgets, not constants. Real fix includes a GC/memory story: `MAX_OBJECTS` is a hard cap. |
| B08 | **Lexer bug: `a?.5:c` is lexed as optional chaining.** `?.` followed by a digit must be `?` then a number. YouTube's minified code contains `...?.5:...`. | engine | S | [P] `probe 'var c=1,a=null; a?.5:c'` -> `SyntaxError at byte ...: expected a property name`. [R] mobile base.js SyntaxError at byte 530,194. |
| B09 | **Parser nesting limit 64** rejects minified YouTube code (deeply nested IIFEs and call chains). | engine | S | [R] hit right after the lexer fix. [P] `probe` nesting case above. |
| B10 | **BigInt missing** (literal `5n` is a SyntaxError, `BigInt` undefined). 54 references in the player `base.js`; used by the PO-token / crypto paths and protobuf varint code. | engine | L | [P] `probe 'BigInt(5)'`, `probe '5n'`. [N] `grep -o BigInt player_base.js \| wc -l` -> 54. |
| B11 | **Typed arrays are almost absent.** Only `Uint8Array` and `Float32Array` exist; no `Int8/16/32`, `Uint16/32`, `Uint8Clamped`, `Float64`, `BigInt64`, `DataView`, `SharedArrayBuffer`, `Atomics`; `Uint8Array` lacks `subarray`, `slice`, `set`, `from`; `new Float32Array(arrayBuffer)` throws "value is not iterable" (no views over `ArrayBuffer`). Used by every protobuf/MP4/crypto path (player `base.js`: 42 `DataView`). | engine | L | [P] `probe 'new Uint32Array(4).length'`, `probe 'typeof DataView'`, `probe 'typeof new Uint8Array(4).subarray'`, `probe 'new Float32Array(new ArrayBuffer(8)).length'`. [R] `Uint32Array is not defined` is the 5th failure in the mobile boot. |
| B12 | **Three disagreeing "globals".** `this` at top level is not `window`/`globalThis` (`this === globalThis` is false); `window.foo = 1` does not create global `foo`; `globalThis.x = 1; x` is undefined; `this.document`, `this.setTimeout` are undefined. YouTube's runtime begins `var window=this; _.Va=this||self; ... _.Va.setTimeout(...)`. | engine | L | [P] `probe 'String(this === globalThis)'` -> `false`; page: `pageprobe 'window.zz=1, typeof zz'` -> `undefined`. [R] first fatal after the syntax fixes: `window.clearTimeout`/`addEventListener` "not callable" through the `this` global. Needs one real global object that owns the host bindings. |
| B13 | **Host objects are opaque.** `for...in`, `Object.keys`, `getOwnPropertyNames` on `window`/`document`/elements/`navigator` throw "cannot enumerate host object"; `Object.defineProperty` on them throws; `window.hasOwnProperty` is not callable; host functions have no `.call/.apply/.bind` (`document.getElementById.call(document, ...)` -> "value is not callable"). Polyfills (webcomponents, intersection-observer, base.js feature detection) depend on all of these. | engine / DOM | L | [P] `pageprobe 'Object.keys(document).length'`; `pageprobe 'document.getElementById.call(document,"a")'`. [R] "value is not callable" at the `Oea(a,b)` base-js lookup; stock desktop `gust measure` ends with `Object.defineProperty target must be an object` and `Polymer is not defined`. |
| B14 | **No prototype chain for DOM.** DOM constructors exist but have no `.prototype`; no `Element.prototype`, `Node.prototype`, `HTMLElement.prototype`, `instanceof Element`. The ResizeObserver polyfill does `HTMLElement.prototype.attachShadow`. | engine / DOM | L | [P] `pageprobe 'typeof HTMLElement.prototype'` -> `undefined`. [R] "cannot read attachShadow of undefined". |
| B15 | **`Error.stack` / `Error.captureStackTrace` missing; `Function.prototype.toString` returns `[native code]` for user functions.** Error reporting and several feature tests in YouTube's libs read these. | engine | S | [P] `probe 'typeof new Error("x").stack'` -> `undefined`; `probe '(function f(a){return a+1}).toString()'` -> `function f() { [native code] }`. |
| B16 | **`Intl` missing** (`Intl.DateTimeFormat`, `NumberFormat`, `Collator`, `PluralRules`, `Segmenter`); also no `WebAssembly` (6 references in the player `base.js`, used for PO-token/attestation helpers), regexp `v` flag unsupported. | engine | L (minimal shim M) | [P] `probe 'typeof Intl'`, `probe 'typeof WebAssembly'`, `probe 'String(/[\p{L}--[a-z]]/v.test("A"))'` -> `SyntaxError: invalid regular expression`. |
| B17 | **Other engine gaps found while probing**: `with` statement unsupported; `structuredClone`, `atob`/`btoa`, `performance`, `TextEncoder`/`TextDecoder`, `URL` (in the shell; `gust js`) undefined. | engine | S-M | [P] `probe 'var o={a:1}; with(o){a}'` -> SyntaxError. 22 of 56 language/stdlib probes fail or misbehave on the stock binary (below). |

### Web platform needed to boot the mobile app

| # | Blocker | Class | Size | Evidence and repro |
|---|---------|-------|------|--------------------|
| B18 | **`window.location` undefined** (also `history`, `screen`, `innerWidth/innerHeight`, `devicePixelRatio`, `scrollTo`, `open`, `top`, `parent`, `name`). First hard throw in base.js: "cannot read hostname of undefined". | DOM / Web API | S | [P] `pageprobe 'typeof location'` -> `undefined`. [R]. |
| B19 | **`navigator` has only `language`/`languages`.** No `userAgent`, `platform`, `vendor`, `userAgentData`, `mediaCapabilities`, `sendBeacon`, `connection`, `storage`, `permissions`, `cookieEnabled`, `onLine`. | DOM / Web API | S | [P] `pageprobe 'typeof navigator.userAgent'`. [R] "cannot read indexOf of undefined" at `navigator.userAgent.indexOf(" (CrKey ")`. |
| B20 | **`performance` missing** (`now`, `mark`, `measure`, `timing`, `getEntriesByType`, `PerformanceObserver`). | Web API | S | [P] `probe 'performance.now()'` -> `ReferenceError`. |
| B21 | **No `XMLHttpRequest`, `fetch`, `Headers`, `Request`, `Response`, `AbortController`, `AbortSignal`, `Blob`, `FormData`.** All YouTube data after the first page (search, next, player, browse, continuations, `/api/stats/*` pings) goes through these, same-origin to `/youtubei/v1/*`, with cookies and `X-Goog-*` headers, JSON and sometimes protobuf bodies, streaming reads. Needs a networking bridge honouring the cookie/CORS policy (B05/B06). | Web API / networking | XL | [P] `pageprobe 'typeof XMLHttpRequest'`, `... 'typeof fetch'`. [R] `XMLHttpRequest is not defined` then `AbortSignal is not defined`. |
| B22 | **No event system.** `Event`, `CustomEvent`, `EventTarget`, `dispatchEvent`, `KeyboardEvent`, `MouseEvent`, `TouchEvent`, `PointerEvent` do not exist, and the engine never fires `DOMContentLoaded`, `readystatechange`, `load`, `pageshow`, `visibilitychange`, `popstate`, `resize`, `scroll` at script-registered listeners. YouTube registers ~30 listeners at boot (`DOMContentLoaded`, `load`, `popstate`, `hashchange`, `resize`, `scroll`, `pagehide`, `beforeunload`, ...). | DOM / Web API | L | [P] `pageprobe 'typeof Event'`. [R] trace of `addEventListener` types during boot; after firing the `DOMContentLoaded`/`load` listeners by hand nothing happened (see B31). |
| B23 | **Timers and scheduling.** No `setInterval` (in the shell host), `requestAnimationFrame`, `cancelAnimationFrame`, `requestIdleCallback`, `MessageChannel`, `postMessage`, `scheduler`. `scheduler.js` and the c3 task queue prefer `MessageChannel`/`rAF`. | Web API | M | [P] `pageprobe 'typeof requestAnimationFrame'`. |
| B24 | **Observers are absent**: `MutationObserver`, `IntersectionObserver`, `ResizeObserver`, `PerformanceObserver`. Lazy thumbnails and continuation loading are driven by `IntersectionObserver` (needs layout). | Web API / layout | L | [P] `pageprobe 'typeof IntersectionObserver'`. [R] stubbed as no-ops; real behaviour needed for lazy images and infinite scroll. |
| B25 | **Custom elements, Shadow DOM, `<template>`, `DocumentFragment`.** Not hit by the mobile app at boot (no `customElements.define` calls observed in [R]) but mandatory for the desktop site (`ytd-*`, Polymer, `webcomponents-sd.js`), and for any future markup that uses them. | DOM | XL | [P] `pageprobe 'typeof customElements'`, `'typeof HTMLTemplateElement'`, `'typeof ShadowRoot'`. Not needed for B31 path; keep out of scope unless you choose desktop. |
| B26 | **Storage.** No `localStorage`, `sessionStorage`, `indexedDB`, `document.cookie`, Cache API. YouTube reads preferences, `yt-player-*`, visitor data and feature flags from them at boot. | Web API | M | [P] `pageprobe 'typeof localStorage'`. |
| B27 | **Small platform APIs used constantly**: `TextEncoder`/`TextDecoder`, `atob`/`btoa`, `crypto.getRandomValues` and `crypto.subtle` (1 reference in player), `URL` constructor ("value is not a constructor" in page), `URLSearchParams`, `structuredClone`, `matchMedia`, `getComputedStyle`, `Image`. | Web API | M | [P] `probe 'new TextDecoder()'`, `pageprobe 'new URL("https://a.b/").host'`, `pageprobe 'typeof getComputedStyle'`. [R] `window.matchMedia` missing; `Image is not defined` also printed by stock `gust screenshot gust-home.html`. |
| B28 | **Document/Element API gaps.** `document.head`, `readyState`, `currentScript`, `cookie`, `createDocumentFragment`, `createComment`, `createElementNS`, `getElementsByTagName`/`ClassName`, `styleSheets`, `fonts`; elements lack `src`/`nonce` reflected properties (`script.src` is `undefined` though `getAttribute('src')` works), `classList`, `dataset`, `closest`, `matches`, `cloneNode`, `innerHTML` getter, `outerHTML`, `getBoundingClientRect`, `offsetWidth`/`clientWidth`, `getAttributeNames`, `focus`, `animate`, `style.setProperty`/`getPropertyValue` (custom properties); `<link>` creation then `head.appendChild` fails (`head` undefined). 73 of ~392 web-platform names present, 319 missing. | DOM | L | [P] `$GUST measure` on a page with the probes in this doc; summary: `typeof document.head`, `...createDocumentFragment`, `...getElementsByTagName`, `typeof document.body.innerHTML` all `undefined`. [R] base-js self-lookup `getElementById("base-js").src` -> `undefined` -> "Da" error. |
| B29 | **Dynamic `<script>` insertion does not execute.** Appending a `<script>` (inline text or `src`) to the document runs nothing; YouTube loads its remaining modules and the player this way (`Oea`/`Sea` in base.js, `strict-dynamic`). | DOM / pipeline | M | [P] append `document.createElement('script')` with `textContent='window.__ran=1'`, then `typeof window.__ran` -> `undefined`. Needs script fetch + execute at runtime, i.e. a path from script back into `native/net.m` (and B02 `strict-dynamic`). |
| B30 | **Memory/GC and time budget of the real app.** Even in a scratch build with limits lifted to ~50M objects, there is no collector (hard `MAX_OBJECTS`), and `MAX_JOBS_PER_CHECKPOINT = 4096`, `MAX_TIMERS = 1024`, `MAX_LISTENERS = 4096`, `MAX_RETAINED_NODES = 100,000`, `MAX_EXPANDOS = 4096` in `src/render/script.rs` are all small for a 1.9 MB app. | engine | L | [C] `src/js/runtime.rs`, `src/js/promise.rs`, `src/render/script.rs`. |
| B31 | **The app boots and then does nothing.** With B07-B29 stubbed/raised in the scratch copy, base.js completes without an uncaught error; the inline scripts run; `getInitialData`/`getInitialCommand` exist; `DOMContentLoaded`/`load` listeners were fired by hand; no `/youtubei` request was ever attempted, `getInitialData` was never consumed, and the DOM stayed at 92 elements (server skeleton). The state machine is built on generator-based coroutines (`_.C(function(m){switch(m.ba){...}})`) and promises awaiting something not provided (candidates: `MessageChannel`, `rAF`, a `trustedTypes` policy path, `ResizeObserver` callbacks, `matchMedia` change events, `customElements`, `fetch` readiness). Needs a debugger-grade trace (a promise graph and pending-awaiter dump) in the engine. | engine / unknown | L (unbounded) | [R] only reproducible in the scratch lab; see "Lab method" below. This is the item with the widest uncertainty: everything after it (B32+) in the app path is unverified. |

### Content and rendering

| # | Blocker | Class | Size | Evidence and repro |
|---|---------|-------|------|--------------------|
| B32 | **Logged-out home is empty.** `FEwhat_to_watch` for a visitor has no `videoRenderer`; it carries a `feedNudgeRenderer` ("Try searching to get started"). Even a perfectly running engine renders a nudge, not thumbnails. Search (`/results?search_query=...`) does contain real results (21 `videoWithContextRenderer`, 123 ytimg thumbnails). | content (not an engine bug) | n/a | [N] `grep -c videoRenderer $W/home.html` -> 0; `grep -o videoWithContextRenderer $W/results.html \| wc -l` -> 21. |
| B33 | **Images.** Thumbnails are `https://i.ytimg.com/vi/<id>/hqdefault.jpg` (JPEG) or `.../vi_webp/<id>/mqdefault.webp`; both return 200. Decoding itself is fine (`CGImageSource` in `native/boxes.m` handles JPEG and WebP on macOS 11+), but loading cross-origin images from script-driven DOM (`img.src=`, `new Image()`, lazy `<img data-src>`), `srcset`, `object-fit`, and `Image.decode()` are not wired (B05, B27). | image decoding / networking | M | [N] `curl -sS -o /dev/null -w '%{http_code} %{content_type}' https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg`. [P] `pageprobe 'typeof new Image().decode'` -> `THROW ReferenceError: Image is not defined`. |
| B34 | **CSS/layout of the live app.** The server skeleton renders correctly (`gust screenshot $W/home.html out.png 390 844 2` -> grey skeleton blocks; watch -> black 16:9 player and spinner). The *app's* styles (custom properties, `var()`, flex/grid, `calc`, `@media`, `position:sticky`, `will-change`, `contain`, `aspect-ratio`, `dvh`) were not measurable because the app never rendered; treat as unknown, plan 5-10 days of fixes once content appears. | CSS / layout | M-L (estimate) | [P] screenshots above; [R] not reachable. |
| B35 | **No rendering of the player.** `ytplayer` is not defined at the point the watch page uses it (`page script: ReferenceError: ytplayer is not defined` from `gust screenshot` of the watch page), the 2.98 MB player `base.js` (`player-plasma-ias-phone-tcl-en_US.vflset/base.js`, `defer`) is an external script behind B02-B04, and it needs B10, B11, B16, B21, B27. | engine / DOM | XL | [P] `gust screenshot $W/watch.html $W/w.png 390 844 2`. [N] `grep -o 'PLAYER_JS_URL":"[^"]*' $W/watch.html`. |

### Media and anti-bot

| # | Blocker | Class | Size | Evidence and repro |
|---|---------|-------|------|--------------------|
| B36 | **Signature and `n`-parameter deciphering need the player JS.** The only URL-bearing format is itag 18 (`signatureCipher`: `s=...&sp=sig&url=...`); its URL carries an `n` parameter that must be transformed by a function inside player `base.js`, or the CDN throttles/403s. Both are pure string functions in a 2.98 MB script that also needs BigInt, typed arrays, `DataView`, `TextDecoder`. A one-off helper (run the player in an isolated engine context with a tiny host) is cheaper than the full page path. | media / engine | L | [N] parse: `signatureCipher` of `formats[0]`; `python3 -I` snippet in "Watch-page analysis" below. |
| B37 | **Adaptive formats have no URL (SABR).** All 26 adaptive formats (H.264 `avc1.*`, VP9, AV1 `av01.*`, `mp4a.40.2`, Opus) carry only metadata (`initRange`, `indexRange`, `contentLength`...) and no `url`/`signatureCipher`. Their data is served through `serverAbrStreamingUrl` (a `sabr=1` endpoint speaking a protobuf "UMP" streaming protocol), which the player drives and which in practice requires a PO token. | media / networking | XL | [N] `playabilityStatus: OK`; `streamingData` keys: `expiresInSeconds, formats, adaptiveFormats, serverAbrStreamingUrl` (+ `hlsManifestUrl` for a Safari UA). Not feasible for a small engine to chase (see "Infeasible"). |
| B38 | **MSE is one SourceBuffer, MP4 only, user-click gated.** `addSourceBuffer` rejects the second buffer (`QuotaExceededError: Only one SourceBuffer is supported`, `src/render/script/mse.rs:247`); `MAX_SOURCE_BUFFER_BYTES` 32 MiB; `isTypeSupported` true only for `avc1` video/mp4 (false for `mp4a`, `vp9`, `av01`, `hvc1`, `opus`); playback only after `endOfStream()` and a user click; `addSourceBuffer` on an unattached MediaSource throws. YouTube needs separate audio and video buffers, appends progressively, seeks, evicts. | media | XL | [C] `src/render/mse.rs`, `src/render/script/mse.rs`; README "supports one completed source buffer". [P] `pageprobe 'MediaSource.isTypeSupported("audio/mp4; codecs=\"mp4a.40.2\"")'` -> `false`. |
| B39 | **Codec reality on this Mac** (M3 Max, macOS 26.6.2, `VTIsHardwareDecodeSupported`): H.264 yes (hardware), HEVC yes, **AV1 yes (M3-class only; M1/M2 have no AV1 hardware)**, VP9 no until `VTRegisterSupplementalVideoDecoderIfAvailable(kCMVideoCodecType_VP9)` is called, then yes. AVFoundation: `video/mp4`, `audio/mp4`, HLS, `mp2t` playable; **`video/webm`, `audio/webm`, VP9-in-WebM, Opus-in-WebM not playable.** YouTube's VP9 and Opus are WebM. So H.264+AAC in MP4 (itag 18, 133-137/160, 140) is the only no-new-demuxer path; VP9/Opus/AV1-in-webm needs a WebM demuxer and a VideoToolbox/AudioToolbox path in Gust. | media | M (H.264) / XL (WebM+VP9+Opus) | Swift probe (kept in the scratch dir, `VTIsHardwareDecodeSupported` + `AVURLAsset.isPlayableExtendedMIMEType`); reproduce with a 25-line Swift file calling those two APIs. |
| B40 | **Cross-origin media.** Media URLs live on `rr*---sn-*.googlevideo.com` (cross-origin, `Range` requests, signed, expiring in ~6 h). Gust's video path is "same-origin video the user clicks"; `net.m` same-origin rule and `restricts_media` (true for these responses) block it. Needs a media-origin policy that allows cross-origin `<video src>` and direct AVPlayer URL playback, honouring `media-src`. | networking / media | M | [C] `native/net.m` `restricts_media`, README video section. |
| B41 | **Anti-bot surface.** (a) UA: native UA is redirected (B01) and a spoofed UA would be a policy decision. (b) PO tokens (`pot`) are required for SABR/streaming URLs for non-trivial clients; the logged-out web response with itag 18 had no `pot` param in the stream URL but `serverAbrStreamingUrl`/segments are tied to one. (c) "Sign in to confirm you're not a bot" was **not** observed in 4 consecutive logged-out fetches from a residential IP, but is the standard response for datacenter IPs, high request rates or missing `visitorData`/cookies, and cannot be solved by engine work. (d) Segment requests to googlevideo for the HLS variant returned 403 from a plain curl; the exact required headers were not determined (I deliberately stopped probing with altered headers). | anti-bot | unbounded | [N] `playabilityStatus` is `OK` in `ytInitialPlayerResponse` for both UAs. |
| B42 | **HLS shortcut exists but is unverified.** With a Safari UA the watch page includes `hlsManifestUrl` (master playlist with 6 variants, `avc1.4D400C` ... `avc1.640028` + `mp4a.40.5/2`, plus a subtitles group). The master and a media playlist fetched fine (200, `application/vnd.apple.mpegurl`; the media playlist is VOD with 3-7 s segments). AVPlayer plays HLS natively, so this could bypass signature, `n`, MSE and SABR entirely. A plain `curl` of the first segment returned **403**, so whether AVPlayer's own requests succeed is untested. | media | M (spike) | [N] `curl -sS -A "$UA_SAFARI" --compressed ... \| python3 -I` (see appendix); needs a native spike with `AVPlayer` before committing. |
| B43 | **Desktop site is out of reach** (if the UA is ever "fixed" to Safari): 9.9 MB `kevlar_base.js`, Polymer, `webcomponents-sd.js` (79 KB, needs `Object.defineProperty` on host objects and Shadow DOM), `intersection-observer.min.js`, `spf.js`, `network.js`, `ytd-*` custom elements. | engine / DOM | XL | [P] `$GUST measure` of the desktop page: `Object.defineProperty target must be an object`, then `Polymer is not defined`. |

43 blockers; 31 of them (B01-B31) are reproduced against the real scripts or the
stock binary, 12 come from content/network/policy analysis.

## Watch-page analysis (what the player response actually contains)

```sh
curl -sS --compressed -A "$UA_SAFARI" -o $W/watch_desktop.html 'https://www.youtube.com/watch?v=dQw4w9WgXcQ'
python3 -I - <<'EOF'
import json, os, urllib.parse
h = open(os.environ['W'] + '/watch.html', encoding='utf-8').read()     # the page as Gust gets it
i = h.find('var ytInitialPlayerResponse = {') + len('var ytInitialPlayerResponse = ')
d, _ = json.JSONDecoder().raw_decode(h[i:])
sd = d['streamingData']
print(d['playabilityStatus']['status'], list(sd))
for f in sd['formats'] + sd['adaptiveFormats']:
    print(f['itag'], f['mimeType'], [k for k in ('url', 'signatureCipher') if k in f])
EOF
```

Observed (mobile page, what Gust receives): `playabilityStatus: OK`;
`streamingData` keys `expiresInSeconds, formats, adaptiveFormats,
serverAbrStreamingUrl`; 1 muxed format (itag 18, `signatureCipher`, URL carries
`n`, no `pot`), 30 adaptive formats and **none** has `url` or `signatureCipher`.
The desktop (Safari UA) response additionally has `hlsManifestUrl`; 26 adaptive
formats: `avc1` 144p-1080p (itags 160, 133-137), `vp9`/webm 144p-2160p (278,
242-248, 271, 313), `av01` 144p-2160p (394-401), `mp4a.40.2` (140) and Opus (249-251).
Player JS: `/s/player/65ba00d2/player_es6_tcl.vflset/en_GB/base.js` (desktop) or
`.../player-plasma-ias-phone-tcl-en_US.vflset/base.js` (mobile), 2,983,893 B.
References in the desktop player: `BigInt` 54, `DataView` 42, `TextDecoder` 15,
`WebAssembly` 6, `crypto.subtle` 1.

## Honest feasibility assessment

* **Feasible with focused work (weeks):** policy/limits (B01-B09), the missing global
  and Web API surface needed to boot the mobile app (B12-B29), search results and
  navigation, itag 18 playback through AVPlayer, if the CDN accepts the request.
* **Feasible but poor value:** running YouTube's own player JS inside Gust just to
  call the signature/`n` functions. A small isolated helper is the better design.
* **Unclear until B31 is debugged:** whether the c3 app renders at all without a much
  larger platform (real layout-dependent observers, `getBoundingClientRect`,
  `ResizeObserver`, `matchMedia`, event dispatch with bubbling/capture,
  `customElements`).
* **Infeasible for a small engine, and probably not worth attempting:** the desktop
  site (B43); SABR/UMP streaming and PO-token generation (B37, B41; the token logic
  is obfuscated, changes, and is the part YouTube actively defends); adaptive
  DASH-style MSE playback with multiple SourceBuffers driven by YouTube's player
  (B38) at feature parity (ABR, seeking, buffer eviction, captions, ads); VP9/AV1/Opus
  WebM parity (B39). Anything that depends on passing bot detection is a moving
  target outside the engine's control.
* Several of these are exactly what makes Gust small; each missing API above is a
  deliberate omission in this codebase, so the cost is real (a large hard-coded
  Rust `match` host in `src/render/script.rs` that would need to become a data-driven
  host-class system first; see B13, B14).

## Conformance numbers

* Existing docs: WPT subset 80/4806 subtests (1.7 %), 15/590 files fully passing
  (`docs/WPT-REPORT.md`; partly stale, since Promise/JSON exist now). Compat corpus
  102/116 (87.9 %), 73 of 107 pages report script errors, www.youtube.com counted as
  "pass" with 4 JS errors because `gust screenshot` loads no external scripts.
* Measured here on the stock binary: 22 of 56 language/stdlib probes fail or
  misbehave (typed arrays, DataView, Intl, WebAssembly, crypto, AbortController, URL,
  Error.stack/captureStackTrace, `this === globalThis`, regexp `v`, shell
  `setInterval`, `Function#toString`, ...), plus 13 failing of 27 in a second set
  (BigInt, `?.5`, Uint32Array/Float64Array, TextDecoder/Encoder, structuredClone,
  performance, atob, `with`, nesting). Passing (not blockers): Promise.*, async/await,
  async generators and `for await`, optional chaining, `??=`, class fields and private
  fields, regexp named groups/lookbehind/`\p{}`, Proxy, Reflect, WeakRef, Symbol.*,
  generators, destructuring, tagged templates, `Object.groupBy`, `toSorted`, `JSON`.
* Page environment: of ~392 web-platform names probed, 73 are present and 319 missing.
* No Test262 checkout is present in the repo or on this machine, so no Test262 count
  was taken; `scripts/test262.py` needs a checkout.

## Lab method (how the chain was found)

The scratch copy lives outside the repo (`.../scratchpad/yt-recon/lab`, not
committed): limits raised (source 256 MiB, 20e9 steps, 100M tokens, 50M objects,
1 GiB storage, nesting 1000), the `?.5` lexer fix, `console.log` to stderr, byte
offsets appended to error messages, a global-object unification (so `window.x=`,
`this.x=` and `globalThis.x=` agree), and a harness that inlines the page's scripts
into one HTML file in document order with a stub prelude. Each stub in the prelude is
a blocker above:

| Stub batch | Provides | Blockers |
|------------|----------|----------|
| S1 | `navigator.userAgent/platform/...` | B19 |
| S2 | `window.location` | B18 |
| S3 | `Uint32Array`, other typed arrays, `DataView` (JS polyfill) | B11 |
| S4 | `XMLHttpRequest` (recording stub) | B21 |
| S5 | DOM constructors with `.prototype` | B14 |
| S6 | `matchMedia` | B27 |
| S7 | `base-js` element `.src` | B28, B13 (`.call` on host fn) |
| S8 | `performance`, `requestAnimationFrame`, `requestIdleCallback`, `setInterval`, observers (no-op), storage, `history`, `screen`, `Event`, `fetch`, `TextEncoder`, `crypto`, `MessageChannel`, `customElements`, `document.head/createDocumentFragment/...` | B20-B28 |
| S9 | `AbortSignal` | B21 |

With S1-S9 the base script's last block (`_.Uh()`, 526) completes with no uncaught
exception; the only caught errors are a top-level "value is not a constructor" (`URL`)
and the intentional "Da" feature-detect `catch`. Timing: whole-page run 0.1-0.7 s.

## Milestone plan

Effort estimates are focused days for one engineer who knows the codebase. Each
milestone has an acceptance test that does not depend on a human eyeballing it.

### M0 policy and pipeline status (B01-B06, B29)

Implemented on the `worktree-agent-a4a23f5380e3b10d3` branch (details in `SECURITY.md`):

| Blocker | Status |
| --- | --- |
| B01 UA | Done. Explicit mobile-Safari-compatible UA with a `Gust/x.y` token, `GUST_USER_AGENT`, per-site table and `GUST_UA_SITES`, `navigator.userAgent` consistent, no `Sec-CH-UA`. |
| B02 CSP | Done for `script-src` (nonce, hashes, `strict-dynamic`, `unsafe-*`, meta CSP, SRI). `m.youtube.com` is no longer blocked: `gust report https://m.youtube.com/` shows `scripts_blocked_by_policy: 0`. Trusted Types enforcement lives in the engine. |
| B03 async/defer/integrity | Done: blocking, then defer and module, then async, each in document order; integrity checked; `noscript` skipped when scripting is on. |
| B04 caps | Done: 16 MiB per script, 2 MiB per stylesheet, 48 MiB per page, 64 external and 512 inline scripts (the 8-script cap is gone). |
| B05 subresources | Done for scripts and stylesheets (any HTTPS origin, no credentials, no private-network targets for a public page, CORS for `crossorigin`). The CORS-aware network `fetch` API exists in Rust (`gust_net::fetch`); exposing it to script is part of B21. |
| B06 cookies | Done: in-memory jar, SameSite Lax default, third-party blocked, `document.cookie` bridge. |
| B29 dynamic `<script>` | Done: inline and external, CSP/`strict-dynamic`, integrity, `load`/`error` events. Dynamic module scripts are not supported. |

First failure now (observed with `gust report https://m.youtube.com/` and in a window with
`GUST_TIMING=1 Gust.app/Contents/MacOS/Gust browse https://m.youtube.com/`, which prints
`GUST_SCRIPT error ...`): the page's scripts are allowed and fetched, and the first problem is an
engine limit, `JavaScript resource limit
exceeded: token count`, not a policy block (engine work, B07 onwards).

`tools/compat/compat_corpus.py` no longer passes a script-driven site on a server-rendered
skeleton: `www.youtube.com` now reports `scripts_failed`.

### M0: Policy, pipeline and engine prerequisites (about 12-15 days)

B01 (explicit mobile UA), B02 (nonce/`strict-dynamic`, Trusted Types policy: ignore
enforcement, never block), B03 (async/defer ordering), B04-B05 (script budgets;
cross-origin allow-list for ytimg/gstatic/googlevideo), B07-B09 (limits as budgets,
`?.5` lexer, nesting), B15, B12 (one global object), B13 (`.call/.apply/.bind` on host
functions, enumerable host objects), B14 (DOM prototypes).

Acceptance:
1. `$GUST js $W/c3_base.js` exits without "resource limit exceeded" or any SyntaxError.
2. `probe 'var c=1,a=null; a?.5:c'` returns 1; `probe 'String(this === globalThis)'`
   returns `true`; `pageprobe 'window.zz=1; typeof zz'` returns `number`.
3. A window-mode (not `gust measure`) load of `https://www.youtube.com/` runs the
   three external scripts and reports the first missing *Web API* as the page
   error (for example `location`), not a policy block. Add a `browse --report`
   mode (or extend `session`) that prints response-CSP-derived flags so this is
   testable from the CLI; today `screenshot`/`measure` ignore headers.

### M1: First real content from the mobile app (about 25-40 days, B31 dominates)

B16 (minimal `Intl`), B10 and B11 (BigInt, full typed arrays/DataView), B18-B24, B26-B30,
B21 (XHR/fetch with cookies, CORS, streaming), B22 (events plus lifecycle dispatch),
B31 (diagnose and fix the stall), B33 (script-driven image loading).

Because the logged-out home feed has no videos (B32), M1's visible target is the
**search results page**, with the home page showing the app-rendered "Try searching"
nudge instead of the skeleton.

Acceptance:
1. Load `https://www.youtube.com/results?search_query=rust` in window mode; the DOM
   contains >= 15 `ytm-video-with-context-renderer` (or equivalent) nodes with
   non-empty title text, and `img` elements whose `src` starts with
   `https://i.ytimg.com/vi`.
2. A `gust session` script (`paint`, then DOM query command) asserts the above and a
   screenshot differs from the skeleton screenshot by more than N% of pixels.
3. Page-script error count for this page is 0 (extend the compat corpus entry for
   youtube from "pass with 4 errors" to a window-mode run with expected counts).

Fallback if B31 turns out to be bottomless: **M1-S** (4-6 days): a site adapter that
reads `ytInitialData` from the HTML (it is `JSON.parse('...')` of an escaped string,
or a plain object on watch pages), and renders a minimal reader-style HTML list
(title, channel, view count, thumbnail, link) for search and the watch page's related
list. It is not YouTube's app, but it makes thumbnails and titles visible quickly and
exercises JSON, images and navigation. Decide this before spending on B31.

### M2: Search results and navigation (about 6-8 days after M1)

Type in the search box, submit, `/youtubei/v1/search` via XHR/fetch (B21), results
re-render, `history.pushState` and `popstate` (B18, B22), click a result to navigate
to the watch URL.

Acceptance: from the home page, enter "rust" in the page's search input via
`session`, submit; within 5 s the DOM shows >= 15 result nodes whose titles contain
data from the XHR response (not the original HTML); `history.length` increases;
back returns to the home page.

### M3: Watch page without video (about 15-20 days)

The player `base.js` (B35) loads and constructs `ytplayer` without playing: needs B10,
B11, B16, B21, B27 and likely `WebAssembly` (or a stub that makes the integrity/
attestation path fail soft, B16). The page shows title, channel, description, related
list and a poster thumbnail in the player box, with the player in an idle state.

Acceptance: `https://www.youtube.com/watch?v=dQw4w9WgXcQ` in window mode: `h1`
text is "Rick Astley - Never Gonna Give You Up (Official Video) (4K Remaster)";
`typeof ytplayer.config` is `object`; zero page-script errors; the 16:9 player box
shows the poster image (screenshot compares to the expected region within tolerance).

### M4: Playback of one progressive H.264 stream (about 8-12 days plus a spike)

Spike first (1-2 days): decipher itag 18 (`signatureCipher` `s` and `n`) with the
player JS in an isolated context, then try AVPlayer on the resulting URL and on the
HLS master (B42). Only if the CDN serves bytes to a native AVPlayer proceed:
cross-origin media policy (B40), `<video src>` driven by the deciphered URL, Range
support, a play button and audio. No MSE needed.

Acceptance: `gust` plays itag 18 for >= 5 s; a `verify-video`-style check shows a
non-black decoded frame at t=3 s and `video.currentTime` advancing; documented
fallback when the URL 403s (spike result recorded in this file).

### M5: Adaptive/MSE (XL, 30+ days, optional)

Multi-SourceBuffer MSE (audio + video), progressive appends, seeking and eviction
(B38), `isTypeSupported` for `avc1`/`mp4a`, plus a feed for it. Without SABR/PO
tokens (B37, B41) there is no data to feed, so this milestone only pays off if a
URL-bearing client path is available. Not recommended until M4 results are known.

### M6: VP9 / AV1 / Opus (XL, 25+ days, optional)

WebM demux, VP9 via VideoToolbox (supplemental decoder registration), AV1 only on
M3-class hardware, Opus via AudioToolbox; only worthwhile alongside M5.

### Totals

M0 12-15 d, M1 25-40 d (or M1-S 4-6 d as a shortcut), M2 6-8 d, M3 15-20 d, M4 8-12 d:
roughly 70-95 focused days to "watch one H.264 video on YouTube mobile" via the
engine path, against ~25 days for a reader-style adapter plus native HLS/itag 18.
M5-M6 are not part of that estimate.

## Progress

Status of the Web API work (B12-B29) on branch `worktree-agent-a5029e2ab9dd99b33`. Numbers come
from `tools/test/web_api_probe.py` run against `target/debug/gust` (515 names; baseline before this
work: 89 present, 426 missing).

| Group | Before | After |
|-------|--------|-------|
| window | 34 / 241 | 233 / 241 |
| document | 3 / 68 | 68 / 68 |
| element | 11 / 114 | 114 / 114 |
| navigator | 3 / 30 | 30 / 30 |
| location, history, screen, performance, console | 0 / 63 | 63 / 63 |
| **Total** | **89 / 515** | **507 / 515** |

Per blocker:

| # | Status |
|---|--------|
| B12 | Partly done. `window`, `self`, `top`, `parent`, `frames` are the host window and `window.x = 1` creates a global. `this` at top level is still the engine's global (engine). |
| B13, B14 | Prototypes exist for every DOM interface (`Element.prototype`, `instanceof Element`, ...) and host objects carry JavaScript methods. Enumeration of host objects, `Object.defineProperty` on them and `.call/.apply` on host functions remain engine work. |
| B15-B17 | Engine, not touched. `structuredClone`, `atob/btoa`, `performance`, `TextEncoder/TextDecoder` and `URL` are done. |
| B18-B20 | Done: `location` (same-document hash navigation, `popstate`/`hashchange`), `history` (push/replace/go, scroll restoration), `screen`, viewport properties, `navigator` (userAgent, platform, mediaCapabilities, sendBeacon, connection, storage, permissions, clipboard, userAgentData, serviceWorker stub), `performance` (marks, measures, timing, navigation/paint/resource entries, `PerformanceObserver`). |
| B21 | Done on the page side: `fetch`, `XMLHttpRequest`, `Headers`, `Request`, `Response`, `AbortController`, `AbortSignal`, `Blob`, `File`, `FormData`, streams, over a request queue. Needs the pipeline to serve it (cookies, CORS, `/youtubei` traffic). Binary bodies are limited by the engine's typed arrays. |
| B22 | Done: the full `Event` hierarchy, `EventTarget` with capture/bubble/once/passive/signal, `on*` handlers, and `DOMContentLoaded`, `readystatechange`, `load`, `pageshow`, `popstate`, `hashchange`, `resize` delivered. `visibilitychange`, `pagehide`, `beforeunload` are not fired by anything yet. |
| B23 | Done: timers, `requestAnimationFrame`, `requestIdleCallback`, `queueMicrotask`, `MessageChannel`, `BroadcastChannel`, `postMessage`. |
| B24 | Done: `MutationObserver` (host mutation log, delivered after the microtask checkpoint), `IntersectionObserver` and `ResizeObserver` (from layout rectangles; treated as visible when no geometry is known), `PerformanceObserver`. |
| B25 | Basics: `<template>.content`, `DocumentFragment`, comments, `attachShadow` (a detached fragment, so shadow content is not rendered or reachable from `document.querySelector`), a `customElements` registry without instance upgrade. Desktop-site support remains out of scope. |
| B26 | Done: `localStorage` (persisted through `take_storage_writes`, quota enforced), `sessionStorage`, `document.cookie` (read/write/expire), `indexedDB` and Cache API stubs that fail cleanly. |
| B27 | Done: `URL`, `URLSearchParams`, `TextEncoder/TextDecoder`, `atob/btoa`, `crypto.getRandomValues/randomUUID/subtle.digest`, `structuredClone`, `matchMedia` with change events, `getComputedStyle` (real cascade over inline and user-agent styles), `Image`/`Audio`/`Option` with `load`/`error` events through the request queue. |
| B28 | Done: `document.head/readyState/currentScript/cookie/URL/...`, `createDocumentFragment/Comment/ElementNS/Range/TreeWalker`, `getElementsBy*`, `elementFromPoint`, `classList`, `dataset`, `attributes`, `closest`, `matches`, `cloneNode`, `innerHTML/outerHTML`, reflected attributes (`href`, `src`, `rel`, `disabled`, ...), `getBoundingClientRect`, `offset*`, `client*`, `focus/blur/click`, CSSOM sheets, `document.fonts`. `document.styleSheets` is filled once after load; constructed and adopted sheets do not restyle the page. |
| B29 | Not done (pipeline). |
| B30 | Unchanged. Collections are now a 1024-slot ring instead of a hard cap. |
| B31 | Not investigated: the engine and pipeline prerequisites (B02-B11, B29) have not landed on `main` (still `e7b5e84`), so the app cannot boot far enough to stall. The platform pieces the earlier trace listed as candidate awaiters (`MessageChannel`, `rAF`, `matchMedia` change events, `ResizeObserver` callbacks, `fetch`) now exist. |

Still missing from the probe (all engine work): `Intl`, `WebAssembly`, `BigInt`, `DataView`,
`Uint32Array`, `Int32Array`, `Float64Array`, `Uint8ClampedArray`. `document.append/prepend/replaceChildren`
exist but throw `HierarchyRequestError` for non-empty input (a document has one child), and
`Element.assignedSlot` returns `null`.

Known approximations a reader of a failing page should check first:

- Geometry is the last layout's, in document coordinates, for block-level boxes only.
- `getComputedStyle` ignores external stylesheets and reports a fixed property set.
- Custom elements are not upgraded; shadow roots are detached fragments.
- Typed-array-heavy code (protobuf, MP4, crypto) is blocked on the engine regardless of the library.

## Appendix: one-liners used above

```sh
# B02: CSP headers on the page Gust ends up on
curl -sI -A "$UA_GUST" https://m.youtube.com/ | grep -i -E '^content-security-policy'
# B04: external scripts in the pages Gust receives
grep -o '<script[^>]*src="[^"]*"' $W/home.html $W/watch.html
# B37: adaptive formats have neither url nor signatureCipher (see python snippet above)
# B42: HLS master playlist (Safari UA only)
curl -sS --compressed -A "$UA_SAFARI" 'https://www.youtube.com/watch?v=dQw4w9WgXcQ' -o $W/wd.html
python3 -I - <<'EOF'
import json, os
h = open(os.environ['W'] + '/wd.html', encoding='utf-8').read()
i = h.find('var ytInitialPlayerResponse = ') + len('var ytInitialPlayerResponse = ')
d, _ = json.JSONDecoder().raw_decode(h[i:])
print(d['streamingData'].get('hlsManifestUrl', 'none')[:120])
EOF
# B39: codec probe, 25 lines of Swift:
#   VTIsHardwareDecodeSupported(kCMVideoCodecType_{H264,HEVC,VP9,AV1});
#   AVURLAsset.isPlayableExtendedMIMEType("video/webm; codecs=\"vp9\"")
# Window-mode screenshots of the skeleton the engine produces today:
$GUST screenshot $W/home.html $W/stock-home.png 390 844 2
$GUST screenshot $W/watch.html $W/stock-watch.png 390 844 2
```
