"""Temporary loopback HTTPS server for the Rust transport tests."""

import gzip
import http.server
from pathlib import Path
import ssl
import subprocess
import sys
import tempfile
import threading


BODY = b"gust fixture\x00\xff\r\n"
SCRIPT = "print('Crossing 港');\n".encode("utf-8")
SCRIPT_LIMIT = 256 * 1024


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        redirects = {
            "/redirect": "/content",
            "/loop": "/loop",
            "/downgrade": "http://127.0.0.1:1/",
            "/outside": "https://127.0.0.2:1/",
            "/script-redirect": "/assets/main.js",
            "/script-other-port": "https://localhost:1/assets/main.js",
        }
        if self.path in redirects:
            self.send_response(302)
            self.send_header("Location", redirects[self.path])
            self.send_header("Content-Length", "0")
            self.end_headers()
            return

        if self.path.startswith("/assets/"):
            self.send_script()
            return

        self.send_response(404 if self.path == "/missing" else 200)
        self.send_header("Content-Type", "application/octet-stream")
        length = {"/oversized": 32 * 1024 * 1024 + 1, "/truncated": 1024}.get(
            self.path, len(BODY)
        )
        self.send_header("Content-Length", str(length))
        self.end_headers()
        if self.path != "/oversized":
            self.wfile.write(BODY)

    def send_script(self):
        body = SCRIPT
        mime = "Text/JavaScript; charset=utf-8"
        status = 200
        length = None
        encoding = None
        if self.path == "/assets/missing.js":
            status = 404
        elif self.path == "/assets/plain.js":
            mime = "text/plain"
        elif self.path == "/assets/quoted-mime.js":
            mime = 'text/javascript; note="a,b"'
        elif self.path == "/assets/combined-mime.js":
            mime = "text/javascript; charset=utf-8, text/html"
        elif self.path == "/assets/no-mime.js":
            mime = None
        elif self.path == "/assets/bad-utf8.js":
            body = b"\xff"
        elif self.path == "/assets/oversized.js":
            body = b""
            length = SCRIPT_LIMIT + 1
        elif self.path == "/assets/small-compressed.js":
            body = gzip.compress(body)
            encoding = "gzip"
        elif self.path == "/assets/large-compressed.js":
            body = gzip.compress(b"x" * (SCRIPT_LIMIT + 1))
            encoding = "gzip"
        elif self.path == "/assets/max-compressed.js":
            body = gzip.compress(b"x" * SCRIPT_LIMIT)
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
subjectAltName = DNS:localhost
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
