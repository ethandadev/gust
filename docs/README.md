# Documentation

Start with [ARCHITECTURE.md](ARCHITECTURE.md) if you are new to the code, and with the
[top-level README](../README.md) if you want to build and run Gust.

| Document | What it covers |
| --- | --- |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Crate graph, the browser and renderer processes, data flow, FFI boundaries, threading and trust boundaries. |
| [TESTING.md](TESTING.md) | The layers of checks (unit tests, lints, compatibility corpus, WPT subset, fuzzing), what each result means and how CI runs them. |
| [PERFORMANCE.md](PERFORMANCE.md) | The speed and memory targets against headless Chromium and how the gate measures them. |
| [PERF-FINDINGS.md](PERF-FINDINGS.md) | Profiling notes: what was measured, what changed, what was tried and reverted. |
| [DOWNLOADS.md](DOWNLOADS.md) | The downloads manager: behavior, segmented transfers, persistence, limits, the C API and its tests. |
| [EXTENSIONS.md](EXTENSIONS.md) | The WebExtensions foundation in `gust-ext`, and what each other layer must add before an extension can run. |
| [COMPAT-REPORT.md](COMPAT-REPORT.md) | Generated report of the real-site compatibility corpus. Regenerate it with `tools/compat/compat_corpus.py`; do not edit it by hand. |
| [WPT-REPORT.md](WPT-REPORT.md) | Generated summary of the Web Platform Tests subset (`tools/test/wpt_runner.py --report`). |
| [compat-sites.txt](compat-sites.txt) | The list of sites the compatibility corpus fetches. |

Elsewhere in the repository:

- [CONTRIBUTING.md](../CONTRIBUTING.md): build, test, lint, package, verify, commit conventions, and
  how to add a feature.
- [SECURITY.md](../SECURITY.md): how to report a vulnerability, the transport audit, the test hooks
  switch and the risks that remain.
- [CHANGELOG.md](../CHANGELOG.md): notable changes.
- `tools/`: benchmarks, conformance runs, the compatibility corpus and the packaging script.
