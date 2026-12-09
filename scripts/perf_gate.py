#!/usr/bin/env python3
"""Gate Gust against Chromium on time and memory for a local fixture.

Targets (see docs/PERFORMANCE.md): Gust's median wall time and median peak
resident memory, summed over the whole process tree, must each be at most
TARGET_RATIO (0.75, i.e. 25% better) of headless Chromium's on the same
fixture. Exits nonzero when a target is missed.
"""

import argparse
import json
import os
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.dont_write_bytecode = True
from compare_chromium import (  # noqa: E402
    CHROME_FLAGS, FIXTURES, HEIGHT, ROOT, WIDTH, find_chrome,
)

TARGET_RATIO = 0.75
SAMPLE_INTERVAL = 0.01


def process_table():
    out = subprocess.run(["ps", "-axo", "pid=,ppid=,rss="], capture_output=True, text=True).stdout
    table = {}
    for line in out.splitlines():
        parts = line.split()
        if len(parts) == 3 and all(p.isdigit() for p in parts):
            table[int(parts[0])] = (int(parts[1]), int(parts[2]))
    return table


def tree_rss_kib(root_pid):
    table = process_table()
    members, changed = {root_pid}, True
    while changed:
        changed = False
        for pid, (ppid, _) in table.items():
            if ppid in members and pid not in members:
                members.add(pid)
                changed = True
    return sum(table[p][1] for p in members if p in table)


def measure(command, timeout):
    """Return (wall_seconds, peak_tree_rss_mib). Peak is sampled every 10 ms,
    so very short-lived children may be under-counted; the same method is used
    for both browsers."""
    start = time.perf_counter()
    proc = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    peak = 0
    while proc.poll() is None:
        if time.perf_counter() - start > timeout:
            proc.kill()
            raise TimeoutError(f"timed out: {command[0]}")
        peak = max(peak, tree_rss_kib(proc.pid))
        time.sleep(SAMPLE_INTERVAL)
    wall = time.perf_counter() - start
    if proc.returncode:
        raise RuntimeError(f"{command[0]} exited with {proc.returncode}")
    return wall, peak / 1024


def parse_args():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--gust", type=Path, default=ROOT / "target/release/gust")
    p.add_argument("--chrome", type=Path, default=None)
    p.add_argument("--fixture", choices=FIXTURES, default="static")
    p.add_argument("--samples", type=int, default=15)
    p.add_argument("--warmup", type=int, default=2)
    p.add_argument("--timeout", type=float, default=30.0)
    p.add_argument("--ratio", type=float, default=TARGET_RATIO)
    p.add_argument("--output", type=Path, default=ROOT / "target/perf-gate.json")
    args = p.parse_args()
    args.chrome = args.chrome or find_chrome()
    if args.chrome is None:
        p.error("Chrome not found; pass --chrome")
    return args


def main():
    args = parse_args()
    html = FIXTURES[args.fixture]["file"]
    results = {"gust": [], "chrome": []}
    with tempfile.TemporaryDirectory(prefix="gust-perf-") as tmp:
        tmp = Path(tmp)
        for i in range(args.warmup + args.samples):
            for name in (("gust", "chrome") if i % 2 == 0 else ("chrome", "gust")):
                png = tmp / f"{name}-{i}.png"
                if name == "gust":
                    cmd = [str(args.gust), "screenshot", str(html), str(png), str(WIDTH), str(HEIGHT), "1"]
                else:
                    cmd = [str(args.chrome), *CHROME_FLAGS, f"--user-data-dir={tmp / f'p{i}'}",
                           f"--screenshot={png}", html.as_uri()]
                wall, rss = measure(cmd, args.timeout)
                if not png.exists() or png.stat().st_size == 0:
                    raise RuntimeError(f"{name} produced no screenshot")
                if i >= args.warmup:
                    results[name].append((wall, rss))
    report, failed = {"fixture": args.fixture, "ratio_target": args.ratio}, False
    for metric, idx, unit in (("time", 0, "s"), ("peak_rss", 1, "MiB")):
        g = statistics.median(s[idx] for s in results["gust"])
        c = statistics.median(s[idx] for s in results["chrome"])
        ratio = g / c
        ok = ratio <= args.ratio
        failed |= not ok
        report[metric] = {"gust": g, "chrome": c, "ratio": ratio, "unit": unit, "pass": ok}
        print(f"{metric:9} gust {g:9.3f} {unit}  chrome {c:9.3f} {unit}  "
              f"ratio {ratio:.2f} (need <= {args.ratio:.2f})  {'PASS' if ok else 'FAIL'}")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
