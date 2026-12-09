# Gust

Gust is an original Rust browser engine for macOS. The first build shares an
HTTPS loader between a command-line fetcher and an AppKit window. The window
paints HTML and CSS in a separate sandboxed renderer using Core Text and Core
Graphics. Rust/Cargo and the Xcode command-line tools build the app without
third-party runtime libraries.

## Build and open

```sh
./tools/package/package.sh
./target/release/gust browse https://example.com/
```

The packaged app is `target/release/Gust.app`. Open it directly to load
`example.com`. Use `⌘T` to open a tab, `⌘W` to close it, `⌘L` to focus the
address bar, and `⌘R` to reload. Enter an HTTPS address or search the web from
the address bar. Use `⌘⌥←` and `⌘⌥→` to switch tabs. The star saves the current
address, and the browser menu opens saved bookmarks.

The renderer supports subsets of HTML, CSS, SVG, JavaScript, and WebGL. It
executes the current Example Domain script to add its illustration,
translations, and link. It loads supported same-origin HTTPS stylesheets,
classic scripts, and JavaScript module graphs. Static and dynamic imports accept
relative and same-origin HTTPS URLs. Import maps are still in development.

Gust supports basic same-origin HTTPS forms and keeps their browser cookies
in memory until quit. Gust blocks form submissions when a page supplies a
`form-action` policy or disallows forms in its sandbox. Use **Open Video URL…** from the browser
menu for direct HTTPS media. This opens a separate native player window.
Click a supported same-origin video on a page to play it inside the page.
Fragmented MP4 appended through `MediaSource` can play after `endOfStream()`
when a user clicks the video. This path supports one completed source buffer.
Gust also supports text WebSockets from pages to their own secure origin.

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

Use `gust socket <wss-url> <https-origin> [text]` to check the native WebSocket
transport. It can send one optional text message and reads one reply.

To check the signed app's renderer isolation and recovery, give the verifier
an absolute path to a harmless file outside the renderer's sandbox.

```sh
./target/release/Gust.app/Contents/MacOS/Gust verify-renderer "$PWD/Cargo.toml"
./target/release/Gust.app/Contents/MacOS/Gust verify-page-socket
./target/release/Gust.app/Contents/MacOS/Gust verify-live-import
./target/release/Gust.app/Contents/MacOS/Gust verify-mse path/to/small-fragmented.mp4
```

The socket verifier requires internet access to the public WebSocket echo
service. It checks that a page can send a message through the browser process
and receive the echoed text in the sandboxed renderer.
The live import check awaits a public same-origin HTTPS module from MDN.
The media check takes a local fragmented MP4 up to 60 KiB and tests that media
appended by the sandboxed renderer produces a decoded native video frame.

## Measure performance

```sh
cargo build --release --locked
python3 tools/bench/benchmark.py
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
`python3 tools/bench/compare_chromium.py` for the static PNG comparison and
`python3 tools/bench/compare_interaction.py` for the warm click comparison. These
are controlled fixture measurements, including PNG output and automation costs.

On a logged-in macOS desktop with screen recording access, run
`python3 tools/test/capture_window.py` to capture the native window after its
first rendered frame. With permission to post keyboard events, check that the
window keeps drawing during a burst of scroll input with the following command.

```sh
python3 tools/test/capture_window.py --scroll \
  --url https://www.rfc-editor.org/rfc/rfc1034.html
```

## License

MIT. See [LICENSE](LICENSE).
