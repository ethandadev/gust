#!/usr/bin/env python3
"""Real-world compatibility smoke test for Gust.

For every HTTPS URL in a list (default docs/compat-sites.txt) this:

  1. fetches the page with `gust fetch`,
  2. renders the fetched HTML with `gust screenshot` (800x600 by default),
  3. records success, wall time, peak memory, crash/timeout, JS errors that
     Gust surfaces on stderr, and whether the screenshot is blank,
  4. optionally (--chrome) screenshots the live URL in Chrome and scores how
     similar the two images are,

  5. unless --no-policy-check, loads the live URL with `gust report`, which applies the
     response's headers (Content-Security-Policy), sends cookies and fetches and runs the
     page's classic scripts, and records how many scripts the policy refused and what the
     scripts that did run threw,

then writes machine-readable JSON (target/compat/report.json) and a Markdown
report (docs/COMPAT-REPORT.md) with a pass rate.

Why step 5 exists: step 2 renders a saved file, which has no response headers
and runs no external scripts, so a script-driven site (category "app") can look
fine there because the server sent a rendered skeleton, while in the browser its
scripts are blocked by policy or fail. For "app" sites the verdict therefore also
needs the scripts to have loaded, to have been allowed by the policy and to have
run without an uncaught error: "scripts_blocked" means the policy refused one,
"scripts_failed" means a script could not be fetched or threw.

What this does and does not measure: `gust screenshot` renders one local HTML
file. It does not fetch the page's stylesheets, scripts, fonts or images, so a
site that relies on external CSS renders unstyled. That is exactly the
"can Gust parse, script, lay out and paint the real document without crashing
or hanging" question this smoke test answers; it is not a visual-fidelity
benchmark. See docs/TESTING.md.

The run is resumable (results are appended to a JSONL file as each site
finishes) and polite (robots.txt is honored, requests are rate-limited
globally and per host, every process has a timeout). It makes real network
requests and is never run in CI by default.
"""

import argparse
import collections
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import statistics
import struct
import subprocess
import sys
import threading
import time
from urllib import request as urlrequest
from urllib import robotparser
from urllib.parse import urlsplit

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "lib"))
from gust_proc import ROOT, find_gust, run_limited, text  # noqa: E402

DEFAULT_SITES = ROOT / "docs/compat-sites.txt"
DEFAULT_OUT = ROOT / "target/compat"
DEFAULT_REPORT = ROOT / "docs/COMPAT-REPORT.md"
USER_AGENT = "GustCompatSmokeTest/1.0 (automated; low rate; one request per site per run)"
TIMING_PREFIX = "GUST_TIMING "
SCRIPT_ERROR = re.compile(r"^page (?:script|timer): (.*)$", re.MULTILINE)
BLANK_INK_FRACTION = 0.0005  # sampled pixels that differ from the dominant colour
GRID = (64, 48)

# Verdict classes. "unreachable" (could not obtain the document) and
# "robots" (disallowed) are not Gust failures and are excluded from the engine
# pass rate, but are reported.
PASS = "pass"
FAILURE_CLASSES = ("render_crash", "render_timeout", "render_error", "blank",
                   "scripts_blocked", "scripts_failed")
# Categories whose pages are meant to be driven by their scripts. A server-rendered skeleton
# is not a pass for these.
SCRIPT_DRIVEN_CATEGORIES = ("app",)
EXCLUDED_CLASSES = ("unreachable", "robots")


# ----------------------------------------------------------------- site list

def read_sites(path):
    sites, seen = [], set()
    for number, line in enumerate(Path(path).read_text(encoding="utf-8").splitlines(), 1):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        fields = line.split()
        url, category = fields[0], (fields[1] if len(fields) > 1 else "uncategorized")
        parts = urlsplit(url)
        if parts.scheme != "https" or not parts.hostname or parts.username or parts.password:
            raise SystemExit(f"{path}:{number}: only HTTPS URLs without credentials are allowed: {url}")
        if url not in seen:
            seen.add(url)
            sites.append({"url": url, "category": category, "host": parts.hostname})
    return sites


def slug(url):
    host = re.sub(r"[^a-z0-9]+", "-", (urlsplit(url).hostname or "site").lower()).strip("-")
    return f"{host}-{hashlib.sha1(url.encode()).hexdigest()[:8]}"


# ------------------------------------------------------------- politeness

class Limiter:
    """Global and per-host minimum spacing between request starts."""

    def __init__(self, global_gap, host_gap):
        self.global_gap, self.host_gap = global_gap, host_gap
        self.lock = threading.Lock()
        self.next_global = 0.0
        self.next_host = {}

    def wait(self, host):
        with self.lock:
            start = max(time.monotonic(), self.next_global, self.next_host.get(host, 0.0))
            self.next_global = start + self.global_gap
            self.next_host[host] = start + self.host_gap
        delay = start - time.monotonic()
        if delay > 0:
            time.sleep(delay)


class Robots:
    def __init__(self, enabled, limiter, timeout=10):
        self.enabled, self.limiter, self.timeout = enabled, limiter, timeout
        self.cache = {}
        self.lock = threading.Lock()

    def allowed(self, url):
        if not self.enabled:
            return True
        parts = urlsplit(url)
        origin = f"{parts.scheme}://{parts.netloc}"
        with self.lock:
            parser = self.cache.get(origin)
        if parser is None:
            parser = robotparser.RobotFileParser()
            self.limiter.wait(parts.hostname)
            try:
                req = urlrequest.Request(origin + "/robots.txt", headers={"User-Agent": USER_AGENT})
                with urlrequest.urlopen(req, timeout=self.timeout) as response:
                    parser.parse(text(response.read(512 * 1024)).splitlines())
            except Exception:  # unreachable, 404, TLS error: treat as no restrictions
                parser.parse([])
            with self.lock:
                self.cache[origin] = parser
        return parser.can_fetch(USER_AGENT, url)


# ----------------------------------------------------------------- imaging

class Image:
    """Uncompressed BMP decoded from a PNG by macOS sips."""

    def __init__(self, png, timeout=30):
        bmp = Path(str(png) + ".bmp")
        result = run_limited(
            ["/usr/bin/sips", "-s", "format", "bmp", str(png), "--out", str(bmp)], timeout
        )
        if result["returncode"] != 0 or not bmp.is_file():
            raise ValueError("sips could not decode the screenshot")
        data = bmp.read_bytes()
        bmp.unlink()
        if len(data) < 54 or data[:2] != b"BM":
            raise ValueError("decoded screenshot is not a BMP")
        self.offset, = struct.unpack_from("<I", data, 10)
        width, height, planes, depth, compression = struct.unpack_from("<iiHHI", data, 18)
        if planes != 1 or depth not in (24, 32) or compression not in (0, 3):
            raise ValueError("unexpected BMP pixel format")
        self.width, self.height, self.top_down = width, abs(height), height < 0
        self.bpp = depth // 8
        self.stride = (width * depth + 31) // 32 * 4
        if self.offset + self.stride * self.height > len(data):
            raise ValueError("decoded screenshot is truncated")
        self.data = data

    def row(self, y):
        index = y if self.top_down else self.height - 1 - y
        start = self.offset + index * self.stride
        return self.data[start:start + self.width * self.bpp]

    def sampled_pixels(self, step):
        for y in range(0, self.height, step):
            row, stride = self.row(y), self.bpp * step
            yield from zip(row[2::stride], row[1::stride], row[0::stride])

    def luma_grid(self, grid_w, grid_h, samples=4):
        """Mean luminance of each grid cell, estimated from a sample lattice."""
        grid = []
        for gy in range(grid_h):
            rows = [
                self.row(min(self.height - 1, int((gy + (s + 0.5) / samples) * self.height / grid_h)))
                for s in range(samples)
            ]
            for gx in range(grid_w):
                total = 0.0
                for row in rows:
                    for s in range(samples):
                        x = min(self.width - 1, int((gx + (s + 0.5) / samples) * self.width / grid_w))
                        i = x * self.bpp
                        total += 0.2126 * row[i + 2] + 0.7152 * row[i + 1] + 0.0722 * row[i]
                grid.append(total / (samples * samples))
        return grid


def analyse_blank(image):
    """Return how much of the image differs from its dominant colour."""
    counts = collections.Counter(image.sampled_pixels(2))
    total = sum(counts.values())
    dominant, dominant_count = counts.most_common(1)[0]
    different = sum(
        count for colour, count in counts.items()
        if max(abs(a - b) for a, b in zip(colour, dominant)) > 10
    )
    fraction = different / total
    return {
        "blank": fraction < BLANK_INK_FRACTION,
        "ink_fraction": round(fraction, 5),
        "dominant_rgb": list(dominant),
        "distinct_colors": len(counts),
        "size": [image.width, image.height],
    }


def similarity(gust, chrome):
    a, b = gust.luma_grid(*GRID), chrome.luma_grid(*GRID)
    luma_sim = 1 - sum(abs(x - y) for x, y in zip(a, b)) / len(a) / 255

    def ncc(u, v):
        mu, mv = sum(u) / len(u), sum(v) / len(v)
        su = math.sqrt(sum((x - mu) ** 2 for x in u))
        sv = math.sqrt(sum((y - mv) ** 2 for y in v))
        if su < 1e-6 or sv < 1e-6:
            return 1.0 if su < 1e-6 and sv < 1e-6 else 0.0
        return sum((x - mu) * (y - mv) for x, y in zip(u, v)) / (su * sv)

    def ahash(grid):
        block_w, block_h = 4, 4  # 64x48 grid -> 16x12 cells
        cells = []
        for cy in range(GRID[1] // block_h):
            for cx in range(GRID[0] // block_w):
                cells.append(sum(
                    grid[(cy * block_h + y) * GRID[0] + cx * block_w + x]
                    for y in range(block_h) for x in range(block_w)
                ) / (block_w * block_h))
        mean = sum(cells) / len(cells)
        return [value > mean for value in cells]

    ha, hb = ahash(a), ahash(b)
    hash_sim = 1 - sum(x != y for x, y in zip(ha, hb)) / len(ha)
    correlation = max(0.0, ncc(a, b))
    return {
        "score": round((hash_sim + correlation) / 2, 4),
        "hash_sim": round(hash_sim, 4),
        "structure_ncc": round(correlation, 4),
        "tone_sim": round(luma_sim, 4),
    }


# ------------------------------------------------------------ site checks

def parse_timing(stderr):
    for line in stderr.splitlines():
        if line.startswith(TIMING_PREFIX):
            try:
                return json.loads(line[len(TIMING_PREFIX):])
            except ValueError:
                return {}
    return {}


def process_outcome(result, stderr):
    if result["timed_out"]:
        return "timeout"
    if result["crashed"] or "panicked at" in stderr or result["returncode"] == 101:
        return "crash"
    return "ok" if result["returncode"] == 0 else "error"


def last_line(message, limit=200):
    lines = [line for line in message.strip().splitlines() if line.strip()]
    return (lines[-1] if lines else "")[:limit]


def fetch_site(gust, site, html, args, env):
    result = run_limited([str(gust), "fetch", site["url"]], args.fetch_timeout, env=env, stdout_path=html)
    stderr = text(result["stderr"])
    status = process_outcome(result, stderr)
    size = html.stat().st_size if html.is_file() else 0
    if status == "ok" and size == 0:
        status = "empty"
    record = {
        "status": status,
        "elapsed_s": round(result["elapsed_s"], 3),
        "bytes": size,
        "maxrss_mb": round(result["maxrss_bytes"] / 1e6, 1),
    }
    if status != "ok":
        record["error"] = last_line(re.sub(r"^GUST_TIMING.*$", "", stderr, flags=re.MULTILINE)) or status
        m = re.search(r"HTTP (\d{3})", stderr)
        if m:
            record["http_status"] = int(m.group(1))
    return record


def render_site(gust, html, png, args, env):
    png.unlink(missing_ok=True)
    result = run_limited(
        [str(gust), "screenshot", str(html), str(png), str(args.width), str(args.height), "1"],
        args.render_timeout, env=env, mem_limit_mb=args.mem_limit_mb,
    )
    stderr = text(result["stderr"])
    status = process_outcome(result, stderr)
    if result["mem_exceeded"]:
        status = "crash"
    errors = [m.group(1).strip() for m in SCRIPT_ERROR.finditer(stderr)]
    record = {
        "status": status,
        "elapsed_s": round(result["elapsed_s"], 3),
        "maxrss_mb": round(result["maxrss_bytes"] / 1e6, 1),
        "timing_ns": parse_timing(stderr),
        "js_error_count": len(errors),
        "js_errors": [e[:200] for e in errors[:5]],
        "png_bytes": png.stat().st_size if png.is_file() else 0,
    }
    if result["mem_exceeded"]:
        record["error"] = f"exceeded {args.mem_limit_mb} MB resident memory"
    elif result["signal"]:
        record["error"] = f"killed by {result['signal']}"
    elif status in ("error", "crash"):
        record["error"] = last_line(re.sub(r"^page (?:script|timer):.*$|^GUST_TIMING.*$", "", stderr,
                                           flags=re.MULTILINE)) or status
    return record


def policy_report(gust, site, args, env):
    """Runs `gust report` on the live URL and returns its JSON object plus the process status."""
    result = run_limited([str(gust), "report", site["url"]], args.render_timeout, env=env)
    stderr = text(result["stderr"])
    status = process_outcome(result, stderr)
    record = {"status": status, "elapsed_s": round(result["elapsed_s"], 3)}
    if status != "ok":
        record["error"] = last_line(stderr) or status
        return record
    try:
        detail = json.loads(text(result["stdout"]))
    except ValueError:
        record["status"] = "error"
        record["error"] = "gust report printed no JSON"
        return record
    record.update({
        "scripts_allowed": detail.get("scripts_allowed"),
        "external_scripts": detail.get("external_scripts", 0),
        "external_scripts_fetched": detail.get("external_scripts_fetched", 0),
        "scripts_blocked_by_policy": detail.get("scripts_blocked_by_policy", 0),
        "policy_errors": [e[:200] for e in detail.get("policy_errors", [])[:5]],
        "fetch_errors": [e[:200] for e in detail.get("fetch_errors", [])[:5]],
        "script_errors": [e[:200] for e in detail.get("script_errors", [])[:5]],
        "csp": bool(detail.get("csp")),
    })
    return record


def chrome_screenshot(chrome, url, png, args, env):
    png.unlink(missing_ok=True)
    profile = png.parent / (png.stem + "-profile")
    command = [
        str(chrome), "--headless", "--disable-gpu", "--no-first-run", "--no-default-browser-check",
        "--disable-background-networking", "--disable-component-update", "--disable-sync",
        "--use-mock-keychain", "--hide-scrollbars", "--force-color-profile=srgb",
        "--force-device-scale-factor=1", f"--window-size={args.width},{args.height}",
        f"--user-agent={USER_AGENT}", "--virtual-time-budget=6000",
        f"--user-data-dir={profile}", f"--screenshot={png}", url,
    ]
    result = run_limited(command, args.chrome_timeout, env=env)
    record = {"status": process_outcome(result, text(result["stderr"])), "elapsed_s": round(result["elapsed_s"], 3)}
    if not png.is_file():
        record["status"] = "timeout" if result["timed_out"] else "error"
        record["error"] = "Chrome produced no screenshot"
    subprocess.run(["/bin/rm", "-rf", str(profile)], check=False)
    return record


def classify(record):
    if record["fetch"]["status"] == "robots":
        return "robots"
    if record["fetch"]["status"] != "ok":
        return "unreachable"
    render = record.get("render", {})
    if render.get("status") == "crash":
        return "render_crash"
    if render.get("status") == "timeout":
        return "render_timeout"
    if render.get("status") != "ok":
        return "render_error"
    if record.get("blank", {}).get("blank", True):
        return "blank"
    policy = record.get("policy")
    if policy and policy.get("status") == "ok" and record["category"] in SCRIPT_DRIVEN_CATEGORIES:
        if policy["scripts_allowed"] is False or policy["scripts_blocked_by_policy"] > 0:
            return "scripts_blocked"
        if policy["fetch_errors"] or policy["script_errors"]:
            return "scripts_failed"
    return PASS


def check_site(ctx, site):
    args, out = ctx.args, ctx.out
    name = slug(site["url"])
    html, png = out / "html" / f"{name}.html", out / "png" / f"{name}.png"
    record = {"url": site["url"], "host": site["host"], "category": site["category"],
              "checked_utc": datetime.now(timezone.utc).isoformat(timespec="seconds"),
              "gust_sha256": ctx.gust_sha}
    previous = ctx.previous.get(site["url"])

    if previous and previous["fetch"]["status"] == "ok" and html.is_file() and not args.refetch:
        record["fetch"] = {**previous["fetch"], "reused": True}
    else:
        if not ctx.robots.allowed(site["url"]):
            record["fetch"] = {"status": "robots", "error": "disallowed by robots.txt"}
            record["verdict"] = classify(record)
            return record
        ctx.limiter.wait(site["host"])
        record["fetch"] = fetch_site(ctx.gust, site, html, args, ctx.env)
    if record["fetch"]["status"] != "ok":
        record["verdict"] = classify(record)
        return record

    if not args.no_policy_check:
        ctx.limiter.wait(site["host"])
        record["policy"] = policy_report(ctx.gust, site, args, ctx.env)
    record["render"] = render_site(ctx.gust, html, png, args, ctx.env)
    if record["render"]["status"] == "ok":
        try:
            record["blank"] = analyse_blank(Image(png))
        except ValueError as error:
            record["render"]["status"] = "error"
            record["render"]["error"] = f"screenshot unusable: {error}"

    if ctx.chrome and record["render"]["status"] == "ok":
        with ctx.chrome_lock:
            ctx.limiter.wait(site["host"])
            chrome_png = out / "chrome" / f"{name}.png"
            record["chrome"] = chrome_screenshot(ctx.chrome, site["url"], chrome_png, args, ctx.env)
            if chrome_png.is_file():
                try:
                    record["chrome"]["similarity"] = similarity(Image(png), Image(chrome_png))
                    record["chrome"]["blank"] = analyse_blank(Image(chrome_png))["blank"]
                except ValueError as error:
                    record["chrome"]["error"] = str(error)
    record["verdict"] = classify(record)
    return record


# ------------------------------------------------------------------ report

def percentile(values, fraction):
    if not values:
        return None
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, math.ceil(fraction * len(ordered)) - 1)]


def summarize(records):
    verdicts = collections.Counter(r["verdict"] for r in records)
    attempted = len(records)
    excluded = sum(verdicts[c] for c in EXCLUDED_CLASSES)
    engine_total = attempted - excluded
    fetched = [r for r in records if r["fetch"]["status"] == "ok"]
    rendered = [r for r in fetched if r.get("render", {}).get("status") == "ok"]
    similarities = [r["chrome"]["similarity"]["score"] for r in records
                    if r.get("chrome", {}).get("similarity")]
    by_category = {}
    for category in sorted({r["category"] for r in records}):
        group = [r for r in records if r["category"] == category]
        considered = [r for r in group if r["verdict"] not in EXCLUDED_CLASSES]
        by_category[category] = {
            "sites": len(group),
            "reachable": len(considered),
            "passed": sum(r["verdict"] == PASS for r in considered),
        }
    render_s = [r["render"]["elapsed_s"] for r in rendered]
    fetch_s = [r["fetch"]["elapsed_s"] for r in fetched if not r["fetch"].get("reused")]
    return {
        "attempted": attempted,
        "verdicts": dict(verdicts),
        "fetched": len(fetched),
        "rendered": len(rendered),
        "passed": verdicts[PASS],
        "pass_rate_overall": verdicts[PASS] / attempted if attempted else None,
        "pass_rate_of_reachable": verdicts[PASS] / engine_total if engine_total else None,
        "render_ok_rate_of_fetched": len(rendered) / len(fetched) if fetched else None,
        "pages_with_js_errors": sum(r.get("render", {}).get("js_error_count", 0) > 0 for r in rendered),
        "fetch_median_s": statistics.median(fetch_s) if fetch_s else None,
        "render_median_s": statistics.median(render_s) if render_s else None,
        "render_p95_s": percentile(render_s, 0.95),
        "render_max_s": max(render_s) if render_s else None,
        "peak_render_rss_mb": max((r["render"]["maxrss_mb"] for r in rendered), default=None),
        "chrome_compared": len(similarities),
        "chrome_similarity_median": statistics.median(similarities) if similarities else None,
        "by_category": by_category,
    }


def pct(value):
    return "n/a" if value is None else f"{value * 100:.1f}%"


def fmt_s(value):
    return "" if value is None else f"{value:.2f}"


def short(url, limit=46):
    parts = urlsplit(url)
    shown = parts.netloc + (parts.path if parts.path != "/" else "") + (f"?{parts.query}" if parts.query else "")
    return shown if len(shown) <= limit else shown[:limit - 1] + "…"


def md_cell(value, limit=60):
    return str(value).replace("|", "\\|").replace("\n", " ")[:limit]


def git_revision():
    try:
        rev = subprocess.run(["git", "-C", str(ROOT), "rev-parse", "--short", "HEAD"],
                             capture_output=True, text=True, check=True).stdout.strip()
        dirty = subprocess.run(["git", "-C", str(ROOT), "status", "--porcelain", "--", "crates", "platform"],
                               capture_output=True, text=True, check=True).stdout.strip()
        return rev + ("+dirty" if dirty else "")
    except (OSError, subprocess.SubprocessError):
        return "unknown"


def render_markdown(meta, summary, records):
    s = summary
    lines = [
        "# Gust real-world compatibility report",
        "",
        f"Generated {meta['generated_utc']} by `tools/compat/compat_corpus.py` "
        f"(source revision `{meta['git_revision']}`, Gust binary sha256 `{meta['gust_sha256'][:12]}`).",
        "Regenerate with `python3 tools/compat/compat_corpus.py` (see docs/TESTING.md). "
        "This file is generated; edit `docs/compat-sites.txt` or the script instead.",
        "",
        "## Result",
        "",
        f"- **Pass rate: {s['passed']}/{s['attempted']} = {pct(s['pass_rate_overall'])}** of all listed sites "
        "(fetched, rendered without crash/timeout/error, and the screenshot is not blank).",
        f"- **Pass rate of reachable sites: {pct(s['pass_rate_of_reachable'])}** "
        "(excludes sites Gust could not fetch, so network blocks and bot walls do not count against the renderer).",
        f"- Fetched {s['fetched']}/{s['attempted']}; of those, rendered without error {s['rendered']}/{s['fetched']} "
        f"({pct(s['render_ok_rate_of_fetched'])}).",
        f"- Pages that surfaced at least one JavaScript error: {s['pages_with_js_errors']} of {s['rendered']} rendered.",
        f"- Render time (process wall, includes PNG encode): median {fmt_s(s['render_median_s'])} s, "
        f"p95 {fmt_s(s['render_p95_s'])} s, max {fmt_s(s['render_max_s'])} s. "
        f"Peak render RSS {s['peak_render_rss_mb']} MB.",
    ]
    if s["chrome_compared"]:
        lines.append(
            f"- Chrome comparison on {s['chrome_compared']} pages: median similarity "
            f"{s['chrome_similarity_median']:.2f} (0 to 1; see Method)."
        )
    lines += ["", "### Outcomes", "", "| Outcome | Sites |", "| --- | ---: |"]
    labels = {
        PASS: "pass", "blank": "rendered but blank", "render_error": "render error (non-zero exit)",
        "render_timeout": "render timeout (hang)", "render_crash": "render crash (signal, panic, memory cap)",
        "scripts_blocked": "script-driven site whose scripts were blocked by policy",
        "scripts_failed": "script-driven site whose scripts failed to load or threw",
        "unreachable": "not fetched (network, TLS, HTTP error, timeout)", "robots": "skipped (robots.txt)",
    }
    for key, label in labels.items():
        if s["verdicts"].get(key):
            lines.append(f"| {label} | {s['verdicts'][key]} |")

    lines += ["", "### By category", "", "| Category | Sites | Reachable | Passed | Pass rate of reachable |",
              "| --- | ---: | ---: | ---: | ---: |"]
    for category, c in s["by_category"].items():
        rate = pct(c["passed"] / c["reachable"]) if c["reachable"] else "n/a"
        lines.append(f"| {category} | {c['sites']} | {c['reachable']} | {c['passed']} | {rate} |")

    lines += ["", "## Per-site results", "",
              "Sim. is the Chrome similarity score (blank when `--chrome` was not used). "
              "Fetch and render times are whole-process wall seconds.", "",
              "| Site | Category | Fetch | Fetch s | KB | Render | Render s | JS errs | Blank | Sim. | Verdict |",
              "| --- | --- | --- | ---: | ---: | --- | ---: | ---: | --- | ---: | --- |"]
    for r in records:
        fetch, render = r["fetch"], r.get("render", {})
        fetch_cell = "ok" if fetch["status"] == "ok" else md_cell(
            f"{fetch['status']}" + (f" {fetch['http_status']}" if fetch.get("http_status") else ""), 24)
        render_cell = render.get("status", "")
        if render.get("error"):
            render_cell += f" ({md_cell(render['error'], 40)})"
        sim = r.get("chrome", {}).get("similarity", {}).get("score")
        blank = r.get("blank", {}).get("blank")
        lines.append(
            f"| {md_cell(short(r['url']), 50)} | {r['category']} | {fetch_cell} | {fmt_s(fetch.get('elapsed_s'))} | "
            f"{fetch.get('bytes', 0) // 1024 if fetch['status'] == 'ok' else ''} | {render_cell} | "
            f"{fmt_s(render.get('elapsed_s'))} | {render.get('js_error_count', '')} | "
            f"{'' if blank is None else ('yes' if blank else 'no')} | {'' if sim is None else f'{sim:.2f}'} | "
            f"{r['verdict']} |"
        )

    problems = [r for r in records if r["verdict"] in FAILURE_CLASSES]
    if problems:
        lines += ["", "## Gust failures (needs investigation)", ""]
        for r in problems:
            policy = r.get("policy", {})
            detail = (r.get("render", {}).get("error")
                      or ("blank screenshot" if r["verdict"] == "blank" else "")
                      or (policy.get("policy_errors") or policy.get("fetch_errors")
                          or policy.get("script_errors") or [""])[0])
            lines.append(f"- `{r['url']}`: {r['verdict']}" + (f" ({md_cell(detail, 120)})" if detail else ""))
    unreachable = [r for r in records if r["verdict"] == "unreachable"]
    if unreachable:
        lines += ["", "## Not fetched", ""]
        for r in unreachable:
            lines.append(f"- `{r['url']}`: {md_cell(r['fetch'].get('error', r['fetch']['status']), 120)}")
    robots = [r for r in records if r["verdict"] == "robots"]
    if robots:
        lines += ["", "## Skipped (robots.txt disallows the URL)", ""]
        lines += [f"- `{r['url']}`" for r in robots]
    erroring = sorted((r for r in records if r.get("render", {}).get("js_error_count")),
                      key=lambda r: -r["render"]["js_error_count"])
    if erroring:
        lines += ["", "## JavaScript errors surfaced (first per page, top 15 pages)", ""]
        for r in erroring[:15]:
            lines.append(f"- `{short(r['url'], 40)}` ({r['render']['js_error_count']}): "
                         f"{md_cell(r['render']['js_errors'][0], 140)}")

    lines += [
        "", "## Method and caveats", "",
        f"- Host: {meta['host']}. Viewport {meta['viewport']}, scale 1. Timeouts: fetch {meta['fetch_timeout_s']} s, "
        f"render {meta['render_timeout_s']} s.",
        "- `gust fetch <url>` gets the main document (HTTPS only, redirects followed by the native loader). "
        "`gust screenshot <file> <png>` then renders that single file: **sub-resources (external CSS, scripts, "
        "images, fonts) are not fetched in headless mode**, so heavily styled sites render without their stylesheets. "
        "Inline scripts do run, which is where the JS errors come from.",
        "- A site passes when the fetch succeeds, the render exits 0 within the timeout without a signal or panic, "
        "and the screenshot is not blank (fewer than "
        f"{BLANK_INK_FRACTION * 100:.2f}% of sampled pixels differ from the dominant colour).",
        "- Pass rate of reachable sites is the number to watch for regressions; the overall rate also moves with "
        "site availability and bot protection.",
        "- Chrome similarity (optional) compares 64x48 luminance grids of Gust's headless screenshot of the fetched "
        "HTML against Chrome's screenshot of the live URL (which does load sub-resources and run all scripts): "
        "score = mean of an average-hash match and the clipped normalised cross-correlation. As a rough guide, "
        "above 0.8 is visually close, 0.5 to 0.8 partially similar, below 0.5 divergent. It is a smoke signal, "
        "not a visual diff.",
        "- Fetch timing and success depend on the network and the site at the moment of the run; sites change "
        "constantly, so treat single-site flips as noise and look at aggregate movement.",
        f"- The native loader sets its own User-Agent, which this script cannot change. Robots.txt is fetched with "
        f"`{USER_AGENT}`; requests are spaced at least {meta['global_gap_s']} s apart globally and "
        f"{meta['host_gap_s']} s per host.",
        "",
    ]
    return "\n".join(lines)


def write_outputs(args, ctx_meta, records):
    summary = summarize(records)
    meta = {
        "generated_utc": datetime.now(timezone.utc).strftime("%Y-%m-%d %H:%M UTC"),
        "git_revision": git_revision(),
        "host": f"{platform.platform()} ({platform.machine()})",
        "viewport": f"{args.width}x{args.height}",
        "fetch_timeout_s": args.fetch_timeout,
        "render_timeout_s": args.render_timeout,
        "global_gap_s": args.delay,
        "host_gap_s": args.host_delay,
        **ctx_meta,
    }
    args.json.parent.mkdir(parents=True, exist_ok=True)
    args.json.write_text(json.dumps({"meta": meta, "summary": summary, "sites": records}, indent=2) + "\n",
                         encoding="utf-8")
    if args.report:
        args.report.parent.mkdir(parents=True, exist_ok=True)
        args.report.write_text(render_markdown(meta, summary, records), encoding="utf-8")
    return summary


# -------------------------------------------------------------------- main

class Context:
    pass


def parse_args():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--sites", type=Path, default=DEFAULT_SITES, help="URL list (default docs/compat-sites.txt)")
    p.add_argument("--gust", type=Path, help="Gust binary (default target/release/gust)")
    p.add_argument("--out", type=Path, default=DEFAULT_OUT, help="work directory (default target/compat)")
    p.add_argument("--json", type=Path, help="JSON report (default <out>/report.json)")
    p.add_argument("--report", type=Path, default=DEFAULT_REPORT, help="Markdown report (default docs/COMPAT-REPORT.md)")
    p.add_argument("--no-report", action="store_true", help="do not write the Markdown report")
    p.add_argument("--limit", type=int, help="check only the first N sites")
    p.add_argument("--only", help="check only URLs containing this substring")
    p.add_argument("--workers", type=int, default=3, help="concurrent sites (default 3)")
    p.add_argument("--delay", type=float, default=0.75, help="minimum seconds between any two requests (default 0.75)")
    p.add_argument("--host-delay", type=float, default=5.0, help="minimum seconds between requests to one host (default 5)")
    p.add_argument("--fetch-timeout", type=float, default=30.0)
    p.add_argument("--render-timeout", type=float, default=60.0)
    p.add_argument("--mem-limit-mb", type=int, default=2048, help="kill a render above this RSS (default 2048)")
    p.add_argument("--width", type=int, default=800)
    p.add_argument("--height", type=int, default=600)
    p.add_argument("--chrome", nargs="?", const="auto", metavar="PATH",
                   help="also screenshot the live URL in Chrome and score similarity")
    p.add_argument("--chrome-timeout", type=float, default=60.0)
    p.add_argument("--no-policy-check", action="store_true",
                   help="skip the `gust report` step (one extra request per site)")
    p.add_argument("--no-robots", action="store_true", help="do not consult robots.txt (not recommended)")
    p.add_argument("--fresh", action="store_true", help="discard saved results and start over")
    p.add_argument("--refetch", action="store_true", help="re-download pages even if a saved copy exists")
    p.add_argument("--retry-failed", action="store_true",
                   help="re-run sites whose saved result was unreachable, robots-skipped or a failure")
    p.add_argument("--report-only", action="store_true", help="rebuild reports from saved results, no network")
    p.add_argument("--min-pass-rate", type=float, help="exit 1 if the reachable pass rate (0-1) is lower")
    args = p.parse_args()
    if args.workers < 1 or args.delay < 0 or args.host_delay < 0:
        p.error("--workers must be positive; delays must be nonnegative")
    args.json = args.json or args.out / "report.json"
    if args.no_report:
        args.report = None
    return args


def main():
    args = parse_args()
    sites = read_sites(args.sites)
    if args.only:
        sites = [s for s in sites if args.only in s["url"]]
    if args.limit:
        sites = sites[:args.limit]
    if not sites:
        raise SystemExit("no sites selected")

    args.out.mkdir(parents=True, exist_ok=True)
    for sub in ("html", "png", "chrome"):
        (args.out / sub).mkdir(exist_ok=True)
    results_path = args.out / "results.jsonl"
    if args.fresh and results_path.exists():
        results_path.unlink()

    saved = {}
    if results_path.exists():
        for line in results_path.read_text(encoding="utf-8").splitlines():
            if line.strip():
                record = json.loads(line)
                saved[record["url"]] = record  # last record wins

    wanted = {s["url"] for s in sites}
    if args.report_only:
        records = [saved[s["url"]] for s in sites if s["url"] in saved]
        if not records:
            raise SystemExit("no saved results; run without --report-only first")
        gust_sha = next(iter(r["gust_sha256"] for r in records))
        summary = write_outputs(args, {"gust_sha256": gust_sha}, records)
        print_summary(summary, args)
        return 0

    gust = find_gust(args.gust)
    ctx = Context()
    ctx.args, ctx.out, ctx.gust = args, args.out, gust
    ctx.gust_sha = hashlib.sha256(gust.read_bytes()).hexdigest()
    ctx.env = {**os.environ, "GUST_TIMING": "1"}
    ctx.limiter = Limiter(args.delay, args.host_delay)
    ctx.robots = Robots(not args.no_robots, ctx.limiter)
    ctx.chrome_lock = threading.Lock()
    ctx.chrome = None
    if args.chrome:
        sys.path.insert(0, str(ROOT / "tools/bench"))
        from compare_chromium import find_chrome
        ctx.chrome = Path(args.chrome) if args.chrome != "auto" else find_chrome()
        if not ctx.chrome or not os.access(ctx.chrome, os.X_OK):
            raise SystemExit("Chrome not found; pass --chrome PATH")

    # Resume: skip sites already checked with this exact binary (and Chrome
    # setting), unless a retry was requested. Saved fetches are reused when the
    # binary changed so a re-render does not re-hit the site.
    ctx.previous = saved
    todo = []
    for site in sites:
        old = saved.get(site["url"])
        stale = (
            old is None
            or old["gust_sha256"] != ctx.gust_sha
            or (ctx.chrome and "chrome" not in old and old.get("render", {}).get("status") == "ok")
            or (args.retry_failed and old["verdict"] != PASS)
        )
        if stale:
            todo.append(site)
    print(f"{len(sites)} sites selected, {len(sites) - len(todo)} already checked with this binary, "
          f"{len(todo)} to run (workers={args.workers}, gap={args.delay}s, per-host gap={args.host_delay}s).",
          flush=True)

    lock = threading.Lock()
    finished = [0]

    def run(site):
        try:
            record = check_site(ctx, site)
        except Exception as error:  # keep the corpus going; record the harness failure
            record = {"url": site["url"], "host": site["host"], "category": site["category"],
                      "checked_utc": datetime.now(timezone.utc).isoformat(timespec="seconds"),
                      "gust_sha256": ctx.gust_sha,
                      "fetch": {"status": "error", "error": f"harness error: {error}"},
                      "verdict": "unreachable"}
        with lock:
            saved[site["url"]] = record
            with results_path.open("a", encoding="utf-8") as handle:
                handle.write(json.dumps(record) + "\n")
            finished[0] += 1
            render = record.get("render", {})
            print(f"[{finished[0]:3}/{len(todo)}] {record['verdict']:<14} {short(site['url'], 52):<52} "
                  f"fetch={record['fetch']['status']} render={render.get('status', '-')} "
                  f"{render.get('elapsed_s', '')}", flush=True)

    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        list(pool.map(run, todo))

    records = [saved[s["url"]] for s in sites if s["url"] in saved]
    summary = write_outputs(args, {"gust_sha256": ctx.gust_sha}, records)
    print_summary(summary, args)
    if args.min_pass_rate is not None and (summary["pass_rate_of_reachable"] or 0) < args.min_pass_rate:
        print(f"pass rate below --min-pass-rate {args.min_pass_rate}", file=sys.stderr)
        return 1
    return 0


def print_summary(s, args):
    print()
    print(f"Pass rate: {s['passed']}/{s['attempted']} = {pct(s['pass_rate_overall'])} overall, "
          f"{pct(s['pass_rate_of_reachable'])} of reachable sites")
    print(f"Fetched {s['fetched']}, rendered {s['rendered']}; outcomes: {s['verdicts']}")
    print(f"JSON: {args.json}" + (f"\nReport: {args.report}" if args.report else ""))


if __name__ == "__main__":
    sys.exit(main())
