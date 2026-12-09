#!/usr/bin/env python3
"""Measure the windowed Gust app: launch-to-first-paint and steady-state memory.

Launches the packaged app (build it first with ./tools/package/package.sh) with
GUST_TIMING=1, waits for the first drawn or presented frame, lets the process
settle, then reads memory for the whole process set:

* the app process and its descendants,
* the sandboxed renderer XPC service (launchd starts it, so it is NOT a child
  of the app; it is found by its executable path inside the app bundle), and
* with --chrome, a headed Chrome-for-Testing run on the same URL for scale.

Two memory figures are reported per process set. "rss" is what `ps` shows and
is what tools/bench/perf_gate.py uses; it counts every resident page of shared
system frameworks, so it overstates a process that merely links AppKit.
"footprint" is the kernel's physical footprint (the number Activity Monitor
calls Memory): dirty, compressed and graphics memory owned by the process.
It is the better figure for comparing browsers. "peak footprint" is the
kernel's lifetime high-water mark, read from `vmmap -summary` just before
the process is stopped.

The default page is https://example.com/ because the window path only loads
HTTPS URLs; use --url for a different page. Launch-to-first-paint includes
the network fetch, so the report also shows it with fetch_ns subtracted.
"""

import argparse
import json
import os
from pathlib import Path
import re
import statistics
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
SAMPLE_INTERVAL = 0.02
PAINT_KEYS = ("launch_to_draw_ns", "launch_to_present_ns")


def process_table():
    out = subprocess.run(["ps", "-axo", "pid=,ppid=,rss=,command="], capture_output=True, text=True).stdout
    table = {}
    for line in out.splitlines():
        parts = line.split(None, 3)
        if len(parts) == 4 and all(p.isdigit() for p in parts[:3]):
            table[int(parts[0])] = (int(parts[1]), int(parts[2]), parts[3])
    return table


def process_set(root_pid, bundle=None):
    """The root, its descendants, and (optionally) any process running from `bundle`."""
    table = process_table()
    members = {root_pid} if root_pid in table else set()
    changed = True
    while changed:
        changed = False
        for pid, (ppid, _, command) in table.items():
            if pid in members:
                continue
            if ppid in members or (bundle and command.startswith(bundle + "/")):
                members.add(pid)
                changed = True
    return {pid: table[pid] for pid in members}


def footprint_mib(pid):
    """Physical footprint in MiB, or None when the process is gone."""
    with tempfile.NamedTemporaryFile(suffix=".json") as out:
        result = subprocess.run(["footprint", "-p", str(pid), "-j", out.name],
                                capture_output=True, text=True)
        try:
            data = json.loads(Path(out.name).read_text())
            return data["processes"][0]["footprint"] / (1024 * 1024)
        except (ValueError, KeyError, IndexError, OSError):
            return None if result.returncode else 0.0


PEAK = re.compile(r"Physical footprint \(peak\):\s+([\d.]+)([KMG])")


def peak_footprint_mib(pid):
    result = subprocess.run(["vmmap", "-summary", str(pid)], capture_output=True, text=True)
    match = PEAK.search(result.stdout)
    if not match:
        return None
    return float(match.group(1)) * {"K": 1 / 1024, "M": 1, "G": 1024}[match.group(2)]


def read_timings(log_path):
    events = {}
    for line in Path(log_path).read_text(errors="replace").splitlines():
        if line.startswith("GUST_TIMING ") and line.endswith("}"):
            try:
                fields = json.loads(line.removeprefix("GUST_TIMING "))
            except ValueError:
                continue
            for key, value in fields.items():
                events.setdefault(key, value)
    return events


def stop(process, bundle):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
    # The XPC renderer should exit with its client; make sure nothing is left behind.
    deadline = time.monotonic() + 3
    while time.monotonic() < deadline and bundle and process_set(0, bundle):
        time.sleep(0.1)
    for pid in process_set(0, bundle):
        try:
            os.kill(pid, 9)
        except ProcessLookupError:
            pass


def sample_gust(binary, bundle, url, settle, timeout):
    env = dict(os.environ, GUST_TIMING="1")
    env.pop("GUST_SNAPSHOT_PATH", None)
    env.pop("GUST_RENDERER", None)
    with tempfile.NamedTemporaryFile(suffix=".log") as log:
        process = subprocess.Popen([str(binary), "browse", url], env=env,
                                   stdout=subprocess.DEVNULL, stderr=log)
        started = time.monotonic()
        peak_rss = 0
        try:
            paint = None
            while time.monotonic() - started < timeout:
                if process.poll() is not None:
                    raise RuntimeError(f"Gust exited with status {process.returncode} before painting")
                peak_rss = max(peak_rss, sum(v[1] for v in process_set(process.pid, bundle).values()))
                events = read_timings(log.name)
                paint = next((k for k in PAINT_KEYS if k in events), None)
                if paint:
                    break
                time.sleep(SAMPLE_INTERVAL)
            if not paint:
                raise RuntimeError("timed out waiting for the first paint (is the network reachable?)")
            events = read_timings(log.name)
            first_paint_s = time.monotonic() - started
            settle_end = time.monotonic() + settle
            while time.monotonic() < settle_end:
                peak_rss = max(peak_rss, sum(v[1] for v in process_set(process.pid, bundle).values()))
                time.sleep(SAMPLE_INTERVAL)
            members = process_set(process.pid, bundle)
            steady_rss = sum(v[1] for v in members.values()) / 1024
            footprints, peaks = {}, {}
            for pid, (_, _, command) in members.items():
                value = footprint_mib(pid)
                if value is not None:
                    footprints[pid] = (Path(command.split(" browse")[0]).name or command, value)
                peak = peak_footprint_mib(pid)
                if peak is not None:
                    peaks[pid] = peak
            return {
                "launch_to_first_paint_ms": events[paint] / 1e6,
                "first_paint_signal": paint,
                "fetch_ms": events.get("fetch_ns", 0) / 1e6,
                "render_ms": events.get("render_ns", 0) / 1e6,
                "renderer_roundtrip_ms": events.get("renderer_roundtrip_ns", 0) / 1e6,
                "wall_to_first_paint_ms": first_paint_s * 1000,
                "processes": len(members),
                "steady_rss_mib": steady_rss,
                "peak_sampled_rss_mib": peak_rss / 1024,
                "steady_footprint_mib": sum(v for _, v in footprints.values()),
                "peak_footprint_mib": sum(peaks.values()),
                "per_process_footprint_mib": {f"{name}[{pid}]": round(v, 1) for pid, (name, v) in footprints.items()},
            }
        finally:
            stop(process, bundle)


def sample_chrome(chrome, url, settle, timeout):
    with tempfile.TemporaryDirectory(prefix="gust-perf-chrome-") as profile:
        process = subprocess.Popen(
            [str(chrome), "--no-first-run", "--no-default-browser-check", "--disable-background-networking",
             "--disable-component-update", "--disable-sync", "--use-mock-keychain",
             "--window-size=800,600", f"--user-data-dir={profile}", url],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            time.sleep(settle + 2)
            members = process_set(process.pid)
            return {
                "processes": len(members),
                "steady_rss_mib": sum(v[1] for v in members.values()) / 1024,
                "steady_footprint_mib": sum(footprint_mib(pid) or 0 for pid in members),
                "peak_footprint_mib": sum(peak_footprint_mib(pid) or 0 for pid in members),
            }
        finally:
            process.terminate()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
            for pid in process_set(process.pid):
                try:
                    os.kill(pid, 9)
                except ProcessLookupError:
                    pass


def median(rows, key):
    return statistics.median(row[key] for row in rows)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--app", type=Path, default=ROOT / "target/release/Gust.app")
    p.add_argument("--url", default="https://example.com/")
    p.add_argument("--samples", type=int, default=5)
    p.add_argument("--settle", type=float, default=3.0, help="seconds to wait after first paint before reading memory")
    p.add_argument("--timeout", type=float, default=30.0)
    p.add_argument("--package", action="store_true", help="run tools/package/package.sh first")
    p.add_argument("--chrome", nargs="?", const="auto", default=None,
                   help="also measure a headed Chrome for Testing (optionally give its path)")
    p.add_argument("--output", type=Path, default=ROOT / "target/perf-window.json")
    args = p.parse_args()

    if args.package:
        subprocess.run([str(ROOT / "tools/package/package.sh")], check=True)
    app = args.app.resolve()
    binary = app / "Contents/MacOS/Gust"
    if not binary.is_file():
        p.error(f"{binary} not found; run ./tools/package/package.sh first (or pass --package)")
    bundle = str(app)

    rows = []
    for i in range(args.samples):
        row = sample_gust(binary, bundle, args.url, args.settle, args.timeout)
        rows.append(row)
        print(f"sample {i + 1}: first paint {row['launch_to_first_paint_ms']:7.1f} ms "
              f"(fetch {row['fetch_ms']:6.1f} ms), {row['processes']} processes, "
              f"rss {row['steady_rss_mib']:6.1f} MiB, footprint {row['steady_footprint_mib']:6.1f} MiB "
              f"(peak {row['peak_footprint_mib']:6.1f})  {row['per_process_footprint_mib']}", flush=True)

    summary = {
        "url": args.url,
        "samples": args.samples,
        "launch_to_first_paint_ms": median(rows, "launch_to_first_paint_ms"),
        "first_paint_minus_fetch_ms": statistics.median(
            r["launch_to_first_paint_ms"] - r["fetch_ms"] for r in rows),
        "fetch_ms": median(rows, "fetch_ms"),
        "steady_rss_mib": median(rows, "steady_rss_mib"),
        "steady_footprint_mib": median(rows, "steady_footprint_mib"),
        "peak_footprint_mib": median(rows, "peak_footprint_mib"),
        "processes": median(rows, "processes"),
    }
    print(f"\nGust window, median of {args.samples} (first paint = {rows[0]['first_paint_signal']}):")
    print(f"  launch to first paint        {summary['launch_to_first_paint_ms']:8.1f} ms "
          f"(minus network fetch: {summary['first_paint_minus_fetch_ms']:.1f} ms)")
    print(f"  process-tree RSS, steady     {summary['steady_rss_mib']:8.1f} MiB")
    print(f"  process-tree footprint       {summary['steady_footprint_mib']:8.1f} MiB "
          f"(peak {summary['peak_footprint_mib']:.1f} MiB)")

    report = {"gust": summary, "samples": rows}
    if args.chrome:
        if args.chrome == "auto":
            sys.path.insert(0, str(ROOT / "tools/bench"))
            from compare_chromium import find_chrome  # noqa: E402
            chrome = find_chrome()
        else:
            chrome = Path(args.chrome)
        if chrome is None:
            p.error("Chrome not found; pass --chrome PATH")
        chrome_rows = [sample_chrome(chrome, args.url, args.settle, args.timeout) for _ in range(max(1, args.samples // 2))]
        chrome_summary = {k: median(chrome_rows, k) for k in ("processes", "steady_rss_mib", "steady_footprint_mib", "peak_footprint_mib")}
        report["chrome"] = chrome_summary
        print(f"\nChrome (headed), median of {len(chrome_rows)}: {chrome_summary['processes']:.0f} processes, "
              f"RSS {chrome_summary['steady_rss_mib']:.1f} MiB, footprint {chrome_summary['steady_footprint_mib']:.1f} MiB "
              f"(peak {chrome_summary['peak_footprint_mib']:.1f})")
        for metric in ("steady_rss_mib", "steady_footprint_mib", "peak_footprint_mib"):
            print(f"  gust/chrome {metric:22} {summary[metric] / chrome_summary[metric]:.2f}")

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(f"Report saved to {args.output}")


if __name__ == "__main__":
    main()
