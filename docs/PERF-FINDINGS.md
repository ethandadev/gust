# Performance findings

Measured on one Apple Silicon Mac (macOS 26, Xcode 26 toolchain), release
build, `tools/bench/perf_gate.py` and `tools/bench/perf_precise.py`. Numbers are medians
unless noted. Chromium is the Playwright headless build found by
`compare_chromium.find_chrome()`.

This file has two parts. "Applied" lists changes made on this branch (all in
files this task owned). "For the other owners" lists findings in files that
other agents are editing, written so they can be applied after the merge.

## Baseline (before any change)

`python3 tools/bench/perf_gate.py --samples 15`, 800x600 fixtures:

| Fixture | Metric | Gust | Chromium | Ratio |
|---|---|---|---|---|
| static | wall | 0.039 s | 0.695 s | 0.06 |
| static | peak tree RSS (sampled) | 9.8 MiB | 973.9 MiB | 0.01 |
| scripted | wall | 0.040 s | 0.694 s | 0.06 |
| scripted | peak tree RSS (sampled) | 10.3 MiB | 969.7 MiB | 0.01 |

Both targets (<= 0.75x) are already met by more than 10x on both fixtures
before any change. The gate's sampled RSS under-counts Gust: the process lives
~20 ms, so a 10 ms `ps` poll sees only a few points. The kernel's exact
`ru_maxrss` (via `tools/bench/perf_precise.py`, which uses `wait4`) is 24-26 MiB
for a screenshot run, still about 2.5% of Chromium's 970 MiB tree.

Where the ~20 ms of a cold `gust screenshot` goes (`GUST_TIMING=1`, a
temporary per-call timer in `platform/macos/graphics/text.m`, and a no-op `--help` run):

| Phase | Cost | Notes |
|---|---|---|
| exec + dyld + Rust runtime (`--help`) | 7.0 ms | 12 MiB RSS. A C `hello` is 2.5 ms bare, 3.8 ms with Foundation, 5.5 ms with Gust's 12 frameworks |
| first Core Text font creation | 4-5.5 ms | Same cost for `.AppleSystemUIFont`, Helvetica, Times, Menlo: it is Core Text's one-time font database start-up, not the font. Later fonts cost 0.0-0.4 ms |
| first `CTLineDraw` | ~2 ms | cold glyph rasterizer |
| everything else in parse/script/style/layout/raster | < 1 ms | |
| PNG encode via ImageIO | 3.7 ms | |

## Applied

### 1. Direct PNG encoder (platform/macos/graphics/text.m, build.rs)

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

`panic = "abort"` is rejected on semantics, not speed: `crates/gust/src/apple.rs` wraps
every FFI entry in `catch_unwind` so a renderer or fetch panic becomes an error
instead of killing the browser process.

### 3. Tried and reverted (platform/macos/graphics/text.m)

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

### 4. Windowed app: `tools/bench/perf_window.py`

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

## Applied: rendering speed and memory pass

All numbers are release builds on this machine, baseline = the app built from
the commit before this pass. Pixel output was checked for every change: 104
screenshots (the fixtures plus ten real pages, four viewports) are byte
identical before and after, and `tools/compat/compare_layout.py` reports the same
2.87% mean mismatch against Chrome.

| area | before | after |
|---|---|---|
| Windowed app, CPU presentation, full-window frame, peak footprint (`perf_scroll.py`) | 291 MiB | 97 MiB |
| Windowed app, example.com, peak footprint (`perf_window.py`) | 420 MiB | 72.7 MiB |
| Key press to drawn frame, median of 40 scrolls | 12.9 to 18.9 ms | 8.3 to 9.7 ms |
| Warm scroll renderer round trip (raster only, no layout or style) | 1.6 to 6.4 ms | 1.6 ms |
| One 256,000-word paragraph, layout | 96 s | 0.175 s |
| 32,000-word paragraph, layout | 1.8 s | 31 ms |
| 5,000 class rules and 20,000 elements, whole page | 750 ms | 163 ms |
| `li:nth-child` rules over 20,000 siblings | 783 ms | 150 ms |
| 40,000 rules on 100 nodes, style stage | 709 ms | 30 ms |
| 6,000 paragraph article, headless peak footprint | 150 MiB | 77.5 MiB |
| 6,000 paragraph article in the app, peak footprint | 233 MiB | 159 MiB |
| Fuzz known-slow list (`tests/data/fuzz-known.json`) | 21 cases | 0; seeds 1 to 3 report no findings |

What changed:

- **Presentation (platform/macos/window/app.m).** The frame is wrapped in a `CGImage` without
  copying and assigned to `layer.contents` (finding A). `drawRect:` stays as
  the fallback. Metal is now opt-in with `GUST_RENDERER=metal`, because in this
  environment it never reports a presented frame (finding B) and the CPU path
  is now cheaper than the Metal staging buffer plus swapchain. The Metal
  presenter also tears itself down after its first never-presented frame while
  the window is visible. The fixed 8 ms wait before a scroll render became a
  run-loop hop.
- **Line breaking (platform/macos/graphics/text.m).** `CTTypesetterSuggestLineBreak` calls the
  ICU break iterator's `preceding`, whose cost grows with the string, so a long
  paragraph was quadratic. Paragraphs over 4,096 UTF-16 units are broken
  through a sliding window with an adaptive chunk size; offsets stay
  paragraph-absolute.
- **Line memory (platform/macos/graphics/text.m, crates/gust-render/src/lib.rs).** A `CTLine` keeps its shaped
  glyph arrays (about 4 KB for an 80-character line). After layout has taken
  the offsets it needs, lines are compacted to their attributed text and are
  shaped again on draw, with a 192-entry shared ring of recently drawn lines.
  Right-to-left and astral-plane lines are never compacted.
- **Inline decorations (crates/gust-render/src/lib.rs).** Decoration ranges were rescanned for
  every line of a paragraph; they are now entered and left once per paragraph.
- **Style (crates/gust-render/src/css.rs, selectors.rs).** Rules are bucketed by the id,
  class or tag their rightmost compound needs; sibling-position pseudo-classes
  and `+`/`~` use positions computed once per style pass for parents with more
  than 24 children; `parse_sheet` no longer searches the whole remaining sheet
  for a semicolon per rule.
- **Panics found by the fuzzer.** Two in inline decoration and one in a
  multibyte `calc()` atom, all reproducible on the baseline.

Scroll path, measured rather than changed. `paint_at` already keeps the layout
and the display list keyed by viewport, so a scroll does no parse, style or
layout (`layout_ms` is 0.0 in `perf_scroll.py`) and re-rasters only. A warm
repaint of a 3,000 paragraph page (161,000 px tall) at 1840x1104 costs 0.52 ms
(`cargo test --release -p gust-render scroll_repaint_cost -- --ignored --nocapture`), about 0.7
to 1.0 ms in the app on the 600 and 6,000 paragraph articles. The rest of the
1.6 ms round trip is XPC transport. A band-only render or frame shifting would
save part of 0.5 ms and needs a protocol change, so it was not done. Frames are
copied once: the renderer hands its allocation to `NSData` without copying and
the app wraps it in a `CGImage` without copying. Reusing the renderer's pixel
buffer is not possible without shared memory, because XPC copies the data.

Not verified: Metal presentation on a real display (no GPU presentation in
this session, so `presentedTime` is always 0), 10 and 50 tab memory, and the
real-site corpus beyond the ten pages above. Two known fuzz cases (1:2414 and
1:2449) did not reproduce even on the baseline.

## For the other owners (not edited here)

### A. platform/macos/window/app.m: 245 MiB footprint spike on every full-window frame (fixed, see above)

**Where:** `presentOnCPU:` stores `imageFromPixels(...)` in `GustCanvas.image`
and `GustCanvas.drawRect:` calls `-[NSImage drawInRect:fromRect:operation:
fraction:respectFlipped:hints:]` inside a layer-backed view (`wantsLayer`).

**Measured:** at the first frame the app's physical footprint goes 38 -> 390
MiB within 30 ms and stays at 260-390 MiB for about 1.2 s before dropping to
63 MiB (`vmmap -summary`: "owned unmapped (graphics)" 195 MiB, about 24
volatile-purgeable 8 MiB blocks, one per 1840x1104 frame copy). The
CPU-presentation path alone (`GUST_RENDERER=cpu`) reaches 239 MiB. RSS
barely moves, so `ps`-based gates never see it.

**Isolated repro:** `tools/bench/perf_canvas_repro.m` (same pixels, same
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
re-verified in the real app after the change with `tools/bench/perf_window.py`.

### B. Metal presenter never reports a presented frame in this environment (now opt-in)

`GUST_METAL drawable was not presented` appears on every launch, and the app
falls back to the CPU path in A. I reproduced it outside the app by compiling
`platform/macos/graphics/metal.m` into a bare NSWindow harness (window visible, key, app
active): `presentedTime` is 0 even when the blit is replaced by a plain clear
pass, and with `presentDrawable:afterMinimumDuration:`, `-[drawable present]`,
opaque layer, no colorspace, or `displaySyncEnabled = NO`. So it is not
`metal.m` logic; it points at this session lacking real GPU presentation (for
example an agent-launched process without a WindowServer GPU connection). The
Metal path itself also adds a ~140 MiB footprint transient in the harness
(8 MiB staging buffer plus drawable swapchain), which could not be validated
on a working display. Re-run `tools/bench/perf_window.py` from a normal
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
(touches `crates/gust/src/apple.rs`, `crates/gust/src/main.rs`, `platform/macos/window/app.m`). Worth about 1.5-2 ms
of the 18 ms headless run; low priority since the target is met 11x over.

### D. tools/bench/perf_gate.py cannot see sub-10 ms changes or Gust's real memory

- It polls every 10 ms and `time.sleep(0.01)` granularity means a ~20 ms
  process is timed to roughly +-10 ms: the 2.4 ms PNG win is invisible
  (0.039 s before and after). Gust's own `GUST_TIMING` totals and
  `tools/bench/perf_precise.py` resolve it.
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

Measured with `tools/bench/perf_load.py` (interleaved A/B launches of two packaged
bundles on real HTTPS pages), `tools/bench/perf_window.py` and
`tools/bench/perf_modules.py` (local HTTPS fixture with per-response latency, driven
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
