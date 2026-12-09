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
