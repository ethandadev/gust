"""Temporary loopback HTTPS server for the Rust transport tests."""

import gzip
import http.server
from pathlib import Path
import ssl
import subprocess
import sys
import tempfile
import threading
import urllib.parse


CORS_LOG = []
CORS_LOCK = threading.Lock()
BODY = b"gust fixture\x00\xff\r\n"
SCRIPT = "print('Crossing 港');\n".encode("utf-8")
STYLESHEET = "body::before { content: '港'; }\n".encode("utf-8")
SCRIPT_LIMIT = 16 * 1024 * 1024
STYLESHEET_LIMIT = 2 * 1024 * 1024
ENFORCING_POLICIES = {
    "self": ["default-src 'none'; style-src  'self'; script-src 'none'"],
    "elem": ["style-src 'none'; STYLE-SRC-ELEM 'SELF'"],
    "elem-deny": ["default-src 'self'; style-src 'self'; style-src-elem 'none'"],
    "default": ["default-src 'self'"],
    "default-deny": ["default-src 'none'"],
    "ungoverned": ["script-src 'none'; style-src-attr 'none'"],
    "wildcard": ["style-src * https:"],
    "empty": ["style-src; default-src 'self'"],
    "first": ["style-src 'self'; STYLE-SRC 'none'"],
    "first-deny": ["style-src 'none'; STYLE-SRC 'self'"],
    "multiple": ["style-src 'self', default-src 'self'"],
    "multiple-deny": ["style-src 'self', default-src 'none'"],
    "repeated-deny": ["style-src 'self'", "style-src 'none'"],
    "sandbox": ["style-src 'self'; sandbox allow-same-origin"],
    "sandbox-deny": ["style-src 'self'; sandbox allow-scripts"],
    "malformed": ["style-src='self'"],
    "malformed-separator": ["style-src 'self', "],
    "malformed-source": ["style-src 'bogus 'self'"],
    "form-script-only": ["require-trusted-types-for 'script'", "script-src 'none'; base-uri 'self'"],
    "form-action": ["form-action 'none'"],
    "frame-only": ["frame-ancestors 'none'"],
    "connect-only": ["connect-src 'self'"],
    "connect-deny": ["connect-src 'none'"],
    "connect-override": ["default-src 'none'; CONNECT-SRC 'SELF'"],
    "connect-empty": ["default-src 'self'; connect-src"],
    "connect-wildcard": ["connect-src * wss:"],
    "connect-host": ["connect-src wss://localhost"],
    "connect-first": ["connect-src 'self'; connect-src 'none'"],
    "connect-multiple": ["connect-src 'self', default-src 'self'"],
    "connect-repeated-deny": ["connect-src 'self'", "default-src 'none'"],
    "connect-malformed-source": ["connect-src 'bogus 'self'"],
    "media-only": ["media-src 'self'"],
    "trusted-types": ["require-trusted-types-for 'script'"],
    "script-attr": ["script-src-attr 'none'"],
    "script-elem": ["frame-ancestors 'none'", "SCRIPT-SRC-ELEM 'none'"],
    "sandbox-scripts-allowed": ["sandbox allow-scripts allow-same-origin"],
    "form-sandbox": ["sandbox allow-same-origin"],
    "form-sandbox-opaque": ["sandbox allow-forms"],
    "form-sandbox-allowed": ["sandbox allow-forms allow-same-origin"],
}


class Handler(http.server.BaseHTTPRequestHandler):
    def html(self, status, body, headers=()):
        self.send_response(status)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        for name, value in headers:
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(body)

    def cors(self, body=b""):
        """/cors/<name>?acao=..&acac=..&acam=..&acah=..&maxage=..&expose=..&redirect=..&setcookie=..

        Answers with whatever CORS headers the query asks for and echoes what it saw, so tests can
        check both what the client sent and what it was allowed to read. /cors-log lists every
        request received since /cors-reset."""
        url = urllib.parse.urlsplit(self.path)
        query = {key: values[0] for key, values in urllib.parse.parse_qs(url.query).items()}
        origin = self.headers.get("Origin")
        with CORS_LOCK:
            CORS_LOG.append(
                f"{self.command} {url.path} origin={origin or ''} "
                f"cookie={self.headers.get('Cookie', '')} referer={self.headers.get('Referer', '')} "
                f"acrm={self.headers.get('Access-Control-Request-Method', '')} "
                f"acrh={self.headers.get('Access-Control-Request-Headers', '')}"
            )
        headers = []
        acao = query.get("acao")
        if acao is not None:
            headers.append(("Access-Control-Allow-Origin", origin or "" if acao == "origin" else acao))
        for key, name in (("acac", "Access-Control-Allow-Credentials"),
                          ("acam", "Access-Control-Allow-Methods"),
                          ("acah", "Access-Control-Allow-Headers"),
                          ("maxage", "Access-Control-Max-Age"),
                          ("expose", "Access-Control-Expose-Headers")):
            if key in query:
                headers.append((name, query[key]))
        headers.append(("X-Open", "open"))
        headers.append(("X-Secret", "secret"))
        if "setcookie" in query:
            headers.append(("Set-Cookie", query["setcookie"]))
        if self.command == "OPTIONS":
            self.html(int(query.get("pstatus", 204)), b"", headers)
            return
        if "redirect" in query:
            headers.append(("Location", query["redirect"]))
            self.html(int(query.get("rstatus", 302)), b"", headers)
            return
        if "js" in query:
            script = b"// cors script\n"
            self.send_response(200)
            self.send_header("Content-Type", query.get("ctype", "text/javascript"))
            self.send_header("Content-Length", str(len(script)))
            for name, value in headers:
                self.send_header(name, value)
            self.end_headers()
            self.wfile.write(script)
            return
        text = (f"{self.command} cookie={self.headers.get('Cookie', '')} origin={origin or ''} "
                f"referer={self.headers.get('Referer', '')} ct={self.headers.get('Content-Type', '')} "
                f"auth={self.headers.get('Authorization', '')} body={body.decode()}")
        self.html(200, text.encode(), headers)

    def do_OPTIONS(self):
        if self.path.startswith("/cors/"):
            self.cors()
        else:
            self.html(405, b"")

    def do_PUT(self):
        self.do_other()

    def do_DELETE(self):
        self.do_other()

    def do_PATCH(self):
        self.do_other()

    def do_other(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if self.path.startswith("/cors/"):
            self.cors(body)
        else:
            self.html(405, b"")

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if self.path.startswith("/cors/"):
            self.cors(body)
            return
        origin = f"https://localhost:{self.server.server_port}"
        if self.path == "/form-post" and self.headers.get("Origin") == origin and \
                self.headers.get("Content-Type") == "application/x-www-form-urlencoded" and \
                self.headers.get("Cookie") == "preflight=ready" and \
                body == b"email=test%40example.com&password=not-a-real-secret":
            self.html(303, b"", [("Location", "/form-session"),
                                 ("Set-Cookie", "session=test; Secure; HttpOnly; Path=/")])
        elif self.path == "/form-cross-origin":
            self.html(307, b"", [("Location", f"https://127.0.0.1:{self.server.server_port}/form-post")])
        else:
            self.html(401, b"Sign-in failed")

    def do_GET(self):
        if self.path.startswith("/cors/"):
            self.cors()
            return
        if self.path == "/cors-log":
            with CORS_LOCK:
                self.html(200, "\n".join(CORS_LOG).encode())
            return
        if self.path == "/cors-reset":
            with CORS_LOCK:
                CORS_LOG.clear()
            self.html(200, b"ok")
            return
        if self.path == "/form-start":
            self.html(200, b"<form method='post' action='/form-post'><input name='email'>"
                      b"<input name='password' type='password'><button>Sign in</button></form>",
                      [("Set-Cookie", "preflight=ready; Secure; HttpOnly; Path=/")])
            return
        if self.path == "/form-session":
            signed_in = "session=test" in self.headers.get("Cookie", "").split("; ")
            self.html(200 if signed_in else 401, b"Signed in" if signed_in else b"Sign-in required")
            return

        redirects = {
            "/redirect": "/content",
            "/loop": "/loop",
            "/downgrade": "http://127.0.0.1:1/",
            "/outside": "https://127.0.0.2:1/",
            "/script-redirect": "/assets/main.js",
            "/script-other-port": f"https://alt.localhost:{self.server.server_port}/assets/main.js",
            "/script-refused": "https://localhost:1/assets/main.js",
            "/stylesheet-redirect": "/assets/main.css",
            "/stylesheet-other-port": f"https://alt.localhost:{self.server.server_port}/assets/main.css",
        }
        if self.path in redirects:
            self.send_response(302)
            self.send_header("Location", redirects[self.path])
            self.send_header("Content-Length", "0")
            self.end_headers()
            return

        if self.path == "/assets/echo-cookie.js":
            body = ("// cookie: " + self.headers.get("Cookie", "") + "\n").encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/javascript")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return

        if self.path.startswith("/assets/"):
            self.send_subresource()
            return

        # Cookie routes. Every host name the fixture answers to serves them, so a test can set
        # cookies on localhost and on alt.localhost (a different site) separately.
        if self.path == "/cookie-set":
            self.html(200, b"set", [
                ("Set-Cookie", "plain=1; Path=/"),
                ("Set-Cookie", "strict=2; Path=/; SameSite=Strict"),
                ("Set-Cookie", "open=3; Path=/; SameSite=None; Secure"),
                ("Set-Cookie", "hidden=4; Path=/; HttpOnly"),
                ("Set-Cookie", "dated=5; Path=/; Expires=Wed, 21 Oct 2037 07:28:00 GMT"),
                ("Set-Cookie", "__Host-pinned=6; Path=/; Secure"),
                ("Set-Cookie", "__Secure-bad=7; Path=/"),
                ("Set-Cookie", "wide=8; Path=/; Domain=com"),
            ])
            return
        if self.path == "/cookie-echo":
            self.html(200, self.headers.get("Cookie", "").encode())
            return
        if self.path in ("/cookie-redirect", "/cookie-cross"):
            target = "/cookie-echo"
            if self.path == "/cookie-cross":
                target = f"https://alt.localhost:{self.server.server_port}/cookie-echo"
            self.send_response(302)
            self.send_header("Location", target)
            self.send_header("Set-Cookie", "hop=1; Path=/; SameSite=Lax")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return

        if self.path == "/echo-headers":
            body = "".join(f"{name}: {value}\n" for name, value in self.headers.items()).encode()
            self.html(200, body)
            return

        self.send_response(404 if self.path == "/missing" else 200)
        self.send_header("Content-Type", "application/octet-stream")
        if self.path.startswith("/csp/"):
            name = self.path.split("/", 2)[2]
            if name == "report-only":
                self.send_header("Content-Security-Policy-Report-Only", "default-src 'none'")
            for policy in ENFORCING_POLICIES.get(name, []):
                self.send_header("Content-Security-Policy", policy)
        length = {"/oversized": 32 * 1024 * 1024 + 1, "/truncated": 1024}.get(
            self.path, len(BODY)
        )
        self.send_header("Content-Length", str(length))
        self.end_headers()
        if self.path != "/oversized":
            self.wfile.write(BODY)

    def send_subresource(self):
        name = Path(self.path).stem
        stylesheet = self.path.endswith(".css")
        limit = STYLESHEET_LIMIT if stylesheet else SCRIPT_LIMIT
        body = STYLESHEET if stylesheet else SCRIPT
        media_type = "Text/CSS" if stylesheet else "Text/JavaScript"
        mime = f"{media_type}; charset=utf-8"
        status = 200
        length = None
        encoding = None
        if name == "missing":
            status = 404
        elif name == "plain":
            mime = "text/plain"
        elif name == "quoted-mime":
            mime = f'{media_type}; note="a,b"'
        elif name == "combined-mime":
            mime = f"{media_type}; charset=utf-8, text/html"
        elif name == "no-mime":
            mime = None
        elif name == "bad-utf8":
            body = b"\xff"
        elif name == "oversized":
            body = b""
            length = limit + 1
        elif name == "small-compressed":
            body = gzip.compress(body)
            encoding = "gzip"
        elif name == "large-compressed":
            body = gzip.compress(b"x" * (limit + 1))
            encoding = "gzip"
        elif name == "max-compressed":
            body = gzip.compress(b"x" * limit)
            encoding = "gzip"

        self.send_response(status)
        if mime is not None:
            self.send_header("Content-Type", mime)
        if encoding is not None:
            self.send_header("Content-Encoding", encoding)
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
""",
        encoding="utf-8",
    )

    def openssl(*args):
        result = subprocess.run(
            ["/usr/bin/openssl", *args],
            cwd=directory,
            capture_output=True,
            timeout=10,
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


def main():
    with tempfile.TemporaryDirectory(prefix="gust-https-") as temporary:
        directory = Path(temporary)
        make_certificates(directory)
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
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
