# Architecture

Gust is a browser engine for macOS written in Rust with Objective-C for the parts that need
Apple frameworks. There are no third-party runtime libraries and no third-party Rust crates.
This document says how the pieces fit: the crates, the two processes, the language boundaries,
the threads and where trust changes.

## Repository layout

```text
gust/
  Cargo.toml            workspace: shared version, edition, license, lints, release profile
  crates/
    gust-js/            JavaScript engine (pure Rust, no native code)
    gust-render/        HTML, CSS, layout, painting, DOM, page scripting, canvas, SVG, WebGL
    gust-net/           HTTPS loader, cache, cookies, WebSocket transport, downloads manager
    gust-ext/           WebExtensions foundation (pure Rust, not wired into the browser yet)
    gust/               the `gust` binary: CLI, FFI glue (apple.rs) and the app/renderer entry points
  platform/macos/       Objective-C sources, headers, plists and entitlements
    window/             app.m (AppKit shell, XPC client and service), chrome.m (tabs, address bar)
    net/                net.m, socket.m, downloads.m, page-socket.m, modules.m
    media/              media.m (AVKit playback)
    graphics/           text.m, boxes.m, vector.m (Core Text and Core Graphics), metal.m, webgl.m
    regex/              regex.m (an NSRegularExpression bridge; nothing calls it yet)
    resources/          Info.plists and the renderer's sandbox entitlements
    build_support.rs    build-script helper shared by the crates that compile Objective-C
    test-hooks.h        the GUST_TEST_HOOKS compile-time switch
  tests/                Python HTTPS fixtures, WPT shim, Test262 assertions, fuzz allow-list
  fixtures/             HTML pages used by benchmarks, comparisons and the fuzzer
  tools/                benchmarks, conformance runs, compatibility corpus, packaging
  docs/                 this directory
```

## Crate graph

```mermaid
graph TD
    gust["gust (binary)<br/>CLI, apple.rs FFI glue, app + renderer entry points"]
    render["gust-render<br/>HTML / CSS / layout / paint / page scripting"]
    js["gust-js<br/>ECMAScript interpreter"]
    net["gust-net<br/>HTTPS loader, cache, sockets, downloads"]
    ext["gust-ext<br/>WebExtensions foundation"]
    gust --> render
    gust --> net
    gust --> js
    render --> js
```

`gust-ext` has no dependents and no dependencies: nothing in the browser calls it yet
(`docs/EXTENSIONS.md`). `gust-js` depends on no other Gust crate, which keeps the interpreter
testable on its own and keeps native code out of it. `gust-net` and `gust-render` do not depend
on each other: the loader never sees a document and the renderer never sees a socket.

Each crate that calls into Objective-C compiles its own part of `platform/macos` in its
`build.rs` (through `platform/macos/build_support.rs`) into a static library, so `cargo test -p
<crate>` links without the rest of the app:

| Crate | Objective-C it owns | Frameworks |
| --- | --- | --- |
| `gust-render` | `graphics/text.m`, `boxes.m`, `vector.m`, `webgl.m` | Foundation, CoreGraphics, CoreText, ImageIO, Metal, zlib |
| `gust-net` | `net/net.m`, `downloads.m`, `socket.m` | Foundation, AppKit, Security |
| `gust` | `window/app.m`, `chrome.m`, `media/media.m`, `net/modules.m`, `page-socket.m`, `graphics/metal.m`, `regex/regex.m` | the full list in `crates/gust/build.rs` |

Static libraries from dependency crates are linked into the final binary, so `app.m` can call
`downloads.m` and the Rust `#[no_mangle]` functions in `apple.rs` can be called from any of them.

## Two processes, one binary

`tools/package/package.sh` builds `target/release/gust` once and installs it twice inside the app
bundle, signed differently:

```text
Gust.app/
  Contents/MacOS/Gust                                  browser process (not sandboxed)
  Contents/XPCServices/GustRenderer.xpc/
    Contents/MacOS/GustRenderer                        renderer process (app-sandbox only)
```

`crates/gust/src/main.rs` looks at its own executable name. `GustRenderer` runs
`apple::run_renderer()`, which starts an `NSXPCListener` service. `Gust` runs the AppKit
browser. Any other name is the command-line tool (`gust fetch`, `gust measure`, `gust js`, ...), which
runs the loader, renderer or interpreter in-process with no window and no XPC connection;
`gust browse` opens the packaged app.

| | Browser process | Renderer process |
| --- | --- | --- |
| Executable | `Gust` | `GustRenderer` (XPC service) |
| Sandbox | none | `com.apple.security.app-sandbox` and no other entitlement |
| Owns | windows, tabs, address bar, network, cookies and cache, downloads, WebSocket and module loading, AVKit video | HTML parsing, CSS, scripts, layout, painting |
| Network and file access | yes | no (a test asserts the entitlement list) |
| Crates it runs | `gust-net` and the glue in `gust` | `gust-render`, `gust-js` |

### Data flow for one navigation

1. The user enters an address. `app.m` (main thread) hands it to a background queue, which
   calls `gust_rust_load_from` (the URL and the page that initiated the navigation, if any) in
   `apple.rs`.
2. `apple.rs` calls `gust_net::net::browse_from`. The loader fetches over HTTPS with
   `NSURLSession` (`net.m`), one hop at a time: for each hop `net.m` calls back into the Rust
   cookie jar (`cookies.rs`) for the `Cookie` header and to store `Set-Cookie`, sends the
   explicit `User-Agent` (`useragent.rs`), and applies the redirect, size, MIME, cache rules.
   It calls back `gust_set_page` with the body, the `restricts_*` flags and the enforced
   `Content-Security-Policy` header value.
3. `app.m` sends the HTML to the tab's renderer over XPC (`prepareHTML:`) together with the
   document URL, the CSP string and a snapshot of the cookies `document.cookie` may read. The
   renderer parses it with `gust-render`, evaluates the CSP and Subresource Integrity for every
   script (`csp.rs`, `loader.rs`, `sri.rs`) and answers with the external scripts, stylesheets and
   module imports that are allowed and needed. It cannot fetch them.
4. The browser process fetches those resources on an `NSOperationQueue` with at most 8
   concurrent operations (any HTTPS origin, no credentials unless `crossorigin=use-credentials`,
   never from a private-network address for a public page; `crossorigin` scripts get a CORS
   check through `gust_net::fetch`), and module graphs through `modules.m` (same-origin). It sends
   the results back with `renderHTML:...resources:...`.
5. The renderer runs the scripts, computes style and layout, paints into a pixel buffer with Core
   Text and Core Graphics, and replies with the pixels plus link and hit regions, form fields,
   video placements and socket commands.
6. The browser process presents the pixels (a `CGImage` on a Core Animation layer by default,
   Metal when `GUST_RENDERER=metal`) and keeps the hit regions. Clicks, typing, scrolling,
   WebSocket events and video events travel back as further XPC calls
   (`clickDocument:`, `endFormInput:`, `socketEvent:`, `videoEvent:`, `completeModuleImport:`,
   `completeInsertedScript:`).
   Replies can end with rows the browser acts on: `@[@"module", ...]` (a dynamic `import()` to
   load), `@[@"socket", ...]`, `@[@"script", @[@[token, url, cors]]]` (a `<script>` the page
   inserted at run time: fetch it and answer with `completeInsertedScript:`) and
   `@[@"cookie", @[assignment, ...]]` (`document.cookie` writes, applied to the browser's jar) and
   `@[@"errors", @[message, ...]]` (script and policy errors, printed as `GUST_SCRIPT policy|error
   <message>` on stderr when `GUST_TIMING=1`, so a window-mode load shows the first policy
   refusal or script error; `tools/test/capture_window.py` hides the app's stderr, so run
   `GUST_TIMING=1 Gust.app/Contents/MacOS/Gust browse <url>` for that).
7. If the renderer exits or the connection breaks, the browser process recovers the tab with a
   new renderer connection (`recoverRenderer:`); `verify-renderer` exercises this.

Things that need a network or a media stack always run in the browser process: page WebSockets
(`page-socket.m`), module graphs, inserted scripts, cookies, `fetch`/CORS (`gust_net::fetch`, which
is not yet reachable from script), inline video (`media.m`) and form posts. The renderer only
ever holds a copy of the document and asks for these through the reply of an XPC call.

## Language and process boundaries

There are three boundaries. Each is narrow and checked on the Rust side.

**Rust to Objective-C (`extern "C"`).** Each crate declares the native functions it calls:
`gust-render` the canvas, text and vector drawing functions, `gust-net` the loader, cache,
socket and download-manager functions. Pointers are borrowed for the duration of the call and
sizes are passed explicitly. Where native code returns memory, Rust releases it through a
matching `*_release` or `*_free` function.

**Objective-C to Rust (`#[no_mangle] extern "C"` in `crates/gust/src/apple.rs`).** About thirty
`gust_rust_*` functions are the only way `app.m`, `modules.m` and friends reach the renderer and
loader. Each one refuses null pointers, non-UTF-8 text and oversized lengths, and the ones that
run renderer code are wrapped in `catch_unwind` so a Rust panic becomes an error reply and never
unwinds into Objective-C. Results come back by calling `gust_set_*` and `gust_add_*` functions that
`app.m` defines, with an opaque context pointer. `crates/gust/src/tests/ffi.rs` checks that bad
pointers are refused.

**Browser to renderer (XPC).** The `GustRenderer` protocol in `app.m` is the whole interface.
Arguments are `NSData`, `NSString`, numbers and arrays of those; there are no object references
and no shared memory. Frames are capped at 16 Mi pixels and the number of external resources and
module imports per document is capped.

## Threading

- **Browser main thread:** AppKit, tabs, presentation. Loads start on a global user-initiated
  dispatch queue so the main thread never waits on the network, and results return to the main
  queue.
- **Loader:** `gust_net::net::fetch*` are synchronous from the caller's point of view. Each call
  starts an `NSURLSession` task and waits on a semaphore with the page or subresource budget. The
  HTTP cache and cookie jar are process-wide and guarded with `@synchronized`. The browsing
  session handle (`BrowserSession`) is `Send + Sync`.
- **Subresources and modules:** an `NSOperationQueue` with at most 8 concurrent operations;
  module imports are requested in parallel but accepted by a sequential walk (`SECURITY.md`).
- **Downloads:** `GustDownloadManager` has its own serial queues for state and disk I/O and a
  third for events (`docs/DOWNLOADS.md`).
- **Renderer:** a document is single-threaded. The JavaScript engine uses `Rc` and `RefCell`, so a
  `Realm` is not `Send` and a document never moves between threads. Each tab has its own XPC
  connection, and the renderer addresses its document by a document id. Generators and `async`
  functions run on separate native stacks switched in assembly
  (`crates/gust-js/src/runtime/coroutine.rs`).

## Trust boundaries

1. **Network to browser process.** Everything from a server is hostile. The loader enforces the
   rules listed in `SECURITY.md`: HTTPS only, system trust with hostname checks, TLS 1.2 or newer,
   bounded redirects, bodies and times, no credential prompts, an in-memory cookie jar limited to
   the main document's domain, and a cache that re-applies every policy to cached responses.
   Subresource, module and WebSocket requests must stay on the document's origin.
2. **Browser process to renderer.** The renderer parses attacker-controlled HTML, CSS and
   JavaScript in a process that has the app sandbox and nothing else. A compromise there can
   reach only what the XPC interface offers. The renderer cannot open files or sockets, so the
   browser process decides what the page may load and passes the answer down (`scriptsAllowed`,
   `stylesAllowed`, and the form, socket and media restrictions derived from CSP and `sandbox`).
3. **Renderer to browser process.** The browser treats replies as untrusted: sizes are bounded,
   strings are validated, and any failure discards the document instead of trusting it.
4. **The browser process itself is not sandboxed.** A bug in the loader, in AVKit media handling or
   in the AppKit shell runs with the user's privileges. This is the largest remaining risk
   (`SECURITY.md`).
5. **Test hooks.** Debug builds, and builds made with the `test-hooks` feature, can trust one extra
   loopback root certificate. Release builds compile that out (`SECURITY.md`, "Test hooks").

## The JavaScript engine's host boundary

`gust-js` is an embeddable interpreter. Its only view of the outside world is the `Host` trait
(`crates/gust-js/src/lib.rs`, documented there in full). The pieces a DOM or Web API layer
needs:

- **Host values.** `Value::HostObject(id)` and `Value::HostFunction(id)` carry host-chosen ids.
  Property access, assignment, deletion, calls and construction are forwarded to `Host::get`,
  `set`, `delete`, `call` and `construct`. Missing names fall back to `Object.prototype` /
  `Function.prototype`, so `hasOwnProperty`, `call`, `apply` and `bind` work on them.
- **Enumeration.** `Host::own_keys` lists a host object's own enumerable string keys (the Web API
  host reports `dataset`, `classList`, `attributes` and node collections); `for-in`,
  `Object.keys`, spread, `Object.assign`, `JSON.stringify` and descriptor queries use it.
- **Classes.** A host function acts as a constructor through `Host::construct`, `instanceof`
  through `Host::has_instance`, and exposes `prototype` through `Host::get_function`.
- **The global object.** `Host::global_object` makes `window` the engine's global object:
  `window === globalThis`, global `var`/`function` declarations are `window` properties and
  `window.x = 1` makes `x` a global. `Host::is_global_object` marks it; `has_property` marks the
  names the host keeps for itself.
- **Binary data.** The engine owns `ArrayBuffer`, every integer/float typed array and `DataView`.
  `Float32Array` arguments reach host functions as `Value::Float32Array`; other buffer sources
  are copied out through `Host::buffer_source_argument`.
- **Safety.** The engine runs on its own 512 MiB lazily-committed stack with recursion guards,
  accepts sources up to 16 MiB and 4,000,000 tokens, and bounds steps, objects and storage, so a
  hostile page can fail a script but not the process.
- **Diagnostics.** Errors carry V8-style `stack` strings; `Realm::eval_with_url` names the
  script in the frames.

## The page library (Web API surface)

Everything a page sees beyond the DOM tree itself is JavaScript that runs in the page's realm
before any page script: `crates/gust-render/src/script/prelude/*.js` (core, util, url, blob,
fetch, window, dom), concatenated by `prelude.rs` into one function that receives `window` and
the hidden `__gust` bridge object. After it ran, the name `__gust` stops resolving.

Layering, from the page down:

1. The page library (JavaScript): events (`Event` hierarchy, `EventTarget` and dispatch),
   timers/rAF/rIC, `AbortController`, `URL`/`URLSearchParams`, `TextEncoder`/`TextDecoder`,
   `atob`/`btoa`, `crypto`, `Blob`/`File`/`FileReader`/`FormData`, `Headers`/`Request`/`Response`,
   streams, `fetch`, `XMLHttpRequest`, `console`, `performance`, `location`, `history`,
   `screen`, `navigator` properties, `localStorage`/`sessionStorage`, `structuredClone`,
   `MessageChannel`/`BroadcastChannel`/`postMessage`, `matchMedia`, the DOM methods written in
   JavaScript, `MutationObserver`, `IntersectionObserver`, `ResizeObserver`, `Range`,
   `Selection`, `TreeWalker`, `DOMParser`, CSSOM sheets, `customElements` registry and the
   stubs pages feature-detect (`Worker`, `AudioContext`, `FontFace`, canvas classes, ...).
2. The bridge, `script/native.rs`: a table of natives (`method`, `entry`, `proto`, `dom`,
   `navigate`, `storage`, `netSend`, ...). `method(class, name, fn)` makes a JavaScript function
   the value of `name` on every host object of a class (`Node`, `Element`, `Document`,
   `DOMTokenList`, ...); `entry(name, fn)` publishes a function Rust calls back into
   (`viewport`, `colorScheme`, `mutations`, `loaded`, `accessorSet`, `netDone`, ...).
3. The Rust host (`script.rs`, `script/dom_ops.rs`, `dom.rs`): the DOM tree, the properties that
   must be computed from it (`innerHTML`, `classList`, `dataset`, `attributes`, geometry), the
   mutation log, the request queue and the outbox.

Host objects are opaque ids to the interpreter, so JavaScript cannot define getters on them.
The split follows from that: methods can be JavaScript (`method`), properties that read the tree
are Rust (`get_ext`), and anything that must run page code later goes through `entry`.

### Embedder interface (`RenderDocument`)

Setters, called before `run_scripts`: `set_document_url`, `set_user_agent`, `set_referrer`,
`set_script_viewport` (also notifies a running page: `resize`, media-query change events),
`set_dark`, `set_local_storage`.
Queues the embedder drains after every turn of the page:

| Method | What it carries |
|--------|-----------------|
| `take_net_requests` / `take_net_aborts` | `fetch`/XHR/`Image.src` requests: method, URL, headers, credentials mode, body bytes |
| `complete_net_request` / `progress_net_request` | the response (status, headers, bytes) or a network error; chunked progress for streaming reads |
| `take_navigations` | `location.assign/replace/reload/href=`; hash-only changes stay in the document |
| `take_storage_writes` | `localStorage` set/remove/clear for the origin, in order |
| `take_cookie_writes` | raw `document.cookie = ...` strings (the jar itself stays with the embedder) |

Geometry: after each layout the renderer publishes border boxes of block-level elements
through the shared `PageInfo::rects`; `getBoundingClientRect`, `offset*`, `client*`,
`IntersectionObserver` and `ResizeObserver` read the last layout. Boxes of inline elements and
anything before the first layout read as zero.

### What the library needs from the other agents

These are the interfaces the library is coded against, with the fallback used today.

| Needs | Owner | Fallback now |
|-------|-------|--------------|
| `new ArrayBuffer(n)` / typed-array construction from a host function, `Uint8Array.subarray/slice/set`, `DataView`, `Int32Array`, `Uint32Array`, `Float64Array`, `Uint8ClampedArray` | engine | delivered: the engine has `ArrayBuffer`, every typed array and `DataView`; the library builds them in `toArrayBuffer`/`toUint8Array`, and `compatDefine` shims are no-ops. `ImageData.data` is still a plain array |
| `class X extends HTMLElement` and `new X()` returning a host node (custom elements) | engine | `customElements.define` records the class and calls its `connectedCallback` once with `this` bound to existing matching elements; instances are not upgraded |
| Getters on host objects that run JavaScript with a realm (`Host::get` receives no realm) | engine | data-derived properties are written in Rust |
| `Symbol.iterator` on host collections (`for (x of document.querySelectorAll(...))`) | engine | `forEach`, `values()` arrays, `Array.from` |
| `.call/.apply/.bind` on host functions | engine | delivered (host functions fall back to `Function.prototype`) |
| `Intl`, `BigInt`, `WebAssembly` | engine | `Intl` (minimal en-US) and `BigInt` delivered; `WebAssembly` is absent |
| Cookie jar integration (`Cookie` header on fetch/XHR, `Set-Cookie` into `document.cookie`) | pipeline | `PageInfo::cookie` seeds `document.cookie`; script writes go to `take_cookie_writes` |
| CORS/CSP/mixed-content policy for the request queue | pipeline | the queue forwards every request; the embedder decides |
| Persisting `localStorage`; loading it into `PageInfo::local_storage` | pipeline | in-memory per document plus `take_storage_writes` |
| Executing script elements inserted at runtime | pipeline | not wired |
| Navigations: acting on `take_navigations` | pipeline | not wired |
| External stylesheet text for `getComputedStyle` | pipeline | inline and user-agent styles only |

## What is not connected yet

- `gust-ext` is a tested data model and decision logic for WebExtensions. No code path in the
  browser calls it (`docs/EXTENSIONS.md`).
- `platform/macos/regex/regex.m` exports `gust_regex_match` but no Rust code calls it; the
  JavaScript regular-expression engine is pure Rust (`crates/gust-js/src/regex.rs`).
- Import maps are not implemented.
