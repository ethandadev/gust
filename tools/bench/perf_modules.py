#!/usr/bin/env python3
"""Measure module-graph loading in the packaged Gust window against a local HTTPS fixture.

The fixture serves one page whose entry module imports a binary tree of modules. Every module
response is delayed by --delay-ms, as a distant server would be, so the time to first paint is
dominated by how the loader schedules the 31 requests. It uses the same test-only trust hook as
tools/test/verify_downloads_app.py (GUST_TEST_FIXTURE_ROOT: one extra root, loopback hosts only).
Only an app built with the test hooks honors it: build one with
./tools/package/package.sh --test-hooks (output: target/test-hooks/release/Gust.app).

    python3 tools/bench/perf_modules.py --app base=/path/A/Gust.app --app new=target/test-hooks/release/Gust.app

Bundles are interleaved so drift hits all of them equally.
"""

import argparse
import http.server
import json
import os
import ssl
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/support"))
from https_fixture import make_certificates  # noqa: E402

NODES = 31  # a full binary tree: depth 4, within the loader's 32-request limit


def module_source(index):
    imports = "".join(f'import "./m{child}.js";\n' for child in (2 * index + 1, 2 * index + 2) if child < NODES)
    return (imports + f"export const node{index} = {index};\n").encode()


MODULE_REQUESTS = []


def make_handler(delay):
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_GET(self):
            if self.path == "/page":
                body = (b'<!doctype html><title>Modules</title><h1>Module graph</h1>'
                        b'<script type="module" src="/m0.js"></script>')
                kind = "text/html; charset=utf-8"
            elif self.path.startswith("/m") and self.path.endswith(".js"):
                MODULE_REQUESTS.append(self.path)
                time.sleep(delay)
                body = module_source(int(self.path[2:-3]))
                kind = "text/javascript; charset=utf-8"
            else:
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_args):
            pass

    return Handler


def sample(app, url, fixture_root, timeout):
    del MODULE_REQUESTS[:]
    env = dict(os.environ, GUST_TIMING="1", GUST_TEST_FIXTURE_ROOT=str(fixture_root))
    process = subprocess.Popen([str(Path(app) / "Contents/MacOS/Gust"), "browse", url], env=env,
                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                               stderr=subprocess.PIPE, text=True)
    timer = threading.Timer(timeout, process.kill)
    timer.start()
    result = {}
    try:
        for line in process.stderr:
            if not line.startswith("GUST_TIMING "):
                continue
            try:
                result.update(json.loads(line[len("GUST_TIMING "):]))
            except ValueError:
                continue
            if "navigation_to_present_ns" in result or "navigation_to_draw_ns" in result:
                break
    finally:
        timer.cancel()
        process.kill()
        process.wait()
    paint = result.get("navigation_to_present_ns", result.get("navigation_to_draw_ns"))
    if paint is None:
        return None
    time.sleep(0.3)  # let in-flight speculative requests land before counting
    return (paint / 1e6, result.get("resource_fetch_ns", 0) / 1e6, len(MODULE_REQUESTS), len(set(MODULE_REQUESTS)))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--app", action="append", required=True, help="LABEL=path/to/Gust.app")
    parser.add_argument("--package", action="store_true", help="build the test-hooks app first")
    parser.add_argument("--samples", type=int, default=5)
    parser.add_argument("--delay-ms", type=float, default=60.0)
    parser.add_argument("--timeout", type=float, default=30.0)
    args = parser.parse_args()
    if args.package:
        subprocess.run([str(ROOT / "tools/package/package.sh"), "--test-hooks"], check=True)
    apps = [tuple(spec.partition("=")[::2]) for spec in args.app]

    with tempfile.TemporaryDirectory(prefix="gust-modules-") as temporary:
        directory = Path(temporary)
        make_certificates(directory)
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), make_handler(args.delay_ms / 1000))
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(directory / "server.pem", directory / "server.key")
        server.socket = context.wrap_socket(server.socket, server_side=True)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        url = f"https://localhost:{server.server_port}/page"
        root = directory / "ca.der"
        results = {label: [] for label, _ in apps}
        for label, path in apps:
            sample(path, url, root, args.timeout)  # warm-up
        for _ in range(args.samples):
            for label, path in apps:
                value = sample(path, url, root, args.timeout)
                if value:
                    results[label].append(value)
        server.shutdown()
        print(f"{NODES} modules, {args.delay_ms:.0f} ms per response, {args.samples} samples")
        for label, _ in apps:
            paints = [item[0] for item in results[label]]
            fetches = [item[1] for item in results[label]]
            requests = [item[2] for item in results[label]]
            distinct = [item[3] for item in results[label]]
            if not paints:
                print(f"  {label:10} no samples")
                continue
            print(f"  {label:10} nav->paint median {statistics.median(paints):7.1f} ms"
                  f" (min {min(paints):7.1f})  | resource fetch median {statistics.median(fetches):7.1f} ms"
                  f"  | module requests {max(requests)} ({max(distinct)} distinct)")


if __name__ == "__main__":
    main()
