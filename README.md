# Gust

Gust is an original Rust browser engine for macOS. The first build shares an
HTTPS loader between a command-line fetcher and an AppKit window. The window
paints HTML and CSS in a separate sandboxed renderer using Core Text and Core
Graphics. Rust/Cargo and the Xcode command-line tools build the app without
third-party runtime libraries.

## Build and open

```sh
./scripts/package.sh
./target/release/gust browse https://example.com/
```

The packaged app is `target/release/Gust.app`. Open it directly to load
`example.com`. Enter an HTTPS URL in the address bar to load another document.
The renderer supports subsets of HTML, CSS, SVG, and JavaScript. It executes
the current Example Domain script to add its illustration, translations, and
link. Many web platform APIs and language features are still in development.

## Fetch and verify

```sh
./target/release/gust fetch https://example.com/ > target/example.gust.html
/usr/bin/curl -qfsSL --compressed https://example.com/ > target/example.curl.html
cmp target/example.gust.html target/example.curl.html
cargo test --locked
```

The fetch command prints the response body to stdout and sends errors to
stderr. The HTTPS tests use a local fixture, a temporary certificate, and
system curl. The fixture uses Python 3 and the macOS OpenSSL command. It
leaves system trust settings intact.

To check the signed app's renderer isolation and recovery, give the verifier
an absolute path to a harmless file outside the renderer's sandbox.

```sh
./target/release/Gust.app/Contents/MacOS/Gust verify-renderer "$PWD/Cargo.toml"
```

## Measure performance

```sh
cargo build --release --locked
python3 scripts/benchmark.py
```

The benchmark reports headless timing on fixed local fixtures and saves
the samples and summary in `target/gust-benchmark.json`. Set
`GUST_TIMING=1` on a `fetch` or `measure` command for stage timings on stderr.
For window diagnostics, launch the packaged app with the same variable and a
log path.

```sh
open -n -a "$PWD/target/release/Gust.app" --env GUST_TIMING=1 \
  --stderr "$PWD/target/gust-window.log" --args browse https://example.com/
```

Window timing records the first AppKit draw or Metal presentation. Run
`python3 scripts/compare_chromium.py` for the static PNG comparison and
`python3 scripts/compare_interaction.py` for the warm click comparison. These
are controlled fixture measurements, including PNG output and automation costs.
