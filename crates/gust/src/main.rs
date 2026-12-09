//! The `gust` binary: the command-line tools, the browser app and the renderer service.
//!
//! The same executable plays three roles depending on its name: `Gust` is the AppKit browser,
//! `GustRenderer` is the sandboxed XPC renderer, and anything else is the command-line tool.
//! `apple.rs` holds the Rust side of the Objective-C boundary (see `docs/ARCHITECTURE.md`).

mod apple;
mod report;

use gust_js as js;
use gust_net::{net, socket};
use gust_render as render;
use std::env;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

const DEFAULT_URL: &str = "https://example.com/";
const USAGE: &str = "Usage: gust js <script-file>\n       gust fetch <https-url>\n       gust report <https-url>\n       gust browse [https-url]\n       gust socket <wss-url> <https-origin> [text]\n       gust measure <html-file> [width height scale]\n       gust screenshot <html-file> <png-file> [width height scale]\n       gust session <html-file> [width height scale]";

fn main() -> ExitCode {
    let started = Instant::now();
    match run(started) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("gust: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(started: Instant) -> Result<(), String> {
    let executable = env::current_exe().map_err(|error| error.to_string())?;
    let name = executable.file_name().and_then(|name| name.to_str());
    let bundled = name == Some("Gust");

    if name == Some("GustRenderer") {
        return apple::run_renderer();
    }

    // env::args() panics on an argument that is not valid Unicode.
    let args = env::args_os()
        .skip(1)
        .map(|argument| {
            argument
                .into_string()
                .map_err(|_| "arguments must be valid UTF-8".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    match args.as_slice() {
        [command, path] if command == "js" => javascript(path),
        [command, url] if command == "fetch" => fetch(url, started),
        [command, url] if command == "report" => report::run(url),
        [command, url, origin, payload @ ..] if command == "socket" && payload.len() <= 1 => {
            verify_socket(url, origin, payload.first().map(String::as_str))
        }
        [command, path, ..] if command == "measure" => headless(path, None, &args[2..], started),
        [command, path, png, ..] if command == "screenshot" => {
            headless(path, Some(png), &args[3..], started)
        }
        [command, path, ..] if command == "session" => snapshot_session(path, &args[2..]),
        [command] if command == "browse" => browse(&executable, bundled, DEFAULT_URL, started),
        [command, url] if command == "browse" => browse(&executable, bundled, url, started),
        [command, path] if command == "verify-renderer" && bundled => apple::verify_renderer(path),
        [command] if command == "verify-page-socket" && bundled => apple::verify_page_socket(),
        [command, path] if command == "verify-mse" && bundled => apple::verify_mse(path),
        [command] if command == "verify-live-import" && bundled => apple::verify_live_import(),
        [] if bundled => apple::run_browser(DEFAULT_URL, started.elapsed()),
        [] => {
            println!("{USAGE}");
            Ok(())
        }
        [help] if help == "--help" || help == "-h" => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

fn verify_socket(url: &str, origin: &str, text: Option<&str>) -> Result<(), String> {
    let mut connection = socket::Socket::connect(url, origin)?;
    if let Some(text) = text {
        connection.send(&socket::Message::Text(text.to_owned()))?;
    }
    match connection.receive()? {
        socket::Event::Message(socket::Message::Text(message)) => println!("{message}"),
        socket::Event::Message(socket::Message::Binary(bytes)) => {
            println!("{} binary bytes", bytes.len())
        }
        socket::Event::Closed(code) => return Err(format!("peer closed with code {code}")),
    }
    Ok(())
}

struct ScriptShell;

impl js::Host for ScriptShell {
    fn get_global(&mut self, name: &str) -> Result<Option<js::Value>, String> {
        Ok(match name {
            "print" => Some(js::Value::HostFunction(1)),
            "console" => Some(js::Value::HostObject(1)),
            _ => None,
        })
    }

    fn get(&mut self, object: u64, name: &str) -> Result<js::Value, String> {
        Ok(if object == 1 && name == "log" {
            js::Value::HostFunction(1)
        } else {
            js::Value::Undefined
        })
    }

    fn call(
        &mut self,
        function: u64,
        _: js::Value,
        args: &[js::Value],
    ) -> Result<js::Value, String> {
        if function != 1 {
            return Err("unavailable shell function".into());
        }
        let mut stdout = io::stdout().lock();
        for (index, value) in args.iter().enumerate() {
            if index > 0 {
                write!(stdout, " ").map_err(|error| error.to_string())?;
            }
            write!(stdout, "{}", value.to_js_string()).map_err(|error| error.to_string())?;
        }
        writeln!(stdout).map_err(|error| error.to_string())?;
        Ok(js::Value::Undefined)
    }
}

fn javascript(path: &str) -> Result<(), String> {
    let source = std::fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))?;
    let mut realm = js::Realm::new();
    let mut host = ScriptShell;
    let result = realm.eval(&source, &mut host);
    let errors = realm.drain_jobs(&mut host);
    result.map_err(|error| error.to_string())?;
    if let Some(error) = errors.first() {
        return Err(error.to_string());
    }
    Ok(())
}

fn fetch(url: &str, started: Instant) -> Result<(), String> {
    let before_fetch = Instant::now();
    let response = net::fetch(url)?;
    let fetch_time = before_fetch.elapsed();
    if env::var_os("GUST_TIMING").as_deref() == Some(std::ffi::OsStr::new("1")) {
        let cache = match response.cache {
            net::CacheState::Network => "network",
            net::CacheState::Fresh => "fresh",
            net::CacheState::Revalidated => "revalidated",
        };
        eprintln!(
            "GUST_NET {{\"protocol\":\"{}\",\"cache\":\"{cache}\"}}",
            response.protocol.escape_default()
        );
    }
    if !(200..300).contains(&response.status) {
        return Err(format!("HTTP {} from {}", response.status, response.url));
    }
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(&response.body)
        .and_then(|()| stdout.flush())
        .map_err(|error| error.to_string())?;

    let mut fields = Vec::with_capacity(3);
    if let Some(headers) = response.headers_elapsed {
        fields.push(("headers_ns", nanos(headers)));
    }
    fields.extend([
        ("fetch_ns", nanos(fetch_time)),
        ("total_ns", nanos(started.elapsed())),
    ]);
    timing(&fields);
    Ok(())
}

fn viewport(args: &[String]) -> Result<(u32, u32, f64), String> {
    Ok(match args {
        [] => (800, 600, 1.0),
        [width, height, scale] => (
            width.parse().map_err(|_| "invalid width")?,
            height.parse().map_err(|_| "invalid height")?,
            scale.parse().map_err(|_| "invalid scale")?,
        ),
        _ => return Err(USAGE.into()),
    })
}

fn snapshot_session(path: &str, args: &[String]) -> Result<(), String> {
    let (width, height, scale) = viewport(args)?;
    let input = std::fs::read(path).map_err(|error| format!("{path}: {error}"))?;
    let mut document = render::RenderDocument::new(&input, true)?;
    if !document.script_errors().is_empty() {
        return Err(document.script_errors().join("\n"));
    }

    let mut hits: Vec<render::HitRegion> = Vec::new();
    let mut has_frame = false;
    let mut stdout = io::stdout().lock();
    write_reply(&mut stdout, "READY")?;
    for command in io::stdin().lock().lines() {
        let command = command.map_err(|error| error.to_string())?;
        document.run_due_timers();
        if command == "quit" {
            return Ok(());
        }
        let result = (|| {
            let (action, arguments) = command.split_once(' ').ok_or("expected paint or click")?;
            let output = match action {
                "paint" => arguments,
                "click" if has_frame => {
                    let mut input = arguments.splitn(3, ' ');
                    let mut coordinate = || {
                        input
                            .next()
                            .and_then(|value| value.parse::<f64>().ok())
                            .filter(|value| value.is_finite())
                            .ok_or("expected a finite CSS coordinate")
                    };
                    let (x, y) = (coordinate()?, coordinate()?);
                    let output = input
                        .next()
                        .filter(|value| !value.is_empty())
                        .ok_or("missing output file")?;
                    let hit = hits
                        .iter()
                        .rev()
                        .find(|hit| {
                            x >= hit.x
                                && x < hit.x + hit.width
                                && y >= hit.y
                                && y < hit.y + hit.height
                        })
                        .ok_or("no click target at those coordinates")?;
                    document.click(hit.element, true);
                    output
                }
                "click" => return Err("paint the document before clicking".into()),
                _ => return Err("expected paint or click".into()),
            };
            let frame = document.paint(width, height, scale)?;
            hits = frame.hits;
            has_frame = true;
            apple::write_png(output, &frame.pixels, width, height)
        })();
        match result {
            Ok(()) => write_reply(&mut stdout, "OK")?,
            Err(error) => write_reply(
                &mut stdout,
                &format!("ERROR {}", error.replace(['\r', '\n'], " ")),
            )?,
        }
    }
    Ok(())
}

fn write_reply(stdout: &mut impl Write, reply: &str) -> Result<(), String> {
    writeln!(stdout, "{reply}")
        .and_then(|()| stdout.flush())
        .map_err(|error| error.to_string())
}

fn headless(
    path: &str,
    png: Option<&str>,
    args: &[String],
    started: Instant,
) -> Result<(), String> {
    let (width, height, scale) = viewport(args)?;
    let input = std::fs::read(path).map_err(|error| format!("{path}: {error}"))?;
    let before_render = Instant::now();
    let document = render::RenderDocument::new(&input, true)?;
    for error in document.script_errors() {
        eprintln!("page script: {error}");
    }
    let frame = document.paint(width, height, scale)?;
    let render_time = before_render.elapsed();
    let png_time = if let Some(png) = png {
        let before = Instant::now();
        apple::write_png(png, &frame.pixels, width, height)?;
        Some(before.elapsed())
    } else {
        None
    };
    println!(
        "Rendered {width}×{height}, {} bytes, {} links",
        frame.pixels.len(),
        frame.links.len()
    );
    let trace = frame.timings;
    let mut fields = vec![
        ("parse_ns", nanos(trace.parse)),
        ("script_ns", nanos(trace.script)),
        ("style_ns", nanos(trace.style)),
        ("layout_ns", nanos(trace.layout)),
        ("raster_ns", nanos(trace.raster)),
        ("render_ns", nanos(render_time)),
        ("total_ns", nanos(started.elapsed())),
    ];
    if let Some(png_time) = png_time {
        fields.push(("png_ns", nanos(png_time)));
    }
    timing(&fields);
    Ok(())
}

fn browse(executable: &Path, bundled: bool, url: &str, started: Instant) -> Result<(), String> {
    if bundled {
        return apple::run_browser(url, started.elapsed());
    }

    let bundle = executable.with_file_name("Gust.app");
    if !bundle.is_dir() {
        return Err("build the macOS app with ./tools/package/package.sh first".into());
    }
    let mut command = Command::new("/usr/bin/open");
    command.arg("-n").arg(&bundle);
    if env::var_os("GUST_TIMING").as_deref() == Some(std::ffi::OsStr::new("1")) {
        command.args(["--env", "GUST_TIMING=1"]);
    }
    let status = command
        .args(["--args", "browse", url])
        .status()
        .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("could not launch {}", bundle.display()))
    }
}

pub(crate) fn nanos(duration: Duration) -> u64 {
    duration.as_nanos().min(u128::from(u64::MAX)) as u64
}

fn timing(fields: &[(&str, u64)]) {
    if env::var_os("GUST_TIMING").as_deref() != Some(std::ffi::OsStr::new("1")) {
        return;
    }
    let fields = fields
        .iter()
        .map(|(name, value)| format!("\"{name}\":{value}"))
        .collect::<Vec<_>>()
        .join(",");
    eprintln!("GUST_TIMING {{{fields}}}");
}
