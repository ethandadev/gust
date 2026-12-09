# Testing Gust

Gust has four layers of checks. The first runs everywhere and gates merges;
the other three need the network or a lot of CPU and are run on demand.

| Layer | Command | Answers | Network | In CI by default |
| --- | --- | --- | --- | --- |
| Unit and integration | `cargo test --workspace --locked` | Does the code do what its authors expected? | local fixture only | yes |
| Style and lints | `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` | Is it formatted and lint-clean? | no | yes |
| Compatibility corpus | `python3 tools/compat/compat_corpus.py` | Does Gust survive real documents from ~100 real sites? | yes | no |
| WPT subset | `python3 tools/test/wpt_runner.py` | How much of a slice of the Web Platform Tests passes? | first run only | no |
| Fuzz smoke | `python3 tools/test/fuzz_smoke.py` | Does malformed input crash, hang or balloon Gust? | no | no |

Older tools that remain: `tools/test/test262.py` (bounded Test262 profile for the
JavaScript engine), `tools/bench/benchmark.py`, `tools/bench/compare_chromium.py`,
`tools/bench/compare_interaction.py` (performance, see the README) and
`tools/test/react_compat.py` (a real React bundle).

All of the new scripts need only Python 3 and a release build:

```sh
cargo build --release --locked
```

Every script writes its working files under `target/` (never committed) and
takes `--gust PATH`/`--binary PATH` to test another build. Shared process
handling (hard timeouts, signal and crash classification, peak RSS, a
resident-memory ceiling) lives in `tools/lib/gust_proc.py`.

## 1. Real-world compatibility corpus

```sh
python3 tools/compat/compat_corpus.py                 # all of docs/compat-sites.txt
python3 tools/compat/compat_corpus.py --chrome        # also compare with Chrome screenshots
python3 tools/compat/compat_corpus.py --limit 10      # quick check
python3 tools/compat/compat_corpus.py --report-only   # rebuild reports from saved results, no network
```

Outputs: `target/compat/report.json` (full per-site detail), the generated
`docs/COMPAT-REPORT.md` (dated; commit it when you want to record a snapshot),
and per-site HTML and PNGs in `target/compat/`.

### What it does

For each URL in `docs/compat-sites.txt` (116 public, logged-out pages: minimal
and text-heavy pages, reference and documentation sites, news, blogs,
government sites, app-like sites, search and commerce landing pages):

1. `gust fetch URL` saves the main document. Records time, size, HTTP errors,
   timeouts, crashes.
2. `gust screenshot page.html out.png 800 600 1` renders it. Records wall time,
   Gust's own stage timings (`GUST_TIMING`), peak RSS, exit status, and every
   `page script:` / `page timer:` error Gust prints on stderr (the JS errors).
3. The PNG is decoded (macOS `sips`) and checked for blankness: a page is blank
   if under 0.05% of sampled pixels differ from the dominant colour.
4. With `--chrome`, Chrome screenshots the live URL and a similarity score is
   computed from 64x48 luminance grids: the mean of an average-hash match and
   the clipped normalised cross-correlation. Above 0.8 is visually close, 0.5
   to 0.8 partial, below 0.5 divergent.

A site **passes** if it fetched, rendered with exit 0 inside the timeout (no
signal, panic, or memory-cap kill) and is not blank. Two pass rates are
reported:

- overall: passes over all listed sites, and
- of reachable sites: excludes sites Gust could not fetch (HTTP 403 bot walls,
  404, TLS or network errors) and sites that robots.txt disallows. This is the
  number to track for renderer regressions, because it does not move when a
  site starts blocking automation.

### Latest snapshot

From `docs/COMPAT-REPORT.md` (2026-12-09, 800x600, with Chrome comparison):
102 of 116 pass (87.9% overall, 95.3% of the 107 reachable sites). All 107
fetched pages rendered without a crash, hang or error. Five rendered blank
(dom.spec.whatwg.org, wpt.fyi, twitch.tv, discord.com, duckduckgo.com), five
were not fetched (HTTP 403 or 404), four were skipped by robots.txt. 73 of the
107 pages surfaced at least one JavaScript error. Median render time 0.04 s,
slowest 1.17 s, peak RSS 92 MB. Median Chrome similarity 0.29.

### Important limits

- **Only the main document is rendered.** `gust screenshot` reads one local
  file and does not fetch stylesheets, scripts, fonts or images, so sites that
  depend on external CSS render unstyled and the Chrome similarity is low (the
  0.29 median is mostly this, not layout bugs). The test answers "does Gust
  parse, run inline scripts, lay out and paint real-world documents without
  crashing or hanging", not "does it look right".
- Results change with the world. Sites change, block, or A/B test, and the
  network varies. Compare aggregate movement, not single sites.
- The native loader sets its own User-Agent and the script cannot change it.

### Politeness and resuming

- One request per site per run, robots.txt consulted first (`--no-robots` to
  disable, not recommended), at least 0.75 s between any two requests and 5 s
  between requests to one host (`--delay`, `--host-delay`), 3 workers.
- Fetch and render have hard timeouts (`--fetch-timeout 30`,
  `--render-timeout 60`) and renders are killed above `--mem-limit-mb 2048`.
- Results append to `target/compat/results.jsonl` as each site finishes. Re-run
  the same command after an interruption and finished sites are skipped. If the
  Gust binary changed, sites are re-rendered but saved HTML is reused so the
  sites are not hit again (`--refetch` to download again, `--retry-failed` to
  re-run non-passing sites, `--fresh` to start over).
- `--min-pass-rate 0.9` makes the exit status reflect the reachable pass rate.

To add a site, append `https://example/ category` to `docs/compat-sites.txt`.
Keep it public, logged-out, and one URL per site.

## 2. Web Platform Tests subset

```sh
python3 tools/test/wpt_runner.py                                   # clones WPT on first run (~65 MB), runs everything
python3 tools/test/wpt_runner.py --suite selectors --suite url     # some suites
python3 tools/test/wpt_runner.py --report docs/WPT-REPORT.md       # write a Markdown summary
python3 tools/test/wpt_runner.py --check-baseline                  # exit 1 if any directory regressed
python3 tools/test/wpt_runner.py --update-baseline                 # record the current numbers
```

WPT is cloned shallowly, sparsely and without blobs into `target/wpt` at a
pinned commit (`PINNED_REVISION` in the script, so numbers are reproducible;
`--revision latest` or any SHA to move). It is never committed. `--no-fetch`
uses an existing checkout offline.

### Honest scope

This is not a conformant WPT run and its numbers must not be compared with
other browsers' WPT scores. The reasons, all verified against the current
engine:

- The real `testharness.js` cannot run in Gust. It needs `Promise`, timers,
  `JSON`, `Object.keys`, classes and more; the engine today has none of
  `Promise`, `JSON`, `String`, `Number`, `parseInt`, `URL`, `URLSearchParams`,
  `TextDecoder`, `Array.prototype.join/indexOf/slice/sort`, or
  `String.prototype.replace/charAt`, and the page DOM lacks
  `createElementNS`, `createComment`, `cloneNode`, `matches`, `closest`,
  `getElementsByTagName` and `document.implementation`.
- So `tests/data/wpt/testharness-shim.js` re-implements the commonly used subset
  of the testharness API (`test`, `async_test`, `setup`, about 25 `assert_*`
  functions, `assert_throws_js/dom`) in plain ES5 restricted to what Gust runs.
  Tests execute synchronously. `async_test` and `promise_test` subtests that
  cannot complete are reported as **not run** and count against the pass rate.
- The shim reports results by throwing one tagged `Error`, which `gust measure`
  prints as a `page script:` line on stderr; the runner parses it. The CLI has
  no other way to get structured output out of a page.
- Page scripts get one fixed step budget per page, so `urltestdata.json` is run
  in chunks of 40 cases and merged.

What it runs: `url/`, `dom/nodes`, `dom/events`, `dom/collections`,
`dom/lists`, `dom/traversal`, `dom/ranges`, `css/selectors` and `encoding/`,
non-recursively: `.any.js` and `.window.js` files plus `.html` files that load
testharness. Each file is built into one page with the shim and the test's local
scripts (`<script src>` and `// META: script=`) inlined. Two adapters add data
driven coverage: `url/resources/urltestdata.json` through `new URL()`, and
`dom/nodes/ParentNode-querySelector-All.html` with its iframe document merged
into the page (the iframe loading is replaced; this adaptation is why it is not
comparable to upstream).

What it skips, with counts in the report: reftests (visual comparison),
files that need `testdriver`, `idlharness`/WebIDL, a WPT server (`.sub.`),
workers, and non-testharness files. Skips are listed, never hidden.

A file is **fully passing** only if it registered at least one subtest, every
subtest passed and no script errors occurred. Subtests are counted only when the
script got far enough to register them, so a file that dies at top level adds no
subtests; look at "files fully passing" as well as the subtest pass rate.

### Latest snapshot

WPT `8a337612f8df`, 2026-12-09, from `docs/WPT-REPORT.md`:

| Directory | Files run | Files fully passing | Subtests | Passed | Subtest pass rate |
| --- | ---: | ---: | ---: | ---: | ---: |
| url | 33 | 0 | 1058 | 0 | 0.0% |
| dom/nodes | 267 | 14 | 1796 | 76 | 4.2% |
| dom/events | 91 | 0 | 204 | 2 | 1.0% |
| dom/collections | 12 | 0 | 45 | 0 | 0.0% |
| dom/lists | 5 | 0 | 14 | 0 | 0.0% |
| dom/traversal | 18 | 0 | 39 | 1 | 2.6% |
| dom/ranges | 49 | 0 | 762 | 0 | 0.0% |
| css/selectors | 80 | 1 | 266 | 1 | 0.4% |
| encoding | 35 | 0 | 622 | 0 | 0.0% |
| **all** | 590 | 15 | 4806 | 80 | 1.7% |

The passes are real selector and traversal tests (`ParentNode-querySelector-*`,
`Element-firstElementChild`). The zeros are mostly missing APIs: the report lists
the top failure reasons per directory (`URL is not defined` 212x,
`TextDecoder is not defined`, `Event is not defined`, "value is not callable"
from missing DOM methods). That makes the report a to-do list for the engine,
and `--check-baseline` (stored in `tests/data/wpt-baseline.json`) lets
engine work show up as monotonic improvement. Regenerate the baseline with
`--update-baseline` when you intend the numbers to move.

Extending coverage: add a directory to `SUITES` in the script; add a missing
testharness function to the shim (use `__h_` prefixes for internals, because
page scripts share one global scope); add a data-driven adapter like
`URL_ADAPTER_JS` for JSON test data.

## 3. Fuzz smoke test

```sh
python3 tools/test/fuzz_smoke.py                       # 400 cases, seed 1
python3 tools/test/fuzz_smoke.py --seed 7 --cases 3000
python3 tools/test/fuzz_smoke.py --kind html --kind css --time-budget 120
python3 tools/test/fuzz_smoke.py --replay 1:638        # regenerate exactly one case
```

No `cargo-fuzz`, no nightly toolchain: Python generates inputs and drives the
release binary.

Case kinds: malformed HTML (tag soup, unterminated constructs, bad entities,
invalid UTF-8, extreme depth and width, adoption-agency stress), CSS (bad
selectors and values, nested `calc`/`var`, custom property cycles, huge numbers,
unterminated blocks), JavaScript through `gust js` (token soup, extreme nesting,
runaway loops and recursion, memory growth, catastrophic regexes, numeric and
string edge cases), page-embedded JavaScript and DOM abuse, byte-mutated copies
of `fixtures/*.html`, extreme viewport arguments, random `gust session` command
streams, `gust screenshot`, and `gust fetch` with invalid or refused loopback
URLs (no external network).

Each case asserts that Gust does not crash (no signal, no Rust panic or stack
overflow message, exit code 0 or 1 only), finishes within `--timeout` (10 s) and
stays below `--mem-limit-mb` (1024). A run that times out is re-run with three
times the allowance: still unfinished is a `hang`, finished late is `slow`
(superlinear work), finished in time was load noise and is dropped.

Reproducibility: case N of seed S is generated from `Random("S/N")` alone, so
`--replay S:N` rebuilds that exact input regardless of job count or the other
cases (verified: identical bytes for `--jobs 3` and `--jobs 5`). Findings are
copied to `target/fuzz-findings/` with the command and replay line.

Known findings live in `tests/data/fuzz-known.json`; only new findings fail the
run, and fixed ones are reported so you can delete them. Cases that take close
to the timeout can flip between runs.
`--update-known` records the current set.

### Latest result

Seeds 1, 2 and 3, 3000 cases each, about 18 to 20 s per seed on a 14-core Apple
Silicon Mac with 6 jobs: no crashes, no panics, no stack overflows, no memory
blowups (peak RSS 258 to 281 MB) and no timing findings. The known list is empty.
Slowest passing case: 1.0 s.

History: the first seed-1 run took about 150 s and found 21 timing findings
(`slow` or `hang`, 11 s to over 30 s on 300 KB to 2 MB generated documents). All of
them were one quadratic: Core Text's `CTTypesetterSuggestLineBreak` costs time
proportional to the length of the string it is given, so breaking a long
paragraph line by line was O(n^2). `platform/macos/graphics/text.m` now breaks paragraphs longer
than 4096 UTF-16 units through a sliding window a few lines long, and:

| Case | Before | After |
| --- | ---: | ---: |
| 150,000-span style page at 3x3 (`--replay 1:200`) | 11.6 s | 0.14 s |
| one paragraph, 8,000 words at 800x600 | 80 ms | 11 ms |
| one paragraph, 32,000 words | 1.1 s | 26 ms |
| the 21 known findings, slowest replay | over 30 s (hang) | 0.97 s |

With the timeouts gone the fuzzer also found three real panics that the old runs
never reached, fixed and covered by unit tests: a block inside a decorated inline
element left a stale decoration (`1:931`, `1:2647`), and a `calc()` term starting
with a multibyte character was sliced inside the character (`1:2687`).

None of the generated deeply nested documents, hostile scripts, session
streams or extreme viewport arguments crashed or hung Gust (deep nesting ends
in a clean `gust: ...` error). Findings 1:2414 and 1:2449 were near the timeout
and did not reproduce on the old build either.

## 4. CI

`.github/workflows/ci.yml` runs on `macos-latest` (Gust needs Core Text, Core
Graphics, Metal and Foundation) for every pull request and push to `main`:

1. `cargo fmt --all -- --check`
2. `cargo clippy --workspace --all-targets --locked -- -D warnings`
3. `cargo build --release --locked`
4. `cargo test --workspace --locked` (every crate; includes the local HTTPS
   fixture, which needs `python3` and the system `openssl`, both on the runner)
5. A tooling check: every Python tool compiles and shows `--help`, and
   `tools/package/package.sh` is valid shell.
6. A check that the release binary contains none of the test-only trust hooks.
7. The release binary is uploaded as an artifact.

The network corpus, the WPT subset, the renderer-isolation check on the packaged
app and the fuzz run are in a separate `extended` job that only runs when started by
hand (Actions tab, "Run workflow", tick *extended*): it uses the live internet
and its results move with the world, so it must not gate merges. To run it on a
schedule add a `schedule:` trigger to the workflow and relax its `if:` accordingly.

The same checks locally:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo build --release --locked
cargo test --workspace --locked
```

`cargo test --workspace` runs the unit tests of all five crates plus the integration test in
`crates/gust/tests`. Run one crate with `cargo test -p gust-render`. A release-mode test run
needs the test hooks: `cargo test --release -p gust-net --features test-hooks` (see `SECURITY.md`).
The app-driving scripts (`tools/test/verify_downloads_app.py`, `tools/bench/perf_scroll.py`,
`tools/bench/perf_modules.py`) need the app from `tools/package/package.sh --test-hooks`.

## Files

| Path | Purpose |
| --- | --- |
| `tools/compat/compat_corpus.py` | Real-world site smoke test, JSON and Markdown reports |
| `docs/compat-sites.txt` | The site list |
| `docs/COMPAT-REPORT.md` | Generated report (dated) |
| `tools/test/wpt_runner.py` | WPT subset runner |
| `tests/data/wpt/testharness-shim.js` | Synchronous testharness subset for Gust's engine |
| `tests/data/wpt-baseline.json` | WPT regression baseline |
| `docs/WPT-REPORT.md` | Generated WPT summary |
| `tools/test/fuzz_smoke.py` | Seeded fuzz smoke test |
| `tests/data/fuzz-known.json` | Known fuzz findings |
| `tools/lib/gust_proc.py` | Shared bounded-process helper |
| `tools/package/package.sh` | Builds and signs `Gust.app` (`--test-hooks` for the scripted-test app) |
| `.github/workflows/ci.yml` | CI workflow |
