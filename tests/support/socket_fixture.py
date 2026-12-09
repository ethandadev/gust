"""TLS WebSocket echo fixture with an exact Origin check."""

import base64
import hashlib
import http.server
from pathlib import Path
import ssl
import struct
import sys
import tempfile
import threading

from https_fixture import make_certificates


ORIGIN = "https://page.example:8443"
GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
LIMIT = 1024 * 1024


def read_frame(stream):
    header = stream.read(2)
    if len(header) < 2:
        return None, b""
    opcode, length = header
    assert opcode & 0x80, "expected one final frame"
    assert length & 0x80, "expected client masking"
    length &= 0x7f
    if length == 126:
        length = struct.unpack("!H", stream.read(2))[0]
    elif length == 127:
        length = struct.unpack("!Q", stream.read(8))[0]
    assert length <= LIMIT
    mask = stream.read(4)
    payload = stream.read(length)
    return opcode & 0x0f, bytes(byte ^ mask[index % 4] for index, byte in enumerate(payload))


def send_frame(stream, opcode, payload):
    length = len(payload)
    if length >= 65536:
        header = b"\x7f" + struct.pack("!Q", length)
    elif length >= 126:
        header = b"\x7e" + struct.pack("!H", length)
    else:
        header = bytes([length])
    stream.write(bytes([0x80 | opcode]) + header + payload)


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        self.close_connection = True
        if self.path == "/redirect":
            self.send_response(302)
            self.send_header("Location", "/echo")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        origins = {"/idn": "https://xn--bcher-kva.example", "/ipv6": "https://[2001:db8::1]"}
        routes = {"/echo?ok=1", "/echo", "/oversized", *origins}
        if self.path not in routes or self.headers.get_all("Origin") != [origins.get(self.path, ORIGIN)]:
            self.send_error(403)
            return
        key = self.headers.get("Sec-WebSocket-Key")
        if self.headers.get("Upgrade", "").lower() != "websocket" or key is None:
            self.send_error(400)
            return
        accept = base64.b64encode(hashlib.sha1((key + GUID).encode("ascii")).digest())
        self.send_response(101)
        self.send_header("Upgrade", "websocket")
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", accept.decode("ascii"))
        self.end_headers()
        self.connection.settimeout(5)
        try:
            if self.path == "/oversized":
                send_frame(self.wfile, 2, b"x" * (LIMIT + 1))
                return
            while True:
                opcode, payload = read_frame(self.rfile)
                if opcode is None:
                    return
                if opcode == 8:
                    send_frame(self.wfile, opcode, payload)
                    return
                if opcode == 1 and payload == b"close":
                    send_frame(self.wfile, 8, struct.pack("!H", 1000))
                    return
                send_frame(self.wfile, opcode, payload)
        except OSError:
            return

    def log_message(self, *_args):
        pass


def main():
    with tempfile.TemporaryDirectory(prefix="gust-wss-") as temporary:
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
