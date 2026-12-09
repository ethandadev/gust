use super::{Event, Message, Socket, MAX_MESSAGE_BYTES};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const ORIGIN: &str = "HTTPS://PAGE.EXAMPLE:8443/";

struct FixtureProcess(Child);

impl Drop for FixtureProcess {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

struct Fixture {
    _process: FixtureProcess,
    port: u16,
    ca_der: Vec<u8>,
}

impl Fixture {
    fn start() -> Self {
        let script =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/support/socket_fixture.py");
        let mut process = FixtureProcess(
            Command::new("python3")
                .env("PYTHONDONTWRITEBYTECODE", "1")
                .arg(script)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("start the WSS fixture"),
        );
        let output = BufReader::new(process.0.stdout.take().expect("fixture stdout"));
        let mut lines = output.lines();
        let port = lines.next().unwrap().unwrap().parse().unwrap();
        let directory = PathBuf::from(lines.next().unwrap().unwrap());
        Self {
            _process: process,
            port,
            ca_der: std::fs::read(directory.join("ca.der")).expect("read fixture root"),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("wss://localhost:{}{path}", self.port)
    }

    fn connect(&self, path: &str, origin: &str) -> Result<Socket, String> {
        Socket::connect_inner(&self.url(path), origin, &self.ca_der)
    }
}

#[test]
fn rejects_invalid_endpoints_and_origins() {
    for url in [
        "",
        "relative",
        "ws://localhost",
        "https://localhost",
        "wss:///no-host",
        "wss://user:pass@localhost",
        "wss://localhost/#fragment",
        "wss://localhost:0",
        "wss://localhost:/",
        "wss://a%2Fb/",
        "wss://localhost:65536",
        "wss://localhost\\other/",
    ] {
        assert!(
            Socket::connect(url, ORIGIN)
                .unwrap_err()
                .contains("absolute WSS URL"),
            "accepted invalid URL {url:?}"
        );
    }
    for origin in [
        "",
        "null",
        "http://example.com",
        "https://example.com/path",
        "https://example.com/?query",
        "https://example.com/\r\n",
    ] {
        assert!(
            Socket::connect("wss://localhost", origin)
                .unwrap_err()
                .contains("HTTPS document origin"),
            "accepted invalid origin {origin:?}"
        );
    }
}

#[test]
fn verified_upgrade_origin_echo_limits_and_close() {
    let fixture = Fixture::start();
    assert!(Socket::connect(&fixture.url("/echo"), ORIGIN).is_err());
    assert!(fixture.connect("/echo", "https://wrong.example").is_err());
    assert!(fixture.connect("/redirect", ORIGIN).is_err());
    for (path, origin) in [
        ("/idn", "https://bücher.example:443/"),
        ("/ipv6", "https://[2001:DB8::1]:443"),
    ] {
        fixture.connect(path, origin).unwrap().close();
    }

    let mut socket = fixture
        .connect("/echo?ok=1", ORIGIN)
        .expect("verified WSS upgrade");
    assert!(socket
        .send(&Message::Binary(vec![0; MAX_MESSAGE_BYTES + 1]))
        .unwrap_err()
        .contains("1 MiB"));
    for message in [
        Message::Text("Hello 港".into()),
        Message::Text(String::new()),
        Message::Binary(vec![0, 0xff, 0x42]),
    ] {
        socket.send(&message).unwrap();
        assert_eq!(socket.receive().unwrap(), Event::Message(message));
    }
    socket.send(&Message::Text("close".into())).unwrap();
    assert_eq!(socket.receive().unwrap(), Event::Closed(1000));
    socket.close();
    assert!(socket.receive().is_err());

    let mut oversized = fixture.connect("/oversized", ORIGIN).unwrap();
    assert!(oversized.receive().is_err());
    assert!(oversized.receive().unwrap_err().contains("closed"));
}
