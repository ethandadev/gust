# Performance and memory targets

## The targets

Against headless Chromium, on the same Mac and the same local fixture:

| Metric | Target |
|---|---|
| Median wall time, fresh process start to validated screenshot | Gust ≤ 0.75 × Chromium (at least 25% faster) |
| Median peak resident memory, summed over the whole process tree | Gust ≤ 0.75 × Chromium (at least 25% smaller) |

Run `python3 tools/bench/perf_gate.py` (after `cargo build --release --locked`).
It alternates the two browsers to reduce drift, samples process-tree memory
every 10 ms, and exits nonzero if either target is missed. Use
`--fixture scripted` for the script-driven page.

## How to read the result

- These are small local fixtures. A win on them says Gust starts fast and
  stays small; it does **not** say Gust is faster than Chromium on real sites.
  Gust renders a subset of the web, so the target only means something on pages
  Gust renders correctly. Every fixture is pixel/ink validated for that reason.
- Memory is sampled, so very short-lived processes can be under-counted. The
  same method is used for both browsers.
- The memory target is a proposal chosen to mirror the speed target. Change it
  with `--ratio` if you want something stricter or looser.

## Next measurements to add

Taken from the checklist's Part 5; none exist yet:

1. Windowed browser: launch-to-first-paint and steady-state memory with 1, 10
   and 50 tabs (the renderer is a separate XPC process, so measure the tree).
2. Click-to-paint and scroll frame times (`tools/bench/compare_interaction.py`).
3. Real-site corpus (Tranco top sites) once compatibility allows, plus
   Speedometer and JetStream for the JavaScript engine.
4. Tab discarding and background throttling to keep memory flat as tabs grow.
