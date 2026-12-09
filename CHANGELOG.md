# Changelog

All notable changes to Gust are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Gust has not been released yet, so
everything is under "Unreleased" and the version in `Cargo.toml` (0.1.0) is a placeholder.

## [Unreleased]

### Changed

- The repository is now a Cargo workspace: `gust-js`, `gust-render`, `gust-net`, `gust-ext` and the
  `gust` binary live in `crates/`. Behavior is unchanged and all 585 tests still pass.
- Objective-C sources, plists and entitlements moved from `native/` to `platform/macos/`, grouped
  into `window/`, `net/`, `media/`, `graphics/`, `regex/` and `resources/`. Each crate compiles only
  the native code it owns, so a crate's tests link on their own.
- Scripts moved from `scripts/` to `tools/` (`bench/`, `test/`, `compat/`, `package/`, `lib/`).
  `scripts/package.sh` is now `tools/package/package.sh`.
- `SECURITY-NOTES.md` is now `SECURITY.md`, with instructions for reporting a vulnerability through
  GitHub private vulnerability reporting.
- CI runs clippy, tests and the tooling check across the workspace and checks that the release
  binary contains no test hooks.

### Added

- `docs/ARCHITECTURE.md`, `docs/README.md`, `CONTRIBUTING.md`, this changelog, `.editorconfig` and
  `rust-toolchain.toml`.
- A `test-hooks` cargo feature and `tools/package/package.sh --test-hooks`, which build the app with
  the test-only trust hooks for the app-driving scripts.
- An integration test for the renderer entitlements and signing flags (`crates/gust/tests/bundle.rs`).

### Security

- The test-only trust hooks (`GUST_TEST_FIXTURE_ROOT`, `gust_set_test_fixture_root`,
  `GustDownloadManager.fixtureRootCertificate`, `gust_downloads_set_fixture_root` and the
  per-request fixture anchors of the loaders) are compiled out of release builds. A release app
  ignores the environment variable. Debug and test builds, and builds with the `test-hooks`
  feature, keep them.

## Foundations (before the changelog)

What the project contained when this file was started:

- **Network layer.** HTTPS-only loader on `NSURLSession` with TLS 1.2 or newer, system trust,
  bounded redirects, bodies and timeouts, an in-memory HTTP cache, an in-memory cookie jar, same-origin
  enforcement for scripts, stylesheets, modules and WebSockets, typed errors, and `gust fetch`.
  A native WebSocket transport (`gust socket`) and a segmented, resumable downloads manager with
  quarantine flags.
- **Renderer.** HTML parser, CSS engine (selectors, cascade, flexbox, grid, tables, positioned
  layout, forms), SVG, images, Core Text layout and Core Graphics painting, canvas 2D, a small
  WebGL subset on an offscreen Metal surface, inline video and a `MediaSource` path for one completed
  fragmented-MP4 buffer.
- **JavaScript engine.** A from-scratch interpreter with classes, generators, async functions,
  promises, modules and dynamic import, regular expressions, `Proxy`, typed arrays and a JavaScript
  prelude for newer built-ins.
- **Browser.** An AppKit window with tabs, an address bar that also searches, bookmarks, a
  downloads list and a native video player. Pages are painted by a sandboxed XPC renderer process
  that is restarted if it dies. `verify-renderer`, `verify-page-socket`, `verify-live-import` and
  `verify-mse` check the packaged app.
- **WebExtensions foundation** (`gust-ext`): manifest, match-pattern, permission, messaging,
  storage and zip logic with tests. Not connected to the browser.
- **Tooling and docs.** Benchmarks and a performance gate against Chrome, a real-site
  compatibility corpus, a WPT subset runner, a Test262 profile, a fuzz smoke test, a React
  compatibility check, a CI workflow, and the documents in `docs/`.
