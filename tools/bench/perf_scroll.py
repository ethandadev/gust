#!/usr/bin/env python3
"""Drive the packaged Gust.app against a local HTTPS page: memory and scroll behaviour.

Serves a long article from a loopback HTTPS fixture (throwaway CA, trusted by Gust only through
GUST_TEST_FIXTURE_ROOT, honored only by an app built with the test hooks), launches the app, waits for the first frame, then

  * reads the physical footprint and the lifetime peak footprint of the app and the XPC renderer,
  * posts Down / Page Down key events and records, per scroll frame, the time from the key event
    to the draw (GUST_TIMING scroll_draw_ns) and the renderer's own timings,
  * screenshots the window so orientation, scale and pixels can be checked by eye.

Needs a logged-in desktop, Screen Recording permission and permission to post keyboard events,
like tools/test/capture_window.py. Build the app first with ./tools/package/package.sh --test-hooks (or pass --package).

  python3 tools/bench/perf_scroll.py                       # default presenter
  python3 tools/bench/perf_scroll.py --renderer cpu        # CPU presentation path only
  python3 tools/bench/perf_scroll.py --paragraphs 4000     # a longer page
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
sys.path.insert(0, str(ROOT / "tools/test"))
sys.path.insert(0, str(ROOT / "tests/support"))
import verify_downloads_app as downloads  # noqa: E402
from verify_downloads_app import Helper, shot, wait_for  # noqa: E402

# The shared helper knows a few keys; add the scrolling ones.
downloads.SWIFT = downloads.SWIFT.replace(
    '"w": kVK_ANSI_W,', '"w": kVK_ANSI_W, "down": kVK_DownArrow, "pagedown": kVK_PageDown, "up": kVK_UpArrow,')
from perf_window import footprint_mib, peak_footprint_mib, process_set  # noqa: E402
from https_fixture import make_certificates  # noqa: E402

import http.server  # noqa: E402
import ssl  # noqa: E402
import threading  # noqa: E402


def article(paragraphs):
    parts = ["<!doctype html><html><head><title>Scroll fixture</title><style>"
             "body{font-family:Helvetica;margin:0;background:#fafaf7;color:#222}"
             "main{max-width:720px;margin:0 auto;padding:24px}"
             "h2{border-bottom:2px solid #c33;padding-bottom:4px}"
             "p{line-height:1.5}"
             "aside{background:#e8eef5;border-radius:8px;padding:12px;margin:16px 0}"
             "</style></head><body><main><h1>Scroll fixture</h1>"]
    text = ("Gust draws this paragraph with Core Text. It repeats so that the page is long enough to scroll "
            "through many windows of content. ")
    for i in range(paragraphs):
        if i % 10 == 0:
            parts.append(f"<h2>Section {i // 10}</h2>")
        if i % 7 == 3:
            parts.append(f"<aside>Note {i}: {text}</aside>")
        parts.append(f"<p>{i}. {text * 2}<a href='#p{i}'>link {i}</a></p>")
    parts.append("</main></body></html>")
    return "".join(parts).encode()


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    paragraphs = 600

    def log_message(self, *_args):
        pass

    def do_GET(self):
        body = article(self.paragraphs)
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def timings(path):
    out = []
    for line in Path(path).read_text(errors="replace").splitlines():
        if line.startswith("GUST_TIMING ") and line.endswith("}"):
            try:
                out.append(json.loads(line.removeprefix("GUST_TIMING ")))
            except ValueError:
                pass
    return out


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--app", type=Path, default=downloads.TEST_HOOKS_APP)
    p.add_argument("--package", action="store_true", help="build the test-hooks app first")
    p.add_argument("--renderer", choices=["default", "cpu"], default="default")
    p.add_argument("--paragraphs", type=int, default=600)
    p.add_argument("--scrolls", type=int, default=40)
    p.add_argument("--key", default="down", help="key to repeat: down or pagedown")
    p.add_argument("--keep-log", type=Path, default=None, help="copy the app's stderr here")
    p.add_argument("--output-dir", type=Path, default=ROOT / "target/perf-scroll")
    args = p.parse_args()
    if args.package:
        downloads.package_test_hooks_app()
    binary = args.app / "Contents/MacOS/Gust"
    bundle = str(args.app.resolve())
    Handler.paragraphs = args.paragraphs

    with tempfile.TemporaryDirectory(prefix="gust-scroll-") as scratch:
        scratch = Path(scratch)
        make_certificates(scratch)
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(scratch / "server.pem", scratch / "server.key")
        server.socket = context.wrap_socket(server.socket, server_side=True)
        threading.Thread(target=server.serve_forever, daemon=True).start()

        env = os.environ.copy()
        env.update({"GUST_TIMING": "1", "GUST_TEST_FIXTURE_ROOT": str(scratch / "ca.der")})
        if args.renderer == "cpu":
            env["GUST_RENDERER"] = "cpu"
        else:
            env.pop("GUST_RENDERER", None)
        log = scratch / "gust.log"
        url = f"https://localhost:{server.server_port}/long"
        proc = subprocess.Popen([str(binary), "browse", url], env=env, stdout=subprocess.DEVNULL,
                                stderr=open(log, "w"))
        helper = Helper(scratch, proc.pid)
        try:
            wait_for("the Gust window", helper.window)
            wait_for("the first frame", lambda: any(
                "navigation_to_draw_ns" in t or "navigation_to_present_ns" in t for t in timings(log)), 30)
            time.sleep(3)
            members = process_set(proc.pid, bundle)
            idle = {pid: (Path(cmd.split(" browse")[0]).name, footprint_mib(pid)) for pid, (_, _, cmd) in members.items()}
            idle_total = sum(v for _, v in idle.values() if v)
            args.output_dir.mkdir(parents=True, exist_ok=True)
            shot(helper, args.output_dir / f"{args.renderer}-first.png")

            before = len(timings(log))
            sent = []
            for _ in range(args.scrolls):
                sent.append(time.clock_gettime_ns(time.CLOCK_UPTIME_RAW))
                helper.send(f"key {args.key}")
                time.sleep(0.12)
            time.sleep(1.5)
            events = timings(log)[before:]
            draws = [e for e in events if "scroll_draw_ns" in e]
            renders = [e for e in events if "render_ns" in e]
            rt = [e["renderer_roundtrip_ns"] / 1e6 for e in renders if "renderer_roundtrip_ns" in e]
            rn = [e["render_ns"] / 1e6 for e in renders]
            ras = [e["raster_ns"] / 1e6 for e in renders if "raster_ns" in e]
            lay = [e["layout_ns"] / 1e6 for e in renders if "layout_ns" in e]
            shot(helper, args.output_dir / f"{args.renderer}-scrolled.png")

            peaks = {pid: peak_footprint_mib(pid) for pid in process_set(proc.pid, bundle)}
            after = {pid: footprint_mib(pid) for pid in peaks}
            # Key post to draw, matched in order (the keys are 120 ms apart, so none coalesce).
            latency = [(d["scroll_draw_ns"] - t) / 1e6 for t, d in zip(sent, draws) if d["scroll_draw_ns"] > t]
            def med(v):
                return round(statistics.median(v), 2) if v else None
            summary = {
                "renderer": args.renderer,
                "key": args.key,
                "paragraphs": args.paragraphs,
                "idle_footprint_mib": round(idle_total, 1),
                "idle_per_process": {f"{n}[{pid}]": round(v or 0, 1) for pid, (n, v) in idle.items()},
                "peak_footprint_mib_sum": round(sum(v for v in peaks.values() if v), 1),
                "peak_per_process": {str(pid): round(v or 0, 1) for pid, v in peaks.items()},
                "after_scroll_footprint_mib": round(sum(v for v in after.values() if v), 1),
                "frames_rendered_during_scroll": len(renders),
                "scroll_draw_events": len(draws),
                "key_to_draw_ms_median": med(latency),
                "key_to_draw_ms_p95": round(sorted(latency)[int(len(latency) * 0.95)], 2) if latency else None,
                "renderer_roundtrip_ms_median": med(rt),
                "renderer_roundtrip_ms_p95": round(sorted(rt)[int(len(rt) * 0.95)], 2) if rt else None,
                "render_ms_median": med(rn),
                "layout_ms_median": med(lay),
                "raster_ms_median": med(ras),
            }
            print(json.dumps(summary, indent=2))
        finally:
            if args.keep_log:
                args.keep_log.write_text(Path(log).read_text(errors="replace"))
            try:
                helper.close()
            except Exception:
                pass
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
            for pid in process_set(0, bundle):
                try:
                    os.kill(pid, 9)
                except ProcessLookupError:
                    pass
            server.shutdown()


if __name__ == "__main__":
    main()
