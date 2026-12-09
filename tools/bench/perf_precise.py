#!/usr/bin/env python3
"""Precise per-process wall time and exact peak RSS for Gust headless runs.

tools/bench/perf_gate.py samples `ps` every 10 ms, which under-counts a process
that lives for ~20 ms. Gust's headless screenshot runs in a single process, so
wait4() gives the kernel's exact ru_maxrss. This script reports that, plus the
cost of a no-op invocation (`--help`) so startup floor and render cost can be
separated.
"""

import argparse
import os
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.dont_write_bytecode = True
from compare_chromium import FIXTURES, HEIGHT, ROOT, WIDTH  # noqa: E402


def run(cmd):
    start = time.perf_counter()
    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    _, status, usage = os.wait4(proc.pid, 0)
    wall = time.perf_counter() - start
    if status:
        raise RuntimeError(f"{cmd[0]} failed with status {status}")
    return wall * 1000, usage.ru_maxrss / (1024 * 1024)  # macOS reports bytes


def summarize(label, samples):
    walls = sorted(s[0] for s in samples)
    rss = sorted(s[1] for s in samples)
    p95 = walls[max(0, int(len(walls) * 0.95) - 1)]
    print(f"{label:28} wall median {statistics.median(walls):7.2f} ms  p95 {p95:7.2f} ms"
          f"   maxrss median {statistics.median(rss):6.2f} MiB")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--gust", type=Path, default=ROOT / "target/release/gust")
    p.add_argument("--samples", type=int, default=60)
    p.add_argument("--warmup", type=int, default=5)
    args = p.parse_args()
    with tempfile.TemporaryDirectory(prefix="gust-precise-") as tmp:
        png = Path(tmp) / "out.png"
        cases = {"startup floor (--help)": [str(args.gust), "--help"]}
        for name, fixture in FIXTURES.items():
            cases[f"screenshot {name}"] = [str(args.gust), "screenshot", str(fixture["file"]), str(png),
                                           str(WIDTH), str(HEIGHT), "1"]
            cases[f"measure {name}"] = [str(args.gust), "measure", str(fixture["file"]), str(WIDTH), str(HEIGHT), "1"]
        for label, cmd in cases.items():
            samples = []
            for i in range(args.warmup + args.samples):
                s = run(cmd)
                if i >= args.warmup:
                    samples.append(s)
            summarize(label, samples)


if __name__ == "__main__":
    main()
