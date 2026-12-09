# WebExtensions in Gust

Status: foundation only. `crates/gust-ext/src/` holds the data model and decision logic for running
Chrome MV3 and Firefox MV2/MV3 extensions. **No extension can run in Gust today.** Nothing in
`crates/gust-ext/src/` is called from the JS engine, the DOM, the renderer, the network stack or the
AppKit shell, and `crates/gust-ext/src/lib.rs` carries `#![allow(dead_code)]` for exactly that reason.
This document says what exists, what each other layer must add, and what real extensions
will and will not do once that is done.

Everything is pure Rust with no third-party crates, matching the rest of the project.

## 1. What exists

| Module | Purpose | Tests |
|---|---|---|
| `json.rs` | Bounded JSON parser/serializer (`Json`, `Limits`). Depth, size and item caps; manifests may carry comments and a BOM. | yes |
| `match_patterns.rs` | URL parsing/normalisation and the WebExtensions match-pattern engine (`<all_urls>`, scheme/host/path wildcards, globs for `include_globs`/`exclude_globs`), pattern subsumption and union. | yes |
| `manifest.rs` | Manifest parsing and validation for Chrome MV3 and Firefox MV2/MV3, `_locales` + `__MSG_x__` resolution (`I18n`), flavor detection, path normalisation, shortcut validation, warnings for unsupported keys. | yes |
| `content_scripts.rs` | `plan()`: for a page URL + frame, which scripts/styles run at `document_start`/`document_end`/`document_idle`, in which world, in what order. `ScriptRegistry` mirrors `scripting.registerContentScripts`. | yes |
| `storage.rs` | `storage.local`/`sync`/`session`/`managed` over a `KvStore` trait: Chrome quotas, atomic writes, `StorageChange` records, `unlimitedStorage`, session access level. | yes |
| `messaging.rs` | Deterministic in-process router for `runtime.sendMessage`/`onMessage` and long-lived ports, including `externally_connectable`. Produces an outbox of `Delivery` records; it never calls into JS. | yes |
| `permissions.rs` | Permission table with install-prompt warnings, optional permissions, per-site access (on click / specific sites / all sites), `activeTab` grants, persistence. | yes |
| `api.rs` | The `chrome.*`/`browser.*` surface table with status per namespace and member, a generated compat report, manifest compatibility analysis, extension URL helpers, and the promise-vs-callback shim specification as testable Rust. | yes |
| `zip.rs` | Dependency-free ZIP + inflate + CRC-32 + CRX2/CRX3 header reader with strict path-traversal protection. Unpacks `.crx`, `.xpi`, `.zip`. | yes |

`cargo test --locked -p gust-ext` runs 205 tests. They are unit tests of logic against hand-built
inputs and a few vectors generated with Python's `zlib`/`zipfile`. They do not exercise a real
extension, a real page or a real browser window.

### Design rules followed throughout

* No I/O in decision code. Time is passed in (`now_ms`), storage is a trait, the router returns
  deliveries instead of invoking callbacks. This makes every behaviour reproducible in a test.
* Every input that comes from an extension or a package is bounded: manifest size, nesting
  depth, array lengths, message size (64 MiB), storage quotas, zip entry counts and expanded size.
* Where Chrome and Firefox differ, a decision was made once and is listed in section 4.

## 2. Pipeline for installing and running an extension

```
.crx / .xpi / .zip bytes
   -> zip::unpack_extension()            strict unpack, manifest.json must be at the root
   -> Unpacked::parse_manifest(locale)   Manifest + warnings, i18n resolved
   -> permissions::install_prompt()      what the UI shows the user
   -> PermissionState::new()             after the user accepts
   -> zip::extract_to_dir()              only after acceptance; fresh, empty directory
   -> per navigation:
        content_scripts::plan()          which scripts to inject into this frame
        permissions::PermissionState::can_access_url()
   -> at runtime:
        Router / StorageManager / PermissionState / ScriptRegistry
```

`api::analyze_manifest()` can run right after parsing to tell the user, before install, that an
extension will not work (see section 6).

## 3. Hooks the other layers must add

Each hook is the smallest thing needed. Nothing below exists yet. Names are suggestions; the
contract is the behaviour. "Owner" is the layer that has to do the work. Items are ordered so
that each unlocks a runnable milestone.

### Milestone A: content scripts only (no background, no popup)

Enough for userscript-style extensions (restyle a site, add a button, read the DOM).

**JS engine (`crates/gust-js/src/**`)**

1. **Multiple realms/globals per page.** An isolated world is a second global object (with its
   own `Object`, `Array`, etc.) that shares the same DOM but not the page's JS properties.
   `World::Isolated` needs one realm per (extension, frame); `World::Main` runs in the page's
   own realm. Required API: `create_realm(label) -> RealmId`, `eval_in_realm(RealmId, source, filename)`,
   `destroy_realm(RealmId)`.
2. **DOM wrapper identity across realms.** A node wrapper created in the isolated realm must refer
   to the same underlying node as the page's wrapper, and expandos set on one must not be visible
   on the other. Without this, isolated worlds are just "run script with a different global" and
   extensions that rely on page-property isolation will break or leak.
3. **Error reporting hook.** `eval_in_realm` must return the exception (message, filename, line)
   so extension errors can be surfaced without crashing the page.
4. **Host-function binding.** A way to install native functions on a realm's global that receive
   JSON-compatible arguments and return JSON-compatible values or a pending token. The shim in
   section 3.3 is written in JS and only needs `__gust_ext_call(method: string, args_json: string) -> token`
   plus a way for native code to resolve/reject a token later and to fire events (see Milestone B).
5. **Structured clone for messages.** `Json` is what `crates/gust-ext` carries; the JS side must serialise
   to and from it (`JSON.stringify` semantics are acceptable; `undefined`, functions and cycles are
   dropped or rejected exactly as Chrome does for `runtime.sendMessage`).

**DOM/page (`crates/gust-render/src/**`, `platform/macos/window/app.m`)**

6. **Frame lifecycle events.** For every frame (top and subframes, including `about:blank`/`srcdoc`/`blob:`
   children) report: `document_start` (before any page script runs, document element may not
   exist), `document_end` (parsing finished, `DOMContentLoaded` time), `document_idle` (after
   `load`, or earlier when the page is idle, never later than a short timeout). These map to
   `manifest::RunAt`.
7. **Frame description.** Per frame provide a `content_scripts::FrameInfo`: its URL, whether it is
   top-level, the parent URL if any, and for opaque-origin frames the initiating URL (needed by
   `match_origin_as_fallback`/`match_about_blank`).
8. **Style injection.** `insert_user_stylesheet(frame, css_text, origin = author|user) -> handle`
   and `remove_user_stylesheet(handle)`. The plan emits CSS steps before JS steps at a phase.
9. **Execution order.** Call `content_scripts::plan(scripts, &frame, &PlanContext)` per frame, then
   for each phase run `InjectionPlan::steps(run_at)` in order (CSS, then JS, per script, scripts in
   manifest order). Files come from the unpacked package via `InjectionPlan::files()`.

**Network (`crates/gust-net/src/net.rs`, `platform/macos/net/net.m`)**

10. **`chrome-extension://` loading.** Serve package files for URLs accepted by
    `api::resolve_extension_url()` (it rejects traversal, encoded dots, backslashes, empty
    segments). Sub-resource requests from web pages to an extension URL must be allowed only when
    `Manifest::is_web_accessible(path, requester_url)` says so. Extension-origin pages are
    same-origin to themselves and must not be reachable from arbitrary web content otherwise.
11. **CSP for extension pages.** Apply `manifest.content_security_policy` (parsed and kept as text for
    `extension_pages`/`sandbox`; no defaults are filled in, so the host must supply Chrome's defaults
    when the manifest declares none, and must not let a declared policy loosen what the platform forbids).
12. **Cross-origin fetch exemption.** Extension contexts with matching host permissions may fetch
    those hosts without CORS (`PermissionState::can_access_url`). Requires a per-request
    "initiator is extension X" flag in the fetch path.

**UI (`platform/macos/window/app.m`)**

13. **Install flow.** Show `InstallPrompt` (warnings are already deduplicated and host-summarised);
    on accept call `PermissionState::new`, `extract_to_dir`, persist `PermissionState::to_json()`.
14. **Per-site access control.** A menu or toolbar item that calls `set_site_access` and, for
    "on click", `grant_active_tab(tab, url)`; revoke on navigation via `on_navigation`.
15. **Private windows and `file://`.** Expose the two opt-ins (`set_allowed_in_private`,
    `set_file_access`) in an extension management page.

### Milestone B: background context and messaging

Needed by almost everything that is not a pure page restyler.

**JS engine**

16. **Long-lived background realm.** A realm with no DOM window (MV3 service worker semantics)
    or with a hidden document (MV2 background page / Firefox event page). Needs timers, `fetch`,
    `Promise` job queue, and the ability to be suspended and woken by an event. A minimal
    approximation is to run the background as a hidden page and never suspend it; this differs
    from Chrome but keeps almost all extensions functional.
17. **ES module support** for `background.type: "module"` and `import` in service workers, if the
    engine lacks it.
18. **Event loop integration.** After each `Router::drain()`, deliver every `Delivery` to the
    target realm by calling the registered listener and reporting back one of:
    `Router::respond`, `Router::decline`, or "listener returned true / a promise", via
    `api::classify_listener_return()`.

**Shim (JavaScript, injected into every extension realm)**

The shim is the one deliverable that must be written in JS. Its behaviour is specified, and
testable, in `api.rs`:

* `chrome.*` and `browser.*` are two objects over one set of native bindings.
* `browser.*` methods always return a Promise and reject if called with a trailing function
  (`api::decide_style`).
* `chrome.*` methods use the trailing function as a callback if there is one, otherwise they
  return a Promise (superset of Chrome MV2 behaviour).
* Optional-argument resolution follows `api::resolve_args` and the signatures in `api::METHOD_SIGS`.
* `runtime.lastError` is set for the duration of a callback; an unchecked error logs
  `api::UNCHECKED_LAST_ERROR_PREFIX` + message.
* A missing member must be `undefined` (not a throwing stub), so feature detection works. Use
  `api::find_namespace()` to decide which namespaces to create for a given manifest and its
  granted permissions.
* `onMessage` listeners: `return true` keeps the channel open for `sendResponse`; returning a
  Promise resolves the response (Gust applies Firefox semantics on both objects);
  anything else declines (`api::classify_listener_return`).
* Replies to `runtime.sendMessage` translate as `api::message_reply_to_js`: with no responder,
  `chrome` reports "The message port closed before a response was received." and `browser`
  resolves `undefined`.

**Native glue**

19. A single native entry point, e.g. `ext_call(ext_id, context_id, method, args_json) -> result`,
    dispatching into `StorageManager`, `Router`, `PermissionState`, `ScriptRegistry`, plus a
    persistence layer behind `storage::KvStore` (a file per extension, atomically replaced, is enough).
20. **Tab model.** `tabs.sendMessage`/`tabs.connect` already route via `Target::Tab`, but need a
    mapping from `(tab id, frame id)` to a content-script `ContextId`. The browser shell must hand
    out stable integer tab and frame ids.
21. **Alarms/timers and wakeups.** Not written (`alarms` is `missing`), but trivially pure.

### Milestone C: UI surfaces

22. **Toolbar action.** Render `manifest.action` / `browser_action` (icon, title, badge, popup).
    The popup is an extension-origin page in a small borderless view; closing it destroys its context
    (`Router::unregister_context`).
23. **Options page** (`options_ui`/`options_page`), **commands** (`manifest.commands`, shortcuts are
    already validated), **context menus**, **notifications**, **side panel/sidebar**: none exist.
24. **Management page** listing installed extensions with enable/disable, remove, site access,
    private/file toggles.

### Milestone D: network interception (required by content blockers)

25. **`declarativeNetRequest`**: a rule engine (URL filter syntax, regex, domain conditions,
    resource types, priorities, redirect/modify-headers/allow actions, static rulesets from
    `declarative_net_request.rule_resources`, dynamic and session rules) plus a hook in the fetch
    path that runs it before the request leaves the process. Not written.
26. **`webRequest`**: observation hooks at each stage; blocking handlers need a *synchronous*
    round trip from the network thread to the background realm, which is a significant
    architecture change. Not written.

## 4. Chrome vs Firefox decisions

Where the two ecosystems disagree the following was chosen, so the behaviour is predictable and
changeable in one place.

* **Flavor detection** (`manifest::Flavor`): Firefox if `browser_specific_settings.gecko` or
  `applications.gecko` is present, or if an MV3 manifest uses `background.scripts` without
  `service_worker`. Otherwise Chrome. Only the version-string rule and a few warnings depend on it.
* **Version strings**: Chrome format (1-4 dot-separated integers, each at most 65535) for Chrome
  manifests; Mozilla toolkit versions for Firefox manifests.
* **Extension URL scheme**: always `chrome-extension://<id>/` (`api::EXTENSION_SCHEME`). Firefox's
  `moz-extension://` is not produced; Firefox extensions that hardcode that scheme will fail.
* **`browser` object**: always present, in both flavors, promise-only.
* **`chrome` object**: always present, callback-or-promise. Chrome MV2 would return `undefined`
  without a callback; Gust returns a Promise (harmless superset).
* **`onMessage` returning a Promise**: honoured on both objects (Firefox behaviour; Chrome ignores it).
* **No response to `sendMessage`**: `chrome` rejects with "message port closed"; `browser` resolves `undefined`.
* **Match patterns**: `*` scheme means http/https only; `<all_urls>` means http, https, ws, wss, ftp,
  file. A missing port matches any port. Paths match against path plus query, never the fragment.
* **`match_about_blank`/`match_origin_as_fallback`**: handled using an initiator URL supplied by the
  host; if the host cannot supply one the frame is treated as opaque and is not matched.
* **Host permissions on MV3**: separate `host_permissions`; on MV2 hosts live in `permissions` and are
  split out by looking for `://` or `<all_urls>`. Whether declared hosts are active right after install is
  the caller's choice (`PermissionState::new(.., hosts_granted_on_install)`): `true` gives all-sites access
  (Chrome's default; Firefox MV2), `false` starts at "on click" (Firefox MV3 treats host permissions as
  optional, and the user can withhold them in Chrome).
* **`storage.session`** exists for both flavors. **`storage.sync`** keeps Chrome's quotas but never
  leaves the device. **`storage.managed`** is always empty.
* **Unsupported manifest keys** (see `manifest::UNSUPPORTED_KEYS`) are accepted with a warning, not an error,
  so an extension is not refused merely because it declares, for example, `devtools_page`.

## 5. Package handling and its limits

`zip.rs` accepts `.zip`, `.xpi` and `.crx` (v2 and v3). It rejects, for the whole archive:

* absolute paths, `..` or `.` segments, empty segments, backslashes, drive letters (`C:`), percent-encoded
  dots, NUL/control characters, non-UTF-8 names, and names that are not already in canonical form;
* duplicate entries and entries that differ only by case (including through a parent directory);
* a path that is both a file and a directory, or lies under a file;
* symlinks and other special files (by the Unix mode in the external attributes);
* encrypted entries, ZIP64, multi-disk archives, compression methods other than stored and deflate;
* sizes or CRC-32 that do not match, data outside the archive, overlapping entries, trailing bytes
  after the end-of-central-directory record;
* more than 20,000 entries, 64 MiB for one file, 256 MiB expanded, or a 128 MiB archive (`UnpackLimits`).

Inflate stops as soon as output exceeds the size the archive declared, so a decompression bomb is
cut off early rather than expanded. `extract_to_dir` additionally re-checks that every path is a chain
of plain components, requires an empty destination, and creates files with `create_new`, so it will not
write through an existing file or symlink.

Gaps, stated plainly:

* **Signatures are not verified.** A CRX's signed header (RSA/ECDSA proofs, CRX id) and an XPI's
  `META-INF` signature are skipped. Whatever delivered the file is the only thing trusted. The extension
  id for a CRX is not derived from the key here; the host must decide how to assign ids (Chrome derives
  it from the public key, Firefox uses `browser_specific_settings.gecko.id`; `Manifest::gecko_id()` is available).
* **No update mechanism**, no Web Store or AMO client, no install-from-URL.
* `extract_to_dir` assumes a private directory: another process racing on the destination is out of scope.
* ZIP64 means no archive can exceed 4 GiB or 65,534 entries; real extensions are far below that.
* The inflater was checked against zlib-generated streams (fixed, dynamic and stored blocks) and fuzzed
  by flipping every byte of a sample archive. It has not been run against a large corpus of real packages.

## 6. Compatibility: what will and will not work

`api::generate_report().to_markdown()` renders the live table. Summary of its current contents: runtime
(messaging only), `storage.*`, `i18n`, `permissions` and the `scripting` registry are implemented as logic;
`tabs` is messaging only. Everything else, including `action`, `alarms`, `commands`, `contextMenus`, `cookies`,
`declarativeNetRequest`, `webRequest`, `webNavigation`, `windows`, `notifications`, `downloads`, `history`, `bookmarks`,
`identity`, `management`, `omnibox`, `devtools`, `proxy`, `sidePanel`, `offscreen`, is **missing**.
Remember also that "implemented" means the Rust logic exists and is tested; it is not callable from a page.

What this means for real extensions, once milestones A and B are done:

| Kind of extension | Expectation |
|---|---|
| Site restyling, "inject a script/CSS on these pages" | Likely works after Milestone A. |
| Extensions that read/write `storage`, show an options page, message between content script and background | Likely works after Milestones A to C, apart from bugs. |
| Anything needing `tabs.query`/`create`/`update`, `windows`, `webNavigation`, `cookies`, `alarms`, `contextMenus`, `notifications` | Needs those namespaces written first. Many popular extensions use at least one. |
| **uBlock Origin** (MV2) | **Will not work.** Its core is blocking `webRequest` (`webRequestBlocking`), plus `webNavigation`, `contextMenus`, `privacy`, a persistent background page and a very large amount of DOM/CSS injection. Milestone D (synchronous network interception) is a prerequisite and is not designed. |
| **uBlock Origin Lite** (MV3) | **Will not work yet.** Needs `declarativeNetRequest` with static rulesets (tens of thousands of rules), `scripting`, `activeTab`. It is the most feasible blocker to target, but requires the rule engine in Milestone D. |
| Password managers | Will not work: need `nativeMessaging`, autofill into arbitrary frames, `identity`, usually `webRequest`. |
| VPN/proxy extensions | Will not work: `proxy`, `webRequest`. |
| DevTools extensions, `debugger`, `tabCapture`, `desktopCapture` | Not planned. |
| Extensions that call Chrome-only or Firefox-only APIs unconditionally | Break at the first call; feature detection works because missing members are `undefined`. |

`analyze_manifest()` classifies a parsed manifest as `LikelyWorks`, `Partial` or `WillNotWork` from its
permissions, background style and declared rulesets, and lists the reasons. It is a heuristic over manifest
declarations only. It cannot see what the extension's code actually calls, so `LikelyWorks` is not a promise.

## 7. What is not verified

* No real extension has been loaded, unpacked or run. All tests use synthetic manifests and archives.
* Nothing has been compared against Chrome's or Firefox's implementation beyond reading their documented
  behaviour. The match-pattern and manifest rules follow MDN and the Chrome docs as understood at the time of
  writing; edge cases (for example IDN hosts, unusual `file:` URLs, quirks in older manifests) may differ.
* The permission warning texts approximate Chrome's but are not a verified copy; wording is for the UI owner to adapt.
* Storage quota accounting counts the JSON text of keys and values; Chrome's exact accounting differs by small amounts.
* Messaging semantics (fan-out of ports, first-response-wins, `externally_connectable`) are modelled, not observed.
  Real-world ordering and timing between processes is not represented.
* The compat table's `implemented` status means logic plus tests, not integration.
* Performance was not measured. Match-pattern evaluation is linear in the number of patterns per script;
  a large ruleset or a manifest with thousands of patterns would want indexing.

## 8. Suggested order of work

1. JS engine: realms, host-function binding, error reporting (hooks 1 to 5).
2. Shell/DOM: frame lifecycle events and style injection (6 to 9), `chrome-extension://` loading (10 to 12).
3. Write the JS shim from `api.rs` and wire `ext_call` (hook 19). Run a trivial content-script extension end to end.
4. Background realm and messaging (16 to 18, 20).
5. Install UI and management page (13 to 15, 24).
6. Tab/window model plus the next namespaces by usage (`tabs`, `alarms`, `contextMenus`, `webNavigation`, `cookies`).
7. Only then decide whether to build `declarativeNetRequest`, which is the entry ticket for content blockers.
