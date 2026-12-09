#!/usr/bin/env python3
"""Measure navigation-to-first-paint in the packaged Gust window.

Each sample launches a fresh Gust process on one URL, waits for the first
GUST_TIMING navigation_to_draw_ns / navigation_to_present_ns line, then quits
the process. Several app bundles can be compared. Samples are interleaved
(A, B, A, B, ...) so that network drift hits all bundles equally.

    python3 tools/bench/perf_load.py --app A=/path/A/Gust.app --app B=target/release/Gust.app \
        --samples 10 https://example.com/ https://news.ycombinator.com/

Real HTTPS sites are noisy; compare medians over many interleaved samples.
"""

import argparse
import json
import os
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PAINT_KEYS = ("navigation_to_present_ns", "navigation_to_draw_ns")


def sample(app, url, timeout):
    binary = Path(app) / "Contents/MacOS/Gust"
    env = dict(os.environ, GUST_TIMING="1")
    process = subprocess.Popen(
        [str(binary), "browse", url],
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        text=True,
    )
    result = {}
    deadline = time.monotonic() + timeout
    timer = threading.Timer(timeout, process.kill)
    timer.start()
    try:
        for line in process.stderr:
            if not line.startswith("GUST_TIMING "):
                continue
            try:
                fields = json.loads(line[len("GUST_TIMING "):])
            except ValueError:
                continue
            result.update(fields)
            if any(key in result for key in PAINT_KEYS):
                break
            if time.monotonic() > deadline:
                break
    finally:
        timer.cancel()
        process.kill()
        process.wait()
    paint = next((result[key] for key in PAINT_KEYS if key in result), None)
    if paint is None:
        return None
    result["paint_ns"] = paint
    result["launch_ns"] = result.get("launch_to_present_ns", result.get("launch_to_draw_ns", paint))
    return result


def ms(value):
    return value / 1e6


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("urls", nargs="+")
    parser.add_argument("--app", action="append", required=True, help="LABEL=path/to/Gust.app")
    parser.add_argument("--samples", type=int, default=8)
    parser.add_argument("--warmup", type=int, default=1)
    parser.add_argument("--timeout", type=float, default=20.0)
    parser.add_argument("--output", type=Path, help="write all samples as JSON")
    args = parser.parse_args()

    apps = []
    for spec in args.app:
        label, _, path = spec.partition("=")
        if not path:
            parser.error("--app takes LABEL=PATH")
        apps.append((label, path))

    everything = {}
    for url in args.urls:
        for label, path in apps:
            for _ in range(args.warmup):
                sample(path, url, args.timeout)
        samples = {label: [] for label, _ in apps}
        for _ in range(args.samples):
            for label, path in apps:
                result = sample(path, url, args.timeout)
                if result is not None:
                    samples[label].append(result)
        everything[url] = samples
        print(url)
        for label, _ in apps:
            paints = [ms(item["paint_ns"]) for item in samples[label]]
            launches = [ms(item["launch_ns"]) for item in samples[label]]
            if not paints:
                print(f"  {label:10} no samples")
                continue
            fetch = [ms(item.get("fetch_ns", 0)) for item in samples[label]]
            scripts = [ms(item.get("resource_fetch_ns", item.get("script_fetch_ns", 0))) for item in samples[label]]
            print(
                f"  {label:10} n={len(paints):2} nav->paint {statistics.median(paints):7.1f} ms"
                f"  launch->paint {statistics.median(launches):7.1f} (min {min(launches):7.1f} max {max(launches):7.1f})"
                f"  | fetch {statistics.median(fetch):6.1f}  scripts {statistics.median(scripts):6.1f}"
            )
    if args.output:
        args.output.write_text(json.dumps(everything, indent=1))


if __name__ == "__main__":
    sys.exit(main())
