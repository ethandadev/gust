#!/usr/bin/env python3
"""Measure Gust in fresh processes on fixed local HTML and optional trusted HTTPS."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import statistics
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from urllib.parse import urlsplit


ROOT = Path(__file__).resolve().parents[2]
FIXTURES = ("field-notes.html", "ridge-walk.html")
TIMING_PREFIX = "GUST_TIMING "


def positive_number(text):
    value = float(text)
    if not math.isfinite(value) or value <= 0:
        raise argparse.ArgumentTypeError("expected a finite positive number")
    return value


def parse_args():
    parser = argparse.ArgumentParser(
        description="Measure Gust's headless renderer and, optionally, its HTTPS fetch command.",
        epilog=(
            "Each sample starts a new Gust process. Warmups may prime operating system caches. "
            "Headless render timings do not measure AppKit presentation."
        ),
    )
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/gust")
    parser.add_argument("--samples", type=int, default=30, help="recorded runs per workload")
    parser.add_argument("--warmup", type=int, default=3, help="unrecorded runs per workload")
    parser.add_argument("--width", type=int, default=800, help="framebuffer width in pixels")
    parser.add_argument("--height", type=int, default=600, help="framebuffer height in pixels")
    parser.add_argument("--scale", type=positive_number, default=1.0, help="pixels per CSS pixel")
    parser.add_argument("--timeout", type=positive_number, default=15.0, help="per-process seconds")
    parser.add_argument("--output", type=Path, default=ROOT / "target/gust-benchmark.json")
    parser.add_argument("--https-url", help="optional, trusted HTTPS fixture URL you control")
    parser.add_argument("--https-fixture", type=Path, help="expected response bytes for --https-url")
    args = parser.parse_args()
    if args.samples < 1 or args.warmup < 0:
        parser.error("--samples must be positive and --warmup must be nonnegative")
    if args.width < 1 or args.height < 1:
        parser.error("--width and --height must be positive")
    if bool(args.https_url) != (args.https_fixture is not None):
        parser.error("--https-url and --https-fixture must be supplied together")
    if args.https_url:
        try:
            url = urlsplit(args.https_url)
            valid_port = url.port is None or url.port > 0
            valid_url = (
                url.scheme == "https"
                and url.hostname
                and url.username is None
                and url.password is None
                and not url.fragment
                and valid_port
            )
        except ValueError:
            valid_url = False
        if not valid_url:
            parser.error("--https-url must be an HTTPS URL without user credentials or a fragment")
    return args


def document_info(contents):
    return {"bytes": len(contents), "sha256": hashlib.sha256(contents).hexdigest()}


def verify_curl(url, expected, timeout):
    result = subprocess.run(
        [
            "/usr/bin/curl", "--disable", "--fail", "--silent", "--show-error", "--location",
            "--proto", "=https", "--proto-redir", "=https", "--compressed",
            "--max-time", str(timeout), "--", url,
        ],
        capture_output=True,
        check=False,
        timeout=timeout + 1,
    )
    if result.returncode:
        error = result.stderr.decode("utf-8", errors="replace").strip()
        raise ValueError(f"curl failed ({result.returncode}): {error}")
    if result.stdout != expected:
        raise ValueError("curl response bytes differ from --https-fixture")


def run_gust(command, timeout, environment):
    started = time.perf_counter_ns()
    result = subprocess.run(
        command, capture_output=True, check=False, env=environment, timeout=timeout
    )
    elapsed = time.perf_counter_ns() - started
    stderr = result.stderr.decode("utf-8", errors="replace")
    if result.returncode:
        raise ValueError(f"Gust exited with status {result.returncode}: {stderr.strip()}")

    timings = {}
    for line in stderr.splitlines():
        if not line.startswith(TIMING_PREFIX):
            continue
        stage_times = json.loads(line[len(TIMING_PREFIX):])
        if not isinstance(stage_times, dict) or not stage_times:
            raise ValueError("Gust timing must be a nonempty JSON object")
        for name, elapsed_ns in stage_times.items():
            if name == "process_wall_ns" or name in timings:
                raise ValueError(f"duplicate timing name: {name}")
            if not name.endswith("_ns") or type(elapsed_ns) is not int or elapsed_ns < 0:
                raise ValueError(f"invalid timing for {name}, expected integer nanoseconds")
        timings.update(stage_times)
    if not timings:
        raise ValueError("Gust emitted no GUST_TIMING record")
    timings["process_wall_ns"] = elapsed
    return result.stdout, timings


def summarize(samples):
    by_metric = {}
    for sample in samples:
        for metric, duration in sample.items():
            by_metric.setdefault(metric, []).append(duration)

    summary = {}
    for metric, values in sorted(by_metric.items()):
        values.sort()
        summary[metric] = {
            "sample_count": len(values),
            "median_ns": statistics.median(values),
            "p95_ns": values[math.ceil(len(values) * 0.95) - 1],
            "min_ns": values[0],
            "max_ns": values[-1],
        }
    return summary


def host_info():
    info = {
        "system": platform.system(),
        "os_release": platform.mac_ver()[0] or platform.release(),
        "architecture": platform.machine(),
    }
    if info["system"] == "Darwin":
        identity = subprocess.run(
            ["/usr/sbin/sysctl", "-n", "hw.model", "machdep.cpu.brand_string"],
            capture_output=True,
            check=False,
            text=True,
            timeout=5,
        )
        lines = identity.stdout.splitlines()
        if identity.returncode == 0 and len(lines) == 2:
            info["model"], info["processor"] = lines
    return info


def benchmark(args):
    binary = args.binary.resolve(strict=True)
    report = {
        "timestamp_utc": datetime.now(timezone.utc).isoformat(),
        "host": host_info(),
        "binary": {"path": str(binary), **document_info(binary.read_bytes())},
        "viewport": {
            "framebuffer_width_px": args.width,
            "framebuffer_height_px": args.height,
            "css_width_px": args.width / args.scale,
            "css_height_px": args.height / args.scale,
            "scale": args.scale,
        },
        "warmups_per_workload": args.warmup,
        "samples_per_workload": args.samples,
        "process_model": "new Gust subprocess per sample",
        "p95_method": "nearest rank",
        "workloads": {},
    }
    commands = {}
    for name in FIXTURES:
        path = ROOT / "fixtures" / name
        key = f"render/{name}"
        viewport = [str(args.width), str(args.height), str(args.scale)]
        commands[key] = ([str(binary), "measure", str(path), *viewport], None)
        report["workloads"][key] = {
            "fixture": name,
            **document_info(path.read_bytes()),
            "samples_ns": [],
        }

    if args.https_url:
        expected = args.https_fixture.read_bytes()
        verify_curl(args.https_url, expected, args.timeout)
        commands["fetch/https"] = ([str(binary), "fetch", args.https_url], expected)
        report["workloads"]["fetch/https"] = {
            "url": args.https_url,
            "fixture": str(args.https_fixture),
            **document_info(expected),
            "samples_ns": [],
        }

    environment = {**os.environ, "GUST_TIMING": "1"}
    for run in range(args.warmup + args.samples):
        # Alternate the traversal direction so a workload does not always run first.
        keys = commands if run % 2 == 0 else reversed(commands)
        for key in keys:
            command, expected = commands[key]
            try:
                output, timings = run_gust(command, args.timeout, environment)
                if expected is not None and output != expected:
                    raise ValueError("Gust response bytes differ from the fixture and curl")
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                if run < args.warmup:
                    label = f"warmup {run + 1}"
                else:
                    label = f"sample {run - args.warmup + 1}"
                raise ValueError(f"{key}, {label}: {error}") from error
            if run >= args.warmup:
                report["workloads"][key]["samples_ns"].append(timings)

    for workload in report["workloads"].values():
        workload["summary"] = summarize(workload["samples_ns"])
    return report


def main():
    args = parse_args()
    try:
        report = benchmark(args)
        args.output.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=args.output.parent) as temporary:
            pending = Path(temporary) / "report.json"
            pending.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
            pending.replace(args.output)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"Gust benchmark failed: {error}", file=sys.stderr)
        return 1

    print("Gust benchmark")
    for name, workload in report["workloads"].items():
        print(name)
        for metric, result in workload["summary"].items():
            median = result["median_ns"] / 1_000_000
            p95 = result["p95_ns"] / 1_000_000
            print(f"  {metric:<24} median {median:8.3f} ms   p95 {p95:8.3f} ms")
    print(f"Report saved to {args.output}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
