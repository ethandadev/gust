#!/usr/bin/env python3
"""Run a subset of the Web Platform Tests (WPT) against Gust and report
per-directory pass rates.

Honest scope: this is NOT a conformant WPT run. Gust cannot execute the real
testharness.js (it needs Promise, timers, JSON and much more), and Gust's CLI
only exposes two script hosts: `gust js <file>` (pure language, no DOM) and the
headless page renderer (`gust measure <html>`) whose scripts see a small DOM.
So this runner:

  * clones WPT shallowly and sparsely into target/wpt (never committed),
  * discovers synchronous testharness tests in url/, dom/*, css/selectors/ and
    encoding/ (.any.js, .window.js and testharness .html files),
  * inlines tests/data/wpt/testharness-shim.js, a synchronous subset of
    testharness.js written for Gust's current engine, plus each test's local
    scripts (external <script src> and `// META: script=`),
  * runs each file as a page with `gust measure`, collecting per-subtest
    results that the shim reports by throwing a tagged Error (surfaced on
    stderr as a page script error),
  * adds two data-driven adapters: url/resources/urltestdata.json run through
    `new URL()`, and dom/nodes/ParentNode-querySelector-All.html with its
    iframe content merged into the page.

Anything it cannot run is reported as skipped with the reason, never silently
dropped. async_test/promise_test subtests that cannot complete are NOTRUN and
count against the pass rate. See docs/TESTING.md for the full limitations.
"""

import argparse
import collections
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "lib"))
from gust_proc import ROOT, find_gust, run_limited, text  # noqa: E402

WPT_URL = "https://github.com/web-platform-tests/wpt.git"
# Pinned so results are reproducible; pass --revision to try another commit.
PINNED_REVISION = "8a337612f8df25e899a88d9af66bac36e347d22a"
DEFAULT_DIR = ROOT / "target/wpt"
RUN_DIR = ROOT / "target/wpt-run"
SHIM = ROOT / "tests/data/wpt/testharness-shim.js"
BASELINE = ROOT / "tests/data/wpt-baseline.json"
REPORT_TAG = "GUSTWPT1"
REC, FIELD = "~#~", "~|~"
STATUS_NAMES = {"P": "pass", "F": "fail", "N": "notrun", "E": "error"}

SUITES = {
    "url": ["url"],
    "dom": ["dom/nodes", "dom/events", "dom/collections", "dom/lists", "dom/traversal", "dom/ranges"],
    "selectors": ["css/selectors"],
    "encoding": ["encoding"],
}
SUPPORT_DIRS = ["resources", "common"]
HARNESS_FILES = {"testharness.js", "testharnessreport.js", "testdriver.js", "testdriver-vendor.js",
                 "testdriver-actions.js"}

SCRIPT_TAG = re.compile(r"<script\b([^>]*)>\s*</script\s*>", re.IGNORECASE)
SRC_ATTR = re.compile(r"""\bsrc\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))""", re.IGNORECASE)
DOCTYPE = re.compile(r"^\s*<!doctype[^>]*>", re.IGNORECASE)
META_LINE = re.compile(r"^\s*//\s*META:\s*(\w+)=(.*)$")
URL_ADAPTER = "urltestdata.json"
URL_CHUNK = 40  # cases per page: Gust caps script execution steps per page
FRAME_ADAPTER = "ParentNode-querySelector-All.html"

URL_ADAPTER_JS = """
var __data = %s;
var __fields = ["href", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "hash"];
for (var __i = 0; __i < __data.length; __i++) {
  (function (c) {
    if (typeof c === "string") { return; }
    test(function () {
      var base = c.base === null ? undefined : c.base;
      if (c.failure) {
        assert_throws_js(TypeError, function () { new URL(c.input, base); });
        return;
      }
      var u = new URL(c.input, base);
      for (var k = 0; k < __fields.length; k++) { assert_equals(u[__fields[k]], c[__fields[k]], __fields[k]); }
      if ("origin" in c) { assert_equals(u.origin, c.origin, "origin"); }
    }, "Parsing <" + c.input + "> against <" + c.base + ">");
  })(__data[__i]);
}
"""


# ------------------------------------------------------------- checkout

def git(directory, *args, check=True):
    result = subprocess.run(["git", "-C", str(directory), *args], capture_output=True, text=True, check=False)
    if check and result.returncode:
        raise SystemExit(f"git {' '.join(args)} failed: {result.stderr.strip()}")
    return result.stdout.strip()


def sparse_paths():
    return sorted({d for dirs in SUITES.values() for d in dirs} | set(SUPPORT_DIRS))


def ensure_checkout(directory, revision):
    """Shallow, sparse, blobless clone of WPT at `revision` (or the tip)."""
    if not (directory / ".git").exists():
        directory.parent.mkdir(parents=True, exist_ok=True)
        print(f"Cloning {WPT_URL} (shallow, sparse) into {directory} ...", flush=True)
        result = subprocess.run(
            ["git", "clone", "--depth", "1", "--filter=blob:none", "--sparse", "--no-checkout",
             WPT_URL, str(directory)], capture_output=True, text=True, check=False)
        if result.returncode:
            raise SystemExit(f"could not clone WPT (network needed): {result.stderr.strip()}")
    if revision != "latest":
        if git(directory, "rev-parse", "HEAD", check=False) != revision:
            print(f"Fetching WPT revision {revision} ...", flush=True)
            git(directory, "fetch", "--depth", "1", "origin", revision)
            git(directory, "checkout", "--detach", "FETCH_HEAD")
    elif not (directory / "url").exists():
        git(directory, "checkout", "--detach", "HEAD")
    git(directory, "sparse-checkout", "set", *sparse_paths())
    if not (directory / "url").is_dir():
        git(directory, "checkout", "--detach", revision if revision != "latest" else "HEAD")
    return git(directory, "rev-parse", "HEAD")


# ------------------------------------------------------------ discovery

def read(path):
    return path.read_bytes().decode("utf-8", errors="replace")


def js_safe(source):
    return source.replace("</script", "<\\/script").replace("<!--", "<\\!--")


def inline_script(source):
    return f"<script>{js_safe(source)}</script>"


def resolve(wpt, test_dir, ref):
    ref = ref.split("?", 1)[0].split("#", 1)[0]
    path = (wpt / ref.lstrip("/")) if ref.startswith("/") else (test_dir / ref)
    try:
        path = path.resolve()
        path.relative_to(wpt.resolve())
    except (OSError, ValueError):
        return None
    return path if path.is_file() else None


def classify_file(wpt, path):
    """Return (kind, skip_reason). kind is 'js', 'html', 'url-data' or 'frame'."""
    name = path.name
    if name == URL_ADAPTER:
        return "url-data", None
    if name == FRAME_ADAPTER:
        return "frame", None
    if name.endswith((".worker.js", ".serviceworker.js", ".sharedworker.js", ".shadowrealm.js")):
        return None, "worker-only test"
    if ".sub." in name or name.endswith(".headers"):
        return None, "needs WPT server substitution or headers"
    source = read(path)
    if re.search(r"idlharness|WebIDLParser|idl_test\(", source):
        return None, "needs idlharness/WebIDL"
    if "test_driver" in source or "testdriver" in source:
        return None, "needs testdriver"
    if name.endswith((".any.js", ".window.js")):
        tokens = []
        for line in source.splitlines()[:40]:
            m = META_LINE.match(line)
            if m and m.group(1) == "global":
                tokens += [t.strip() for t in m.group(2).split(",")]
        if "!default" in tokens and "window" not in tokens:
            return None, "not a window-global test"
        return "js", None
    if name.endswith((".html", ".htm")):
        if re.search(r"""<link[^>]+rel\s*=\s*["']?(?:match|mismatch)""", source, re.IGNORECASE):
            return None, "reftest (visual comparison, not scriptable)"
        if "testharness.js" not in source:
            return None, "not a testharness test"
        return "html", None
    return None, "not a test file"


def discover(wpt, group, limit):
    directory = wpt / group
    entries, skipped = [], []
    candidates = sorted(p for p in directory.iterdir() if p.is_file())
    if group == "url":
        candidates.append(directory / "resources" / URL_ADAPTER)
    for path in candidates:
        if not path.is_file():
            continue
        if path.suffix not in (".js", ".html", ".htm", ".json") and not path.name.endswith(".html"):
            continue
        if path.suffix == ".js" and not path.name.endswith((".any.js", ".window.js", ".worker.js")):
            continue  # helper scripts, not tests
        if path.suffix == ".json" and path.name != URL_ADAPTER:
            continue
        kind, reason = classify_file(wpt, path)
        label = str(path.relative_to(wpt))
        if kind is None:
            if reason not in ("not a test file",):
                skipped.append({"file": label, "reason": reason})
            continue
        entries.append({"file": label, "path": path, "kind": kind})
    if limit:
        entries = entries[:limit]
    return entries, skipped


# ------------------------------------------------------------- page build

def build_page(wpt, entry, shim):
    path, kind = entry["path"], entry["kind"]
    test_dir = path.parent
    report = "<script>__gust_wpt_report()</script>"
    head = f"<!doctype html><meta charset=utf-8><body>{inline_script(shim)}"
    if kind == "url-data":
        return head + inline_script(URL_ADAPTER_JS % json.dumps(entry["cases"])) + report, []
    if kind == "js":
        source, scripts, missing = read(path), [], []
        for line in source.splitlines():
            m = META_LINE.match(line)
            if m and m.group(1) == "script":
                resolved = resolve(wpt, test_dir, m.group(2).strip())
                if resolved is None:
                    missing.append(m.group(2).strip())
                elif resolved.name not in HARNESS_FILES:
                    scripts.append(inline_script(read(resolved)))
        return head + "".join(scripts) + inline_script(source) + report, missing

    # html and frame
    missing = []
    html = read(path)

    def replace_script(match):
        src = SRC_ATTR.search(match.group(1))
        if not src:
            return match.group(0)
        ref = next(g for g in src.groups() if g is not None)
        if re.search(r"""\btype\s*=\s*["']?module""", match.group(1), re.IGNORECASE):
            return ""
        if Path(ref.split("?", 1)[0]).name in HARNESS_FILES:
            return ""
        resolved = resolve(wpt, test_dir, ref)
        if resolved is None:
            missing.append(ref)
            return ""
        return inline_script(read(resolved))

    html = SCRIPT_TAG.sub(replace_script, html)
    extra = ""
    if kind == "frame":
        # Replace the iframe loading dance with the frame's own markup in this page.
        start, end = html.find("async_test(function() {"), html.find("function init(")
        if start < 0 or end < start:
            raise ValueError("unexpected structure in ParentNode-querySelector-All.html")
        html = html[:start] + html[end:]
        content = read(test_dir / "ParentNode-querySelector-All-content.html")
        body = re.search(r"<body[^>]*>(.*)</body>", content, re.DOTALL | re.IGNORECASE)
        html = html.replace('<div id="log">', body.group(1) + '<div id="log">', 1)
        extra = "<script>init({contentDocument: document});</script>"
    prefix = ""
    doctype = DOCTYPE.match(html)
    if doctype:
        prefix, html = html[:doctype.end()], html[doctype.end():]
    close = html.lower().rfind("</body>")
    tail = extra + report
    html = html + tail if close < 0 else html[:close] + tail + html[close:]
    return (prefix or "<!doctype html>") + inline_script(shim) + html, missing


# -------------------------------------------------------------- running

def parse_report(stderr):
    errors, records = [], None
    for line in stderr.splitlines():
        if line.startswith("page script: "):
            message = line[len("page script: "):]
            marker = f"Uncaught Error: {REPORT_TAG}"
            if message.startswith(marker):
                records = message[len("Uncaught Error: "):].split(REC)[1:]
            else:
                errors.append(message[:200])
    return records, errors


def run_page(ctx, entry, label):
    wpt, args = ctx["wpt"], ctx["args"]
    result = {"file": label, "kind": entry["kind"]}
    try:
        page, missing = build_page(wpt, entry, ctx["shim"])
    except ValueError as error:
        return {**result, "status": "skipped", "reason": str(error)}
    page_path = RUN_DIR / (hashlib.sha1(label.encode()).hexdigest()[:10] + "-"
                           + re.sub(r"[^A-Za-z0-9_.-]", "_", Path(entry["file"]).name) + ".html")
    page_path.write_bytes(page.encode("utf-8", errors="replace"))
    run = run_limited([str(ctx["gust"]), "measure", str(page_path), "800", "600", "1"],
                      args.timeout, mem_limit_mb=args.mem_limit_mb)
    stderr = text(run["stderr"])
    result["elapsed_s"] = round(run["elapsed_s"], 3)
    result["missing_resources"] = missing
    if run["timed_out"]:
        return {**result, "status": "timeout", "subtests": [], "script_errors": []}
    if run["crashed"] or run["mem_exceeded"] or "panicked at" in stderr:
        reason = run["signal"] or ("memory limit" if run["mem_exceeded"] else "panic")
        return {**result, "status": "crash", "reason": reason, "subtests": [], "script_errors": []}
    records, errors = parse_report(stderr)
    if run["returncode"] != 0 and records is None:
        return {**result, "status": "error", "subtests": [], "script_errors": errors or [stderr.strip()[-200:]]}
    subtests = []
    for record in records or []:
        fields = record.split(FIELD)
        if len(fields) >= 2 and fields[0] in STATUS_NAMES:
            subtests.append({"status": fields[0], "name": fields[1], "message": FIELD.join(fields[2:])})
    status = "ok" if records is not None else "no_report"
    return {**result, "status": status, "subtests": subtests, "script_errors": errors}


def run_entry(ctx, group, entry):
    if entry["kind"] != "url-data":
        return run_page(ctx, entry, entry["file"])
    # urltestdata.json is split over several pages; merge them back into one file result.
    cases = [c for c in json.loads(read(entry["path"])) if isinstance(c, dict)]
    parts = []
    for start in range(0, len(cases), URL_CHUNK):
        chunk = {**entry, "cases": cases[start:start + URL_CHUNK]}
        parts.append(run_page(ctx, chunk, f"{entry['file']}[{start}]"))
    merged = {"file": entry["file"], "kind": "url-data", "status": "ok", "subtests": [], "script_errors": [],
              "elapsed_s": round(sum(p.get("elapsed_s", 0) for p in parts), 3), "chunks": len(parts)}
    for part in parts:
        if part["status"] != "ok" and merged["status"] == "ok":
            merged["status"] = part["status"]
        merged["subtests"] += part.get("subtests", [])
        merged["script_errors"] += [e for e in part.get("script_errors", []) if e not in merged["script_errors"]]
    return merged


def file_verdict(result):
    if result["status"] in ("timeout", "crash"):
        return result["status"]
    if result["status"] in ("error", "no_report"):
        return "error"
    counts = collections.Counter(s["status"] for s in result["subtests"])
    total = sum(counts.values())
    if total == 0:
        return "error" if result["script_errors"] else "empty"
    if counts["P"] == total and not result["script_errors"]:
        return "pass"
    return "partial" if counts["P"] else "fail"


def reason_key(message):
    message = message.strip()
    m = re.match(r"(?:\w+Error: )?(.+ is not defined)", message)
    if m:
        return m.group(1)[:70]
    m = re.match(r"\w+Error: (assert_\w+):", message)
    if m:
        return m.group(1)
    m = re.match(r"(assert_\w+):", message)
    if m:
        return m.group(1)
    return re.sub(r"\d+", "N", message)[:70] or "(no message)"


def aggregate(group, results, skipped):
    verdicts = collections.Counter(file_verdict(r) for r in results)
    subtests = collections.Counter(s["status"] for r in results for s in r["subtests"])
    total = sum(subtests.values())
    reasons = collections.Counter()
    for r in results:
        for s in r["subtests"]:
            if s["status"] in "FN":
                reasons[reason_key(s["message"])] += 1
        for e in r["script_errors"]:
            reasons["(script) " + reason_key(e.replace("Uncaught ", ""))] += 1
    run_files = len(results)
    return {
        "group": group,
        "files_selected": run_files,
        "files_skipped": len(skipped),
        "file_verdicts": dict(verdicts),
        "files_passing": verdicts["pass"],
        "file_pass_rate": verdicts["pass"] / run_files if run_files else None,
        "subtests": {STATUS_NAMES[k]: subtests.get(k, 0) for k in STATUS_NAMES},
        "subtests_total": total,
        "subtests_passed": subtests.get("P", 0),
        "subtest_pass_rate": subtests.get("P", 0) / total if total else None,
        "top_reasons": reasons.most_common(6),
    }


# ----------------------------------------------------------------- output

def pct(value):
    return "n/a" if value is None else f"{value * 100:.1f}%"


def render_markdown(meta, summaries, skips):
    lines = [
        "# Gust Web Platform Tests subset",
        "",
        f"Generated {meta['generated_utc']} by `tools/test/wpt_runner.py` against WPT `{meta['wpt_revision'][:12]}` "
        f"(source revision `{meta['git_revision']}`).",
        "This is a bounded, synchronous subset run through a custom harness shim, not a conformant WPT run. "
        "Read docs/TESTING.md before quoting these numbers.",
        "",
        "| Directory | Files run | Files fully passing | File pass rate | Subtests | Passed | Failed | Not run | Subtest pass rate | Files skipped |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    totals = collections.Counter()
    for s in summaries:
        st = s["subtests"]
        lines.append(
            f"| {s['group']} | {s['files_selected']} | {s['files_passing']} | {pct(s['file_pass_rate'])} | "
            f"{s['subtests_total']} | {st['pass']} | {st['fail'] + st['error']} | {st['notrun']} | "
            f"{pct(s['subtest_pass_rate'])} | {s['files_skipped']} |")
        totals.update({"files": s["files_selected"], "passing": s["files_passing"],
                       "subtests": s["subtests_total"], "passed": st["pass"], "skipped": s["files_skipped"]})
    lines.append(
        f"| **all** | {totals['files']} | {totals['passing']} | "
        f"{pct(totals['passing'] / totals['files'] if totals['files'] else None)} | {totals['subtests']} | "
        f"{totals['passed']} | | | {pct(totals['passed'] / totals['subtests'] if totals['subtests'] else None)} | "
        f"{totals['skipped']} |")
    lines += ["", "A file is fully passing only if it registered at least one subtest and every subtest passed "
              "with no script errors. Subtests are counted only if the test script got far enough to register "
              "them, so files that die at top level add no subtests and show up as non-passing files.", "",
              "## Most common failure reasons", ""]
    for s in summaries:
        if s["top_reasons"]:
            reasons = "; ".join(f"{reason} ({count})" for reason, count in s["top_reasons"])
            lines.append(f"- **{s['group']}**: {reasons}")
    lines += ["", "## Skipped files by reason", ""]
    for reason, count in sorted(skips.items(), key=lambda kv: -kv[1]):
        lines.append(f"- {reason}: {count}")
    lines.append("")
    return "\n".join(lines)


def git_revision():
    try:
        return subprocess.run(["git", "-C", str(ROOT), "rev-parse", "--short", "HEAD"],
                              capture_output=True, text=True, check=True).stdout.strip()
    except (OSError, subprocess.SubprocessError):
        return "unknown"


def check_baseline(baseline_path, summaries, revision):
    if not baseline_path.exists():
        print(f"no baseline at {baseline_path}; run with --update-baseline", file=sys.stderr)
        return 1
    baseline = json.loads(baseline_path.read_text())
    if baseline["wpt_revision"] != revision:
        print(f"baseline is for WPT {baseline['wpt_revision'][:12]}, run used {revision[:12]}; not comparable",
              file=sys.stderr)
        return 1
    failed = 0
    for s in summaries:
        old = baseline["groups"].get(s["group"])
        if not old:
            continue
        for key in ("subtests_passed", "files_passing"):
            if s[key] < old[key]:
                print(f"REGRESSION {s['group']}: {key} {old[key]} -> {s[key]}", file=sys.stderr)
                failed = 1
    if not failed:
        print("baseline check: no regressions")
    return failed


def preflight(ctx):
    """Prove the shim and the engine work before trusting any numbers."""
    probe = (
        "test(function(){ assert_equals(1 + 1, 2); }, 'good');"
        "test(function(){ assert_equals(1 + 1, 3); }, 'bad');"
        "test(function(){ assert_throws_js(TypeError, function(){ null.x; }); }, 'throws');"
        "async_test('never');"
    )
    page = f"<!doctype html><body>{inline_script(ctx['shim'])}{inline_script(probe)}<script>__gust_wpt_report()</script>"
    path = RUN_DIR / "preflight.html"
    path.write_text(page)
    run = run_limited([str(ctx["gust"]), "measure", str(path)], 20)
    records, _ = parse_report(text(run["stderr"]))
    got = [(r.split(FIELD)[0], r.split(FIELD)[1]) for r in (records or [])]
    want = [("P", "good"), ("F", "bad"), ("P", "throws"), ("N", "never")]
    if got != want:
        raise SystemExit(f"harness preflight failed: expected {want}, got {got}\n{text(run['stderr'])[:500]}")


def parse_args():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--suite", action="append", choices=sorted(SUITES), help="suite to run (repeatable; default all)")
    p.add_argument("--wpt-dir", type=Path, default=DEFAULT_DIR, help="WPT checkout (default target/wpt)")
    p.add_argument("--revision", default=PINNED_REVISION,
                   help=f"WPT commit to test, or 'latest' (default pinned {PINNED_REVISION[:12]})")
    p.add_argument("--no-fetch", action="store_true", help="use --wpt-dir as is; no git network access")
    p.add_argument("--binary", type=Path, help="Gust binary (default target/release/gust)")
    p.add_argument("--jobs", type=int, default=min(8, os.cpu_count() or 2))
    p.add_argument("--timeout", type=float, default=20.0, help="seconds per test file")
    p.add_argument("--mem-limit-mb", type=int, default=2048)
    p.add_argument("--limit", type=int, help="run only the first N files of each directory (quick check)")
    p.add_argument("--json", type=Path, default=ROOT / "target/wpt-results.json")
    p.add_argument("--report", type=Path, help="write a Markdown summary (docs/WPT-REPORT.md is the usual place)")
    p.add_argument("--baseline", type=Path, default=BASELINE)
    p.add_argument("--update-baseline", action="store_true", help="record this run as the regression baseline")
    p.add_argument("--check-baseline", action="store_true", help="exit 1 if any group regressed against the baseline")
    return p.parse_args()


def main():
    args = parse_args()
    gust = find_gust(args.binary)
    suites = args.suite or sorted(SUITES)
    if args.no_fetch:
        if not (args.wpt_dir / "url").is_dir():
            raise SystemExit(f"{args.wpt_dir} is not a WPT checkout with url/")
        revision = git(args.wpt_dir, "rev-parse", "HEAD", check=False) or "unknown"
    else:
        revision = ensure_checkout(args.wpt_dir, args.revision)
    wpt = args.wpt_dir.resolve()
    RUN_DIR.mkdir(parents=True, exist_ok=True)
    ctx = {"gust": gust, "wpt": wpt, "args": args, "shim": read(SHIM)}
    preflight(ctx)

    summaries, all_results, skip_reasons = [], {}, collections.Counter()
    for suite in suites:
        for group in SUITES[suite]:
            if not (wpt / group).is_dir():
                raise SystemExit(f"{group}/ missing from the checkout")
            entries, skipped = discover(wpt, group, args.limit)
            for item in skipped:
                skip_reasons[item["reason"]] += 1
            with ThreadPoolExecutor(max_workers=args.jobs) as pool:
                results = list(pool.map(lambda e: run_entry(ctx, group, e), entries))
            runnable = [r for r in results if r["status"] != "skipped"]
            skipped += [{"file": r["file"], "reason": r["reason"]} for r in results if r["status"] == "skipped"]
            summary = aggregate(group, runnable, skipped)
            summaries.append(summary)
            all_results[group] = {"summary": summary, "files": runnable, "skipped": skipped}
            st = summary["subtests"]
            print(f"{group:<18} files {summary['files_selected']:>4} (pass {summary['files_passing']:>3}, "
                  f"skipped {summary['files_skipped']:>3})  subtests {summary['subtests_total']:>6}: "
                  f"pass {st['pass']:>5} fail {st['fail'] + st['error']:>5} notrun {st['notrun']:>5}  "
                  f"-> {pct(summary['subtest_pass_rate'])} of subtests, {pct(summary['file_pass_rate'])} of files",
                  flush=True)

    meta = {
        "generated_utc": datetime.now(timezone.utc).strftime("%Y-%m-%d %H:%M UTC"),
        "wpt_revision": revision,
        "git_revision": git_revision(),
        "gust_sha256": hashlib.sha256(gust.read_bytes()).hexdigest(),
        "host": f"{platform.platform()} ({platform.machine()})",
        "suites": suites,
        "limit_per_directory": args.limit,
    }
    args.json.parent.mkdir(parents=True, exist_ok=True)
    args.json.write_text(json.dumps({"meta": meta, "groups": all_results}, indent=1, default=str) + "\n")
    print(f"Detailed results: {args.json}")
    if args.report:
        args.report.parent.mkdir(parents=True, exist_ok=True)
        args.report.write_text(render_markdown(meta, summaries, skip_reasons))
        print(f"Report: {args.report}")
    if args.update_baseline:
        args.baseline.parent.mkdir(parents=True, exist_ok=True)
        args.baseline.write_text(json.dumps({
            "wpt_revision": revision,
            "note": "Minimum acceptable results; tools/test/wpt_runner.py --check-baseline fails on any decrease.",
            "groups": {s["group"]: {"files_passing": s["files_passing"], "subtests_passed": s["subtests_passed"],
                                    "subtests_total": s["subtests_total"]} for s in summaries},
        }, indent=2) + "\n")
        print(f"Baseline written: {args.baseline}")
    if args.check_baseline:
        return check_baseline(args.baseline, summaries, revision)
    return 0


if __name__ == "__main__":
    sys.exit(main())
