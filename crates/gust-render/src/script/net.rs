//! The network bridge for `fetch`, `XMLHttpRequest` and friends.
//!
//! The renderer cannot open sockets. The page library describes a request with
//! `__gust.netSend` (or `netSendBytes` when it has a body); the embedder drains the queue
//! with [`ScriptState::take_net_requests`], performs the requests however it likes (the
//! current loader, or the pipeline's fetch API once it exists) and answers each with
//! [`ScriptState::complete_net_request`]. Response bodies stay in Rust; the library pulls
//! them in chunks with `netBody` when a body method asks for them.

use std::collections::HashMap;

use gust_js::Value;

use super::{call_entry, DocumentHost, ScriptState};
use crate::dom::Document;

const MAX_PENDING: usize = 256;
const MAX_BODY_BYTES: usize = 128 * 1024 * 1024;
/// Largest slice `netBody` hands back at once; the interpreter caps string size.
const CHUNK_CHARS: usize = 131_072;

/// A request the page started and the embedder must perform.
#[derive(Debug, Clone, PartialEq)]
pub struct NetRequest {
    pub id: u32,
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// `omit`, `same-origin` or `include`.
    pub credentials: String,
    /// `cors`, `no-cors`, `same-origin` or `navigate`.
    pub mode: String,
    /// `fetch`, `xhr` or `beacon`.
    pub kind: String,
}

/// The embedder's answer to a [`NetRequest`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NetResponse {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    /// The final URL after redirects; empty when it is the request's URL.
    pub url: String,
    pub body: Vec<u8>,
}

#[derive(Default)]
pub(super) struct NetState {
    requests: Vec<NetRequest>,
    aborts: Vec<u32>,
    bodies: HashMap<u32, Vec<u8>>,
    open: usize,
}

fn text(args: &[Value], index: usize) -> String {
    args.get(index).unwrap_or(&Value::Undefined).to_js_string()
}

fn id(args: &[Value], index: usize) -> Result<u32, String> {
    match args.get(index) {
        Some(Value::Number(n)) if *n >= 1.0 && *n <= f64::from(u32::MAX) => Ok(*n as u32),
        _ => Err("Invalid request id".into()),
    }
}

fn parse_headers(text: &str) -> Vec<(String, String)> {
    text.split('\n')
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_owned(), value.trim().to_owned()))
        .collect()
}

/// `netSend(id, method, url, headers, credentials, mode, kind)`; the body, when there is
/// one, arrives through [`send_with_body`].
pub(super) fn send(host: &mut DocumentHost<'_>, args: &[Value]) -> Result<Value, String> {
    queue(host, args, 0, Vec::new())
}

/// `netSendBytes(bytes, id, method, url, headers, credentials, mode, kind)`.
pub(super) fn send_with_body(
    host: &mut DocumentHost<'_>,
    args: &[Value],
    bytes: Vec<u8>,
) -> Result<Value, String> {
    queue(host, args, 1, bytes)
}

fn queue(
    host: &mut DocumentHost<'_>,
    args: &[Value],
    first: usize,
    body: Vec<u8>,
) -> Result<Value, String> {
    let net = &mut host.state.net;
    if net.open >= MAX_PENDING {
        return Err("Too many pending requests".into());
    }
    if body.len() > MAX_BODY_BYTES {
        return Err("Request body too large".into());
    }
    net.open += 1;
    net.requests.push(NetRequest {
        id: id(args, first)?,
        method: text(args, first + 1),
        url: text(args, first + 2),
        headers: parse_headers(&text(args, first + 3)),
        body,
        credentials: text(args, first + 4),
        mode: text(args, first + 5),
        kind: text(args, first + 6),
    });
    Ok(Value::Undefined)
}

/// `netAbort(id)`: the page no longer wants the answer.
pub(super) fn abort(host: &mut DocumentHost<'_>, args: &[Value]) -> Result<Value, String> {
    let request = id(args, 0)?;
    let net = &mut host.state.net;
    if let Some(position) = net.requests.iter().position(|item| item.id == request) {
        net.requests.remove(position);
        net.open = net.open.saturating_sub(1);
    } else {
        net.aborts.push(request);
    }
    Ok(Value::Undefined)
}

/// `netBodySize(id)`: the length in bytes of a completed response's body.
pub(super) fn body_size(host: &mut DocumentHost<'_>, args: &[Value]) -> Result<Value, String> {
    let length = host.state.net.bodies.get(&id(args, 0)?).map_or(0, Vec::len);
    Ok(Value::Number(length as f64))
}

/// `netBody(id, start)`: up to a chunk of the body from `start`, one char per byte.
pub(super) fn body(host: &mut DocumentHost<'_>, args: &[Value]) -> Result<Value, String> {
    let bytes = host
        .state
        .net
        .bodies
        .get(&id(args, 0)?)
        .map_or(&[][..], Vec::as_slice);
    let start = match args.get(1) {
        Some(Value::Number(n)) if *n >= 0.0 => *n as usize,
        _ => 0,
    }
    .min(bytes.len());
    let end = (start + CHUNK_CHARS).min(bytes.len());
    Ok(Value::String(
        bytes[start..end]
            .iter()
            .map(|byte| char::from(*byte))
            .collect(),
    ))
}

/// `netRelease(id)`: the library has read the body and no longer needs it.
pub(super) fn release(host: &mut DocumentHost<'_>, args: &[Value]) -> Result<Value, String> {
    host.state.net.bodies.remove(&id(args, 0)?);
    Ok(Value::Undefined)
}

fn headers_text(headers: &[(String, String)]) -> String {
    headers
        .iter()
        .map(|(name, value)| format!("{name}:{value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

impl ScriptState {
    /// Requests the page started since the last call, in order.
    pub fn take_net_requests(&mut self) -> Vec<NetRequest> {
        std::mem::take(&mut self.host.net.requests)
    }

    /// Ids of requests the page abandoned after the embedder had taken them.
    pub fn take_net_aborts(&mut self) -> Vec<u32> {
        let aborted = std::mem::take(&mut self.host.net.aborts);
        for request in &aborted {
            self.host.net.bodies.remove(request);
        }
        self.host.net.open = self.host.net.open.saturating_sub(aborted.len());
        aborted
    }

    /// Delivers the outcome of a request: a response, or a network error. Returns the
    /// errors the page's handlers threw.
    pub fn complete_net_request(
        &mut self,
        document: &mut Document,
        request: u32,
        outcome: Result<NetResponse, String>,
    ) -> Vec<String> {
        self.host.net.open = self.host.net.open.saturating_sub(1);
        let args = match outcome {
            Ok(response) => {
                self.host.net.bodies.insert(request, response.body);
                vec![
                    Value::Number(f64::from(request)),
                    Value::Number(f64::from(response.status)),
                    Value::String(response.status_text),
                    Value::String(headers_text(&response.headers)),
                    Value::String(response.url),
                    Value::Undefined,
                ]
            }
            Err(error) => vec![
                Value::Number(f64::from(request)),
                Value::Number(0.0),
                Value::String(String::new()),
                Value::String(String::new()),
                Value::String(String::new()),
                Value::String(error),
            ],
        };
        call_entry(self, document, "netDone", &args).1
    }

    /// Reports download progress for a request still in flight.
    pub fn progress_net_request(
        &mut self,
        document: &mut Document,
        request: u32,
        loaded: u64,
        total: u64,
    ) -> Vec<String> {
        let args = [
            Value::Number(f64::from(request)),
            Value::Number(loaded as f64),
            Value::Number(total as f64),
        ];
        call_entry(self, document, "netProgress", &args).1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_text_round_trips() {
        let headers = vec![
            ("content-type".to_owned(), "text/plain".to_owned()),
            ("x-a".to_owned(), "b: c".to_owned()),
        ];
        assert_eq!(parse_headers(&headers_text(&headers)), headers);
    }
}
