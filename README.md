# Gust

[![CI](https://github.com/ethandadev/gust/actions/workflows/ci.yml/badge.svg)](https://github.com/ethandadev/gust/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform: macOS](https://img.shields.io/badge/platform-macOS-lightgrey.svg)

Gust is an original browser engine for macOS, written in Rust with Objective-C for the Apple
frameworks. It has its own HTML and CSS renderer and its own JavaScript interpreter, and it uses
no third-party runtime libraries or Rust crates: Cargo and the Xcode command-line tools are enough
to build it. A command-line tool and an AppKit window share one HTTPS loader, and the window paints
pages in a separate sandboxed renderer process.

## Status

Gust is an early, experimental project. It renders a subset of the web, so many real sites look
wrong or partly work, and some do not render usefully at all. It is not a replacement for a daily
browser, and it has not had an external security review (see [SECURITY.md](SECURITY.md) for what is
known). In particular:

- macOS only. It uses Core Text, Core Graphics, Metal, Foundation networking and AVKit.
- HTTPS only. There is no plain HTTP, and server authentication challenges (Basic, Digest,
  client certificates) are declined.
- The renderer is sandboxed; the browser process (networking, media, the window) is not.
- Import maps, `Intl`, `BigInt`, `TextEncoder`, `fetch` and many DOM and Web APIs are missing.
  Scripts that need them fail.
- WebExtensions exist only as a tested foundation (`crates/gust-ext`); no extension can run.
- A debug or `test-hooks` build can trust one extra loopback certificate for tests; release builds
  cannot (see [SECURITY.md](SECURITY.md)).

[docs/COMPAT-REPORT.md](docs/COMPAT-REPORT.md) records how Gust did on a list of real sites, and
[docs/TESTING.md](docs/TESTING.md) says what each number does and does not mean.

## What it does

- **Network.** An HTTPS loader on Foundation networking with TLS 1.2 or newer, system trust,
  bounded redirects, bodies and timeouts, an in-memory HTTP cache and an in-memory cookie jar.
  `gust fetch` uses it from the command line.
- **Window.** Tabs, an address bar that also searches, bookmarks, reload, a downloads list, a
  separate native player for direct video URLs, and same-origin HTTPS forms.
- **Renderer.** HTML parsing, a CSS engine with selectors, flexbox, grid, tables, positioned
  layout and forms, inline SVG, images, Core Text text layout and Core Graphics painting, in a
  sandboxed XPC process that is restarted if it dies.
- **Scripting.** A JavaScript interpreter with classes, generators, `async` functions, promises,
  modules (static and dynamic `import` of same-origin HTTPS modules), regular expressions with named
  groups, `Proxy`, typed arrays, `Map` and `Set`, and JSON. Page scripts can use the DOM, timers,
  canvas 2D, a small WebGL subset, text WebSockets to their own origin, inline `<video>` and a
  `MediaSource` path for one completed fragmented-MP4 source buffer.
- **Downloads.** A segmented, resumable downloads manager with quarantine flags and safe file
  names ([docs/DOWNLOADS.md](docs/DOWNLOADS.md)).
- **Tooling.** Benchmarks against Chrome, a real-site compatibility corpus, a WPT subset, Test262
  profile, a fuzz smoke test and a packaging script, all under [tools/](tools).

## Quick start

You need macOS, the Xcode command-line tools (`xcode-select --install`), a stable Rust toolchain
(`rustup` is fine) and Python 3 for the tests and tools.

```sh
tools/package/package.sh                  # builds target/release/Gust.app and signs it ad hoc
open target/release/Gust.app              # opens example.com
target/release/gust browse https://example.com/
```

In the window: `⌘T` opens a tab, `⌘W` closes it, `⌘L` focuses the address bar, `⌘R` reloads,
`⌘⌥←` and `⌘⌥→` switch tabs. The star saves the current address and the browser menu opens the
bookmarks. **Open Video URL…** in the browser menu plays a direct HTTPS media URL in a native
player window; click a supported same-origin video on a page to play it inline.

Command line, without the window (build with `cargo build --release --locked` first):

```sh
target/release/gust fetch https://example.com/ > page.html      # body to stdout, errors to stderr
target/release/gust report https://m.youtube.com/               # JSON: CSP, scripts blocked by policy, script errors
target/release/gust measure fixtures/static-snapshot.html       # render headlessly, print timings
target/release/gust screenshot fixtures/static-snapshot.html out.png 800 600 1
target/release/gust js script.js                                # run a script in the interpreter
target/release/gust socket <wss-url> <https-origin> [text]      # check the WebSocket transport
```

## Verify

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

The tests use a local HTTPS fixture (Python 3 and the system `openssl`, with a temporary
certificate; system trust settings are untouched). To check the signed app's renderer isolation and
recovery, give the verifier an absolute path to a harmless file outside the renderer's sandbox:

```sh
target/release/Gust.app/Contents/MacOS/Gust verify-renderer "$PWD/Cargo.toml"
target/release/Gust.app/Contents/MacOS/Gust verify-page-socket   # needs internet
target/release/Gust.app/Contents/MacOS/Gust verify-live-import   # needs internet
target/release/Gust.app/Contents/MacOS/Gust verify-mse path/to/small-fragmented.mp4
```

[CONTRIBUTING.md](CONTRIBUTING.md) has the full workflow, and [docs/TESTING.md](docs/TESTING.md)
describes the compatibility, WPT and fuzz runs.

## Measure performance

```sh
cargo build --release --locked
python3 tools/bench/benchmark.py            # headless timings on fixed local fixtures
python3 tools/bench/perf_gate.py            # time and memory against headless Chrome
python3 tools/bench/compare_chromium.py     # static PNG comparison
```

Set `GUST_TIMING=1` for stage timings on stderr (for the window, launch the app with the variable
and `--stderr`). These are controlled fixture measurements, not claims about real sites; read
[docs/PERFORMANCE.md](docs/PERFORMANCE.md) and [docs/PERF-FINDINGS.md](docs/PERF-FINDINGS.md) before
quoting a number.

## Repository layout

```text
crates/
  gust-js/        JavaScript engine (no native code)
  gust-render/    HTML, CSS, layout, painting, DOM and page scripting
  gust-net/       HTTPS loader, cache, cookies, WebSocket transport, downloads manager
  gust-ext/       WebExtensions foundation (not wired into the browser)
  gust/           the binary: command line, FFI glue, app and renderer entry points
platform/macos/   Objective-C for the window, networking, media, graphics; plists, entitlements
tools/            bench/, test/, compat/ and package/ scripts
tests/            Python test fixtures and test data
fixtures/         HTML pages for benchmarks, comparisons and the fuzzer
docs/             architecture, testing, performance, downloads, extensions
```

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains the crate graph, the browser and renderer
processes and the trust boundaries. [docs/README.md](docs/README.md) indexes the rest.

## License

MIT. See [LICENSE](LICENSE).
