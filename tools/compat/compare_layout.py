#!/usr/bin/env python3
"""Pixel-compare Gust and Chrome renderings of the fixtures in fixtures/render/.

For each page the script renders an 800x600 PNG with both browsers, decodes
them through the system `sips`, and reports the share of pixels whose color
differs by more than a small threshold. Lower is better. PNGs for both
browsers and a side-by-side difference map are saved to the output directory.
"""

import argparse
import json
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bench"))
from compare_chromium import CHROME_FLAGS, HEIGHT, WIDTH, find_chrome  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
THRESHOLD = 40  # summed absolute channel difference that counts as a mismatch


def decode(png, timeout):
    bitmap = png.with_suffix(".bmp")
    subprocess.run(
        ["/usr/bin/sips", "-s", "format", "bmp", str(png), "--out", str(bitmap)],
        check=True, capture_output=True, timeout=timeout,
    )
    data = bitmap.read_bytes()
    offset, = struct.unpack_from("<I", data, 10)
    width, height, _, depth, _ = struct.unpack_from("<iiHHI", data, 18)
    stride = (width * depth + 31) // 32 * 4
    rows = []
    step = depth // 8
    for row in range(abs(height)):
        source = row if height < 0 else abs(height) - 1 - row
        start = offset + source * stride
        rows.append(data[start:start + width * step])
    return width, abs(height), step, rows


def compare(a, b):
    width, height, step_a, rows_a = a
    width_b, height_b, step_b, rows_b = b
    if (width, height) != (width_b, height_b):
        return 100.0, None
    mismatched = 0
    diff_rows = []
    for ra, rb in zip(rows_a, rows_b):
        if ra == rb:
            diff_rows.append(bytes(width))
            continue
        flags = bytearray(width)
        for x in range(width):
            ia, ib = x * step_a, x * step_b
            d = (abs(ra[ia] - rb[ib]) + abs(ra[ia + 1] - rb[ib + 1])
                 + abs(ra[ia + 2] - rb[ib + 2]))
            if d > THRESHOLD:
                flags[x] = 1
                mismatched += 1
        diff_rows.append(bytes(flags))
    return 100.0 * mismatched / (width * height), diff_rows


def write_diff(rows, width, path):
    height = len(rows)
    stride = (width * 3 + 3) // 4 * 4
    pixels = bytearray()
    for row in reversed(rows):
        line = bytearray()
        for flag in row:
            line += b"\x00\x00\xff" if flag else b"\xff\xff\xff"
        line += bytes(stride - len(line))
        pixels += line
    header = b"BM" + struct.pack("<IHHI", 54 + len(pixels), 0, 0, 54)
    header += struct.pack("<IiiHHIIiiII", 40, width, height, 1, 24, 0, len(pixels), 2835, 2835, 0, 0)
    bmp = path.with_suffix(".bmp")
    bmp.write_bytes(header + pixels)
    subprocess.run(["/usr/bin/sips", "-s", "format", "png", str(bmp), "--out", str(path)],
                   check=True, capture_output=True)
    bmp.unlink()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gust", type=Path, default=ROOT / "target/release/gust")
    parser.add_argument("--chrome", type=Path)
    parser.add_argument("--output", type=Path, default=ROOT / "target/layout-compare")
    parser.add_argument("--timeout", type=float, default=30.0)
    parser.add_argument("pages", nargs="*", help="fixture names (default: all)")
    args = parser.parse_args()
    chrome = args.chrome or find_chrome()
    if chrome is None:
        parser.error("Chrome was not found; pass --chrome")
    pages = sorted((ROOT / "fixtures/render").glob("*.html"))
    if args.pages:
        pages = [p for p in pages if p.stem in args.pages]
    args.output.mkdir(parents=True, exist_ok=True)
    results = {}
    with tempfile.TemporaryDirectory(prefix="gust-layout-") as temporary:
        profile = Path(temporary) / "profile"
        for page in pages:
            gust_png = args.output / f"{page.stem}.gust.png"
            chrome_png = args.output / f"{page.stem}.chrome.png"
            subprocess.run(
                [str(args.gust), "screenshot", str(page), str(gust_png), str(WIDTH), str(HEIGHT), "1"],
                check=True, capture_output=True, timeout=args.timeout,
            )
            subprocess.run(
                [str(chrome), *CHROME_FLAGS, f"--user-data-dir={profile}",
                 f"--screenshot={chrome_png}", page.as_uri()],
                check=True, capture_output=True, timeout=args.timeout,
            )
            percent, rows = compare(decode(gust_png, args.timeout), decode(chrome_png, args.timeout))
            if rows is not None:
                write_diff(rows, WIDTH, args.output / f"{page.stem}.diff.png")
            results[page.stem] = round(percent, 2)
            print(f"{page.stem:<24} {percent:6.2f}% pixels differ")
    mean = sum(results.values()) / max(len(results), 1)
    print(f"{'mean':<24} {mean:6.2f}%")
    (args.output / "summary.json").write_text(json.dumps({"pages": results, "mean": mean}, indent=2) + "\n")


if __name__ == "__main__":
    main()
