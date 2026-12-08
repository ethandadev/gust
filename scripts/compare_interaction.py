#!/usr/bin/env python3
"""Compare warmed headless click dispatch through PNG output on one local page."""

import argparse
from contextlib import contextmanager
from datetime import datetime, timezone
import json
from pathlib import Path
import selectors
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit
from urllib.request import urlopen

sys.dont_write_bytecode = True
from benchmark import ROOT, document_info, host_info, positive_number, summarize
from compare_chromium import CHROME_FLAGS, HEIGHT, WIDTH, find_chrome, validate_snapshot


HTML = ROOT / "fixtures/click-benchmark.html"
CLICK = (80, 120)
READY_COLOR = (209, 231, 215)
MUTED_COLOR = (243, 218, 213)
BASE_COLORS = (
    ((4, 4), (23, 61, 66)),
    ((30, 120), (218, 230, 234)),
    ((600, 130), (243, 245, 239)),
    ((30, 245), (243, 245, 239)),
)
BASE_TEXT_REGIONS = (
    (24, 16, 400, 60, True),
    (40, 104, 205, 138, False),
    (40, 165, 170, 198, False),
)
CDP_SOURCES = [
    "https://chromedevtools.github.io/devtools-protocol/tot/Input/#method-dispatchMouseEvent",
    "https://chromedevtools.github.io/devtools-protocol/tot/Page/#method-captureScreenshot",
    "https://chromedevtools.github.io/devtools-protocol/tot/Emulation/#method-setDeviceMetricsOverride",
]

# One request from Python corresponds to one operation in either warm browser.
# Chrome uses the protocol's mouse press/release and screenshot operations.
CHROME_BRIDGE = r"""
import {writeFile} from "node:fs/promises";
import {createInterface} from "node:readline";

const [address, location, width, height] = process.argv.slice(1);
const socket = new WebSocket(address);
await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve, {once: true});
    socket.addEventListener("error", () => reject(new Error("WebSocket could not open")), {once: true});
});

let nextId = 0;
const requests = new Map();
socket.addEventListener("message", event => {
    const reply = JSON.parse(event.data);
    const pending = requests.get(reply.id);
    if (!pending) return;
    requests.delete(reply.id);
    if (reply.error) pending.reject(new Error(reply.error.message));
    else pending.resolve(reply.result);
});
socket.addEventListener("close", () => {
    for (const pending of requests.values()) pending.reject(new Error("Chrome closed CDP"));
    requests.clear();
});

function cdp(method, params = {}) {
    const id = ++nextId;
    return new Promise((resolve, reject) => {
        requests.set(id, {resolve, reject});
        socket.send(JSON.stringify({id, method, params}));
    });
}

await cdp("Emulation.setDeviceMetricsOverride", {
    width: Number(width), height: Number(height), deviceScaleFactor: 1, mobile: false,
});
const navigation = await cdp("Page.navigate", {url: location});
if (navigation.errorText) throw new Error(navigation.errorText);
const waitUntilLoaded = "location.href === " + JSON.stringify(location) + " && document.readyState === 'complete'";
for (;;) {
    const state = await cdp("Runtime.evaluate", {expression: waitUntilLoaded, returnByValue: true});
    if (state.result.value === true) break;
    await new Promise(resolve => setTimeout(resolve, 20));
}
console.log("READY");

const input = createInterface({input: process.stdin, crlfDelay: Infinity, terminal: false});
for await (const line of input) {
    try {
        const request = JSON.parse(line);
        if (request.kind === "quit") break;
        if (request.kind === "click") {
            const mouse = {x: request.x, y: request.y, button: "left", clickCount: 1};
            await cdp("Input.dispatchMouseEvent", {...mouse, type: "mousePressed", buttons: 1});
            await cdp("Input.dispatchMouseEvent", {...mouse, type: "mouseReleased", buttons: 0});
        } else if (request.kind !== "paint") {
            throw new Error("unsupported Chrome bridge command");
        }
        const frame = await cdp("Page.captureScreenshot", {
            format: "png", fromSurface: true, captureBeyondViewport: false,
        });
        await writeFile(request.output, Buffer.from(frame.data, "base64"));
        console.log("OK");
    } catch (error) {
        console.log("ERROR " + error.message.replace(/\s+/g, " "));
    }
}
socket.close();
"""


def parse_args():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gust", type=Path, default=ROOT / "target/release/gust")
    parser.add_argument("--chrome", type=Path, help="path to Chrome or Chrome for Testing")
    parser.add_argument("--node", default="node", help="Node executable with a built-in WebSocket client")
    parser.add_argument("--samples", type=int, default=30, help="number of timed clicks per browser")
    parser.add_argument("--warmup", type=int, default=5, help="number of untimed clicks per browser")
    parser.add_argument("--timeout", type=positive_number, default=20.0, help="seconds per operation")
    parser.add_argument("--output", type=Path, default=ROOT / "target/chromium-compare-interaction")
    args = parser.parse_args()
    if args.samples < 1 or args.warmup < 0:
        parser.error("--samples must be positive and --warmup must be nonnegative")
    args.chrome = args.chrome or find_chrome()
    if args.chrome is None:
        parser.error("Chrome was not found. Pass --chrome with the executable path.")
    return args


@contextmanager
def process(command, stderr, stdin=None, stdout=None):
    with stderr.open("wb") as log:
        child = subprocess.Popen(
            command,
            stdin=stdin,
            stdout=stdout,
            stderr=log,
            start_new_session=True,
            encoding="utf-8",
        )
        try:
            yield child
        finally:
            if child.poll() is None:
                for sig in (signal.SIGTERM, signal.SIGKILL):
                    try:
                        # This process group was created for this benchmark only.
                        import os
                        os.killpg(child.pid, sig)
                    except ProcessLookupError:
                        break
                    try:
                        child.wait(timeout=2)
                        break
                    except subprocess.TimeoutExpired:
                        pass
                child.wait(timeout=2)


def check_reply(child, expected, timeout, label, stderr):
    with selectors.DefaultSelector() as selector:
        selector.register(child.stdout, selectors.EVENT_READ)
        if not selector.select(timeout):
            raise ValueError(f"{label} timed out waiting for {expected}")
    line = child.stdout.readline().strip()
    if line != expected:
        tail = stderr.read_text(encoding="utf-8", errors="replace")[-2000:].strip()
        detail = line or f"process exited with status {child.poll()}"
        raise ValueError(f"{label} expected {expected}, got {detail}\n{tail}".rstrip())


def chrome_address(chrome, profile, timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if chrome.poll() is not None:
            raise ValueError(f"Chrome exited before exposing DevTools, status {chrome.returncode}")
        try:
            port = int((profile / "DevToolsActivePort").read_text().splitlines()[0])
            with urlopen(f"http://127.0.0.1:{port}/json/list", timeout=1) as response:
                targets = json.load(response)
        except (OSError, ValueError, IndexError):
            time.sleep(0.02)
            continue
        for target in targets:
            if target.get("type") != "page" or target.get("url") != "about:blank":
                continue
            address = target["webSocketDebuggerUrl"]
            parsed = urlsplit(address)
            if parsed.scheme != "ws" or parsed.hostname != "127.0.0.1" or parsed.port != port:
                raise ValueError("Chrome returned a non-local DevTools address")
            return address
        time.sleep(0.02)
    raise ValueError("Chrome timed out exposing a blank page through DevTools")


def command_for(name, kind, output):
    if name == "gust":
        if kind == "click":
            return f"{kind} {CLICK[0]} {CLICK[1]} {output}"
        return f"{kind} {output}"
    return json.dumps({"kind": kind, "x": CLICK[0], "y": CLICK[1], "output": str(output)})


def submit(child, name, kind, output, timeout, log):
    command = command_for(name, kind, output)
    start = time.perf_counter_ns()
    child.stdin.write(command + "\n")
    child.stdin.flush()
    check_reply(child, "OK", timeout, name, log)
    return time.perf_counter_ns() - start


def validate_state(png, active, timeout):
    color = READY_COLOR if active else MUTED_COLOR
    regions = BASE_TEXT_REGIONS
    if active:
        # The longer active message must extend beyond the short muted label.
        regions += ((170, 167, 310, 197, False),)
    return validate_snapshot(
        png,
        {
            "colors": BASE_COLORS + (((715, 180), color), ((30, 180), color)),
            "text_regions": regions,
        },
        timeout,
    )


def run_clicks(args, sessions, logs, temporary, browsers):
    for name, child in sessions.items():
        png = temporary / f"{name}-initial.png"
        submit(child, name, "paint", png, args.timeout, logs[name])
        validate_state(png, False, args.timeout)

    for index in range(args.warmup + args.samples):
        order = ("gust", "chrome") if index % 2 == 0 else ("chrome", "gust")
        active = index % 2 == 0
        for name in order:
            png = temporary / f"{name}-{index}.png"
            try:
                duration = submit(sessions[name], name, "click", png, args.timeout, logs[name])
                validation = validate_state(png, active, args.timeout)
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                raise ValueError(f"{name} click {index + 1}: {error}") from error
            if index >= args.warmup:
                browser = browsers[name]
                browser["samples"].append({
                    "timing_ns": {"click_to_png_ns": duration},
                    "expected_state": "active" if active else "muted",
                    "png": validation,
                })
                if index < args.warmup + 2:
                    state = "active" if active else "muted"
                    shutil.copyfile(png, temporary / f"{name}-{state}.png")


def run_comparison(args):
    gust = args.gust.resolve(strict=True)
    chrome = args.chrome.resolve(strict=True)
    version = subprocess.run(
        [str(chrome), "--version"], text=True, capture_output=True, check=True, timeout=args.timeout
    ).stdout.strip()
    node_version = subprocess.run(
        [args.node, "--version"], text=True, capture_output=True, check=True, timeout=args.timeout
    ).stdout.strip()
    browsers = {
        "gust": {"path": str(gust), **document_info(gust.read_bytes()), "samples": []},
        "chrome": {"path": str(chrome), "version": version, "flags": CHROME_FLAGS, "samples": []},
    }
    report = {
        "timestamp_utc": datetime.now(timezone.utc).isoformat(),
        "host": host_info(),
        "fixture": {"file": str(HTML.relative_to(ROOT)), **document_info(HTML.read_bytes())},
        "viewport_css_px": {"width": WIDTH, "height": HEIGHT, "scale": 1},
        "click_at_css_px": CLICK,
        "scope": "warm headless click command through completed PNG write on this fixture; includes different automation and rendering paths",
        "automation": {
            "gust": "session command dispatches click, paints, and writes PNG",
            "chrome": "Node CDP bridge dispatches mouse press and release, captures screenshot, and writes PNG",
        },
        "validation": "sampled alternating status colors, geometry probes, and visible text regions; not pixel equivalence",
        "warmups_per_browser": args.warmup,
        "samples_per_browser": args.samples,
        "p95_method": "nearest rank",
        "node_version": node_version,
        "cdp": CDP_SOURCES,
        "browsers": browsers,
    }
    with tempfile.TemporaryDirectory(prefix="gust-interaction-") as directory:
        temporary = Path(directory)
        logs = {name: temporary / f"{name}.log" for name in ("gust", "chrome", "browser")}
        profile = temporary / "chrome-profile"
        chrome_command = [
            str(chrome), *CHROME_FLAGS, f"--user-data-dir={profile}",
            "--remote-debugging-address=127.0.0.1", "--remote-debugging-port=0", "about:blank",
        ]
        gust_command = [str(gust), "session", str(HTML), str(WIDTH), str(HEIGHT), "1"]
        with process(chrome_command, logs["browser"], stdout=subprocess.DEVNULL) as browser:
            address = chrome_address(browser, profile, args.timeout)
            bridge_command = [
                args.node, "--input-type=module", "-e", CHROME_BRIDGE,
                address, HTML.as_uri(), str(WIDTH), str(HEIGHT),
            ]
            with process(bridge_command, logs["chrome"], subprocess.PIPE, subprocess.PIPE) as bridge:
                check_reply(bridge, "READY", args.timeout, "Chrome", logs["chrome"])
                with process(gust_command, logs["gust"], subprocess.PIPE, subprocess.PIPE) as session:
                    check_reply(session, "READY", args.timeout, "Gust", logs["gust"])
                    run_clicks(args, {"gust": session, "chrome": bridge}, logs, temporary, browsers)
                    session.stdin.write("quit\n")
                    session.stdin.flush()
                bridge.stdin.write('{"kind":"quit"}\n')
                bridge.stdin.flush()

        for entry in browsers.values():
            entry["summary"] = summarize([sample["timing_ns"] for sample in entry["samples"]])
        if document_info(gust.read_bytes())["sha256"] != browsers["gust"]["sha256"]:
            raise ValueError("Gust binary changed during the benchmark")
        if document_info(HTML.read_bytes())["sha256"] != report["fixture"]["sha256"]:
            raise ValueError("the fixture changed during the benchmark")

        args.output.mkdir(parents=True, exist_ok=True)
        for png in temporary.glob("*-initial.png"):
            shutil.copyfile(png, args.output / png.name)
        for name in browsers:
            for state in ("active", "muted"):
                sample = temporary / f"{name}-{state}.png"
                if sample.is_file():
                    shutil.copyfile(sample, args.output / sample.name)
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
        print(f"Gust click comparison failed: {error}", file=sys.stderr)
        return 1
    print(f"Gust vs. {report['browsers']['chrome']['version']}")
    print(f"{WIDTH}×{HEIGHT} warm headless click to PNG, {args.samples} samples per browser")
    for name, browser in report["browsers"].items():
        result = browser["summary"]["click_to_png_ns"]
        median, p95 = result["median_ns"] / 1_000_000, result["p95_ns"] / 1_000_000
        print(f"  {name:<8} median {median:8.3f} ms   p95 {p95:8.3f} ms")
    scores = [report["browsers"][name]["summary"]["click_to_png_ns"]["median_ns"]
              for name in ("gust", "chrome")]
    print(f"  Chrome/Gust median ratio for this workflow: {scores[1] / scores[0]:.2f}×")
    print("  Includes different automation and rendering paths; not interactive display latency.")
    print(f"Report and screenshots saved to {args.output}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
