# Contributing to Gust

Thanks for helping. This page says how to build, test, lint, package and verify Gust, how commits
are written and where a new feature goes. For how the pieces fit together read
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) first.

## Requirements

- macOS. Gust uses Core Text, Core Graphics, Metal, Foundation networking and AVKit, so it builds
  and tests only on macOS (CI runs on `macos-latest`).
- Xcode command-line tools (`xcode-select --install`): the build scripts call `xcrun clang`.
- A stable Rust toolchain with `rustfmt` and `clippy`. `rust-toolchain.toml` selects `stable`;
  rustup does not download a toolchain that is already installed.
- Python 3 and the system `openssl` for the HTTPS test fixtures and the tools. Chrome is needed
  only for the comparison tools.
- No third-party crates or libraries. A change that adds one needs a very good reason and a
  discussion first.

## Build

```sh
cargo build --locked                  # debug, all crates
cargo build --release --locked        # release
```

`Cargo.lock` is committed and CI builds with `--locked`. When you add a crate or dependency, run
`cargo update --workspace --offline` once and commit the lock file.

## Test

```sh
cargo test --workspace --locked       # every crate: 585 tests pass, 3 ignored benchmarks and live probes
cargo test -p gust-render             # one crate
cargo test --locked -p gust-net downloads   # a name filter
```

Expect the suite to take under a minute. The network tests start local Python HTTPS servers
(`tests/support/*.py`) with throwaway certificates; they need no internet and leave system trust
settings alone. Ignored tests are benchmarks you run on purpose, for example
`python3 tools/bench/bench_download.py`.

Rust unit tests live next to the code they test: in a `tests` module or file inside the crate (for
example `crates/gust-net/src/tests/`). Bundle and packaging checks that read repository files are
integration tests in `crates/gust/tests/`.

### Test hooks

Debug and test builds can trust one extra loopback certificate so the real loaders and the window
can talk to the local fixtures. Release builds compile that out (`GUST_TEST_HOOKS` is 0), so:

- `cargo test --release` fails the fixture tests unless you add the feature:
  `cargo test --release -p gust-net --features test-hooks`.
- The scripts that drive the real app (`tools/test/verify_downloads_app.py`,
  `tools/bench/perf_scroll.py`, `tools/bench/perf_modules.py`) need an app built with the hooks:
  `tools/package/package.sh --test-hooks` writes it to `target/test-hooks/release/Gust.app`, and
  each of those scripts accepts `--package` to build it first. Never distribute that bundle.

See the "Test hooks" section of [SECURITY.md](SECURITY.md).

## Lint and format

```sh
cargo fmt --all
cargo clippy --workspace --all-targets --locked -- -D warnings
```

CI fails on any formatting difference or any clippy warning. Shared lint settings live in
`[workspace.lints]` in the root `Cargo.toml`; every crate opts in with `[lints] workspace = true`.
`.editorconfig` covers the other file types (4 spaces, LF, final newline).

## Package and verify

```sh
tools/package/package.sh              # target/release/Gust.app, signed ad hoc
target/release/Gust.app/Contents/MacOS/Gust verify-renderer "$PWD/Cargo.toml"
```

`verify-renderer` must print every `verified` line: the renderer is sandboxed (it cannot read the
file or reach the network), recovers from a crash and renders its checks. Run it whenever you touch
`platform/macos/window`, `crates/gust/src/apple.rs`, the entitlements or `package.sh`. The other
verifiers (`verify-page-socket`, `verify-live-import`, `verify-mse <mp4>`) are described in the
README and some need internet access.

Python tools run from the repository root and work from any directory. Before you change one, run
it with `--help`, and run the relevant one end to end:

```sh
python3 tools/bench/perf_gate.py           # time and memory against headless Chrome
python3 tools/compat/compare_layout.py     # pixel comparison of fixtures/render with Chrome
python3 tools/test/fuzz_smoke.py --cases 100
```

The network corpus, WPT subset and long fuzz run are manual (`docs/TESTING.md`).

## Commits and pull requests

- Write a short imperative subject, 72 characters or fewer: "Fix flex item min-content sizing". An
  optional area prefix is fine when it helps (`net:`, `app:`, `docs:`). Say why in the body when it
  is not obvious.
- One logical change per commit. Keep moves and renames in their own commit and use `git mv`, so
  history follows the file. Do not mix a restructure with a behavior change.
- Every commit should build and pass the four checks: `cargo build --locked`,
  `cargo test --workspace --locked`, the clippy command above and `cargo fmt --all --check`.
- Say what you ran and what you could not run in the pull request. Changes to the renderer or
  loader should include a test; changes to packaging or the window should say whether
  `verify-renderer` was run.
- Security problems go through private reporting, not issues: see [SECURITY.md](SECURITY.md).

## How to add a feature

Pick the crate by the layer the feature belongs to:

| Feature | Where |
| --- | --- |
| A JavaScript language or built-in feature | `crates/gust-js/src/` (parser, `runtime/`, `prelude.js`) |
| HTML, CSS, layout, painting, DOM or a page API | `crates/gust-render/src/` (`css.rs`, `html.rs`, `script/` ...) |
| Network behavior: redirects, cache, cookies, sockets, downloads | `crates/gust-net/src/` and `platform/macos/net/` |
| Window, tabs, address bar, presentation | `platform/macos/window/` |
| Something that crosses a process boundary | the `GustRenderer` XPC protocol in `app.m` and `crates/gust/src/apple.rs` |
| WebExtensions logic | `crates/gust-ext/src/` |

Then:

1. **Write the test first or with the change**, in the same crate. Pure logic gets a unit test; a
   page-level behavior gets a document test in `gust-render`; a network rule gets a fixture test in
   `gust-net` (see `crates/gust-net/src/tests/hardening.rs` for the pattern).
2. **Keep the Rust surface narrow.** Prefer `pub(crate)` and re-export what other crates need from
   the crate root. A crate may not depend on a crate above it in the graph
   (`gust-js` <- `gust-render` <- `gust`; `gust-net` <- `gust`).
3. **Crossing into Objective-C?** Put the Objective-C in `platform/macos/<area>/`, add the file to the
   `sources` list in the owning crate's `build.rs`, declare the function in an `extern "C"` block
   next to its only caller, and check pointers and lengths on the Rust side. Anything callable from
   Objective-C gets the same null, UTF-8 and size checks as the functions in `apple.rs`, and a test
   in `crates/gust/src/tests/ffi.rs`.
4. **Touching trust or the network?** Keep to the rules in [SECURITY.md](SECURITY.md) (HTTPS only,
   same-origin subresources, bounded sizes and times) and add a regression test.
5. **Update the docs** that describe the behavior ([docs/](docs)), and add a line to
   [CHANGELOG.md](CHANGELOG.md) under "Unreleased".
6. **Run the checks** from "Lint and format", "Test" and, for window or packaging changes,
   "Package and verify".
