"""Temporary loopback HTTPS servers for the Rust transport tests.

The first server presents a certificate that chains to a throwaway CA. Three more
servers present deliberately broken certificates (wrong name, expired, and
self-signed) so the tests can prove that verification rejects them.
"""

import email.utils
import gzip
import http.server
import json
from pathlib import Path
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import zlib


BODY = b"gust fixture\x00\xff\r\n"
# `printf 'gust fixture\x00\xff\r\n' | brotli -c`
BROTLI_BODY = bytes.fromhex("8f078067757374206669787475726500ff0d0a03")
SCRIPT = "print('Crossing 港');\n".encode("utf-8")
SCRIPT_LIMIT = 16 * 1024 * 1024
PAGE_LIMIT = 32 * 1024 * 1024
HTML = b"<!doctype html><title>t</title><p>hello</p>"

# A fixed validator, so a conditional request can match it.
LAST_MODIFIED = email.utils.formatdate(time.time() - 10 * 86400, usegmt=True)

LOCK = threading.Lock()
COUNTS = {}
CONDITIONAL = {}
BOMB = []


def bomb():
    """A small gzip stream that inflates past the 32 MiB page limit."""
    with LOCK:
        if not BOMB:
            BOMB.append(gzip.compress(bytes(PAGE_LIMIT + 4096), 1))
        return BOMB[0]


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        url = urllib.parse.urlsplit(self.path)
        path = url.path
        if path == "/stats":
            self.send_stats(urllib.parse.parse_qs(url.query).get("p", [""])[0])
            return

        with LOCK:
            COUNTS[path] = COUNTS.get(path, 0) + 1
            if "If-None-Match" in self.headers or "If-Modified-Since" in self.headers:
                CONDITIONAL[path] = CONDITIONAL.get(path, 0) + 1

        port = self.server.server_port
        redirects = {
            "/redirect": "/content",
            "/loop": "/loop",
            "/downgrade": "http://127.0.0.1:1/",
            "/outside": "https://127.0.0.2:1/",
            "/script-redirect": "/assets/main.js",
            "/script-other-port": f"https://alt.localhost:{port}/assets/main.js",
            "/script-refused": "https://localhost:1/assets/main.js",
            "/userinfo-redirect": f"https://user:pw@localhost:{port}/content",
            "/scheme-redirect": "javascript:alert(1)",
            "/file-redirect": "file:///etc/passwd",
            "/port0-redirect": "https://localhost:0/",
        }
        if path.startswith("/chain/"):
            remaining = int(path.rsplit("/", 1)[1])
            if remaining > 0:
                redirects[path] = f"/chain/{remaining - 1}"
        if path in redirects:
            self.send_response(302)
            self.send_header("Location", redirects[path])
            self.send_header("Content-Length", "0")
            self.end_headers()
            return

        if path.startswith("/assets/"):
            self.send_script(path)
            return
        if path.startswith("/cache/"):
            self.send_cached(path)
            return

        simple = {
            "/headers": self.send_headers_echo,
            "/set-cookie": self.send_set_cookie,
            "/auth-basic": lambda: self.send_challenge('Basic realm="gust"'),
            "/auth-negotiate": lambda: self.send_challenge("Negotiate"),
            "/gzip": lambda: self.send_encoded("gzip", gzip.compress(BODY)),
            "/deflate": lambda: self.send_encoded("deflate", zlib.compress(BODY)),
            "/br": lambda: self.send_encoded("br", BROTLI_BODY),
            "/bad-gzip": lambda: self.send_encoded("gzip", b"this is not gzip data"),
            "/bomb": lambda: self.send_encoded("gzip", bomb()),
            "/stall": self.send_stall,
            "/trickle": self.send_trickle,
            "/html": lambda: self.send_html(HTML),
            "/csp": lambda: self.send_html(HTML, {"Content-Security-Policy": "script-src 'none'"}),
            "/csp-report-only": lambda: self.send_html(
                HTML, {"Content-Security-Policy-Report-Only": "script-src 'none'"}
            ),
            "/meta-csp": lambda: self.send_html(
                b"<!doctype html><META charset=utf-8 HTTP-EQUIV='Content-Security-Policy' "
                b"content=\"script-src 'none'\"><p>x</p>"
            ),
        }
        if path in simple:
            simple[path]()
            return

        self.send_response(404 if path == "/missing" else 200)
        self.send_header("Content-Type", "application/octet-stream")
        length = {"/oversized": PAGE_LIMIT + 1, "/truncated": 1024}.get(path, len(BODY))
        self.send_header("Content-Length", str(length))
        self.end_headers()
        if path != "/oversized":
            self.wfile.write(BODY)

    def send_stats(self, path):
        with LOCK:
            body = json.dumps(
                {"count": COUNTS.get(path, 0), "conditional": CONDITIONAL.get(path, 0)}
            ).encode()
        self.reply(200, body, {"Content-Type": "application/json", "Cache-Control": "no-store"})

    def reply(self, status, body, headers=None):
        self.send_response(status)
        for name, value in (headers or {}).items():
            self.send_header(name, value)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def send_html(self, body, headers=None):
        self.reply(200, body, {"Content-Type": "text/html; charset=utf-8", **(headers or {})})

    def send_headers_echo(self):
        body = json.dumps({name.lower(): value for name, value in self.headers.items()}).encode()
        self.reply(200, body, {"Content-Type": "application/json", "Cache-Control": "no-store"})

    def send_set_cookie(self):
        self.send_response(200)
        self.send_header("Set-Cookie", "sid=secret; Path=/; Secure; HttpOnly; SameSite=Strict")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"ok")

    def send_challenge(self, challenge):
        self.reply(
            401,
            b"denied",
            {"WWW-Authenticate": challenge, "Content-Type": "text/plain", "Cache-Control": "no-store"},
        )

    def send_encoded(self, encoding, body):
        self.reply(
            200,
            body,
            {
                "Content-Type": "application/octet-stream",
                "Content-Encoding": encoding,
                "Cache-Control": "no-store",
            },
        )

    def send_stall(self):
        self.send_response(200)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", "10")
        self.end_headers()
        self.wfile.write(b"x")
        self.wfile.flush()
        time.sleep(8)

    def send_trickle(self):
        self.send_response(200)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", "100")
        self.end_headers()
        try:
            for _ in range(40):
                self.wfile.write(b"x")
                self.wfile.flush()
                time.sleep(0.5)
        except OSError:
            pass

    def send_cached(self, path):
        with LOCK:
            count = COUNTS[path]
        name = path[len("/cache/"):]
        match = self.headers.get("If-None-Match")
        since = self.headers.get("If-Modified-Since")
        lm = LAST_MODIFIED
        headers = {"Content-Type": "text/plain"}
        body = f"{name} #{count}".encode()
        status = 200
        if name == "max-age":
            headers["Cache-Control"] = "max-age=60"
        elif name == "etag":
            headers.update({"ETag": '"v1"', "Cache-Control": "no-cache"})
            body = b"etag-body"
            if match == '"v1"':
                status, body = 304, b""
        elif name == "last-modified":
            headers.update({"Last-Modified": lm, "Cache-Control": "max-age=0"})
            body = b"lm-body"
            if since == lm:
                status, body = 304, b""
        elif name == "changes":
            tag = '"a"' if count == 1 else '"b"'
            headers.update({"ETag": tag, "Cache-Control": "no-cache"})
            body = b"A" if count == 1 else b"B"
            if match == tag:
                status, body = 304, b""
        elif name == "no-store":
            headers.update({"Cache-Control": "no-store, max-age=60", "ETag": '"s"'})
        elif name == "vary":
            headers.update({"Cache-Control": "max-age=60", "Vary": "Cookie"})
        elif name == "vary-encoding":
            headers.update({"Cache-Control": "max-age=60", "Vary": "Accept-Encoding"})
        elif name == "heuristic":
            headers["Last-Modified"] = lm
        elif name == "stale-age":
            headers.update({"Cache-Control": "max-age=60", "Age": "120"})
        elif name == "unvalidated":
            pass
        elif name == "no-cache-no-validator":
            headers["Cache-Control"] = "no-cache, max-age=60"
        elif name == "huge":
            headers["Cache-Control"] = "max-age=60"
            body = bytes(9 * 1024 * 1024)
        elif name == "csp":
            headers.update({"Content-Type": "text/html", "Cache-Control": "max-age=60"})
            headers["Content-Security-Policy"] = "script-src 'none'"
            body = HTML
        elif name == "not-found":
            status = 404
            headers["Cache-Control"] = "max-age=60"
        self.send_response(status)
        for key, value in headers.items():
            self.send_header(key, value)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def send_script(self, path):
        body = SCRIPT
        mime = "Text/JavaScript; charset=utf-8"
        status = 200
        length = None
        encoding = None
        cache = None
        if path == "/assets/missing.js":
            status = 404
        elif path == "/assets/plain.js":
            mime = "text/plain"
        elif path == "/assets/quoted-mime.js":
            mime = 'text/javascript; note="a,b"'
        elif path == "/assets/combined-mime.js":
            mime = "text/javascript; charset=utf-8, text/html"
        elif path == "/assets/no-mime.js":
            mime = None
        elif path == "/assets/bad-utf8.js":
            body = b"\xff"
        elif path == "/assets/oversized.js":
            body = b""
            length = SCRIPT_LIMIT + 1
        elif path == "/assets/small-compressed.js":
            body = gzip.compress(body)
            encoding = "gzip"
        elif path == "/assets/large-compressed.js":
            body = gzip.compress(b"x" * (SCRIPT_LIMIT + 1))
            encoding = "gzip"
        elif path == "/assets/max-compressed.js":
            body = gzip.compress(b"x" * SCRIPT_LIMIT)
            encoding = "gzip"
        elif path == "/assets/cached.js":
            cache = "max-age=60"
        elif path == "/assets/cached-plain.js":
            cache = "max-age=60"
            mime = "text/plain"

        self.send_response(status)
        if mime is not None:
            self.send_header("Content-Type", mime)
        if encoding is not None:
            self.send_header("Content-Encoding", encoding)
        if cache is not None:
            self.send_header("Cache-Control", cache)
        self.send_header("Content-Length", str(len(body) if length is None else length))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_args):
        pass


def make_certificates(directory):
    (directory / "openssl.cnf").write_text(
        """[req]
distinguished_name = subject
x509_extensions = ca
prompt = no
[subject]
CN = Gust Fixture CA
[ca]
basicConstraints = critical,CA:TRUE
keyUsage = critical,keyCertSign,cRLSign
[leaf]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature,keyEncipherment
extendedKeyUsage = serverAuth
subjectAltName = DNS:localhost,DNS:alt.localhost
[selfsigned]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature,keyEncipherment
extendedKeyUsage = serverAuth
subjectAltName = DNS:localhost,DNS:alt.localhost
""",
        encoding="utf-8",
    )
    # A separate config for `openssl ca`, which can backdate a certificate.
    (directory / "sign.cnf").write_text(
        """[ca]
default_ca = signer
[signer]
dir = .
database = index.txt
new_certs_dir = .
serial = serial.txt
default_md = sha256
policy = anything
unique_subject = no
[anything]
commonName = supplied
[leaf]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature,keyEncipherment
extendedKeyUsage = serverAuth
subjectAltName = DNS:localhost,DNS:alt.localhost
[wrong_name]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature,keyEncipherment
extendedKeyUsage = serverAuth
subjectAltName = DNS:not-localhost.invalid
""",
        encoding="utf-8",
    )
    (directory / "index.txt").write_text("")
    (directory / "serial.txt").write_text("10\n")

    def openssl(*args):
        result = subprocess.run(
            ["/usr/bin/openssl", *args],
            cwd=directory,
            capture_output=True,
            timeout=20,
        )
        if result.returncode:
            raise RuntimeError(result.stderr.decode(errors="replace"))

    openssl(
        "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "ca.key",
        "-out", "ca.pem", "-days", "2", "-config", "openssl.cnf",
    )
    openssl(
        "req", "-new", "-newkey", "rsa:2048", "-nodes", "-keyout", "server.key",
        "-out", "server.csr", "-subj", "/CN=localhost", "-config", "openssl.cnf",
    )
    openssl(
        "x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
        "-CAcreateserial", "-out", "server.pem", "-days", "2", "-sha256",
        "-extfile", "openssl.cnf", "-extensions", "leaf",
    )
    openssl("x509", "-in", "ca.pem", "-outform", "DER", "-out", "ca.der")

    # Valid chain, but the leaf names another host.
    openssl(
        "ca", "-config", "sign.cnf", "-batch", "-notext", "-cert", "ca.pem",
        "-keyfile", "ca.key", "-in", "server.csr", "-out", "wrong.pem",
        "-days", "2", "-extensions", "wrong_name",
    )
    # Valid chain and name, but the leaf expired years ago.
    openssl(
        "ca", "-config", "sign.cnf", "-batch", "-notext", "-cert", "ca.pem",
        "-keyfile", "ca.key", "-in", "server.csr", "-out", "expired.pem",
        "-startdate", "200101000000Z", "-enddate", "200102000000Z",
        "-extensions", "leaf",
    )
    # Right name, but signed by nobody the test trusts.
    openssl(
        "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "self.key",
        "-out", "self.pem", "-days", "2", "-subj", "/CN=localhost",
        "-config", "openssl.cnf", "-extensions", "selfsigned",
    )


def serve(certificate, key):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(certificate, key)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    worker = threading.Thread(target=server.serve_forever, daemon=True)
    worker.start()
    return server, worker


def main():
    with tempfile.TemporaryDirectory(prefix="gust-https-") as temporary:
        directory = Path(temporary)
        make_certificates(directory)
        servers = [
            serve(directory / "server.pem", directory / "server.key"),
            serve(directory / "wrong.pem", directory / "server.key"),
            serve(directory / "expired.pem", directory / "server.key"),
            serve(directory / "self.pem", directory / "self.key"),
        ]
        try:
            # Line 1: trusted port. Line 2: certificate directory. Then the wrong-name,
            # expired, and self-signed servers.
            print(servers[0][0].server_port, flush=True)
            print(directory, flush=True)
            for server, _worker in servers[1:]:
                print(server.server_port, flush=True)
            sys.stdin.read(1)
        finally:
            for server, worker in servers:
                server.shutdown()
                server.server_close()
                worker.join()


if __name__ == "__main__":
    main()
