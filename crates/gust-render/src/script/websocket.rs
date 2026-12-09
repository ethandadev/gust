use super::*;

pub(super) const CONSTRUCTOR: u64 = 56;
pub(super) const SEND: u64 = 57;
pub(super) const CLOSE: u64 = 58;

const OBJECT_START: u64 = WINDOW + 1024;
const MAX_SOCKETS: usize = 256;
const MAX_ACTIVE: usize = 16;
const MAX_COMMANDS: usize = 32;
const MAX_TEXT_BYTES: usize = 64 * 1024;
const MAX_URL_BYTES: usize = 8192;

#[derive(Debug, PartialEq, Eq)]
pub enum WebSocketCommand {
    Open { id: u32, url: String },
    Send { id: u32, text: String },
    Close { id: u32, code: u16, reason: String },
}

#[derive(Debug, PartialEq, Eq)]
pub enum WebSocketEvent {
    Open,
    Message(String),
    Error,
    Close {
        code: u16,
        reason: String,
        was_clean: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadyState {
    Connecting,
    Open,
    Closing,
    Closed,
}

struct Socket {
    url: String,
    ready_state: ReadyState,
}

#[derive(Default)]
pub(super) struct Sockets {
    entries: Vec<Socket>,
    commands: Vec<WebSocketCommand>,
}

impl Sockets {
    pub(super) fn id(&self, object: u64) -> Option<u32> {
        let id = object.checked_sub(OBJECT_START)?;
        (id < self.entries.len() as u64).then_some(id as u32)
    }

    pub(super) fn construct(&mut self, args: &[Value]) -> Result<Value, String> {
        let url = args
            .first()
            .ok_or("WebSocket requires a URL")?
            .to_js_string();
        let authority = url
            .get(..6)
            .filter(|scheme| scheme.eq_ignore_ascii_case("wss://"))
            .map(|_| url[6..].split(['/', '?', '#']).next().unwrap_or(""));
        if url.len() > MAX_URL_BYTES
            || url.contains(['#', '\\'])
            || url.chars().any(|ch| ch.is_whitespace() || ch.is_control())
            || !authority.is_some_and(|host| !host.is_empty() && !host.contains('@'))
        {
            return Err("Expected an absolute WSS URL without credentials or a fragment".into());
        }
        if !matches!(args.get(1), None | Some(Value::Undefined)) {
            return Err("WebSocket subprotocol selection is unavailable".into());
        }
        if self.entries.len() >= MAX_SOCKETS
            || self
                .entries
                .iter()
                .filter(|socket| socket.ready_state != ReadyState::Closed)
                .count()
                >= MAX_ACTIVE
        {
            return Err("WebSocket limit exceeded".into());
        }
        let id = self.entries.len() as u32;
        self.queue(WebSocketCommand::Open {
            id,
            url: url.clone(),
        })?;
        self.entries.push(Socket {
            url,
            ready_state: ReadyState::Connecting,
        });
        Ok(Value::HostObject(OBJECT_START + u64::from(id)))
    }

    pub(super) fn get(&self, id: u32, key: &str) -> Value {
        let socket = &self.entries[id as usize];
        match key {
            "url" => string(&socket.url),
            "readyState" => Value::Number(socket.ready_state as u8 as f64),
            "protocol" | "extensions" => string(""),
            "send" => Value::HostFunction(SEND),
            "close" => Value::HostFunction(CLOSE),
            "addEventListener" => Value::HostFunction(ADD_LISTENER),
            "removeEventListener" => Value::HostFunction(REMOVE_LISTENER),
            "onopen" | "onmessage" | "onerror" | "onclose" => Value::Null,
            _ => constant(key),
        }
    }

    pub(super) fn send(&mut self, id: u32, args: &[Value]) -> Result<Value, String> {
        match self.entries[id as usize].ready_state {
            ReadyState::Connecting => return Err("WebSocket is still connecting".into()),
            ReadyState::Closing | ReadyState::Closed => return Ok(Value::Undefined),
            ReadyState::Open => {}
        }
        let Some(Value::String(text)) = args.first() else {
            return Err("WebSocket.send requires text".into());
        };
        if text.len() > MAX_TEXT_BYTES {
            return Err("WebSocket text exceeds the message size limit".into());
        }
        self.queue(WebSocketCommand::Send {
            id,
            text: text.clone(),
        })?;
        Ok(Value::Undefined)
    }

    pub(super) fn close(&mut self, id: u32, args: &[Value]) -> Result<Value, String> {
        let code = match args.first() {
            None | Some(Value::Undefined) => 1000,
            Some(Value::Number(code))
                if code.fract() == 0.0 && (*code == 1000.0 || (3000.0..=4999.0).contains(code)) =>
            {
                *code as u16
            }
            _ => return Err("Invalid WebSocket close code".into()),
        };
        let reason = match args.get(1) {
            None | Some(Value::Undefined) => String::new(),
            Some(value) => value.to_js_string(),
        };
        if reason.len() > 123 {
            return Err("WebSocket close reason exceeds 123 bytes".into());
        }
        if matches!(
            self.entries[id as usize].ready_state,
            ReadyState::Connecting | ReadyState::Open
        ) {
            self.queue(WebSocketCommand::Close { id, code, reason })?;
            self.entries[id as usize].ready_state = ReadyState::Closing;
        }
        Ok(Value::Undefined)
    }

    fn queue(&mut self, command: WebSocketCommand) -> Result<(), String> {
        if self.commands.len() >= MAX_COMMANDS {
            return Err("WebSocket command queue is full".into());
        }
        self.commands.push(command);
        Ok(())
    }
}

pub(super) fn constant(key: &str) -> Value {
    let state = match key {
        "CONNECTING" => ReadyState::Connecting,
        "OPEN" => ReadyState::Open,
        "CLOSING" => ReadyState::Closing,
        "CLOSED" => ReadyState::Closed,
        _ => return Value::Undefined,
    };
    Value::Number(state as u8 as f64)
}

impl ScriptState {
    pub fn drain_websocket_commands(&mut self) -> Vec<WebSocketCommand> {
        std::mem::take(&mut self.host.sockets.commands)
    }

    pub fn dispatch_websocket_event(
        &mut self,
        document: &mut Document,
        id: u32,
        event: WebSocketEvent,
    ) -> Vec<String> {
        let Some(socket) = self.host.sockets.entries.get_mut(id as usize) else {
            return Vec::new();
        };
        let (name, mut properties) = match event {
            WebSocketEvent::Open if socket.ready_state == ReadyState::Connecting => {
                socket.ready_state = ReadyState::Open;
                ("open", Vec::new())
            }
            WebSocketEvent::Message(text) if socket.ready_state == ReadyState::Open => {
                ("message", vec![("data", Value::String(text))])
            }
            WebSocketEvent::Error if socket.ready_state != ReadyState::Closed => {
                ("error", Vec::new())
            }
            WebSocketEvent::Close {
                code,
                reason,
                was_clean,
            } if socket.ready_state != ReadyState::Closed => {
                socket.ready_state = ReadyState::Closed;
                (
                    "close",
                    vec![
                        ("code", Value::Number(f64::from(code))),
                        ("reason", Value::String(reason)),
                        ("wasClean", Value::Bool(was_clean)),
                    ],
                )
            }
            _ => return Vec::new(),
        };
        let target = OBJECT_START + u64::from(id);
        let receiver = Value::HostObject(target);
        let listeners: Vec<_> = self
            .host
            .listeners
            .iter()
            .filter(|item| item.target == target && item.name == name)
            .cloned()
            .collect();
        let handler = self
            .host
            .expandos
            .get(&(target, format!("on{name}")))
            .cloned();
        let handler =
            handler.filter(|value| matches!(value, Value::Object(_) | Value::HostFunction(_)));
        if listeners.is_empty() && handler.is_none() {
            return Vec::new();
        }

        properties.extend([
            ("type", string(name)),
            ("target", receiver.clone()),
            ("currentTarget", receiver.clone()),
            ("isTrusted", Value::Bool(true)),
        ]);
        let event = match self.realm.host_record(&properties) {
            Ok(event) => event,
            Err(error) => return vec![error.to_string()],
        };
        let mut host = DocumentHost {
            document,
            state: &mut self.host,
        };
        let mut errors = Vec::new();
        for listener in listeners {
            if !host.state.listeners.contains(&listener) {
                continue;
            }
            if let Err(error) = self.realm.call(
                listener.callback,
                receiver.clone(),
                std::slice::from_ref(&event),
                &mut host,
            ) {
                errors.push(error.to_string());
            }
        }
        if let Some(handler) = handler {
            if let Err(error) = self.realm.call(handler, receiver, &[event], &mut host) {
                errors.push(error.to_string());
            }
        }
        flush_microtasks(&mut self.realm, &mut host, &mut errors);
        errors
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn websocket_events_enter_the_owner_realm_and_queue_text_commands() {
        let mut document = Document::parse(
            br#"<p id="result"></p><script>
                let sink = document.getElementById('result');
                let ws = new window.WebSocket('wss://example.test/chat');
                sink.textContent = (ws instanceof WebSocket) + ':' + (ws.readyState === WebSocket.CONNECTING);
                ws.addEventListener('open', function(event) {
                    sink.textContent += ':' + (event.target === ws && this === ws && ws.readyState === ws.OPEN);
                    ws.send('ping');
                });
                ws.onmessage = function(event) {
                    queueMicrotask(function() { sink.textContent += ':' + event.data; });
                    ws.close(3001, 'done');
                };
                ws.onerror = function(event) { sink.textContent += ':' + event.type; };
                ws.onclose = function(event) {
                    sink.textContent += ':' + ws.readyState + ':' + event.code + ':' + event.reason + ':' + event.wasClean;
                };
            </script>"#,
        )
        .unwrap();
        let scripts = document.scripts();
        let (mut scripts, errors) = run(&mut document, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            scripts.drain_websocket_commands(),
            vec![WebSocketCommand::Open {
                id: 0,
                url: "wss://example.test/chat".into()
            },]
        );
        assert!(scripts
            .dispatch_websocket_event(&mut document, 0, WebSocketEvent::Open)
            .is_empty());
        assert_eq!(
            scripts.drain_websocket_commands(),
            vec![WebSocketCommand::Send {
                id: 0,
                text: "ping".into()
            },]
        );
        assert!(scripts
            .dispatch_websocket_event(&mut document, 0, WebSocketEvent::Message("pong".into()))
            .is_empty());
        assert_eq!(
            scripts.drain_websocket_commands(),
            vec![WebSocketCommand::Close {
                id: 0,
                code: 3001,
                reason: "done".into()
            },]
        );
        assert!(scripts
            .dispatch_websocket_event(&mut document, 0, WebSocketEvent::Error)
            .is_empty());
        assert!(scripts
            .dispatch_websocket_event(
                &mut document,
                0,
                WebSocketEvent::Close {
                    code: 1006,
                    reason: String::new(),
                    was_clean: false,
                }
            )
            .is_empty());
        assert!(scripts
            .dispatch_websocket_event(&mut document, 0, WebSocketEvent::Open)
            .is_empty());
        assert!(scripts.drain_websocket_commands().is_empty());
        assert_eq!(
            document
                .text_content(document.by_id("result").unwrap())
                .as_deref(),
            Some("true:true:true:pong:error:3:1006::false")
        );
    }

    #[test]
    fn websocket_rejects_unsupported_urls_and_early_sends() {
        let mut document = Document::parse(
            br#"<p id="result"></p><script>
                let result = document.getElementById('result');
                try { new WebSocket('ws://example.test/chat'); }
                catch (e) { result.textContent = 'blocked'; }
                let ws = new WebSocket('wss://example.test/chat');
                try { ws.send('early'); }
                catch (e) { result.textContent += ':connecting'; }
                ws.close();
            </script>"#,
        )
        .unwrap();
        let input = document.scripts();
        let (mut scripts, errors) = run(&mut document, input);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            scripts.drain_websocket_commands(),
            vec![
                WebSocketCommand::Open {
                    id: 0,
                    url: "wss://example.test/chat".into()
                },
                WebSocketCommand::Close {
                    id: 0,
                    code: 1000,
                    reason: String::new()
                },
            ]
        );
        assert_eq!(
            document
                .text_content(document.by_id("result").unwrap())
                .as_deref(),
            Some("blocked:connecting")
        );
    }
}
