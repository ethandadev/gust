#!/usr/bin/env python3
"""Single-stream versus segmented download throughput of Gust's downloads manager.

It runs the real native manager (platform/macos/net/downloads.m) against the loopback HTTPS fixture
(tests/support/download_fixture.py) through an ignored cargo test, once for every
combination of per-connection throttle and connection limit, and prints a table:

    python3 tools/bench/bench_download.py                # 16 MiB, three throttles, 1/2/4/8 connections
    python3 tools/bench/bench_download.py --quick        # 8 MiB, one throttle, 1 and 4 connections
    python3 tools/bench/bench_download.py --size-mib 64 --rates 0,1000000 --runs 3

"Connections" is the limit given to the manager; 1 is the old single-stream behavior. A
throttle of 0 means unthrottled loopback. What the numbers say, and what they do not:

* A throttle is per connection, like a server or CDN that limits each stream. There, N
  connections should come close to N times the single-stream rate. That is the case
  segmented downloading is for.
* Unthrottled loopback has no per-connection limit: one connection already fills the pipe,
  so more of them cannot help and cost a little. The fixture is Python and shares one
  interpreter between connections, so unthrottled numbers mostly measure the fixture.
* Nothing here covers real networks, HTTP/2 or CDNs. See docs/DOWNLOADS.md.

The raw samples and the summary are saved in target/gust-download-bench.json.
"""

import argparse
import json
import os
import re
import statistics
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LINE = re.compile(
    r"BENCH rate=(\d+) connections=(\d+) run=(\d+) bytes=(\d+) seconds=([0-9.]+)"
)


def run_bench(args):
    environment = dict(os.environ)
    environment.update(
        GUST_BENCH_BYTES=str(int(args.size_mib * 1024 * 1024)),
        GUST_BENCH_RATES=args.rates,
        GUST_BENCH_CONNECTIONS=args.connections,
        GUST_BENCH_RUNS=str(args.runs),
    )
    command = [
        "cargo", "test", "--locked", "-p", "gust-net", "bench_single_versus_segmented_throughput",
        "--", "--ignored", "--nocapture", "--test-threads=1",
    ]
    if args.release:
        # A release build compiles the loopback test hooks out, and the fixture needs them.
        command[2:2] = ["--release", "--features", "test-hooks"]
    print("running:", " ".join(command), flush=True)
    process = subprocess.run(
        command, cwd=ROOT, env=environment, capture_output=True, text=True
    )
    samples = [
        {
            "rate": int(m.group(1)),
            "connections": int(m.group(2)),
            "run": int(m.group(3)),
            "bytes": int(m.group(4)),
            "seconds": float(m.group(5)),
        }
        for m in map(LINE.search, process.stdout.splitlines())
        if m
    ]
    if process.returncode != 0 or not samples:
        sys.stderr.write(process.stdout[-3000:])
        sys.stderr.write(process.stderr[-3000:])
        sys.exit("the benchmark did not run")
    return samples


def describe_rate(rate):
    return "unthrottled" if rate == 0 else f"{rate / 1e6:g} MB/s per connection"


def summarize(samples):
    summary = []
    for rate in sorted({s["rate"] for s in samples}):
        rows = []
        baseline = None
        for connections in sorted({s["connections"] for s in samples if s["rate"] == rate}):
            runs = [
                s for s in samples if s["rate"] == rate and s["connections"] == connections
            ]
            seconds = statistics.median(s["seconds"] for s in runs)
            throughput = runs[0]["bytes"] / seconds / 1e6
            if baseline is None:
                baseline = throughput
            rows.append(
                {
                    "connections": connections,
                    "median_seconds": seconds,
                    "megabytes_per_second": throughput,
                    "speedup": throughput / baseline,
                    "runs": len(runs),
                }
            )
        summary.append({"rate": rate, "rows": rows})
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--size-mib", type=float, default=16, help="file size (default 16)")
    parser.add_argument(
        "--rates",
        default="0,8000000,2000000",
        help="comma separated per-connection throttles in bytes/s, 0 = none",
    )
    parser.add_argument("--connections", default="1,2,4,8", help="connection limits to try")
    parser.add_argument("--runs", type=int, default=1, help="repeat each case (median is shown)")
    parser.add_argument("--quick", action="store_true", help="small and fast")
    parser.add_argument("--release", action="store_true", help="cargo --release")
    args = parser.parse_args()
    if args.quick:
        args.size_mib, args.rates, args.connections = 8, "2000000", "1,4"

    samples = run_bench(args)
    summary = summarize(samples)
    size = samples[0]["bytes"]
    print(f"\nfile: {size / 1024 / 1024:g} MiB over loopback HTTPS, native downloads manager\n")
    for block in summary:
        print(f"{describe_rate(block['rate'])}")
        print(f"  {'connections':>11}  {'seconds':>8}  {'MB/s':>8}  {'vs 1':>6}")
        for row in block["rows"]:
            print(
                f"  {row['connections']:>11}  {row['median_seconds']:>8.2f}  "
                f"{row['megabytes_per_second']:>8.2f}  {row['speedup']:>5.2f}x"
            )
        print()
    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    (target / "gust-download-bench.json").write_text(
        json.dumps({"bytes": size, "samples": samples, "summary": summary}, indent=2) + "\n"
    )
    print("saved target/gust-download-bench.json")


if __name__ == "__main__":
    main()
