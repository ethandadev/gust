//! Deterministic in-process router for `runtime.sendMessage`, `tabs.sendMessage`,
//! `runtime.connect`/`tabs.connect` and their external variants.
//!
//! The router owns no threads and performs no I/O. Callers feed it operations
//! (register a context, send, respond, post to a port) and collect [`Delivery`]
//! records with [`Router::drain`]; the JS layer turns those into listener calls
//! in the right realm. Given the same sequence of operations the output is
//! identical, which is what makes it testable.
//!
//! Routing rules follow Chrome (Firefox differs only in edge cases listed in
//! `docs/EXTENSIONS.md`):
//!
//! * `runtime.sendMessage` from an extension page or content script reaches the
//!   extension's other non-content-script contexts that registered `onMessage`.
//! * `tabs.sendMessage` reaches that extension's content scripts in the tab
//!   (optionally one frame).
//! * Messages to another extension, or from a web page, need that extension's
//!   `externally_connectable` policy to allow it and arrive at `onMessageExternal`.
//! * The first response wins; later ones are ignored.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use super::json::Json;
use super::manifest::ExternallyConnectable;
use super::match_patterns::parse_url;

pub const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_CONTEXTS: usize = 4096;
pub const MAX_OPEN_PORTS: usize = 16 * 1024;
pub const MAX_PENDING_MESSAGES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContextId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PortId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MessageId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextKind {
    /// Background page, event page or service worker.
    Background,
    /// Popup, options page, extension tab, devtools page.
    ExtensionPage,
    ContentScript,
    /// An ordinary web page talking to an extension through `externally_connectable`.
    WebPage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listener {
    OnMessage,
    OnConnect,
    OnMessageExternal,
    OnConnectExternal,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Listeners {
    on_message: bool,
    on_connect: bool,
    on_message_external: bool,
    on_connect_external: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Context {
    pub id: ContextId,
    /// Empty for `WebPage` contexts.
    pub ext_id: String,
    pub kind: ContextKind,
    pub tab_id: Option<u32>,
    pub frame_id: Option<u32>,
    pub url: String,
    listeners: Listeners,
}

/// The `MessageSender` object handed to listeners.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SenderInfo {
    pub ext_id: Option<String>,
    pub kind: ContextKind,
    pub tab_id: Option<u32>,
    pub frame_id: Option<u32>,
    pub url: Option<String>,
    pub origin: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Own extension's non-content-script contexts (`runtime.sendMessage(msg)`).
    Runtime,
    /// Another extension (`runtime.sendMessage(extensionId, msg)`); also how web pages address one.
    Extension(String),
    /// Content scripts in a tab (`tabs.sendMessage`).
    Tab { tab_id: u32, frame_id: Option<u32> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessagingError {
    NoReceiver,
    PortClosed,
    UnknownContext,
    MessageTooLarge { size: usize },
    TooManyContexts,
    TooManyPorts,
    TooManyPending,
    NotAllowed(String),
    InvalidArgument(String),
    DisconnectedPort,
}

impl fmt::Display for MessagingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MessagingError::NoReceiver => {
                f.write_str("Could not establish connection. Receiving end does not exist.")
            }
            MessagingError::PortClosed => {
                f.write_str("The message port closed before a response was received.")
            }
            MessagingError::UnknownContext => f.write_str("Extension context is no longer valid."),
            MessagingError::MessageTooLarge { size } => {
                write!(f, "Message length exceeded maximum allowed length ({size} bytes, limit {MAX_MESSAGE_BYTES}).")
            }
            MessagingError::TooManyContexts => f.write_str("Too many extension contexts."),
            MessagingError::TooManyPorts => f.write_str("Too many open ports."),
            MessagingError::TooManyPending => f.write_str("Too many messages awaiting a response."),
            MessagingError::NotAllowed(m) | MessagingError::InvalidArgument(m) => f.write_str(m),
            MessagingError::DisconnectedPort => {
                f.write_str("Attempting to use a disconnected port object")
            }
        }
    }
}

impl std::error::Error for MessagingError {}

#[derive(Clone, Debug, PartialEq)]
pub enum ReplyOutcome {
    Response(Json),
    /// Listeners existed but none replied. Chrome surfaces this as `lastError`
    /// ("The message port closed before a response was received."); Firefox
    /// resolves with `undefined`.
    NoResponse,
}

/// What the host must do next. Produced in operation order.
#[derive(Clone, Debug, PartialEq)]
pub enum Delivery {
    /// Invoke `onMessage` (or `onMessageExternal`) listeners in `to`.
    Message {
        to: ContextId,
        message_id: MessageId,
        message: Json,
        sender: SenderInfo,
        external: bool,
    },
    /// Settle the sender's pending `sendMessage` promise or callback.
    Reply {
        to: ContextId,
        message_id: MessageId,
        outcome: ReplyOutcome,
    },
    /// Invoke `onConnect` (or `onConnectExternal`) listeners in `to` with a new port.
    PortConnect {
        to: ContextId,
        port: PortId,
        name: String,
        sender: SenderInfo,
        external: bool,
    },
    PortMessage {
        to: ContextId,
        port: PortId,
        message: Json,
    },
    PortDisconnect {
        to: ContextId,
        port: PortId,
        error: Option<MessagingError>,
    },
}

#[derive(Debug)]
struct Pending {
    sender: ContextId,
    awaiting: BTreeSet<ContextId>,
}

#[derive(Debug)]
struct Port {
    channel: u64,
    owner: ContextId,
    is_sender: bool,
}

#[derive(Debug)]
struct Channel {
    sender_port: PortId,
    receivers: BTreeSet<PortId>,
}

#[derive(Default)]
pub struct Router {
    next_context: u64,
    next_port: u64,
    next_message: u64,
    next_channel: u64,
    contexts: BTreeMap<ContextId, Context>,
    pending: BTreeMap<MessageId, Pending>,
    ports: BTreeMap<PortId, Port>,
    channels: BTreeMap<u64, Channel>,
    external_policy: BTreeMap<String, ExternallyConnectable>,
    outbox: Vec<Delivery>,
}

impl Router {
    pub fn new() -> Router {
        Router::default()
    }

    /// Record an extension's `externally_connectable` manifest key (`None` clears it).
    pub fn set_external_policy(&mut self, ext_id: &str, policy: Option<ExternallyConnectable>) {
        match policy {
            Some(p) => {
                self.external_policy.insert(ext_id.to_string(), p);
            }
            None => {
                self.external_policy.remove(ext_id);
            }
        }
    }

    pub fn register_context(
        &mut self,
        ext_id: &str,
        kind: ContextKind,
        tab_id: Option<u32>,
        frame_id: Option<u32>,
        url: &str,
    ) -> Result<ContextId, MessagingError> {
        if self.contexts.len() >= MAX_CONTEXTS {
            return Err(MessagingError::TooManyContexts);
        }
        if kind != ContextKind::WebPage && ext_id.is_empty() {
            return Err(MessagingError::InvalidArgument(
                "extension contexts need an extension id".into(),
            ));
        }
        if kind == ContextKind::ContentScript && tab_id.is_none() {
            return Err(MessagingError::InvalidArgument(
                "content script contexts need a tab id".into(),
            ));
        }
        self.next_context += 1;
        let id = ContextId(self.next_context);
        self.contexts.insert(
            id,
            Context {
                id,
                ext_id: ext_id.to_string(),
                kind,
                tab_id,
                frame_id,
                url: url.to_string(),
                listeners: Listeners::default(),
            },
        );
        Ok(id)
    }

    pub fn context(&self, id: ContextId) -> Option<&Context> {
        self.contexts.get(&id)
    }

    pub fn context_count(&self) -> usize {
        self.contexts.len()
    }

    pub fn open_port_count(&self) -> usize {
        self.ports.len()
    }

    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    pub fn set_listener(
        &mut self,
        ctx: ContextId,
        which: Listener,
        enabled: bool,
    ) -> Result<(), MessagingError> {
        let c = self
            .contexts
            .get_mut(&ctx)
            .ok_or(MessagingError::UnknownContext)?;
        match which {
            Listener::OnMessage => c.listeners.on_message = enabled,
            Listener::OnConnect => c.listeners.on_connect = enabled,
            Listener::OnMessageExternal => c.listeners.on_message_external = enabled,
            Listener::OnConnectExternal => c.listeners.on_connect_external = enabled,
        }
        Ok(())
    }

    /// The context went away (page unloaded, worker terminated): close its ports
    /// and release any message it was supposed to answer.
    pub fn unregister_context(&mut self, ctx: ContextId) {
        let owned: Vec<PortId> = self
            .ports
            .iter()
            .filter(|(_, p)| p.owner == ctx)
            .map(|(id, _)| *id)
            .collect();
        for port in owned {
            self.close_port(port, ctx);
        }
        let awaiting: Vec<MessageId> = self
            .pending
            .iter()
            .filter(|(_, p)| p.awaiting.contains(&ctx))
            .map(|(id, _)| *id)
            .collect();
        for message in awaiting {
            self.decline(message, ctx);
        }
        self.pending.retain(|_, p| p.sender != ctx);
        self.contexts.remove(&ctx);
    }

    fn sender_info(&self, ctx: &Context) -> SenderInfo {
        let origin = parse_url(&ctx.url)
            .filter(|u| u.is_hierarchical())
            .map(|u| u.origin());
        SenderInfo {
            ext_id: (!ctx.ext_id.is_empty()).then(|| ctx.ext_id.clone()),
            kind: ctx.kind,
            tab_id: ctx.tab_id,
            frame_id: ctx.frame_id,
            url: (!ctx.url.is_empty()).then(|| ctx.url.clone()),
            origin,
        }
    }

    fn check_size(message: &Json) -> Result<(), MessagingError> {
        let size = message.serialized_len();
        if size > MAX_MESSAGE_BYTES {
            return Err(MessagingError::MessageTooLarge { size });
        }
        Ok(())
    }

    /// Resolve a target to its receiving contexts (sorted by id) and whether the call is external.
    fn receivers(
        &self,
        from: &Context,
        target: &Target,
        connect: bool,
    ) -> Result<(Vec<ContextId>, bool), MessagingError> {
        let has_listener = |c: &Context, external: bool| match (connect, external) {
            (false, false) => c.listeners.on_message,
            (true, false) => c.listeners.on_connect,
            (false, true) => c.listeners.on_message_external,
            (true, true) => c.listeners.on_connect_external,
        };
        match target {
            Target::Runtime => {
                if from.kind == ContextKind::WebPage {
                    return Err(MessagingError::NotAllowed(
                        "Web pages must address an extension id to send messages.".into(),
                    ));
                }
                let list = self
                    .contexts
                    .values()
                    .filter(|c| {
                        c.ext_id == from.ext_id
                            && c.id != from.id
                            && matches!(
                                c.kind,
                                ContextKind::Background | ContextKind::ExtensionPage
                            )
                            && has_listener(c, false)
                    })
                    .map(|c| c.id)
                    .collect();
                Ok((list, false))
            }
            Target::Tab { tab_id, frame_id } => {
                if !matches!(
                    from.kind,
                    ContextKind::Background | ContextKind::ExtensionPage
                ) {
                    return Err(MessagingError::NotAllowed(
                        "tabs.sendMessage is only available to extension pages.".into(),
                    ));
                }
                let list = self
                    .contexts
                    .values()
                    .filter(|c| {
                        c.ext_id == from.ext_id
                            && c.kind == ContextKind::ContentScript
                            && c.tab_id == Some(*tab_id)
                            && frame_id.is_none_or(|f| c.frame_id == Some(f))
                            && has_listener(c, false)
                    })
                    .map(|c| c.id)
                    .collect();
                Ok((list, false))
            }
            Target::Extension(target_id) => {
                if from.kind != ContextKind::WebPage && &from.ext_id == target_id {
                    return self.receivers(from, &Target::Runtime, connect);
                }
                if from.kind == ContextKind::ContentScript {
                    return Err(MessagingError::NotAllowed(
                        "Content scripts cannot message other extensions directly.".into(),
                    ));
                }
                self.check_external_allowed(from, target_id)?;
                let list = self
                    .contexts
                    .values()
                    .filter(|c| {
                        &c.ext_id == target_id
                            && matches!(
                                c.kind,
                                ContextKind::Background | ContextKind::ExtensionPage
                            )
                            && has_listener(c, true)
                    })
                    .map(|c| c.id)
                    .collect();
                Ok((list, true))
            }
        }
    }

    fn check_external_allowed(
        &self,
        from: &Context,
        target_id: &str,
    ) -> Result<(), MessagingError> {
        let policy = self.external_policy.get(target_id);
        let denied = || {
            Err(MessagingError::NotAllowed(format!(
                "Extension \"{target_id}\" does not allow connections from this sender."
            )))
        };
        match (from.kind, policy) {
            (ContextKind::WebPage, None) => denied(),
            (ContextKind::WebPage, Some(p)) => {
                if p.matches.matches_str(&from.url) {
                    Ok(())
                } else {
                    denied()
                }
            }
            (_, None) => Ok(()),
            (_, Some(p)) => {
                if p.ids.iter().any(|id| id == "*" || id == &from.ext_id) {
                    Ok(())
                } else {
                    denied()
                }
            }
        }
    }

    /// `runtime.sendMessage` / `tabs.sendMessage`. Errors are returned synchronously so the
    /// caller can reject on its own microtask; on success a [`Delivery::Reply`] follows later.
    pub fn send_message(
        &mut self,
        from: ContextId,
        target: Target,
        message: Json,
    ) -> Result<MessageId, MessagingError> {
        Self::check_size(&message)?;
        let sender_ctx = self
            .contexts
            .get(&from)
            .ok_or(MessagingError::UnknownContext)?
            .clone();
        let (receivers, external) = self.receivers(&sender_ctx, &target, false)?;
        if receivers.is_empty() {
            return Err(MessagingError::NoReceiver);
        }
        if self.pending.len() >= MAX_PENDING_MESSAGES {
            return Err(MessagingError::TooManyPending);
        }
        self.next_message += 1;
        let id = MessageId(self.next_message);
        let sender = self.sender_info(&sender_ctx);
        for to in &receivers {
            self.outbox.push(Delivery::Message {
                to: *to,
                message_id: id,
                message: message.clone(),
                sender: sender.clone(),
                external,
            });
        }
        self.pending.insert(
            id,
            Pending {
                sender: from,
                awaiting: receivers.into_iter().collect(),
            },
        );
        Ok(id)
    }

    /// A listener called `sendResponse(value)` (or returned a promise that resolved).
    pub fn respond(&mut self, message: MessageId, by: ContextId, response: Json) {
        if self
            .pending
            .get(&message)
            .is_some_and(|p| p.awaiting.contains(&by))
        {
            if let Some(p) = self.pending.remove(&message) {
                self.outbox.push(Delivery::Reply {
                    to: p.sender,
                    message_id: message,
                    outcome: ReplyOutcome::Response(response),
                });
            }
        }
    }

    /// A listener returned without responding and without keeping the channel open,
    /// or its context went away.
    pub fn decline(&mut self, message: MessageId, by: ContextId) {
        let done = match self.pending.get_mut(&message) {
            Some(p) => {
                p.awaiting.remove(&by);
                p.awaiting.is_empty()
            }
            None => false,
        };
        if done {
            if let Some(p) = self.pending.remove(&message) {
                self.outbox.push(Delivery::Reply {
                    to: p.sender,
                    message_id: message,
                    outcome: ReplyOutcome::NoResponse,
                });
            }
        }
    }

    /// `runtime.connect` / `tabs.connect`. Like Chrome, a connection with no receiver still
    /// returns a port; it disconnects asynchronously with an error.
    pub fn connect(
        &mut self,
        from: ContextId,
        target: Target,
        name: &str,
    ) -> Result<PortId, MessagingError> {
        let sender_ctx = self
            .contexts
            .get(&from)
            .ok_or(MessagingError::UnknownContext)?
            .clone();
        let (receivers, external) = self.receivers(&sender_ctx, &target, true)?;
        if self.ports.len() + receivers.len() + 1 > MAX_OPEN_PORTS {
            return Err(MessagingError::TooManyPorts);
        }
        self.next_channel += 1;
        let channel_id = self.next_channel;
        self.next_port += 1;
        let sender_port = PortId(self.next_port);
        if receivers.is_empty() {
            self.outbox.push(Delivery::PortDisconnect {
                to: from,
                port: sender_port,
                error: Some(MessagingError::NoReceiver),
            });
            return Ok(sender_port);
        }
        self.ports.insert(
            sender_port,
            Port {
                channel: channel_id,
                owner: from,
                is_sender: true,
            },
        );
        let sender = self.sender_info(&sender_ctx);
        let mut receiver_ports = BTreeSet::new();
        for to in receivers {
            self.next_port += 1;
            let port = PortId(self.next_port);
            self.ports.insert(
                port,
                Port {
                    channel: channel_id,
                    owner: to,
                    is_sender: false,
                },
            );
            receiver_ports.insert(port);
            self.outbox.push(Delivery::PortConnect {
                to,
                port,
                name: name.to_string(),
                sender: sender.clone(),
                external,
            });
        }
        self.channels.insert(
            channel_id,
            Channel {
                sender_port,
                receivers: receiver_ports,
            },
        );
        Ok(sender_port)
    }

    pub fn post_message(
        &mut self,
        port: PortId,
        from: ContextId,
        message: Json,
    ) -> Result<(), MessagingError> {
        Self::check_size(&message)?;
        let info = self
            .ports
            .get(&port)
            .ok_or(MessagingError::DisconnectedPort)?;
        if info.owner != from {
            return Err(MessagingError::DisconnectedPort);
        }
        let channel = self
            .channels
            .get(&info.channel)
            .ok_or(MessagingError::DisconnectedPort)?;
        if info.is_sender {
            for receiver in &channel.receivers {
                let to = self.ports[receiver].owner;
                self.outbox.push(Delivery::PortMessage {
                    to,
                    port: *receiver,
                    message: message.clone(),
                });
            }
        } else {
            let sender_port = channel.sender_port;
            let to = self.ports[&sender_port].owner;
            self.outbox.push(Delivery::PortMessage {
                to,
                port: sender_port,
                message,
            });
        }
        Ok(())
    }

    /// `port.disconnect()`. Disconnecting a port that is already gone is a no-op, as in browsers.
    pub fn disconnect(&mut self, port: PortId, by: ContextId) {
        if self.ports.get(&port).is_some_and(|p| p.owner == by) {
            self.close_port(port, by);
        }
    }

    fn close_port(&mut self, port: PortId, _by: ContextId) {
        let Some(info) = self.ports.remove(&port) else {
            return;
        };
        let Some(channel) = self.channels.get_mut(&info.channel) else {
            return;
        };
        if info.is_sender {
            let receivers = std::mem::take(&mut channel.receivers);
            self.channels.remove(&info.channel);
            for receiver in receivers {
                if let Some(p) = self.ports.remove(&receiver) {
                    self.outbox.push(Delivery::PortDisconnect {
                        to: p.owner,
                        port: receiver,
                        error: None,
                    });
                }
            }
        } else {
            channel.receivers.remove(&port);
            if channel.receivers.is_empty() {
                let sender_port = channel.sender_port;
                self.channels.remove(&info.channel);
                if let Some(p) = self.ports.remove(&sender_port) {
                    self.outbox.push(Delivery::PortDisconnect {
                        to: p.owner,
                        port: sender_port,
                        error: None,
                    });
                }
            }
        }
    }

    /// Take everything queued since the last call, in order.
    pub fn drain(&mut self) -> Vec<Delivery> {
        std::mem::take(&mut self.outbox)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::match_patterns::MatchPatternSet;

    const EXT: &str = "ext-a";

    struct World {
        router: Router,
        bg: ContextId,
        popup: ContextId,
        cs1: ContextId,
        cs2: ContextId,
    }

    fn world() -> World {
        let mut r = Router::new();
        let bg = r
            .register_context(
                EXT,
                ContextKind::Background,
                None,
                None,
                "chrome-extension://ext-a/bg.js",
            )
            .unwrap();
        let popup = r
            .register_context(
                EXT,
                ContextKind::ExtensionPage,
                None,
                None,
                "chrome-extension://ext-a/popup.html",
            )
            .unwrap();
        let cs1 = r
            .register_context(
                EXT,
                ContextKind::ContentScript,
                Some(1),
                Some(0),
                "https://a.com/page",
            )
            .unwrap();
        let cs2 = r
            .register_context(
                EXT,
                ContextKind::ContentScript,
                Some(1),
                Some(7),
                "https://ads.com/frame",
            )
            .unwrap();
        for ctx in [bg, popup, cs1, cs2] {
            r.set_listener(ctx, Listener::OnMessage, true).unwrap();
            r.set_listener(ctx, Listener::OnConnect, true).unwrap();
        }
        World {
            router: r,
            bg,
            popup,
            cs1,
            cs2,
        }
    }

    fn s(text: &str) -> Json {
        Json::str(text)
    }

    #[test]
    fn runtime_message_reaches_other_extension_pages_not_content_scripts_or_self() {
        let mut w = world();
        let id = w
            .router
            .send_message(w.cs1, Target::Runtime, s("hi"))
            .unwrap();
        let out = w.router.drain();
        let targets: Vec<ContextId> = out
            .iter()
            .map(|d| match d {
                Delivery::Message { to, .. } => *to,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(targets, vec![w.bg, w.popup]); // deterministic: ascending context id
        match &out[0] {
            Delivery::Message {
                message_id,
                sender,
                message,
                external,
                ..
            } => {
                assert_eq!(*message_id, id);
                assert_eq!(message, &s("hi"));
                assert!(!external);
                assert_eq!(sender.ext_id.as_deref(), Some(EXT));
                assert_eq!(sender.tab_id, Some(1));
                assert_eq!(sender.frame_id, Some(0));
                assert_eq!(sender.url.as_deref(), Some("https://a.com/page"));
                assert_eq!(sender.origin.as_deref(), Some("https://a.com"));
            }
            _ => unreachable!(),
        }
        // From the background, the popup is the only target (a context never receives its own message).
        w.router
            .send_message(w.bg, Target::Runtime, s("x"))
            .unwrap();
        let out = w.router.drain();
        assert_eq!(out.len(), 1);
        assert!(matches!(&out[0], Delivery::Message { to, .. } if *to == w.popup));
    }

    #[test]
    fn first_response_wins_and_later_ones_are_ignored() {
        let mut w = world();
        let id = w
            .router
            .send_message(w.cs1, Target::Runtime, s("q"))
            .unwrap();
        w.router.drain();
        w.router.respond(id, w.popup, s("from popup"));
        w.router.respond(id, w.bg, s("too late"));
        let out = w.router.drain();
        assert_eq!(
            out,
            vec![Delivery::Reply {
                to: w.cs1,
                message_id: id,
                outcome: ReplyOutcome::Response(s("from popup"))
            }]
        );
        assert_eq!(w.router.pending_count(), 0);
    }

    #[test]
    fn no_response_once_every_listener_declined() {
        let mut w = world();
        let id = w
            .router
            .send_message(w.cs1, Target::Runtime, s("q"))
            .unwrap();
        w.router.drain();
        w.router.decline(id, w.bg);
        assert!(w.router.drain().is_empty());
        w.router.decline(id, w.popup);
        assert_eq!(
            w.router.drain(),
            vec![Delivery::Reply {
                to: w.cs1,
                message_id: id,
                outcome: ReplyOutcome::NoResponse
            }]
        );
        // A late response after resolution is ignored.
        w.router.respond(id, w.bg, s("late"));
        assert!(w.router.drain().is_empty());
    }

    #[test]
    fn response_from_a_context_that_was_not_asked_is_ignored() {
        let mut w = world();
        let id = w
            .router
            .send_message(w.bg, Target::Runtime, s("q"))
            .unwrap();
        w.router.drain();
        w.router.respond(id, w.cs1, s("forged"));
        assert!(w.router.drain().is_empty());
        assert_eq!(w.router.pending_count(), 1);
    }

    #[test]
    fn no_receiver_is_an_error() {
        let mut r = Router::new();
        let bg = r
            .register_context(EXT, ContextKind::Background, None, None, "")
            .unwrap();
        let e = r.send_message(bg, Target::Runtime, s("x")).unwrap_err();
        assert_eq!(e, MessagingError::NoReceiver);
        assert_eq!(
            e.to_string(),
            "Could not establish connection. Receiving end does not exist."
        );
        assert!(r.drain().is_empty());
        assert_eq!(r.pending_count(), 0);
    }

    #[test]
    fn listener_must_be_registered() {
        let mut w = world();
        w.router
            .set_listener(w.popup, Listener::OnMessage, false)
            .unwrap();
        w.router
            .send_message(w.cs1, Target::Runtime, s("x"))
            .unwrap();
        let out = w.router.drain();
        assert_eq!(out.len(), 1);
        assert!(matches!(&out[0], Delivery::Message { to, .. } if *to == w.bg));
    }

    #[test]
    fn tab_messages_reach_content_scripts_by_tab_and_frame() {
        let mut w = world();
        let other_tab = w
            .router
            .register_context(
                EXT,
                ContextKind::ContentScript,
                Some(2),
                Some(0),
                "https://b.com/",
            )
            .unwrap();
        w.router
            .set_listener(other_tab, Listener::OnMessage, true)
            .unwrap();
        w.router
            .send_message(
                w.bg,
                Target::Tab {
                    tab_id: 1,
                    frame_id: None,
                },
                s("t"),
            )
            .unwrap();
        let to: Vec<ContextId> = w
            .router
            .drain()
            .iter()
            .map(|d| {
                if let Delivery::Message { to, .. } = d {
                    *to
                } else {
                    panic!()
                }
            })
            .collect();
        assert_eq!(to, vec![w.cs1, w.cs2]);
        w.router
            .send_message(
                w.bg,
                Target::Tab {
                    tab_id: 1,
                    frame_id: Some(7),
                },
                s("t"),
            )
            .unwrap();
        let to: Vec<ContextId> = w
            .router
            .drain()
            .iter()
            .map(|d| {
                if let Delivery::Message { to, .. } = d {
                    *to
                } else {
                    panic!()
                }
            })
            .collect();
        assert_eq!(to, vec![w.cs2]);
        assert_eq!(
            w.router
                .send_message(
                    w.bg,
                    Target::Tab {
                        tab_id: 99,
                        frame_id: None
                    },
                    s("t")
                )
                .unwrap_err(),
            MessagingError::NoReceiver
        );
        assert_eq!(
            w.router
                .send_message(
                    w.bg,
                    Target::Tab {
                        tab_id: 1,
                        frame_id: Some(3)
                    },
                    s("t")
                )
                .unwrap_err(),
            MessagingError::NoReceiver
        );
        // Content scripts cannot use tab targeting.
        assert!(matches!(
            w.router.send_message(
                w.cs1,
                Target::Tab {
                    tab_id: 1,
                    frame_id: None
                },
                s("t")
            ),
            Err(MessagingError::NotAllowed(_))
        ));
    }

    #[test]
    fn extensions_are_isolated() {
        let mut w = world();
        let other_bg = w
            .router
            .register_context("ext-b", ContextKind::Background, None, None, "")
            .unwrap();
        w.router
            .set_listener(other_bg, Listener::OnMessage, true)
            .unwrap();
        w.router
            .send_message(w.cs1, Target::Runtime, s("x"))
            .unwrap();
        assert!(w
            .router
            .drain()
            .iter()
            .all(|d| !matches!(d, Delivery::Message { to, .. } if *to == other_bg)));
        // And tab messages do not leak to another extension's content scripts in the same tab.
        let other_cs = w
            .router
            .register_context(
                "ext-b",
                ContextKind::ContentScript,
                Some(1),
                Some(0),
                "https://a.com/",
            )
            .unwrap();
        w.router
            .set_listener(other_cs, Listener::OnMessage, true)
            .unwrap();
        w.router
            .send_message(
                w.bg,
                Target::Tab {
                    tab_id: 1,
                    frame_id: None,
                },
                s("t"),
            )
            .unwrap();
        assert!(w
            .router
            .drain()
            .iter()
            .all(|d| !matches!(d, Delivery::Message { to, .. } if *to == other_cs)));
    }

    #[test]
    fn external_messages_follow_externally_connectable() {
        let mut r = Router::new();
        let sender = r
            .register_context("ext-a", ContextKind::Background, None, None, "")
            .unwrap();
        let target = r
            .register_context("ext-b", ContextKind::Background, None, None, "")
            .unwrap();
        // Listening only on the internal event does not receive external traffic.
        r.set_listener(target, Listener::OnMessage, true).unwrap();
        assert_eq!(
            r.send_message(sender, Target::Extension("ext-b".into()), s("x"))
                .unwrap_err(),
            MessagingError::NoReceiver
        );
        r.set_listener(target, Listener::OnMessageExternal, true)
            .unwrap();
        // No externally_connectable key: extensions may talk.
        r.send_message(sender, Target::Extension("ext-b".into()), s("x"))
            .unwrap();
        let out = r.drain();
        assert!(matches!(&out[0], Delivery::Message { external: true, to, .. } if *to == target));
        // With a policy that lists other ids only, ext-a is rejected.
        let policy = ExternallyConnectable {
            ids: vec!["ext-z".into()],
            matches: MatchPatternSet::default(),
        };
        r.set_external_policy("ext-b", Some(policy));
        assert!(matches!(
            r.send_message(sender, Target::Extension("ext-b".into()), s("x")),
            Err(MessagingError::NotAllowed(_))
        ));
        let policy = ExternallyConnectable {
            ids: vec!["*".into()],
            matches: MatchPatternSet::default(),
        };
        r.set_external_policy("ext-b", Some(policy));
        r.send_message(sender, Target::Extension("ext-b".into()), s("x"))
            .unwrap();
    }

    #[test]
    fn web_pages_need_matching_externally_connectable_patterns() {
        let mut r = Router::new();
        let ext = r
            .register_context("ext-b", ContextKind::Background, None, None, "")
            .unwrap();
        r.set_listener(ext, Listener::OnMessageExternal, true)
            .unwrap();
        r.set_listener(ext, Listener::OnConnectExternal, true)
            .unwrap();
        let good = r
            .register_context(
                "",
                ContextKind::WebPage,
                Some(1),
                Some(0),
                "https://app.example.com/x",
            )
            .unwrap();
        let bad = r
            .register_context(
                "",
                ContextKind::WebPage,
                Some(2),
                Some(0),
                "https://evil.com/",
            )
            .unwrap();
        // No policy: web pages are never allowed.
        assert!(matches!(
            r.send_message(good, Target::Extension("ext-b".into()), s("x")),
            Err(MessagingError::NotAllowed(_))
        ));
        let policy = ExternallyConnectable {
            ids: vec![],
            matches: MatchPatternSet::parse_all(&["https://*.example.com/*"]).unwrap(),
        };
        r.set_external_policy("ext-b", Some(policy));
        let id = r
            .send_message(good, Target::Extension("ext-b".into()), s("ping"))
            .unwrap();
        let out = r.drain();
        match &out[0] {
            Delivery::Message {
                sender, external, ..
            } => {
                assert!(external);
                assert_eq!(sender.ext_id, None);
                assert_eq!(sender.kind, ContextKind::WebPage);
                assert_eq!(sender.origin.as_deref(), Some("https://app.example.com"));
            }
            other => panic!("{other:?}"),
        }
        r.respond(id, ext, s("pong"));
        assert_eq!(
            r.drain(),
            vec![Delivery::Reply {
                to: good,
                message_id: id,
                outcome: ReplyOutcome::Response(s("pong"))
            }]
        );
        assert!(matches!(
            r.send_message(bad, Target::Extension("ext-b".into()), s("x")),
            Err(MessagingError::NotAllowed(_))
        ));
        assert!(matches!(
            r.connect(bad, Target::Extension("ext-b".into()), "c"),
            Err(MessagingError::NotAllowed(_))
        ));
        r.connect(good, Target::Extension("ext-b".into()), "c")
            .unwrap();
        // Web pages cannot use the internal runtime target; content scripts cannot go external.
        assert!(matches!(
            r.send_message(good, Target::Runtime, s("x")),
            Err(MessagingError::NotAllowed(_))
        ));
        let cs = r
            .register_context(
                "ext-a",
                ContextKind::ContentScript,
                Some(1),
                None,
                "https://a.com/",
            )
            .unwrap();
        assert!(matches!(
            r.send_message(cs, Target::Extension("ext-b".into()), s("x")),
            Err(MessagingError::NotAllowed(_))
        ));
    }

    #[test]
    fn sending_to_own_id_behaves_like_runtime() {
        let mut w = world();
        w.router
            .send_message(w.cs1, Target::Extension(EXT.into()), s("x"))
            .unwrap();
        let out = w.router.drain();
        assert!(matches!(
            &out[0],
            Delivery::Message {
                external: false,
                ..
            }
        ));
    }

    // ---- Ports -----------------------------------------------------------------------

    #[test]
    fn port_roundtrip() {
        let mut w = world();
        let p = w.router.connect(w.cs1, Target::Runtime, "chan").unwrap();
        let out = w.router.drain();
        assert_eq!(out.len(), 2); // bg and popup both get a port
        let (bg_port, popup_port) = match (&out[0], &out[1]) {
            (
                Delivery::PortConnect {
                    to: a,
                    port: pa,
                    name,
                    sender,
                    ..
                },
                Delivery::PortConnect {
                    to: b, port: pb, ..
                },
            ) => {
                assert_eq!((*a, *b), (w.bg, w.popup));
                assert_eq!(name, "chan");
                assert_eq!(sender.tab_id, Some(1));
                (*pa, *pb)
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(w.router.open_port_count(), 3);

        // Sender posts: every receiver gets it.
        w.router.post_message(p, w.cs1, s("hello")).unwrap();
        assert_eq!(
            w.router.drain(),
            vec![
                Delivery::PortMessage {
                    to: w.bg,
                    port: bg_port,
                    message: s("hello")
                },
                Delivery::PortMessage {
                    to: w.popup,
                    port: popup_port,
                    message: s("hello")
                },
            ]
        );
        // A receiver posts: only the sender gets it, on the sender's port.
        w.router.post_message(bg_port, w.bg, s("reply")).unwrap();
        assert_eq!(
            w.router.drain(),
            vec![Delivery::PortMessage {
                to: w.cs1,
                port: p,
                message: s("reply")
            }]
        );

        // One receiver leaves: the sender stays connected to the rest.
        w.router.disconnect(bg_port, w.bg);
        assert!(w.router.drain().is_empty());
        assert!(w.router.post_message(bg_port, w.bg, s("x")).is_err());
        w.router.post_message(p, w.cs1, s("still")).unwrap();
        assert_eq!(w.router.drain().len(), 1);
        // The last receiver leaves: the sender is told.
        w.router.disconnect(popup_port, w.popup);
        assert_eq!(
            w.router.drain(),
            vec![Delivery::PortDisconnect {
                to: w.cs1,
                port: p,
                error: None
            }]
        );
        assert_eq!(w.router.open_port_count(), 0);
        assert_eq!(
            w.router.post_message(p, w.cs1, s("x")).unwrap_err(),
            MessagingError::DisconnectedPort
        );
    }

    #[test]
    fn sender_disconnect_notifies_all_receivers() {
        let mut w = world();
        let p = w
            .router
            .connect(
                w.bg,
                Target::Tab {
                    tab_id: 1,
                    frame_id: None,
                },
                "c",
            )
            .unwrap();
        let out = w.router.drain();
        assert_eq!(out.len(), 2);
        w.router.disconnect(p, w.bg);
        let out = w.router.drain();
        assert_eq!(out.len(), 2);
        assert!(out
            .iter()
            .all(|d| matches!(d, Delivery::PortDisconnect { error: None, .. })));
        assert_eq!(w.router.open_port_count(), 0);
        // Idempotent.
        w.router.disconnect(p, w.bg);
        assert!(w.router.drain().is_empty());
    }

    #[test]
    fn connect_without_receiver_disconnects_with_error() {
        let mut r = Router::new();
        let bg = r
            .register_context(EXT, ContextKind::Background, None, None, "")
            .unwrap();
        let p = r.connect(bg, Target::Runtime, "c").unwrap();
        assert_eq!(
            r.drain(),
            vec![Delivery::PortDisconnect {
                to: bg,
                port: p,
                error: Some(MessagingError::NoReceiver)
            }]
        );
        assert_eq!(r.open_port_count(), 0);
        assert_eq!(
            r.post_message(p, bg, s("x")).unwrap_err(),
            MessagingError::DisconnectedPort
        );
    }

    #[test]
    fn only_the_owner_may_use_a_port() {
        let mut w = world();
        let p = w.router.connect(w.cs1, Target::Runtime, "c").unwrap();
        w.router.drain();
        assert_eq!(
            w.router.post_message(p, w.bg, s("x")).unwrap_err(),
            MessagingError::DisconnectedPort
        );
        w.router.disconnect(p, w.bg); // not the owner: ignored
        assert_eq!(w.router.open_port_count(), 3);
    }

    #[test]
    fn unregistering_a_context_closes_its_ports_and_releases_pending_messages() {
        let mut w = world();
        let p = w.router.connect(w.cs1, Target::Runtime, "c").unwrap();
        let id = w
            .router
            .send_message(w.cs1, Target::Runtime, s("q"))
            .unwrap();
        w.router.drain();
        // Receivers vanish one by one.
        w.router.unregister_context(w.bg);
        assert!(w.router.drain().is_empty());
        w.router.unregister_context(w.popup);
        let out = w.router.drain();
        assert!(out.contains(&Delivery::PortDisconnect {
            to: w.cs1,
            port: p,
            error: None
        }));
        assert!(out.contains(&Delivery::Reply {
            to: w.cs1,
            message_id: id,
            outcome: ReplyOutcome::NoResponse
        }));
        assert_eq!(w.router.open_port_count(), 0);
        assert_eq!(w.router.pending_count(), 0);
        // Sender vanishing drops its pending messages without delivering a reply.
        let mut w = world();
        w.router
            .send_message(w.cs1, Target::Runtime, s("q"))
            .unwrap();
        w.router.drain();
        w.router.unregister_context(w.cs1);
        assert_eq!(w.router.pending_count(), 0);
        assert!(w.router.drain().is_empty());
        assert!(w.router.context(w.cs1).is_none());
        assert_eq!(
            w.router
                .send_message(w.cs1, Target::Runtime, s("x"))
                .unwrap_err(),
            MessagingError::UnknownContext
        );
    }

    #[test]
    fn registration_validation_and_limits() {
        let mut r = Router::new();
        assert!(r
            .register_context("", ContextKind::Background, None, None, "")
            .is_err());
        assert!(r
            .register_context(EXT, ContextKind::ContentScript, None, None, "")
            .is_err());
        assert!(r
            .set_listener(ContextId(99), Listener::OnMessage, true)
            .is_err());
        for _ in 0..MAX_CONTEXTS {
            r.register_context(EXT, ContextKind::ExtensionPage, None, None, "")
                .unwrap();
        }
        assert_eq!(
            r.register_context(EXT, ContextKind::ExtensionPage, None, None, "")
                .unwrap_err(),
            MessagingError::TooManyContexts
        );
    }

    #[test]
    fn oversized_messages_are_rejected() {
        let mut w = world();
        let big = Json::Str("x".repeat(MAX_MESSAGE_BYTES + 1));
        assert!(matches!(
            w.router.send_message(w.cs1, Target::Runtime, big.clone()),
            Err(MessagingError::MessageTooLarge { .. })
        ));
        let p = w.router.connect(w.cs1, Target::Runtime, "c").unwrap();
        assert!(matches!(
            w.router.post_message(p, w.cs1, big),
            Err(MessagingError::MessageTooLarge { .. })
        ));
    }

    #[test]
    fn port_count_is_bounded() {
        let mut r = Router::new();
        let a = r
            .register_context(EXT, ContextKind::Background, None, None, "")
            .unwrap();
        let b = r
            .register_context(EXT, ContextKind::ExtensionPage, None, None, "")
            .unwrap();
        r.set_listener(b, Listener::OnConnect, true).unwrap();
        let mut opened = 0;
        loop {
            match r.connect(a, Target::Runtime, "c") {
                Ok(_) => opened += 1,
                Err(e) => {
                    assert_eq!(e, MessagingError::TooManyPorts);
                    break;
                }
            }
            r.drain();
        }
        assert_eq!(opened, MAX_OPEN_PORTS / 2);
    }

    #[test]
    fn determinism_same_operations_same_deliveries() {
        let run = || {
            let mut w = world();
            let m1 = w
                .router
                .send_message(w.cs1, Target::Runtime, s("a"))
                .unwrap();
            let p = w.router.connect(w.cs2, Target::Runtime, "x").unwrap();
            w.router.respond(m1, w.popup, s("r"));
            w.router.post_message(p, w.cs2, s("m")).unwrap();
            w.router.disconnect(p, w.cs2);
            w.router.drain()
        };
        assert_eq!(run(), run());
    }
}
