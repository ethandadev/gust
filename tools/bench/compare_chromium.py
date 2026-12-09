#!/usr/bin/env python3
"""Compare the time to produce a validated PNG from a local document."""

import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
from benchmark import ROOT, document_info, host_info, positive_number, run_gust, summarize


WIDTH, HEIGHT = 800, 600

FIXTURES = {
    "static": {
        "file": ROOT / "fixtures/static-snapshot.html",
        "colors": (
            ((4, 4), (23, 61, 66)),
            ((600, 40), (23, 61, 66)),
            ((4, 86), (243, 245, 239)),
            ((715, 120), (220, 231, 214)),
            ((4, 350), (243, 245, 239)),
        ),
        "text_regions": (
            (24, 16, 390, 60, True),
            (48, 106, 350, 145, False),
            (48, 145, 430, 173, False),
        ),
    },
    "scripted": {
        "file": ROOT / "fixtures/scripted-snapshot.html",
        "colors": (
            ((4, 4), (23, 61, 66)),
            ((720, 110), (209, 231, 215)),  # Ready state requires the computed total and all cards.
            ((30, 180), (220, 231, 214)),
            ((262, 180), (238, 225, 186)),
            ((494, 180), (220, 231, 214)),
            ((242, 180), (243, 245, 239)),  # Both spaces between the flex items.
            ((474, 180), (243, 245, 239)),
            ((40, 220), (243, 245, 239)),
        ),
        "text_regions": (
            (24, 16, 400, 60, True),
            (40, 106, 260, 137, False),
            (40, 170, 210, 203, False),
            (272, 170, 448, 203, False),
            (504, 170, 680, 203, False),
        ),
    },
}

CHROME_FLAGS = (
    "--headless",
    "--disable-gpu",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-sync",
    "--no-proxy-server",
    "--use-mock-keychain",
    "--force-color-profile=srgb",
    "--force-device-scale-factor=1",
    f"--window-size={WIDTH},{HEIGHT}",
)


def find_chrome():
    downloads = Path.home() / "Library/Caches/ms-playwright"
    revisions = [p for p in downloads.glob("chromium-*") if p.name.split("-")[-1].isdigit()]
    for revision in sorted(revisions, key=lambda p: int(p.name.split("-")[-1]), reverse=True):
        candidates = sorted(revision.glob(
            "chrome-mac-*/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"
        ))
        for candidate in candidates:
            if os.access(candidate, os.X_OK):
                return candidate
    installed = Path("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
    if os.access(installed, os.X_OK):
        return installed
    return None


def parse_args():
    parser = argparse.ArgumentParser(
        description="Compare fresh Gust and Chrome processes producing a PNG of a local fixture.",
        epilog="This measures headless snapshots, including process startup and PNG encoding.",
    )
    parser.add_argument("--gust", type=Path, default=ROOT / "target/release/gust")
    parser.add_argument("--chrome", type=Path, help="path to the Chrome executable")
    parser.add_argument("--samples", type=int, default=20, help="recorded runs per browser")
    parser.add_argument("--warmup", type=int, default=3, help="unrecorded runs per browser")
    parser.add_argument("--timeout", type=positive_number, default=20.0, help="per-process seconds")
    parser.add_argument("--fixture", choices=FIXTURES, default="static", help="local workload")
    parser.add_argument("--output", type=Path, help="report and sample screenshots directory")
    args = parser.parse_args()
    if args.samples < 1 or args.warmup < 0:
        parser.error("--samples must be positive and --warmup must be nonnegative")
    if args.output is None:
        name = "chromium-compare" if args.fixture == "static" else f"chromium-compare-{args.fixture}"
        args.output = ROOT / "target" / name
    args.chrome = args.chrome or find_chrome()
    if args.chrome is None:
        parser.error("Google Chrome was not found. Pass --chrome with the executable path.")
    return args


def validate_snapshot(png, fixture, timeout):
    if not png.is_file():
        raise ValueError("browser did not produce a PNG")
    bitmap = png.with_suffix(".bmp")
    subprocess.run(
        ["/usr/bin/sips", "-s", "format", "bmp", str(png), "--out", str(bitmap)],
        check=True,
        capture_output=True,
        timeout=timeout,
    )
    data = bitmap.read_bytes()
    if len(data) < 54 or data[:2] != b"BM":
        raise ValueError("could not decode screenshot pixels")
    offset, = struct.unpack_from("<I", data, 10)
    width, height, planes, depth, compression = struct.unpack_from("<iiHHI", data, 18)
    if (width, abs(height)) != (WIDTH, HEIGHT) or planes != 1:
        raise ValueError(f"unexpected screenshot size or plane count: {width}×{abs(height)}")
    if (depth, compression) == (32, 3):
        masks = struct.unpack_from("<III", data, 54)
        if masks != (0xFF0000, 0xFF00, 0xFF):
            raise ValueError("unexpected color channel masks in decoded screenshot")
    elif depth not in (24, 32) or compression != 0:
        raise ValueError("unexpected pixel format in decoded screenshot")
    stride = (width * depth + 31) // 32 * 4
    if offset + stride * abs(height) > len(data):
        raise ValueError("decoded screenshot is incomplete")

    def pixel(x, y):
        row = y if height < 0 else height - 1 - y
        index = offset + row * stride + x * (depth // 8)
        blue, green, red = data[index:index + 3]
        return red, green, blue

    for point, expected in fixture["colors"]:
        actual = pixel(*point)
        if any(abs(a - b) > 3 for a, b in zip(actual, expected)):
            raise ValueError(f"incorrect color at {point}: {actual}, expected {expected}")

    ink_counts = []
    for left, top, right, bottom, light in fixture["text_regions"]:
        count = 0
        for y in range(top, bottom):
            for x in range(left, right):
                red, green, blue = pixel(x, y)
                if light and min(red, green, blue) > 240:
                    count += 1
                elif not light and max(red, green, blue) < 100:
                    count += 1
        if count < 200:
            raise ValueError(f"missing visible text in screenshot region {(left, top, right, bottom)}")
        ink_counts.append(count)

    return {**document_info(png.read_bytes()), "text_ink_counts": ink_counts}


def chrome_run(executable, directory, png, html, timeout):
    command = [
        str(executable), *CHROME_FLAGS, f"--user-data-dir={directory / 'chrome-profile'}",
        f"--screenshot={png}", html.as_uri(),
    ]
    start = time.perf_counter_ns()
    result = subprocess.run(command, capture_output=True, check=False, timeout=timeout)
    elapsed = time.perf_counter_ns() - start
    if result.returncode:
        error = result.stderr.decode("utf-8", errors="replace").strip()
        raise ValueError(f"Chrome exited with status {result.returncode}: {error}")
    return {"process_wall_ns": elapsed}


def run_comparison(args):
    fixture = FIXTURES[args.fixture]
    html = fixture["file"]
    gust = args.gust.resolve(strict=True)
    chrome = args.chrome.resolve(strict=True)
    version = subprocess.run(
        [str(chrome), "--version"], text=True, capture_output=True, check=True, timeout=args.timeout
    ).stdout.strip()
    if not version:
        raise ValueError("Chrome did not report a version")
    report = {
        "timestamp_utc": datetime.now(timezone.utc).isoformat(),
        "host": host_info(),
        "fixture": {
            "mode": args.fixture,
            "file": str(html.relative_to(ROOT)),
            **document_info(html.read_bytes()),
        },
        "viewport_css_px": {"width": WIDTH, "height": HEIGHT, "scale": 1},
        "scope": "fresh CLI process start through exit after validated PNG output",
        "validation": (
            f"pixel dimensions, {len(fixture['colors'])} color probes, "
            f"and {len(fixture['text_regions'])} regions with text ink"
        ),
        "warmups_per_browser": args.warmup,
        "samples_per_browser": args.samples,
        "p95_method": "nearest rank",
        "browsers": {
            "gust": {"path": str(gust), **document_info(gust.read_bytes()), "samples": []},
            "chrome": {"path": str(chrome), "version": version, "flags": CHROME_FLAGS, "samples": []},
        },
    }
    environment = {**os.environ, "GUST_TIMING": "1"}
    with tempfile.TemporaryDirectory(prefix="gust-chromium-") as temporary:
        root = Path(temporary)
        for index in range(args.warmup + args.samples):
            order = ("gust", "chrome") if index % 2 == 0 else ("chrome", "gust")
            for name in order:
                directory = root / f"{index}-{name}"
                directory.mkdir()
                screenshot = directory / f"{name}.png"
                try:
                    if name == "gust":
                        command = [
                            str(gust), "screenshot", str(html), str(screenshot),
                            str(WIDTH), str(HEIGHT), "1",
                        ]
                        _, timings = run_gust(command, args.timeout, environment)
                        if args.fixture == "scripted" and not timings.get("script_ns", 0):
                            raise ValueError("Gust did not report executing the fixture script")
                    else:
                        timings = chrome_run(chrome, directory, screenshot, html, args.timeout)
                    validation = validate_snapshot(screenshot, fixture, args.timeout)
                except (OSError, ValueError, subprocess.SubprocessError) as error:
                    raise ValueError(f"{name}, run {index + 1}: {error}") from error

                if index >= args.warmup:
                    browser = report["browsers"][name]
                    browser["samples"].append({"timing_ns": timings, "png": validation})
                    if index == args.warmup:
                        shutil.copyfile(screenshot, root / f"{name}.png")
                shutil.rmtree(directory)

        for browser in report["browsers"].values():
            browser["summary"] = summarize([sample["timing_ns"] for sample in browser["samples"]])

        if document_info(gust.read_bytes())["sha256"] != report["browsers"]["gust"]["sha256"]:
            raise ValueError("Gust binary changed during the benchmark")
        if document_info(html.read_bytes())["sha256"] != report["fixture"]["sha256"]:
            raise ValueError("the fixture changed during the benchmark")

        args.output.mkdir(parents=True, exist_ok=True)
        for name in report["browsers"]:
            shutil.copyfile(root / f"{name}.png", args.output / f"{name}.png")
        with tempfile.TemporaryDirectory(dir=args.output) as pending:
            output = Path(pending) / "report.json"
            output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
            output.replace(args.output / "report.json")
    return report


def main():
    args = parse_args()
    try:
        report = run_comparison(args)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"Gust comparison failed: {error}", file=sys.stderr)
        return 1
    print(f"Gust vs. {report['browsers']['chrome']['version']}")
    print(f"{WIDTH}×{HEIGHT} {args.fixture} local PNG, {args.samples} fresh processes per browser")
    for name, browser in report["browsers"].items():
        result = browser["summary"]["process_wall_ns"]
        median, p95 = result["median_ns"] / 1_000_000, result["p95_ns"] / 1_000_000
        print(f"  {name:<8} median {median:8.3f} ms   p95 {p95:8.3f} ms")
    scores = [report["browsers"][name]["summary"]["process_wall_ns"]["median_ns"]
              for name in ("gust", "chrome")]
    print(f"  PNG command median ratio: {scores[1] / scores[0]:.2f}×")
    print(f"Report and PNGs saved to {args.output}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
