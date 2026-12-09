# Performance findings

Measured on one Apple Silicon Mac (macOS 26, Xcode 26 toolchain), release
build, `scripts/perf_gate.py` and `scripts/perf_precise.py`. Numbers are medians
unless noted. Chromium is the Playwright headless build found by
`compare_chromium.find_chrome()`.

This file has two parts. "Applied" lists changes made on this branch (all in
files this task owned). "For the other owners" lists findings in files that
other agents are editing, written so they can be applied after the merge.

## Baseline (before any change)

`python3 scripts/perf_gate.py --samples 15`, 800x600 fixtures:

| Fixture | Metric | Gust | Chromium | Ratio |
|---|---|---|---|---|
| static | wall | 0.039 s | 0.695 s | 0.06 |
| static | peak tree RSS (sampled) | 9.8 MiB | 973.9 MiB | 0.01 |
| scripted | wall | 0.040 s | 0.694 s | 0.06 |
| scripted | peak tree RSS (sampled) | 10.3 MiB | 969.7 MiB | 0.01 |

Both targets (<= 0.75x) are already met by more than 10x on both fixtures
before any change. The gate's sampled RSS under-counts Gust: the process lives
~20 ms, so a 10 ms `ps` poll sees only a few points. The kernel's exact
`ru_maxrss` (via `scripts/perf_precise.py`, which uses `wait4`) is 24-26 MiB
for a screenshot run, still about 2.5% of Chromium's 970 MiB tree.

Where the ~20 ms of a cold `gust screenshot` goes (`GUST_TIMING=1`, a
temporary per-call timer in `native/text.m`, and a no-op `--help` run):

| Phase | Cost | Notes |
|---|---|---|
| exec + dyld + Rust runtime (`--help`) | 7.0 ms | 12 MiB RSS. A C `hello` is 2.5 ms bare, 3.8 ms with Foundation, 5.5 ms with Gust's 12 frameworks |
| first Core Text font creation | 4-5.5 ms | Same cost for `.AppleSystemUIFont`, Helvetica, Times, Menlo: it is Core Text's one-time font database start-up, not the font. Later fonts cost 0.0-0.4 ms |
| first `CTLineDraw` | ~2 ms | cold glyph rasterizer |
| everything else in parse/script/style/layout/raster | < 1 ms | |
| PNG encode via ImageIO | 3.7 ms | |

## Applied

### 1. Direct PNG encoder (native/text.m, build.rs)

`gust_write_png` encoded through `CGImageDestination`, 3.7 ms for an 800x600
frame. It now builds the PNG itself: BGRA to RGB (or RGBA when any alpha < 255,
un-premultiplied), Up filter, zlib level 1, four horizontal bands deflated in
parallel on `dispatch_apply`, each ending on a byte-aligned full flush so the
concatenated raw deflate data is one stream, with `adler32_combine` for the
trailer. The file is staged then renamed, as before. Any failure falls back to
the previous ImageIO path. Links `libz` (already in the dyld shared cache).

Verified pixel-identical to the ImageIO output through `sips`, and covered by
`apple::png_tests` (1x1, odd sizes, banded sizes, translucent, failed-write
keeps the old file).

| | before | after |
|---|---|---|
| `png_ns` | 3.7 ms | 1.1 ms |
| `gust screenshot` static, wall | 20.5 ms | 18.2 ms |
| `gust screenshot` scripted, wall | 21.6 ms | 18.2 ms |
| max RSS | 24.7 MiB | 24.1 MiB |

### 2. Cargo profile experiments (Cargo.toml: no change kept)

Each variant built in its own target dir, 80 samples of `perf_precise.py`.
Differences are inside the ~0.3 ms run-to-run noise; none is worth the extra
build time or semantic risk, so `Cargo.toml` is unchanged.

| Variant | binary | `--help` | screenshot static | screenshot scripted |
|---|---|---|---|---|
| thin LTO, cgu=1 (current) | 2.54 MB | 6.98 ms | 18.31 ms | 18.15 ms |
| `lto = "fat"` | 2.48 MB | 6.67 | 18.57 | 18.71 |
| `strip = "symbols"` | 2.21 MB | 6.59 | 19.16 | 18.67 |
| `strip` + `panic = "abort"` | 1.98 MB | 6.94 | 18.63 | 18.58 |
| `opt-level = "s"` | 2.24 MB | 7.13 | 18.29 | 18.36 |
| `opt-level = 3` | n/a | | | (JS micro-loop: 7.7 vs 8.2 ms, noise) |

`panic = "abort"` is rejected on semantics, not speed: `src/apple.rs` wraps
every FFI entry in `catch_unwind` so a renderer or fetch panic becomes an error
instead of killing the browser process.

### 3. Tried and reverted (native/text.m)

Both were measured, did not help, and were removed.

- **Bounded font cache** (64 slots keyed by family, traits, size). Cold layout
  7.9 -> 7.6 ms (field-notes) and 8.9 -> 8.6 ms (ridge-walk), inside noise.
  Warm repaint through `gust session` is 1.1 ms (field-notes) and 1.3 ms
  (ridge-walk) with or without it, so Core Text's own descriptor cache already
  makes repeat `CTFontCreate*` calls cheap. The fixed cost is the one-time
  Core Text start-up, which a cache cannot touch.
- **Background glyph warm-up** (a throwaway `CTLineDraw` on a worker thread once
  the first font exists, to hide the 2 ms cold rasterizer). `raster_ns` stayed
  at 2.1-2.5 ms. Nothing useful overlaps: layout after the first paragraph is
  under 2 ms and contends on the same Core Text locks.

### 4. Windowed app: `scripts/perf_window.py`

New script. Launches `Gust.app/Contents/MacOS/Gust browse <url>` with
`GUST_TIMING=1`, waits for the first draw, settles 3 s, then reads RSS (`ps`),
physical footprint (`footprint`) and lifetime peak footprint (`vmmap`) for the
app and the XPC renderer. launchd parents the renderer, not the app, so the
process set is "descendants plus anything running from the bundle path".
`--chrome` adds a headed Chrome for Testing run for scale. Median of 4-5 runs
on https://example.com/ (the window path is HTTPS only):

| | Gust window | Chrome (headed) | Ratio |
|---|---|---|---|
| processes | 2 (app 62.8 MiB + renderer 14.2 MiB footprint) | 13 | |
| steady RSS, tree | 136 MiB | 1159 MiB | 0.12 |
| steady footprint, tree | 77 MiB | 320 MiB | 0.24 |
| peak footprint, tree | 412 MiB | 717 MiB | 0.57 |
| launch to first draw | 590-650 ms, of which 250-350 ms is the network fetch | not measured | |

Peak footprints are sums of per-process lifetime maxima, so they overstate
both browsers equally. RSS counts every resident shared-framework page
(`__TEXT` alone is ~537 MiB of mapped system libraries), so footprint is the
fairer figure. The memory target holds in windowed mode on all three measures,
but the Gust peak is five times its steady state, which is the largest memory
item left (next section). Not measured: 10 and 50 tabs, which need synthetic
keyboard events and Accessibility permission.

## For the other owners (not edited here)

### A. native/app.m: 245 MiB footprint spike on every full-window frame (high value)

**Where:** `presentOnCPU:` stores `imageFromPixels(...)` in `GustCanvas.image`
and `GustCanvas.drawRect:` calls `-[NSImage drawInRect:fromRect:operation:
fraction:respectFlipped:hints:]` inside a layer-backed view (`wantsLayer`).

**Measured:** at the first frame the app's physical footprint goes 38 -> 390
MiB within 30 ms and stays at 260-390 MiB for about 1.2 s before dropping to
63 MiB (`vmmap -summary`: "owned unmapped (graphics)" 195 MiB, about 24
volatile-purgeable 8 MiB blocks, one per 1840x1104 frame copy). The
CPU-presentation path alone (`GUST_RENDERER=cpu`) reaches 239 MiB. RSS
barely moves, so `ps`-based gates never see it.

**Isolated repro:** `scripts/perf_canvas_repro.m` (same pixels, same
`CGImageCreate` over a `CFData` provider, same view setup):

| variant | steady footprint | lifetime peak |
|---|---|---|
| current: `NSImage drawInRect` SourceOver | 45.5 MiB | 245 MiB |
| `NSCompositingOperationCopy` | 46.8 MiB | 247 MiB (no help) |
| `canvas.layer.contents = (__bridge id)cgImage; layer.contentsScale = scale` | 38.9 MiB | 41 MiB |

**Proposed fix:** in `presentOnCPU:`, when the canvas is layer-backed, build
the `CGImage` as today and assign it to `canvas.layer.contents` (with
`contentsScale = scale` and `contentsGravity = kCAGravityTopLeft`) instead of
setting `image` and calling `setNeedsDisplay:`; keep `drawRect:` for the
non-layer fallback. Core Animation then uploads the bitmap once instead of
drawing it through Core Graphics tile by tile. Expected: peak footprint 412 ->
about 100 MiB in windowed mode and a faster first paint. This must be
re-verified in the real app after the change with `scripts/perf_window.py`.

### B. Metal presenter never reports a presented frame in this environment

`GUST_METAL drawable was not presented` appears on every launch, and the app
falls back to the CPU path in A. I reproduced it outside the app by compiling
`native/metal.m` into a bare NSWindow harness (window visible, key, app
active): `presentedTime` is 0 even when the blit is replaced by a plain clear
pass, and with `presentDrawable:afterMinimumDuration:`, `-[drawable present]`,
opaque layer, no colorspace, or `displaySyncEnabled = NO`. So it is not
`metal.m` logic; it points at this session lacking real GPU presentation (for
example an agent-launched process without a WindowServer GPU connection). The
Metal path itself also adds a ~140 MiB footprint transient in the harness
(8 MiB staging buffer plus drawable swapchain), which could not be validated
on a working display. Re-run `scripts/perf_window.py` from a normal
interactive Terminal before drawing conclusions about the Metal path, and do
not change `metal.m` until it can be checked there.

### C. Headless startup: 1.7 ms of 7 ms floor is unused frameworks

`gust screenshot`/`measure`/`fetch`/`js` link AppKit, AVFoundation, AVKit,
Metal, CoreMedia, CoreVideo, QuartzCore and Security even though they never
open a window. A C `hello` costs 2.5 ms bare, 3.8 ms with Foundation, 5.5 ms
with the same 12 frameworks. ld-prime (Xcode 26) rejects `-lazy_framework`, so
the build alone cannot defer them. Options: split headless commands into a
second small binary linked only to Foundation, CoreGraphics, CoreText and
ImageIO, or `dlopen` the window frameworks from `apple::run_browser`
(touches `src/apple.rs`, `src/main.rs`, `native/app.m`). Worth about 1.5-2 ms
of the 18 ms headless run; low priority since the target is met 11x over.

### D. scripts/perf_gate.py cannot see sub-10 ms changes or Gust's real memory

- It polls every 10 ms and `time.sleep(0.01)` granularity means a ~20 ms
  process is timed to roughly +-10 ms: the 2.4 ms PNG win is invisible
  (0.039 s before and after). Gust's own `GUST_TIMING` totals and
  `scripts/perf_precise.py` resolve it.
- Peak RSS for Gust is a handful of `ps` samples (8.7-10 MiB) while the
  kernel's `ru_maxrss` is 24-25 MiB (still 2.5% of Chromium). A more faithful
  gate would take Gust's number from `wait4` rusage and keep the sampled tree
  only for Chromium. Chromium also keeps spawning children after the
  screenshot is written, so its sampled peak is a lower bound.

### E. Cold-start floor that no file here can remove

First Core Text font creation (4-5.5 ms), first `CTLineDraw` (2 ms) and the
exec/dyld floor (7 ms) are ~70% of an 18 ms run and are OS start-up costs. The
parse/script/style/layout/raster work Gust itself does is under 2 ms on both
fixtures, so engine-level layout or JS optimisation will not move the gate
numbers; only fixtures with much more content would show it.

## Page-load pipeline (windowed app)

Measured with `scripts/perf_load.py` (interleaved A/B launches of two packaged
bundles on real HTTPS pages), `scripts/perf_window.py` and
`scripts/perf_modules.py` (local HTTPS fixture with per-response latency, driven
through the real window with `GUST_TEST_FIXTURE_ROOT`). Medians; real sites are
noisy, so only differences that held across repeated runs are listed.

Applied on top of the pooled session and in-memory cache that main already had:

| Change | Result |
|---|---|
| Warm each tab's renderer XPC service and Core Text off the critical path (`warmUp` message, first tab at launch, new tabs when opened) | nav-to-paint example.com 524 -> 413 ms, python.org 1051 -> 907, Wikipedia 1241 -> 1103; renderer footprint unchanged (22.2 vs 22.3 MiB) |
| Start the first request before AppKit finishes launching; the first `navigate:` of the first tab adopts it once for the same URL (downloads claims are enabled first, so an attachment as first URL is still handed to the downloads manager) | launch-to-paint -30 to -70 ms |
| Module graph: depth-first walk unchanged, but each arriving module's validated same-origin imports are requested at once (recursively), within the 32-request and depth-12 limits | 31-module tree at 60 ms/response: 2150 -> 592 ms to paint; the server sees exactly the same 31 requests |
| Resource queue 4 -> 8 concurrent fetches | python.org 856 -> 801 ms, rust-lang.org 723 -> 689 ms, Wikipedia unchanged |

Window total (`perf_window.py`, example.com, 4 samples): launch to first paint
602 -> 486 ms.

Tried or considered and not kept:

- A second shared `NSURLSession` plus `NSURLCache`: main already pools sessions and
  has a stricter cache. Repeat script fetch in one process is 0.04-0.11 ms with
  main's cache and was 0.4-3 ms with `NSURLCache`, so main's is kept and nothing is
  cached twice (`live_script_cache`, ignored test, needs the network).
- A streaming preload scanner: the renderer's resource-discovery round trip is about
  0.6 ms once warm, so there is nothing to win on the pages tried.
- Avoiding the second XPC body copy: tens of KB, negligible next to network time.
- Link-hover DNS or preconnect: same-origin links already reuse the pooled
  connection, and cross-origin prefetch would reveal hover targets before a click.
