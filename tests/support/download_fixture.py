"""Temporary loopback HTTPS server for the downloads manager tests.

Prints the port and the certificate directory (like https_fixture.py), then serves until
stdin closes. Every request is appended to <directory>/requests.log as
"<path> range=<Range> if-range=<If-Range>" so tests can check how the client behaved.

Endpoints (query parameters in brackets):
  /file/<size>   deterministic bytes: byte i is (i * 131 + 17 + 7 * version) & 0xFF
      [etag=0]        omit the strong ETag
      [lm=1]          send a Last-Modified header
      [ranges=0]      ignore Range and answer 200 with the whole body
      [chunk=<n>]     bytes per write, default 65536
      [delay=<ms>]    pause between writes
      [break=<n>]     the first request for this URL closes the connection after n bytes
      [chunked=1]     no Content-Length, chunked transfer encoding
      [cd=<value>]    Content-Disposition header value
      [type=<mime>]   Content-Type, default application/octet-stream
      [declared=<n>]  announce n bytes but send none, then close
      [versioned=1]   content and ETag follow the version raised by /__bump
      [rate=<bps>]    throttle each connection to about <bps> bytes per second
      [breakeach=<n>] the first request for every distinct (URL, Range) closes after n bytes
      [flip=1|2]      ranged requests see a different file: another ETag and other bytes.
                      1 honours If-Range (answers 200 with the new file), 2 ignores it (206)
      [badrange=1|2]  ranged requests answer 206 with a wrong Content-Range:
                      1 shifts the first byte by one, 2 reports another total size
      [lie=1]         advertise Accept-Ranges: bytes but ignore Range (always 200)
      [fail503=<n>]   the first n ranged requests answer 503 with Retry-After: 1
      [rate0=<bps>]   a slow first piece: requests that start at byte 0 use this rate instead
      [dropranged=<k>:<n>]  the first k ranged requests close the connection after n bytes
      [weak=1]        the ETag is weak (W/"...")
  /status/<code>  empty response with that status
  /redirect?to=<url>   302 to the given URL
  /__bump         raises the version used by versioned files
  /__stats        JSON: highest number of file responses in flight at once, and per-connection
                  peak (connections that carried a body at the same time); reset by /__reset
  /__reset        clears the stats and the one-shot memory of break, breakeach and fail503
  /__heal         from now on fail503 is ignored (the server "recovers"); /__reset undoes it
  /page           a small HTML page of links to the files above, for driving the real app
"""

import http.server
import json
import os
import socket
import ssl
import sys
import tempfile
import threading
import time
import urllib.parse
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from https_fixture import make_certificates  # noqa: E402

PAGE = b"""<!doctype html>
<html><head><title>Download fixture</title></head>
<body style="font-family: sans-serif; margin: 32px">
<h1>Download fixture</h1>
<p><a href="/file/6000000?cd=attachment%3B%20filename%3D%22report.bin%22&chunk=32768&delay=60">report.bin (attachment, 6 MB, slow)</a></p>
<p><a href="/file/200000?cd=attachment%3B%20filename%3D%22install.command%22&chunk=65536">install.command (attachment, executable-like)</a></p>
<p><a href="/file/90000?type=application/zip">archive.zip (type only)</a></p>
</body></html>
"""
LAST_MODIFIED = "Wed, 21 Oct 2015 07:28:00 GMT"
LOCK = threading.Lock()
STATE = {"version": 0, "broken": set(), "log": None, "active": 0, "max_active": 0, "failed503": {}, "ranged_seen": {}, "healed": False}


_TABLES = {}


def pattern(start, count, version):
    # Byte i is (i * 131 + 17 + 7 * version) & 0xFF, which repeats every 256 bytes, so build
    # the content from a rotated copy of one period instead of byte by byte (this keeps the
    # fixture fast enough not to be the bottleneck of an unthrottled benchmark).
    table = _TABLES.get(version)
    if table is None:
        table = _TABLES[version] = bytes((i * 131 + 17 + 7 * version) & 0xFF for i in range(256))
    shift = start % 256
    rotated = table[shift:] + table[:shift]
    return (rotated * (count // 256 + 1))[:count]


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_args):
        pass

    def record(self):
        line = "{} range={} if-range={}\n".format(
            self.path,
            self.headers.get("Range", "-"),
            self.headers.get("If-Range", "-"),
        )
        with LOCK:
            with open(STATE["log"], "a", encoding="utf-8") as log:
                log.write(line)

    def respond(self, status, headers=(), body=b""):
        self.send_response(status)
        for name, value in headers:
            self.send_header(name, value)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.record()
        url = urllib.parse.urlsplit(self.path)
        query = {k: v[0] for k, v in urllib.parse.parse_qs(url.query).items()}
        try:
            if url.path.startswith("/file/"):
                self.serve_file(url, query, int(url.path.rsplit("/", 1)[1]))
            elif url.path.startswith("/status/"):
                self.respond(int(url.path.rsplit("/", 1)[1]))
            elif url.path == "/redirect":
                self.respond(302, [("Location", query["to"])])
            elif url.path == "/page":
                self.respond(200, [("Content-Type", "text/html; charset=utf-8")], PAGE)
            elif url.path == "/__bump":
                with LOCK:
                    STATE["version"] += 1
                self.respond(200, body=b"ok")
            elif url.path == "/__stats":
                with LOCK:
                    body = json.dumps({"max_active": STATE["max_active"]}).encode()
                self.respond(200, [("Content-Type", "application/json")], body)
            elif url.path == "/__reset":
                with LOCK:
                    STATE["max_active"] = 0
                    STATE["broken"] = set()
                    STATE["failed503"] = {}
                    STATE["ranged_seen"] = {}
                    STATE["healed"] = False
                self.respond(200, body=b"ok")
            elif url.path == "/__heal":
                with LOCK:
                    STATE["healed"] = True
                self.respond(200, body=b"ok")
            else:
                self.respond(404)
        except (BrokenPipeError, ConnectionResetError, ssl.SSLError):
            self.close_connection = True

    def serve_file(self, url, query, size):
        with LOCK:
            version = STATE["version"] if query.get("versioned") == "1" else 0
        range_header = self.headers.get("Range")
        ranged = bool(range_header and range_header.startswith("bytes="))
        flip = int(query.get("flip", "0")) if ranged else 0
        if flip:
            version = 1000  # other bytes and another ETag for every ranged request
        etag = None
        if query.get("etag", "1") != "0":
            etag = '"fixture-{}-{}"'.format(size, version)
            if query.get("weak") == "1":
                etag = "W/" + etag
        lie = query.get("lie") == "1"
        use_ranges = query.get("ranges", "1") != "0" and not lie
        chunk = int(query.get("chunk", "65536"))
        delay = int(query.get("delay", "0")) / 1000.0
        rate = int(query.get("rate", "0"))

        headers = [("Content-Type", query.get("type", "application/octet-stream"))]
        if etag:
            headers.append(("ETag", etag))
        if query.get("lm") == "1":
            headers.append(("Last-Modified", LAST_MODIFIED))
        if use_ranges or lie:
            headers.append(("Accept-Ranges", "bytes"))
        if "cd" in query:
            headers.append(("Content-Disposition", query["cd"]))

        if "declared" in query:
            self.send_response(200)
            for name, value in headers:
                self.send_header(name, value)
            self.send_header("Content-Length", query["declared"])
            self.end_headers()
            self.wfile.flush()
            self.hard_close()
            return

        if ranged and "fail503" in query:
            with LOCK:
                seen = STATE["failed503"].get(self.path, 0)
                fail = seen < int(query["fail503"]) and not STATE["healed"]
                if fail:
                    STATE["failed503"][self.path] = seen + 1
            if fail:
                self.respond(503, [("Retry-After", "1")])
                return

        start, end, status = 0, size - 1, 200
        if use_ranges and ranged:
            validator = self.headers.get("If-Range")
            current = etag if etag else (LAST_MODIFIED if query.get("lm") == "1" else None)
            honours = validator is None or validator == current or flip == 2
            if honours:
                first, _, last = range_header[len("bytes="):].partition("-")
                start = int(first)
                if start >= size:
                    self.respond(416, [("Content-Range", "bytes */{}".format(size))])
                    return
                end = min(int(last), size - 1) if last else size - 1
                status = 206
                shown_start, shown_total = start, size
                if query.get("badrange") == "1":
                    shown_start = start + 1
                elif query.get("badrange") == "2":
                    shown_total = size + 1
                headers.append(
                    ("Content-Range", "bytes {}-{}/{}".format(shown_start, end, shown_total))
                )

        if "rate0" in query and start == 0:
            rate = int(query["rate0"])
        if rate:
            chunk = max(512, min(chunk, rate // 40))

        length = end - start + 1
        self.send_response(status)
        for name, value in headers:
            self.send_header(name, value)
        chunked = query.get("chunked") == "1"
        if chunked:
            self.send_header("Transfer-Encoding", "chunked")
        else:
            self.send_header("Content-Length", str(length))
        self.end_headers()

        limit = length
        key = self.path
        if "break" in query:
            with LOCK:
                first_time = key not in STATE["broken"]
                STATE["broken"].add(key)
            if first_time:
                limit = min(length, int(query["break"]))
        if "breakeach" in query:
            each = (key, range_header)
            with LOCK:
                first_time = each not in STATE["broken"]
                STATE["broken"].add(each)
            if first_time:
                limit = min(length, int(query["breakeach"]))

        if ranged and "dropranged" in query:
            count, _, after = query["dropranged"].partition(":")
            with LOCK:
                seen = STATE["ranged_seen"].get(self.path, 0)
                STATE["ranged_seen"][self.path] = seen + 1
            if seen < int(count):
                limit = min(limit, int(after))

        with LOCK:
            STATE["active"] += 1
            STATE["max_active"] = max(STATE["max_active"], STATE["active"])
        try:
            began = time.monotonic()
            sent = 0
            while sent < limit:
                count = min(chunk, limit - sent)
                data = pattern(start + sent, count, version)
                if chunked:
                    self.wfile.write("{:x}\r\n".format(len(data)).encode() + data + b"\r\n")
                else:
                    self.wfile.write(data)
                self.wfile.flush()
                sent += count
                if delay:
                    threading.Event().wait(delay)
                if rate:
                    pause = began + sent / rate - time.monotonic()
                    if pause > 0:
                        time.sleep(pause)
        finally:
            with LOCK:
                STATE["active"] -= 1
        if limit < length:
            self.hard_close()
        elif chunked:
            self.wfile.write(b"0\r\n\r\n")
            self.wfile.flush()

    def hard_close(self):
        self.close_connection = True
        # Let the bytes already written reach the client before the connection drops,
        # otherwise the reset can discard them and the tests become timing dependent.
        threading.Event().wait(0.2)
        try:
            self.connection.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass


class Server(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def handle_error(self, request, client_address):
        pass  # clients disconnect on purpose


def main():
    with tempfile.TemporaryDirectory(prefix="gust-downloads-") as temporary:
        directory = Path(temporary)
        make_certificates(directory)
        STATE["log"] = str(directory / "requests.log")
        Path(STATE["log"]).touch()
        with Server(("127.0.0.1", 0), Handler) as server:
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.load_cert_chain(directory / "server.pem", directory / "server.key")
            server.socket = context.wrap_socket(server.socket, server_side=True)
            worker = threading.Thread(target=server.serve_forever, daemon=True)
            worker.start()
            try:
                print(server.server_port, flush=True)
                print(directory, flush=True)
                sys.stdin.read(1)
            finally:
                server.shutdown()
                worker.join()


if __name__ == "__main__":
    main()
