mod canvas2d;
mod classes;
mod dom_ops;
mod media;
mod mse;
mod native;
mod net;
mod prelude;
mod websocket;

pub use media::{VideoPlaybackEvent, VideoPlaybackState};
pub use net::{NetRequest, NetResponse};
pub use websocket::{WebSocketCommand, WebSocketEvent};

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::dom::{Document, NodeId, PageScript};
use super::html::Kind;
use classes::class_name;
use gust_js::{Host, Realm, Value};

const WEBGL: u64 = 1 << 40;
const GL_OBJECT: u64 = 1 << 48;
const WINDOW: u64 = 1 << 63;
const CONSOLE: u64 = WINDOW + 1;
const NAVIGATOR: u64 = WINDOW + 2;
const LANGUAGES: u64 = WINDOW + 3;
const MEDIA_PROTOTYPE: u64 = WINDOW + 4;
/// The `__gust` object the page-facing JavaScript library uses to reach the host.
const NATIVE: u64 = WINDOW + 5;
/// Expando owner for global functions that need `window` as their receiver, such as the
/// bare `addEventListener(...)`.
const GLOBAL_ALIAS: u64 = WINDOW + 6;
/// Function ids of the natives behind `NATIVE`, one per entry of `native::NATIVES`.
const NATIVE_FN: u64 = 1 << 41;
const EVENT_START: u64 = WINDOW + 4096;
const CHILDREN: u64 = 1 << 32;
const CHILD_NODES: u64 = 1 << 33;
const LIST: u64 = 1 << 34;
const LAST_COLLECTION: u64 = LIST + 1023;
const STYLE: u64 = 1 << 36;
/// `element.attributes`, `element.classList` and `element.dataset` of node `n` are the host
/// objects `ATTRS + n`, `CLASS_LIST + n` and `DATASET + n`; an `Attr` is `ATTR_OBJECT +
/// n * 256 + index`.
const ATTRS: u64 = 1 << 35;
const ATTR_OBJECT: u64 = (1 << 35) + (1 << 30);
const CLASS_LIST: u64 = 1 << 37;
const DATASET: u64 = 1 << 38;
const STYLE_END: u64 = STYLE + MAX_RETAINED_NODES as u64;

const ID: u64 = 1;
const QUERY: u64 = 2;
const QUERY_ALL: u64 = 3;
const CREATE_ELEMENT: u64 = 4;
const CREATE_TEXT: u64 = 5;
const GET_ATTRIBUTE: u64 = 6;
const SET_ATTRIBUTE: u64 = 7;
const REMOVE_ATTRIBUTE: u64 = 8;
const HAS_ATTRIBUTE: u64 = 9;
const APPEND_CHILD: u64 = 10;
const APPEND: u64 = 11;
const PREPEND: u64 = 12;
const REMOVE: u64 = 13;
const INSERT_HTML: u64 = 14;
const ITEM: u64 = 15;
const LOG: u64 = 16;
const ADD_LISTENER: u64 = 17;
const REMOVE_LISTENER: u64 = 18;
const PREVENT_DEFAULT: u64 = 19;
const STOP_PROPAGATION: u64 = 20;
const STOP_IMMEDIATE: u64 = 21;

const GET_CONTEXT: u64 = 22;
const CLEAR_COLOR: u64 = 23;
const CLEAR: u64 = 24;
const CREATE_SHADER: u64 = 25;
const SHADER_SOURCE: u64 = 26;
const COMPILE_SHADER: u64 = 27;
const GET_SHADER_PARAMETER: u64 = 28;
const GET_SHADER_INFO_LOG: u64 = 29;
const CREATE_PROGRAM: u64 = 30;
const ATTACH_SHADER: u64 = 31;
const LINK_PROGRAM: u64 = 32;
const GET_PROGRAM_PARAMETER: u64 = 33;
const GET_PROGRAM_INFO_LOG: u64 = 34;
const USE_PROGRAM: u64 = 35;
const GET_ATTRIB_LOCATION: u64 = 36;
const CREATE_BUFFER: u64 = 37;
const BIND_BUFFER: u64 = 38;
const BUFFER_DATA: u64 = 39;
const VERTEX_ATTRIB_POINTER: u64 = 40;
const ENABLE_VERTEX_ATTRIB_ARRAY: u64 = 41;
const DRAW_ARRAYS: u64 = 42;
const INSERT_BEFORE: u64 = 43;
const REMOVE_CHILD: u64 = 44;
const REPLACE_CHILD: u64 = 45;
const CONTAINS: u64 = 46;
const SET_TIMEOUT: u64 = 48;
const CLEAR_TIMEOUT: u64 = 49;
const NODE_CTOR: u64 = 50;
const ELEMENT_CTOR: u64 = 51;
const HTML_ELEMENT_CTOR: u64 = 52;
const IFRAME_CTOR: u64 = 53;
const DOCUMENT_CTOR: u64 = 54;
const TEXT_CTOR: u64 = 55;

const MAX_RETAINED_NODES: usize = 100_000;
const MAX_EXPANDOS: usize = 16_384;
const MAX_CLICK_EVENTS: usize = 4096;
const MAX_MEDIA_EVENTS: usize = 4096;
const MAX_MEDIA_TIME_UPDATES: usize = 65_536;
const MAX_LISTENERS: usize = 4096;
const MAX_TIMERS: usize = 8192;

pub struct ScriptState {
    realm: Realm,
    host: HostState,
}

#[derive(Clone, PartialEq)]
struct Listener {
    target: u64,
    name: String,
    callback: Value,
    capture: bool,
}

struct Event {
    name: &'static str,
    target: u64,
    current: Option<u64>,
    phase: u8,
    trusted: bool,
    cancelled: bool,
    stopped: bool,
    immediate: bool,
}

struct Timer {
    id: u32,
    due: Instant,
    callback: Value,
    args: Vec<Value>,
}

struct HostState {
    lists: Vec<Vec<NodeId>>,
    retained_nodes: usize,
    expandos: HashMap<(u64, String), Value>,
    languages: Vec<String>,
    listeners: Vec<Listener>,
    events: Vec<Event>,
    click_events: usize,
    media_events: usize,
    media_time_updates: usize,
    webgl: HashMap<NodeId, crate::webgl::WebGlSurface>,
    canvas2d: HashMap<NodeId, canvas2d::Canvas2d>,
    clear_colors: HashMap<NodeId, [f64; 4]>,
    programs: HashMap<NodeId, crate::gl_program::ProgramState>,
    gl_objects: Vec<(NodeId, u8, u32)>,
    buffers: HashMap<NodeId, crate::gl_buffer::BufferState>,
    timers: Vec<Timer>,
    next_timer_id: u32,
    sockets: websocket::Sockets,
    mse: mse::Sources,
    video_playback: HashMap<NodeId, VideoPlaybackState>,
    /// The document's Content-Security-Policy and what the browser says about itself.
    env: crate::PageEnv,
    /// JavaScript implementations of host methods, by member name and host class.
    js_methods: HashMap<String, Vec<(&'static str, Value)>>,
    /// JavaScript functions Rust calls back into, by name.
    entries: HashMap<String, Value>,
    /// True while the page-facing library may still use the `__gust` object.
    native_open: bool,
    /// Event types some listener was registered for.
    listener_types: HashSet<String>,
    console: Vec<(String, String)>,
    pending_errors: Vec<String>,
    time_origin: Instant,
    /// JavaScript prototype objects of host classes, as `Class.prototype`.
    protos: HashMap<&'static str, Value>,
    page: PageInfo,
    net: net::NetState,
    outbox: Outbox,
    /// Properties of `window` or `document` whose assignment the library handles.
    accessors: Vec<(u64, String)>,
    deferred_sets: Vec<(u64, String, Value)>,
    /// `document.cookie` as the page sees it, in order.
    cookies: Vec<(String, String)>,
    /// Shadow root stand-ins by host element.
    shadow_roots: HashMap<NodeId, NodeId>,
    next_list: usize,
    /// The fragment holding a `<template>` element's content.
    template_content: HashMap<NodeId, NodeId>,
    /// The cascade of the whole document, by (revision, viewport width, dark).
    computed: Option<((u64, u64, bool), Vec<crate::css::Style>)>,
}

/// A navigation the page asked for (`location.assign`, `location.href = ...`, `reload`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Navigation {
    pub url: String,
    /// Replace the current history entry instead of adding one.
    pub replace: bool,
    pub reload: bool,
}

/// A change to `localStorage` the embedder should persist for the document's origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageWrite {
    Set { key: String, value: String },
    Remove { key: String },
    Clear,
}

/// Things scripts produced that only the embedder can act on.
#[derive(Default)]
struct Outbox {
    navigations: Vec<Navigation>,
    storage: Vec<StorageWrite>,
    cookies: Vec<String>,
}

impl ScriptState {
    /// Navigations requested by script since the last call.
    pub fn take_navigations(&mut self) -> Vec<Navigation> {
        std::mem::take(&mut self.host.outbox.navigations)
    }

    /// `localStorage` changes since the last call, in order.
    pub fn take_storage_writes(&mut self) -> Vec<StorageWrite> {
        std::mem::take(&mut self.host.outbox.storage)
    }

    /// `document.cookie = ...` strings scripts wrote since the last call.
    pub fn take_cookie_writes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.host.outbox.cookies)
    }

    /// Updates the viewport and tells the page (`resize`, `matchMedia` listeners).
    pub fn set_viewport(&mut self, document: &mut Document, width: f64, height: f64, scale: f64) {
        self.host.page.viewport = (width, height);
        self.host.page.scale = scale;
        let args = [
            Value::Number(width),
            Value::Number(height),
            Value::Number(scale),
        ];
        for error in call_entry(self, document, "viewport", &args).1 {
            eprintln!("page event: {error}");
        }
    }

    /// Switches the colour scheme `matchMedia('(prefers-color-scheme: dark)')` reports.
    pub fn set_color_scheme(&mut self, document: &mut Document, dark: bool) {
        if self.host.page.dark != dark {
            self.host.page.dark = dark;
            for error in call_entry(self, document, "colorScheme", &[Value::Bool(dark)]).1 {
                eprintln!("page event: {error}");
            }
        }
    }
}

/// What the embedder tells scripts about the page they run in.
#[derive(Clone, Debug)]
pub struct PageInfo {
    pub url: String,
    pub user_agent: String,
    pub viewport: (f64, f64),
    pub scale: f64,
    pub referrer: String,
    pub dark: bool,
    /// `localStorage` of the document's origin when it was loaded.
    pub local_storage: Vec<(String, String)>,
    /// `document.cookie` of the page when it loaded (`a=b; c=d`).
    pub cookie: String,
    /// Border boxes (x, y, width, height) of laid-out elements, by node id. The renderer
    /// refreshes it after every layout; scripts read the last layout's geometry.
    pub rects: std::rc::Rc<std::cell::RefCell<HashMap<usize, [f64; 4]>>>,
}

impl Default for PageInfo {
    fn default() -> Self {
        Self {
            url: "about:blank".to_owned(),
            user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Gust/0.1 Safari/605.1.15".to_owned(),
            viewport: (1280.0, 800.0),
            scale: 1.0,
            referrer: String::new(),
            dark: false,
            local_storage: Vec::new(),
            cookie: String::new(),
            rects: Default::default(),
        }
    }
}

#[cfg(test)]
fn run(document: &mut Document, sources: Vec<PageScript>) -> (ScriptState, Vec<String>) {
    run_with_modules(
        document,
        sources,
        super::ModuleGraph::default(),
        PageInfo::default(),
    )
}

#[cfg(test)]
pub(super) fn run_with_modules(
    document: &mut Document,
    sources: Vec<PageScript>,
    modules: super::ModuleGraph,
    page: PageInfo,
) -> (ScriptState, Vec<String>) {
    run_with_env(document, sources, modules, crate::PageEnv::default(), page)
}

/// Runs the page's scripts with the document's policy and embedding info (`env`) as well as the
/// page info scripts can read (`page`).
pub(super) fn run_with_env(
    document: &mut Document,
    sources: Vec<PageScript>,
    modules: super::ModuleGraph,
    env: crate::PageEnv,
    page: PageInfo,
) -> (ScriptState, Vec<String>) {
    let mut state = ScriptState {
        realm: Realm::new(),
        host: HostState {
            lists: Vec::new(),
            retained_nodes: 0,
            expandos: HashMap::new(),
            languages: preferred_languages(),
            listeners: Vec::new(),
            events: Vec::new(),
            click_events: 0,
            media_events: 0,
            media_time_updates: 0,
            webgl: HashMap::new(),
            canvas2d: HashMap::new(),
            clear_colors: HashMap::new(),
            programs: HashMap::new(),
            gl_objects: Vec::new(),
            buffers: HashMap::new(),
            timers: Vec::new(),
            next_timer_id: 1,
            sockets: websocket::Sockets::default(),
            mse: mse::Sources::default(),
            video_playback: HashMap::new(),
            env,
            js_methods: HashMap::new(),
            entries: HashMap::new(),
            native_open: true,
            listener_types: HashSet::new(),
            console: Vec::new(),
            pending_errors: Vec::new(),
            time_origin: Instant::now(),
            protos: HashMap::new(),
            page: page.clone(),
            net: net::NetState::default(),
            outbox: Outbox::default(),
            accessors: Vec::new(),
            deferred_sets: Vec::new(),
            cookies: page
                .cookie
                .split(';')
                .filter_map(|part| {
                    let part = part.trim();
                    (!part.is_empty()).then(|| match part.split_once('=') {
                        Some((name, value)) => (name.trim().to_owned(), value.trim().to_owned()),
                        None => (String::new(), part.to_owned()),
                    })
                })
                .collect(),
            shadow_roots: HashMap::new(),
            next_list: 0,
            template_content: HashMap::new(),
            computed: None,
        },
    };
    let mut host = DocumentHost {
        document,
        state: &mut state.host,
    };
    let mut errors = Vec::new();
    if !sources.is_empty() {
        prelude::load(&mut state.realm, &mut host, &mut errors);
    }
    for (index, script) in sources.into_iter().enumerate() {
        let result = match script {
            PageScript::Inline(source) => state.realm.eval(&source, &mut host).map(|_| ()),
            PageScript::External {
                source: Some(source),
                resolved_url,
                ..
            } => state
                .realm
                .eval_with_url(
                    &source,
                    resolved_url.as_deref().unwrap_or_default(),
                    &mut host,
                )
                .map(|_| ()),
            PageScript::External { source: None, .. } => continue,
            PageScript::Module { input, inline, key } => {
                let key = match key {
                    Some(key) => key,
                    None if inline => format!("gust:inline-{index}"),
                    None => continue,
                };
                let Some(source) = modules
                    .sources
                    .get(&key)
                    .or_else(|| inline.then_some(&input))
                else {
                    continue;
                };
                let mut resolve =
                    |importer: &str, specifier: &str| modules.resolve(importer, specifier);
                let inline_url = inline
                    .then(|| key.strip_prefix("inline-module:"))
                    .flatten()
                    .and_then(|key| key.split_once(':'))
                    .map(|(_, url)| url);
                if let Some(url) = inline_url {
                    state
                        .realm
                        .evaluate_module_with_url(&key, url, source, &mut host, &mut resolve)
                } else {
                    state
                        .realm
                        .evaluate_module(&key, source, &mut host, &mut resolve)
                }
            }
        };
        if let Err(error) = result {
            errors.push(error.to_string());
        }
        flush_microtasks(&mut state.realm, &mut host, &mut errors);
    }
    // The document has been parsed and every script has run: DOMContentLoaded and load.
    if let Some(entry) = host.state.entries.get("loaded").cloned() {
        if let Err(error) = state.realm.call(entry, Value::Undefined, &[], &mut host) {
            errors.push(error.to_string());
        }
        let mut late = Vec::new();
        flush_microtasks(&mut state.realm, &mut host, &mut late);
        // A runaway microtask chain was already reported while the scripts ran.
        late.retain(|error| !errors.contains(error));
        errors.extend(late);
    }
    (state, errors)
}

impl ScriptState {
    /// Runs one classic script that was inserted into the document after it loaded. `url` is
    /// empty for an inline script.
    pub fn run_inserted_script(
        &mut self,
        document: &mut Document,
        source: &str,
        url: &str,
    ) -> Vec<String> {
        let mut host = DocumentHost {
            document,
            state: &mut self.host,
        };
        let mut errors = Vec::new();
        let result = if url.is_empty() {
            self.realm.eval(source, &mut host).map(|_| ())
        } else {
            self.realm.eval_with_url(source, url, &mut host).map(|_| ())
        };
        if let Err(error) = result {
            errors.push(error.to_string());
        }
        flush_microtasks(&mut self.realm, &mut host, &mut errors);
        errors
    }

    /// Fires `load` or `error` at a script element whose source the browser fetched.
    pub fn dispatch_script_event(
        &mut self,
        document: &mut Document,
        node: NodeId,
        name: &'static str,
    ) -> Vec<String> {
        self.dispatch_event(document, node, name, true).1
    }

    pub fn take_dynamic_imports(&mut self) -> Vec<gust_js::DynamicImportRequest> {
        self.realm.take_dynamic_import_requests()
    }

    pub fn complete_dynamic_import(
        &mut self,
        document: &mut Document,
        request: u32,
        response: Result<&str, &str>,
        graph: super::ModuleGraph,
    ) -> Vec<String> {
        let mut host = DocumentHost {
            document,
            state: &mut self.host,
        };
        let module = response.map_err(str::to_owned).and_then(|key| {
            graph
                .sources
                .get(key)
                .map(|source| (key, source.as_str()))
                .ok_or_else(|| "Module source unavailable".to_owned())
        });
        let mut errors = Vec::new();
        if let Err(error) = self.realm.complete_dynamic_import(
            request,
            module,
            &mut host,
            &mut |importer, specifier| graph.resolve(importer, specifier),
        ) {
            errors.push(error.to_string());
        }
        flush_microtasks(&mut self.realm, &mut host, &mut errors);
        errors
    }
    pub fn next_timer_delay(&self) -> Option<Duration> {
        self.host
            .timers
            .iter()
            .map(|timer| timer.due.saturating_duration_since(Instant::now()))
            .min()
    }

    pub fn run_due_timers(&mut self, document: &mut Document) -> bool {
        let mut host = DocumentHost {
            document,
            state: &mut self.host,
        };
        {
            let now = Instant::now();
            let Some((index, _)) = host
                .state
                .timers
                .iter()
                .enumerate()
                .filter(|(_, timer)| timer.due <= now)
                .min_by_key(|(_, timer)| (timer.due, timer.id))
            else {
                return false;
            };
            let timer = host.state.timers.remove(index);
            let mut errors = Vec::new();
            if let Err(error) = self.realm.call(
                timer.callback,
                Value::HostObject(WINDOW),
                &timer.args,
                &mut host,
            ) {
                errors.push(error.to_string());
            }
            flush_microtasks(&mut self.realm, &mut host, &mut errors);
            for error in errors {
                eprintln!("page timer: {error}");
            }
        }
        true
    }
    pub fn canvas_pixels(&self, id: NodeId) -> Option<(u32, u32, Vec<u8>)> {
        if let Some(surface) = self.host.canvas2d.get(&id) {
            return surface.pixels();
        }
        let surface = self.host.webgl.get(&id)?;
        Some((surface.width(), surface.height(), surface.read_rgba().ok()?))
    }

    pub fn has_click_handlers(&self) -> bool {
        self.host.listener_types.contains("click")
            || self.host.expandos.iter().any(|((_, name), value)| {
                name == "onclick" && matches!(value, Value::Object(_) | Value::HostFunction(_))
            })
    }

    pub fn update_video_playback(
        &mut self,
        document: &mut Document,
        target: NodeId,
        state: VideoPlaybackState,
        event: Option<VideoPlaybackEvent>,
    ) -> (bool, Vec<String>) {
        if document
            .node(target)
            .is_none_or(|node| node.name() != "video")
            || (!self.host.video_playback.contains_key(&target)
                && self.host.video_playback.len() >= MAX_RETAINED_NODES)
        {
            return (false, Vec::new());
        }
        self.host.video_playback.insert(target, state.normalized());
        if let Some(event) = event {
            let name = event.name();
            let handler = format!("on{name}");
            if self.host.listener_types.contains(name)
                || self.host.expandos.contains_key(&(target as u64, handler))
            {
                return (true, self.dispatch_event(document, target, name, true).1);
            }
        }
        (false, Vec::new())
    }

    pub fn dispatch_click(
        &mut self,
        document: &mut Document,
        target: NodeId,
        trusted: bool,
    ) -> (bool, Vec<String>) {
        self.dispatch_event(document, target, "click", trusted)
    }

    fn dispatch_event(
        &mut self,
        document: &mut Document,
        target: NodeId,
        name: &'static str,
        trusted: bool,
    ) -> (bool, Vec<String>) {
        if document.node(target).is_none() {
            return (false, Vec::new());
        }
        let (count, limit) = match name {
            "click" => (&mut self.host.click_events, MAX_CLICK_EVENTS),
            "timeupdate" => (&mut self.host.media_time_updates, MAX_MEDIA_TIME_UPDATES),
            _ => (&mut self.host.media_events, MAX_MEDIA_EVENTS),
        };
        // Time updates have their own budget so playback and click events stay available.
        if *count >= limit {
            return (false, Vec::new());
        }
        *count += 1;
        let Some(entry) = self.host.entries.get("dispatch").cloned() else {
            return (false, Vec::new());
        };
        let mut host = DocumentHost {
            document,
            state: &mut self.host,
        };
        let mut errors = Vec::new();
        let cancelled = match self.realm.call(
            entry,
            Value::Undefined,
            &[
                Value::HostObject(target as u64),
                Value::String(name.into()),
                Value::Bool(trusted),
            ],
            &mut host,
        ) {
            Ok(value) => value == Value::Bool(true),
            Err(error) => {
                errors.push(error.to_string());
                false
            }
        };
        flush_microtasks(&mut self.realm, &mut host, &mut errors);
        (cancelled, errors)
    }
}

struct DomDispatch<'a> {
    index: usize,
    runtime: &'a mut Realm,
    errors: Vec<String>,
}

impl DomDispatch<'_> {
    fn invoke(&mut self, host: &mut DocumentHost<'_>, target: u64, phase: u8, capture: bool) {
        let event = &mut host.state.events[self.index];
        event.phase = phase;
        event.current = Some(target);
        let name = event.name;
        let event_object = [Value::HostObject(EVENT_START + self.index as u64)];
        let callbacks: Vec<_> = host
            .state
            .listeners
            .iter()
            .filter(|item| item.target == target && item.name == name && item.capture == capture)
            .cloned()
            .collect();
        for listener in callbacks {
            if host.state.events[self.index].immediate {
                return;
            }
            if host.state.listeners.iter().any(|item| {
                item.target == target
                    && item.name == name
                    && item.capture == capture
                    && item.callback == listener.callback
            }) {
                if let Err(error) = self.runtime.call(
                    listener.callback,
                    Value::HostObject(target),
                    &event_object,
                    host,
                ) {
                    self.errors.push(error.to_string());
                }
            }
        }
        if !capture && !host.state.events[self.index].immediate {
            if let Some(callback) = host
                .state
                .expandos
                .get(&(target, format!("on{name}")))
                .cloned()
            {
                if matches!(callback, Value::Object(_) | Value::HostFunction(_)) {
                    match self.runtime.call(
                        callback,
                        Value::HostObject(target),
                        &event_object,
                        host,
                    ) {
                        Ok(Value::Bool(false)) if name == "click" => {
                            host.state.events[self.index].cancelled = true;
                        }
                        Ok(_) => {}
                        Err(error) => self.errors.push(error.to_string()),
                    }
                }
            }
        }
    }
}

struct DocumentHost<'a> {
    document: &'a mut Document,
    state: &'a mut HostState,
}

/// Calls a library entry point (`__gust.entry`) and settles the microtasks it started.
fn call_entry(
    state: &mut ScriptState,
    document: &mut Document,
    name: &str,
    args: &[Value],
) -> (Value, Vec<String>) {
    let Some(entry) = state.host.entries.get(name).cloned() else {
        return (Value::Undefined, Vec::new());
    };
    let mut host = DocumentHost {
        document,
        state: &mut state.host,
    };
    let mut errors = Vec::new();
    let value = match state.realm.call(entry, Value::Undefined, args, &mut host) {
        Ok(value) => value,
        Err(error) => {
            errors.push(error.to_string());
            Value::Undefined
        }
    };
    flush_microtasks(&mut state.realm, &mut host, &mut errors);
    (value, errors)
}

fn flush_microtasks(realm: &mut Realm, host: &mut DocumentHost<'_>, errors: &mut Vec<String>) {
    for _ in 0..8 {
        errors.extend(
            realm
                .drain_jobs(host)
                .into_iter()
                .map(|error| error.to_string()),
        );
        mse::checkpoint(realm, host, errors);
        let mut worked = false;
        if let Some(log) = host.document.take_mutations() {
            if let Some(entry) = host.state.entries.get("mutations").cloned() {
                worked = true;
                if let Err(error) = realm.call(entry, Value::Undefined, &[Value::String(log)], host)
                {
                    errors.push(error.to_string());
                }
            }
        }
        let sets = std::mem::take(&mut host.state.deferred_sets);
        if let (false, Some(entry)) = (
            sets.is_empty(),
            host.state.entries.get("accessorSet").cloned(),
        ) {
            worked = true;
            for (object, name, value) in sets {
                let owner = match object {
                    0 => "document",
                    WINDOW => "window",
                    _ => "node",
                };
                if let Err(error) = realm.call(
                    entry.clone(),
                    Value::Undefined,
                    &[
                        Value::String(owner.into()),
                        Value::String(name),
                        value,
                        Value::Number(object as f64),
                    ],
                    host,
                ) {
                    errors.push(error.to_string());
                }
            }
        }
        if !worked {
            break;
        }
    }
    errors.append(&mut host.state.pending_errors);
}

impl Host for DocumentHost<'_> {
    fn require_trusted_types(&self) -> bool {
        self.state.env.csp.requires_trusted_types()
    }

    fn allow_trusted_type_policy(&self, name: &str, duplicate: bool) -> bool {
        self.state.env.csp.allows_trusted_policy(name, duplicate)
    }

    fn allow_string_compilation(&self) -> Result<(), String> {
        self.state
            .env
            .csp
            .check_eval()
            .map_err(|violation| violation.to_string())
    }

    fn trusted_property_sink(&self, object: u64, name: &str) -> Option<gust_js::TrustedType> {
        use gust_js::TrustedType;
        if object >= CHILDREN {
            return None;
        }
        let node = self.document.node(object as NodeId)?;
        match name {
            "innerHTML" if !node.name().is_empty() => Some(TrustedType::Html),
            "textContent" | "text" if node.name() == "script" => Some(TrustedType::Script),
            "src" if node.name() == "script" => Some(TrustedType::ScriptUrl),
            _ => None,
        }
    }

    fn trusted_call_sink(
        &self,
        function: u64,
        receiver: &Value,
        args: &[Value],
    ) -> Option<(usize, gust_js::TrustedType)> {
        use gust_js::TrustedType;
        let Value::HostObject(object) = receiver else {
            return None;
        };
        if *object >= CHILDREN {
            return None;
        }
        let node = self.document.node(*object as NodeId)?;
        if node.name().is_empty() {
            return None;
        }
        if function == INSERT_HTML {
            return Some((1, TrustedType::Html));
        }
        if function == SET_ATTRIBUTE
            && node.name() == "script"
            && matches!(args.first(), Some(Value::String(name)) if name.eq_ignore_ascii_case("src"))
        {
            return Some((1, TrustedType::ScriptUrl));
        }
        None
    }
    fn is_global_object(&self, object: u64) -> bool {
        object == WINDOW
    }
    fn construct(&mut self, constructor: u64, args: &[Value]) -> Result<Option<Value>, String> {
        if constructor == mse::CONSTRUCTOR {
            return self.state.mse.construct().map(Some);
        }
        if constructor == websocket::CONSTRUCTOR {
            return self.state.sockets.construct(args).map(Some);
        }
        Ok(None)
    }

    fn get_function(&mut self, function: u64, name: &str) -> Result<Value, String> {
        Ok(match function {
            websocket::CONSTRUCTOR => websocket::constant(name),
            media::MEDIA_CTOR if name == "prototype" => Value::HostObject(MEDIA_PROTOTYPE),
            media::MEDIA_CTOR..=media::AUDIO_CTOR => media::constant(name),
            NODE_CTOR if name != "prototype" => node_constant(name),
            _ => {
                let class = match function {
                    NODE_CTOR => Some("Node"),
                    ELEMENT_CTOR => Some("Element"),
                    HTML_ELEMENT_CTOR => Some("HTMLElement"),
                    IFRAME_CTOR => Some("HTMLIFrameElement"),
                    DOCUMENT_CTOR => Some("Document"),
                    TEXT_CTOR => Some("Text"),
                    other => classes::constructor_class(other),
                };
                match class.zip((name == "prototype").then_some(())) {
                    Some((class, ())) => self
                        .state
                        .protos
                        .get(class)
                        .cloned()
                        .unwrap_or(Value::Undefined),
                    None => mse::get_function(function, name),
                }
            }
        })
    }

    fn has_instance(&mut self, constructor: u64, value: &Value) -> Result<Option<bool>, String> {
        if let Some(result) = self.state.mse.instance(constructor, value) {
            return Ok(Some(result));
        }
        if constructor == websocket::CONSTRUCTOR {
            return Ok(Some(
                matches!(value, Value::HostObject(id) if self.state.sockets.id(*id).is_some()),
            ));
        }
        let class = match constructor {
            NODE_CTOR => "Node",
            ELEMENT_CTOR => "Element",
            HTML_ELEMENT_CTOR => "HTMLElement",
            IFRAME_CTOR => "HTMLIFrameElement",
            DOCUMENT_CTOR => "Document",
            TEXT_CTOR => "Text",
            media::MEDIA_CTOR => "HTMLMediaElement",
            media::VIDEO_CTOR => "HTMLVideoElement",
            media::AUDIO_CTOR => "HTMLAudioElement",
            other => match classes::constructor_class(other) {
                Some(class) => class,
                None => return Ok(None),
            },
        };
        let node = match value {
            Value::HostObject(id) if *id < CHILDREN => self.document.node(*id as NodeId),
            _ => None,
        };
        Ok(Some(node.is_some_and(|node| {
            classes::node_is(&node.kind, node.name(), class)
        })))
    }

    fn get_global(&mut self, name: &str) -> Result<Option<Value>, String> {
        if name == "__gust" {
            return Ok(self.state.native_open.then_some(Value::HostObject(NATIVE)));
        }
        if let Some(value) = self.state.expandos.get(&(WINDOW, name.to_owned())) {
            return Ok(Some(value.clone()));
        }
        if let Some(value) = self.state.expandos.get(&(GLOBAL_ALIAS, name.to_owned())) {
            return Ok(Some(value.clone()));
        }
        if let Some(constructor) = dom_constructor(name) {
            return Ok(Some(Value::HostFunction(constructor)));
        }
        if let Some(method) = match name {
            "setTimeout" => Some(SET_TIMEOUT),
            "clearTimeout" => Some(CLEAR_TIMEOUT),
            _ => None,
        } {
            return Ok(Some(Value::HostFunction(method)));
        }
        let id = match name {
            "document" => 0,
            "window" | "self" | "globalThis" => WINDOW,
            "console" => CONSOLE,
            "navigator" => NAVIGATOR,
            _ => return Ok(None),
        };
        Ok(Some(Value::HostObject(id)))
    }

    fn get(&mut self, object: u64, name: &str) -> Result<Value, String> {
        if let Some(value) = self.state.expandos.get(&(object, name.to_owned())) {
            return Ok(value.clone());
        }
        if object == NATIVE {
            return native::lookup(name).ok_or_else(|| format!("Unknown native function {name}"));
        }
        if let Some(method) = self.js_method(object, name) {
            return Ok(method);
        }
        if let Some(value) = self.get_ext(object, name)? {
            return Ok(value);
        }
        if object == WINDOW {
            if let Some(constructor) = dom_constructor(name) {
                return Ok(Value::HostFunction(constructor));
            }
        }
        if let Some(id) = self.state.sockets.id(object) {
            return Ok(self.state.sockets.get(id, name));
        }
        if let Some(value) = self.state.mse.get(object, name) {
            return Ok(value);
        }
        if (STYLE..STYLE_END).contains(&object) {
            let node = self
                .document
                .node((object - STYLE) as NodeId)
                .ok_or("Invalid style object")?;
            let text = node.attribute("style").unwrap_or("");
            return Ok(if name == "cssText" {
                string(text)
            } else if let Some(property) = style_property(name) {
                string(style_value(text, &property))
            } else {
                Value::Undefined
            });
        }
        if (GL_OBJECT..WINDOW).contains(&object) {
            return Ok(Value::Undefined);
        }
        if let Some(canvas) = canvas2d_node(object) {
            let context = self
                .state
                .canvas2d
                .get(&canvas)
                .ok_or("Invalid 2D context")?;
            return Ok(match name {
                "canvas" => host_node(canvas),
                "fillStyle" => context.fill_style(),
                "fillRect" => Value::HostFunction(canvas2d::FILL_RECT),
                "clearRect" => Value::HostFunction(canvas2d::CLEAR_RECT),
                _ => Value::Undefined,
            });
        }
        if (WEBGL..GL_OBJECT).contains(&object) {
            return Ok(match name {
                "createShader" => Value::HostFunction(CREATE_SHADER),
                "shaderSource" => Value::HostFunction(SHADER_SOURCE),
                "compileShader" => Value::HostFunction(COMPILE_SHADER),
                "getShaderParameter" => Value::HostFunction(GET_SHADER_PARAMETER),
                "getShaderInfoLog" => Value::HostFunction(GET_SHADER_INFO_LOG),
                "createProgram" => Value::HostFunction(CREATE_PROGRAM),
                "attachShader" => Value::HostFunction(ATTACH_SHADER),
                "linkProgram" => Value::HostFunction(LINK_PROGRAM),
                "getProgramParameter" => Value::HostFunction(GET_PROGRAM_PARAMETER),
                "getProgramInfoLog" => Value::HostFunction(GET_PROGRAM_INFO_LOG),
                "useProgram" => Value::HostFunction(USE_PROGRAM),
                "getAttribLocation" => Value::HostFunction(GET_ATTRIB_LOCATION),
                "createBuffer" => Value::HostFunction(CREATE_BUFFER),
                "bindBuffer" => Value::HostFunction(BIND_BUFFER),
                "bufferData" => Value::HostFunction(BUFFER_DATA),
                "vertexAttribPointer" => Value::HostFunction(VERTEX_ATTRIB_POINTER),
                "enableVertexAttribArray" => Value::HostFunction(ENABLE_VERTEX_ATTRIB_ARRAY),
                "drawArrays" => Value::HostFunction(DRAW_ARRAYS),
                "ARRAY_BUFFER" => Value::Number(34962.0),
                "STATIC_DRAW" => Value::Number(35044.0),
                "DYNAMIC_DRAW" => Value::Number(35048.0),
                "STREAM_DRAW" => Value::Number(35040.0),
                "FLOAT" => Value::Number(5126.0),
                "TRIANGLES" => Value::Number(4.0),
                "VERTEX_SHADER" => Value::Number(35633.0),
                "FRAGMENT_SHADER" => Value::Number(35632.0),
                "COMPILE_STATUS" => Value::Number(35713.0),
                "LINK_STATUS" => Value::Number(35714.0),
                "SHADER_TYPE" => Value::Number(35663.0),
                "clearColor" => Value::HostFunction(CLEAR_COLOR),
                "clear" => Value::HostFunction(CLEAR),
                "COLOR_BUFFER_BIT" => Value::Number(16384.0),
                "canvas" => host_node((object - WEBGL) as NodeId),
                "drawingBufferWidth" => Value::Number(
                    self.state
                        .webgl
                        .get(&((object - WEBGL) as NodeId))
                        .map_or(0, |s| s.width()) as f64,
                ),
                "drawingBufferHeight" => Value::Number(
                    self.state
                        .webgl
                        .get(&((object - WEBGL) as NodeId))
                        .map_or(0, |s| s.height()) as f64,
                ),
                _ => Value::Undefined,
            });
        }
        if object >= EVENT_START {
            return self.get_event(object, name);
        }
        if name == "addEventListener" && (object == WINDOW || object < CHILDREN) {
            return Ok(Value::HostFunction(ADD_LISTENER));
        }
        if name == "removeEventListener" && (object == WINDOW || object < CHILDREN) {
            return Ok(Value::HostFunction(REMOVE_LISTENER));
        }
        let value = match object {
            WINDOW => match name {
                "setTimeout" => Value::HostFunction(SET_TIMEOUT),
                "clearTimeout" => Value::HostFunction(CLEAR_TIMEOUT),
                "document" => Value::HostObject(0),
                "window" | "self" | "globalThis" => Value::HostObject(WINDOW),
                "console" => Value::HostObject(CONSOLE),
                "navigator" => Value::HostObject(NAVIGATOR),
                _ => Value::Undefined,
            },
            CONSOLE => match name {
                "log" | "info" | "warn" | "error" => Value::HostFunction(LOG),
                _ => Value::Undefined,
            },
            NAVIGATOR => match name {
                "language" => string(self.state.languages.first().map_or("en-US", String::as_str)),
                "languages" => Value::HostObject(LANGUAGES),
                "userAgent" if !self.state.env.user_agent.is_empty() => {
                    string(&self.state.env.user_agent)
                }
                _ => Value::Undefined,
            },
            MEDIA_PROTOTYPE => match name {
                "canPlayType" => Value::HostFunction(media::CAN_PLAY_TYPE),
                _ => media::constant(name),
            },
            LANGUAGES => match name {
                "length" => Value::Number(self.state.languages.len() as f64),
                _ => property_index(name)
                    .and_then(|index| self.state.languages.get(index))
                    .map_or(Value::Undefined, |language| string(language)),
            },
            CHILDREN..=LAST_COLLECTION => match name {
                "length" => Value::Number(self.collection_iter(object)?.count() as f64),
                "item" => Value::HostFunction(ITEM),
                _ => {
                    let index = property_index(name);
                    index
                        .and_then(|index| self.collection_item(object, index).ok().flatten())
                        .map_or(Value::Undefined, host_node)
                }
            },
            _ => self.get_node(object as NodeId, name)?,
        };
        Ok(value)
    }

    fn set(&mut self, object: u64, name: &str, value: Value) -> Result<(), String> {
        if self.state.mse.is_read_only(object, name) {
            return Ok(());
        }
        if (object == WINDOW || object == 0)
            && self
                .state
                .accessors
                .iter()
                .any(|(owner, property)| *owner == object && property == name)
        {
            // Library-implemented setter: run it once the current script step ends.
            if self.state.deferred_sets.len() < 64 {
                self.state
                    .deferred_sets
                    .push((object, name.to_owned(), value));
            }
            return Ok(());
        }
        if let Some(canvas) = canvas2d_node(object) {
            if name == "fillStyle" {
                let context = self
                    .state
                    .canvas2d
                    .get_mut(&canvas)
                    .ok_or("Invalid 2D context")?;
                context.set_fill_style(value);
                return Ok(());
            }
            if name == "canvas" {
                return Ok(());
            }
        }
        if self.state.sockets.id(object).is_some()
            && (matches!(name, "readyState" | "url" | "protocol" | "extensions")
                || websocket::constant(name) != Value::Undefined)
        {
            return Ok(());
        }
        if (STYLE..STYLE_END).contains(&object) {
            let id = (object - STYLE) as NodeId;
            if name == "cssText" {
                let text = if matches!(value, Value::Null) {
                    String::new()
                } else {
                    value.to_js_string()
                };
                return self.document.set_attribute(id, "style", text);
            }
            if let Some(property) = style_property(name) {
                let text = self
                    .document
                    .node(id)
                    .ok_or("Invalid style object")?
                    .attribute("style")
                    .unwrap_or("");
                let value = if matches!(value, Value::Null) {
                    String::new()
                } else {
                    value.to_js_string()
                };
                if value.contains(';') {
                    return Ok(());
                }
                let mut declarations: Vec<String> = text
                    .split(';')
                    .filter_map(|part| {
                        let (key, _) = part.split_once(':')?;
                        (!key.trim().eq_ignore_ascii_case(&property))
                            .then(|| part.trim().to_owned())
                    })
                    .collect();
                if !value.trim().is_empty() {
                    declarations.push(format!("{}: {}", property, value.trim()));
                }
                let text = if declarations.is_empty() {
                    String::new()
                } else {
                    format!("{};", declarations.join("; "))
                };
                return self.document.set_attribute(id, "style", text);
            }
        }
        if self.set_ext(object, name, &value)? {
            return Ok(());
        }
        if let Some(node) = self.document.node(object as NodeId) {
            match name {
                "innerHTML" if !node.name().is_empty() => {
                    let html = if matches!(value, Value::Null) {
                        String::new()
                    } else {
                        value.to_js_string()
                    };
                    return self.document.replace_inner_html(object as NodeId, &html);
                }
                "text" if node.name() == "script" => {
                    return self
                        .document
                        .set_text_content(object as NodeId, value.to_js_string());
                }
                "src" if node.name() == "script" => {
                    return self.document.set_attribute(
                        object as NodeId,
                        name,
                        value.to_js_string(),
                    );
                }
                "textContent" => {
                    let text = if matches!(value, Value::Null) {
                        String::new()
                    } else {
                        value.to_js_string()
                    };
                    return self.document.set_text_content(object as NodeId, text);
                }
                name if media::is_media_element(node.name())
                    && VideoPlaybackState::default().property(name) != Value::Undefined =>
                {
                    return Ok(());
                }
                "src" if node.name() == "video" => {
                    return self.set_video_src(object as NodeId, Some(value.to_js_string()));
                }
                "value" if node.name() == "input" => {
                    let value = if matches!(value, Value::Null) {
                        String::new()
                    } else {
                        value.to_js_string()
                    };
                    return self
                        .document
                        .set_script_input_value(object as NodeId, value);
                }
                "name" if node.name() == "input" => {
                    return self.document.set_attribute(
                        object as NodeId,
                        name,
                        value.to_js_string(),
                    );
                }
                "width" | "height" if node.name() == "canvas" => {
                    let id = object as NodeId;
                    let result = self.document.set_attribute(id, name, value.to_js_string());
                    if result.is_ok() {
                        self.resize_canvas(id);
                    }
                    return result;
                }
                "id" | "className" | "lang" if !node.name().is_empty() => {
                    let name = if name == "className" { "class" } else { name };
                    return self.document.set_attribute(
                        object as NodeId,
                        name,
                        value.to_js_string(),
                    );
                }
                "style" if !node.name().is_empty() => {
                    return self.document.set_attribute(
                        object as NodeId,
                        "style",
                        value.to_js_string(),
                    );
                }
                "parentElement" | "lastChild" | "nextSibling" | "previousSibling" => return Ok(()),
                "lastElementChild" if object == 0 || !node.name().is_empty() => return Ok(()),
                "nextElementSibling" | "previousElementSibling" if object != 0 => return Ok(()),
                _ => {}
            }
        }
        let key = (object, name.to_owned());
        if self.state.expandos.len() >= MAX_EXPANDOS && !self.state.expandos.contains_key(&key) {
            return Err("DOM object property limit exceeded".into());
        }
        self.state.expandos.insert(key, value);
        Ok(())
    }

    fn uses_array_methods(&self, object: u64) -> bool {
        object == LANGUAGES
    }

    /// `Object.keys`, `for-in`, spread and `Object.assign` over the array-like and map-like
    /// host objects: `dataset`, `classList`, `attributes` and node collections.
    fn own_keys(&mut self, object: u64) -> Result<Option<Vec<String>>, String> {
        if let Some(keys) = self.view_keys(object) {
            return Ok(Some(keys));
        }
        if (CHILDREN..=LAST_COLLECTION).contains(&object) {
            let count = self.collection_iter(object)?.count();
            return Ok(Some((0..count).map(|index| index.to_string()).collect()));
        }
        Ok(None)
    }

    fn has_property(&mut self, object: u64, name: &str) -> Result<bool, String> {
        if self.state.expandos.contains_key(&(object, name.to_owned())) {
            return Ok(true);
        }
        Ok(!matches!(self.get(object, name)?, Value::Undefined))
    }

    fn iterable(&mut self, object: u64) -> Result<Option<Vec<Value>>, String> {
        if object == LANGUAGES {
            return Ok(Some(
                self.state
                    .languages
                    .iter()
                    .map(|language| string(language))
                    .collect(),
            ));
        }
        if (CHILDREN..=LAST_COLLECTION).contains(&object) {
            return Ok(Some(self.collection_iter(object)?.map(host_node).collect()));
        }
        Ok(None)
    }

    fn buffer_source_argument(&self, method: u64) -> Option<usize> {
        (method == mse::APPEND_BUFFER || method == native::function("netSendBytes")).then_some(0)
    }

    fn call_with_buffer_source(
        &mut self,
        method: u64,
        receiver: Value,
        args: &[Value],
        bytes: Vec<u8>,
    ) -> Result<Value, String> {
        if method == mse::APPEND_BUFFER {
            return self.state.mse.append(receiver, &bytes);
        }
        if method == native::function("netSendBytes") {
            return net::send_with_body(self, args, bytes);
        }
        Err("Invalid buffer source method".into())
    }

    fn call(&mut self, method: u64, receiver: Value, args: &[Value]) -> Result<Value, String> {
        if (NATIVE_FN..NATIVE_FN + native::NATIVES.len() as u64).contains(&method) {
            return native::call(self, method, args);
        }
        if mse::handles_method(method) {
            return self.state.mse.call(method, receiver, args);
        }
        if (NODE_CTOR..=TEXT_CTOR).contains(&method)
            || (media::MEDIA_CTOR..=media::AUDIO_CTOR).contains(&method)
            || classes::constructor_class(method).is_some()
            || method == websocket::CONSTRUCTOR
        {
            return Err("Illegal constructor".into());
        }
        if method == CLEAR_TIMEOUT {
            let id = match args.first() {
                Some(Value::Number(n)) if *n >= 1.0 && *n <= u32::MAX as f64 => *n as u32,
                _ => 0,
            };
            self.state.timers.retain(|timer| timer.id != id);
            return Ok(Value::Undefined);
        }
        if method == SET_TIMEOUT {
            let callback = args
                .first()
                .filter(|value| matches!(value, Value::Object(_) | Value::HostFunction(_)))
                .ok_or("Expected a timer callback")?;
            if self.state.timers.len() >= MAX_TIMERS {
                return Err("Timer limit exceeded".into());
            }
            let delay = match args.get(1) {
                Some(Value::Number(n)) => *n,
                Some(Value::String(s)) => s.trim().parse().unwrap_or(0.0),
                Some(Value::Bool(b)) => f64::from(u8::from(*b)),
                _ => 0.0,
            };
            let delay = if delay.is_finite() {
                delay.clamp(0.0, i32::MAX as f64) as u64
            } else {
                0
            };
            let mut id = self.state.next_timer_id;
            while self.state.timers.iter().any(|timer| timer.id == id) {
                id = id.wrapping_add(1).max(1);
            }
            self.state.next_timer_id = id.wrapping_add(1).max(1);
            self.state.timers.push(Timer {
                id,
                due: Instant::now() + Duration::from_millis(delay),
                callback: callback.clone(),
                args: args.iter().skip(2).cloned().collect(),
            });
            return Ok(Value::Number(id as f64));
        }
        if method == LOG {
            return Ok(Value::Undefined);
        }
        let Value::HostObject(receiver) = receiver else {
            return Err("Invalid receiver for DOM method".into());
        };
        if method == media::CAN_PLAY_TYPE {
            if receiver >= CHILDREN
                || !self
                    .document
                    .node(receiver as NodeId)
                    .is_some_and(|node| media::is_media_element(node.name()))
            {
                return Err("Invalid media element receiver".into());
            }
            let mime = args.first().ok_or("Expected a media type")?.to_js_string();
            return Ok(string(media::can_play_type(&mime)));
        }
        if matches!(method, websocket::SEND | websocket::CLOSE) {
            let id = self
                .state
                .sockets
                .id(receiver)
                .ok_or("Invalid WebSocket receiver")?;
            return if method == websocket::SEND {
                self.state.sockets.send(id, args)
            } else {
                self.state.sockets.close(id, args)
            };
        }
        if matches!(method, canvas2d::FILL_RECT | canvas2d::CLEAR_RECT) {
            let context = canvas2d_node(receiver)
                .and_then(|id| self.state.canvas2d.get_mut(&id))
                .ok_or("Invalid 2D context")?;
            context.rect(args, method == canvas2d::CLEAR_RECT);
            return Ok(Value::Undefined);
        }
        if (CREATE_BUFFER..=DRAW_ARRAYS).contains(&method) {
            return self.call_buffer(method, receiver, args);
        }
        if (CREATE_SHADER..=GET_ATTRIB_LOCATION).contains(&method) {
            return self.call_program(method, receiver, args);
        }
        if matches!(method, CLEAR_COLOR | CLEAR) {
            let id = receiver
                .checked_sub(WEBGL)
                .ok_or("Invalid WebGL receiver")? as NodeId;
            let surface = self
                .state
                .webgl
                .get_mut(&id)
                .ok_or("Invalid WebGL context")?;
            let number = |i: usize| match args.get(i) {
                Some(Value::Number(n)) => *n,
                Some(Value::Bool(v)) => {
                    if *v {
                        1.0
                    } else {
                        0.0
                    }
                }
                Some(Value::Null) => 0.0,
                Some(Value::String(s)) => s.parse().unwrap_or(f64::NAN),
                _ => f64::NAN,
            };
            if method == CLEAR_COLOR {
                let color = [number(0), number(1), number(2), number(3)];
                surface.clear_color(color[0], color[1], color[2], color[3]);
                self.state.clear_colors.insert(id, color);
            } else if (number(0) as u32) & 16384 != 0 {
                surface.clear().map_err(str::to_owned)?;
            }
            return Ok(Value::Undefined);
        }
        if method == GET_CONTEXT {
            let id = receiver as NodeId;
            let node = self.document.node(id).ok_or("Invalid canvas")?;
            if node.name() != "canvas" {
                return Ok(Value::Null);
            }
            let context = args.first().unwrap_or(&Value::Undefined).to_js_string();
            if context == "2d" && !self.state.webgl.contains_key(&id) {
                self.state
                    .canvas2d
                    .entry(id)
                    .or_insert_with(|| new_canvas2d(node));
                return Ok(Value::HostObject(canvas2d::CONTEXT + receiver));
            }
            if !matches!(context.as_str(), "webgl" | "experimental-webgl")
                || self.state.canvas2d.contains_key(&id)
            {
                return Ok(Value::Null);
            }
            if let std::collections::hash_map::Entry::Vacant(entry) = self.state.webgl.entry(id) {
                let width = canvas_dimension(node, "width", 300);
                let height = canvas_dimension(node, "height", 150);
                let Ok(surface) = crate::webgl::WebGlSurface::new(width, height) else {
                    return Ok(Value::Null);
                };
                entry.insert(surface);
                self.state.programs.entry(id).or_default();
            }
            return Ok(Value::HostObject(WEBGL + receiver));
        }
        if matches!(method, PREVENT_DEFAULT | STOP_PROPAGATION | STOP_IMMEDIATE) {
            let event = self
                .state
                .events
                .get_mut(event_index(receiver)?)
                .ok_or("Invalid event")?;
            match method {
                PREVENT_DEFAULT if event.name == "click" => event.cancelled = true,
                PREVENT_DEFAULT => {}
                STOP_PROPAGATION => event.stopped = true,
                STOP_IMMEDIATE => {
                    event.stopped = true;
                    event.immediate = true;
                }
                _ => unreachable!(),
            }
            return Ok(Value::Undefined);
        }
        if matches!(method, ADD_LISTENER | REMOVE_LISTENER) {
            return self.listener(receiver, method == ADD_LISTENER, args);
        }
        if method == ITEM {
            let index = args
                .first()
                .and_then(|value| property_index(&value.to_js_string()));
            let found = index.map_or(Ok(None), |index| self.collection_item(receiver, index))?;
            return Ok(found.map_or(Value::Null, host_node));
        }
        let node = self
            .document
            .node(receiver as NodeId)
            .ok_or("Invalid DOM node")?;
        let id = receiver as NodeId;
        let arg = |index: usize| args.get(index).unwrap_or(&Value::Undefined).to_js_string();

        let result = match method {
            ID if id == 0 => self.document.by_id(&arg(0)).map_or(Value::Null, host_node),
            QUERY => self
                .document
                .query_selector_all(id, &arg(0))?
                .first()
                .copied()
                .map_or(Value::Null, host_node),
            QUERY_ALL => {
                let matching = self.document.query_selector_all(id, &arg(0))?;
                self.save_collection(matching)?
            }
            CREATE_ELEMENT if id == 0 => host_node(self.document.create_element(&arg(0))?),
            CREATE_TEXT if id == 0 => host_node(self.document.create_text(arg(0))?),
            GET_ATTRIBUTE => node
                .attribute_ignore_ascii_case(&arg(0))
                .map_or(Value::Null, string),
            HAS_ATTRIBUTE => Value::Bool(node.attribute_ignore_ascii_case(&arg(0)).is_some()),
            SET_ATTRIBUTE | REMOVE_ATTRIBUTE => {
                let name = arg(0).to_ascii_lowercase();
                if node.name() == "video" && name == "src" {
                    self.set_video_src(id, (method == SET_ATTRIBUTE).then(|| arg(1)))?;
                    return Ok(Value::Undefined);
                }
                let resize = node.name() == "canvas" && matches!(name.as_str(), "width" | "height");
                let video = match (node.name(), name.as_str()) {
                    ("source", "src" | "type") => node.parent,
                    _ => None,
                }
                .filter(|video| self.state.video_playback.contains_key(video));
                let selected = video.and_then(|video| {
                    super::video::direct_source(self.document, video)
                        .map(|source| source.src.to_owned())
                });
                if method == SET_ATTRIBUTE {
                    self.document.set_attribute(id, &name, arg(1))?;
                } else {
                    self.document.remove_attribute(id, &name);
                }
                if let Some(video) = video {
                    let current =
                        super::video::direct_source(self.document, video).map(|source| source.src);
                    if selected.as_deref() != current {
                        self.state.video_playback.remove(&video);
                    }
                }
                if resize {
                    self.resize_canvas(id);
                }
                Value::Undefined
            }
            APPEND_CHILD => {
                let child = node_argument(args.first())?;
                self.document.insert_child(id, child, false)?;
                host_node(child)
            }
            INSERT_BEFORE => {
                let child = node_argument(args.first())?;
                let reference = match args.get(1) {
                    Some(Value::Null | Value::Undefined) => None,
                    value => Some(node_argument(value)?),
                };
                self.document.insert_before(id, child, reference)?;
                host_node(child)
            }
            REMOVE_CHILD => {
                let child = node_argument(args.first())?;
                self.document.remove_child(id, child)?;
                host_node(child)
            }
            REPLACE_CHILD => {
                let child = node_argument(args.first())?;
                let old = node_argument(args.get(1))?;
                self.document.replace_child(id, child, old)?;
                host_node(old)
            }
            CONTAINS => {
                let child = match args.first() {
                    None | Some(Value::Null | Value::Undefined) => None,
                    Some(Value::HostObject(node)) if *node < CHILDREN => Some(*node as NodeId),
                    _ => return Err("Expected a DOM node".into()),
                };
                Value::Bool(child.is_some_and(|child| self.document.contains(id, child)))
            }
            APPEND | PREPEND => {
                let prepend = method == PREPEND;
                if prepend {
                    for value in args.iter().rev() {
                        self.append(id, value, true)?;
                    }
                } else {
                    for value in args {
                        self.append(id, value, false)?;
                    }
                }
                Value::Undefined
            }
            REMOVE => {
                self.document.remove(id);
                Value::Undefined
            }
            INSERT_HTML => {
                self.document.insert_adjacent_html(id, &arg(0), &arg(1))?;
                Value::Undefined
            }
            _ => return Err("Invalid DOM method or receiver".into()),
        };
        Ok(result)
    }
}

impl DocumentHost<'_> {
    /// Classes of a host object, most specific first, ending with empty strings.
    fn host_classes(&self, object: u64) -> [&'static str; 6] {
        if object == WINDOW {
            return ["Window", "EventTarget", "", "", "", ""];
        }
        if object < CHILDREN {
            if let Some(node) = self.document.node(object as NodeId) {
                return classes::chain(&node.kind, node.name());
            }
        }
        if canvas2d_node(object).is_some() {
            return ["CanvasRenderingContext2D", "", "", "", "", ""];
        }
        if self.owner_of(object).is_some() {
            let class = match dom_ops::view_kind(object) {
                Some(dom_ops::View::Attributes) => "NamedNodeMap",
                Some(dom_ops::View::Dataset) => "DOMStringMap",
                _ => "DOMTokenList",
            };
            return [class, "", "", "", "", ""];
        }
        if (CHILDREN..=LAST_COLLECTION).contains(&object) {
            return [
                if object >= CHILD_NODES {
                    "NodeList"
                } else {
                    "HTMLCollection"
                },
                "",
                "",
                "",
                "",
                "",
            ];
        }
        [""; 6]
    }

    /// A method written in JavaScript for this host object, if the library registered one.
    fn js_method(&self, object: u64, name: &str) -> Option<Value> {
        let candidates = self.state.js_methods.get(name)?;
        let classes = self.host_classes(object);
        classes
            .iter()
            .take_while(|class| !class.is_empty())
            .find_map(|class| {
                candidates
                    .iter()
                    .find(|(candidate, _)| candidate == class)
                    .map(|(_, function)| function.clone())
            })
    }

    fn call_buffer(&mut self, method: u64, receiver: u64, args: &[Value]) -> Result<Value, String> {
        let context = receiver
            .checked_sub(WEBGL)
            .filter(|_| receiver < GL_OBJECT)
            .ok_or("Invalid WebGL receiver")? as NodeId;
        if !self.state.webgl.contains_key(&context) {
            return Err("Invalid WebGL context".into());
        }
        let number = |i: usize| match args.get(i) {
            Some(Value::Number(n)) if n.is_finite() => *n,
            _ => f64::NAN,
        };
        let buffer = match args.get(1) {
            Some(Value::HostObject(handle)) => handle
                .checked_sub(GL_OBJECT)
                .and_then(|i| self.state.gl_objects.get(i as usize))
                .and_then(|&(owner, kind, id)| (owner == context && kind == 2).then_some(id)),
            _ => None,
        };
        let state = self.state.buffers.entry(context).or_default();
        match method {
            CREATE_BUFFER => {
                return Ok(state.create_buffer().map_or(Value::Null, |id| {
                    let handle = GL_OBJECT + self.state.gl_objects.len() as u64;
                    self.state.gl_objects.push((context, 2, id));
                    Value::HostObject(handle)
                }));
            }
            BIND_BUFFER => {
                if buffer.is_some() || matches!(args.get(1), Some(Value::Null)) {
                    state.bind_buffer(number(0) as u32, buffer);
                }
            }
            BUFFER_DATA => {
                if let Some(Value::Float32Array(values)) = args.get(1) {
                    let bytes: Vec<u8> = values
                        .borrow()
                        .iter()
                        .flat_map(|v| v.to_ne_bytes())
                        .collect();
                    state.buffer_data(number(0) as u32, &bytes, number(2) as u32);
                }
            }
            VERTEX_ATTRIB_POINTER => {
                let offset = number(5);
                if offset.is_finite()
                    && offset >= 0.0
                    && offset.fract() == 0.0
                    && offset <= usize::MAX as f64
                {
                    state.vertex_attrib_pointer(
                        number(0) as u32,
                        number(1) as i32,
                        number(2) as u32,
                        matches!(args.get(3), Some(Value::Bool(true))),
                        number(4) as i32,
                        offset as usize,
                    );
                }
            }
            ENABLE_VERTEX_ATTRIB_ARRAY => {
                state.enable_vertex_attrib_array(number(0) as u32, true);
            }
            DRAW_ARRAYS => {
                if let Some(executable) = self
                    .state
                    .programs
                    .get(&context)
                    .and_then(|s| s.current_executable())
                {
                    if let Ok(vertices) =
                        state.draw_arrays(number(0) as u32, number(1) as i32, number(2) as i32, 0)
                    {
                        if !vertices.is_empty() {
                            self.state
                                .webgl
                                .get_mut(&context)
                                .unwrap()
                                .draw_triangles(&vertices, &executable.color)
                                .map_err(str::to_owned)?;
                        }
                    }
                }
            }
            _ => return Err("Invalid WebGL method".into()),
        }
        Ok(Value::Undefined)
    }

    fn call_program(
        &mut self,
        method: u64,
        receiver: u64,
        args: &[Value],
    ) -> Result<Value, String> {
        use crate::gl_program::ShaderKind;
        let context = receiver
            .checked_sub(WEBGL)
            .filter(|_| receiver < GL_OBJECT)
            .ok_or("Invalid WebGL receiver")? as NodeId;
        if !self.state.webgl.contains_key(&context) {
            return Err("Invalid WebGL context".into());
        }
        let lookup = |arg: Option<&Value>, shader: bool| -> Option<u32> {
            let Value::HostObject(handle) = arg? else {
                return None;
            };
            let index = handle.checked_sub(GL_OBJECT)? as usize;
            let &(owner, kind, id) = self.state.gl_objects.get(index)?;
            (owner == context && kind == if shader { 0 } else { 1 }).then_some(id)
        };
        let first_shader = lookup(args.first(), true);
        let first_program = lookup(args.first(), false);
        let second_shader = lookup(args.get(1), true);
        let number = |i: usize| match args.get(i) {
            Some(Value::Number(n)) => *n as u32,
            _ => 0,
        };
        let state = self.state.programs.entry(context).or_default();
        let result = match method {
            CREATE_SHADER => {
                let kind = match number(0) {
                    35633 => ShaderKind::Vertex,
                    35632 => ShaderKind::Fragment,
                    _ => return Ok(Value::Null),
                };
                state.create_shader(kind).map(|id| (true, id))
            }
            CREATE_PROGRAM => state.create_program().map(|id| (false, id)),
            SHADER_SOURCE => {
                if let Some(id) = first_shader {
                    state.shader_source(
                        id,
                        &args.get(1).unwrap_or(&Value::Undefined).to_js_string(),
                    );
                }
                return Ok(Value::Undefined);
            }
            COMPILE_SHADER => {
                if let Some(id) = first_shader {
                    state.compile_shader(id);
                }
                return Ok(Value::Undefined);
            }
            GET_SHADER_PARAMETER => {
                return Ok(first_shader
                    .and_then(|id| match number(1) {
                        35713 => state.shader_compile_status(id).map(Value::Bool),
                        35663 => state.shader_kind(id).map(|kind| {
                            Value::Number(match kind {
                                ShaderKind::Vertex => 35633.0,
                                ShaderKind::Fragment => 35632.0,
                            })
                        }),
                        _ => None,
                    })
                    .unwrap_or(Value::Null));
            }
            GET_SHADER_INFO_LOG => {
                return Ok(first_shader
                    .and_then(|id| state.shader_info_log(id))
                    .map_or(Value::Null, string));
            }
            ATTACH_SHADER => {
                if let (Some(p), Some(s)) = (first_program, second_shader) {
                    state.attach_shader(p, s);
                }
                return Ok(Value::Undefined);
            }
            LINK_PROGRAM => {
                if let Some(id) = first_program {
                    state.link_program(id);
                }
                return Ok(Value::Undefined);
            }
            GET_PROGRAM_PARAMETER => {
                return Ok(first_program
                    .filter(|_| number(1) == 35714)
                    .and_then(|id| state.program_link_status(id))
                    .map_or(Value::Null, Value::Bool));
            }
            GET_PROGRAM_INFO_LOG => {
                return Ok(first_program
                    .and_then(|id| state.program_info_log(id))
                    .map_or(Value::Null, string));
            }
            USE_PROGRAM => {
                if matches!(args.first(), Some(Value::Null)) {
                    state.use_program(None);
                } else if let Some(id) = first_program {
                    state.use_program(Some(id));
                }
                return Ok(Value::Undefined);
            }
            GET_ATTRIB_LOCATION => {
                return Ok(Value::Number(
                    first_program
                        .and_then(|id| state.executable(id))
                        .filter(|exe| {
                            args.get(1).unwrap_or(&Value::Undefined).to_js_string()
                                == exe.attribute_name
                        })
                        .map_or(-1.0, |_| 0.0),
                ));
            }
            _ => return Err("Invalid WebGL method".into()),
        };
        Ok(result.map_or(Value::Null, |(shader, id)| {
            let handle = GL_OBJECT + self.state.gl_objects.len() as u64;
            self.state
                .gl_objects
                .push((context, if shader { 0 } else { 1 }, id));
            Value::HostObject(handle)
        }))
    }
    fn get_event(&self, object: u64, name: &str) -> Result<Value, String> {
        let event = self
            .state
            .events
            .get(event_index(object)?)
            .ok_or("Invalid event")?;
        Ok(match name {
            "type" => string(event.name),
            "target" => Value::HostObject(event.target),
            "currentTarget" => event.current.map_or(Value::Null, Value::HostObject),
            "eventPhase" => Value::Number(f64::from(event.phase)),
            "bubbles" | "cancelable" => Value::Bool(event.name == "click"),
            "isTrusted" => Value::Bool(event.trusted),
            "defaultPrevented" => Value::Bool(event.cancelled),
            "preventDefault" => Value::HostFunction(PREVENT_DEFAULT),
            "stopPropagation" => Value::HostFunction(STOP_PROPAGATION),
            "stopImmediatePropagation" => Value::HostFunction(STOP_IMMEDIATE),
            _ => Value::Undefined,
        })
    }

    fn set_video_src(&mut self, video: NodeId, url: Option<String>) -> Result<(), String> {
        let previous =
            super::video::direct_source(self.document, video).map(|source| source.src.to_owned());
        let node = self.document.node(video).ok_or("Invalid video element")?;
        let previous_blob = node.attribute("src").filter(|url| url.starts_with("blob:"));
        let blob_changed = previous_blob != url.as_deref().filter(|url| url.starts_with("blob:"));
        if let Some(url) = url {
            self.document.set_attribute(video, "src", url)?;
        } else {
            self.document.remove_attribute(video, "src");
        }
        let node = self.document.node(video).ok_or("Invalid video element")?;
        self.state.mse.sync_video(video, node.attribute("src"));
        let current = super::video::direct_source(self.document, video).map(|source| source.src);
        if blob_changed || previous.as_deref() != current {
            self.state.video_playback.remove(&video);
        }
        Ok(())
    }

    fn listener(&mut self, target: u64, add: bool, args: &[Value]) -> Result<Value, String> {
        if target != WINDOW
            && self.state.sockets.id(target).is_none()
            && !self.state.mse.has_target(target)
            && (target >= CHILDREN || self.document.node(target as NodeId).is_none())
        {
            return Err("Invalid event target".into());
        }
        let name = args.first().unwrap_or(&Value::Undefined).to_js_string();
        let Some(callback @ (Value::Object(_) | Value::HostFunction(_))) = args.get(1) else {
            return Ok(Value::Undefined);
        };
        let capture = matches!(args.get(2), Some(Value::Bool(true)));
        let matching = |item: &Listener| {
            item.target == target
                && item.name == name
                && item.capture == capture
                && item.callback == *callback
        };
        if !add {
            self.state.listeners.retain(|item| !matching(item));
        } else if !self.state.listeners.iter().any(matching) {
            if self.state.listeners.len() >= MAX_LISTENERS || name.len() > 128 {
                return Err("DOM event listener limit exceeded".into());
            }
            self.state.listeners.push(Listener {
                target,
                name,
                callback: callback.clone(),
                capture,
            });
        }
        Ok(Value::Undefined)
    }

    fn resize_canvas(&mut self, id: NodeId) {
        let node = &self.document.nodes[id];
        if let Some(context) = self.state.canvas2d.get_mut(&id) {
            *context = new_canvas2d(node);
        }
        if !self.state.webgl.contains_key(&id) {
            return;
        }
        if let Ok(mut surface) = crate::webgl::WebGlSurface::new(
            canvas_dimension(node, "width", 300),
            canvas_dimension(node, "height", 150),
        ) {
            if let Some(&[r, g, b, a]) = self.state.clear_colors.get(&id) {
                surface.clear_color(r, g, b, a);
            }
            self.state.webgl.insert(id, surface);
        } else {
            self.state.webgl.remove(&id);
        }
    }

    fn get_node(&self, id: NodeId, name: &str) -> Result<Value, String> {
        let node = self.document.node(id).ok_or("Invalid DOM node")?;
        let is_element = !node.name().is_empty();
        let value = match name {
            "src" if node.name() == "video" => string(node.attribute("src").unwrap_or_default()),
            "value" if node.name() == "input" => {
                string(self.document.input_value(id).unwrap_or_default())
            }
            "name" if node.name() == "input" => string(node.attribute("name").unwrap_or_default()),
            "canPlayType" if media::is_media_element(node.name()) => {
                Value::HostFunction(media::CAN_PLAY_TYPE)
            }
            "getContext" if node.name() == "canvas" => Value::HostFunction(GET_CONTEXT),
            "width" if node.name() == "canvas" => {
                Value::Number(canvas_dimension(node, "width", 300) as f64)
            }
            "height" if node.name() == "canvas" => {
                Value::Number(canvas_dimension(node, "height", 150) as f64)
            }
            "documentElement" if id == 0 => node
                .children
                .iter()
                .copied()
                .find(|&child| self.document.nodes[child].name() == "html")
                .map_or(Value::Null, host_node),
            "title" if id == 0 => super::document_title(&self.document.nodes)
                .map_or_else(|| string(""), Value::String),
            "body" if id == 0 => self.document.body().map_or(Value::Null, host_node),
            "activeElement" if id == 0 => self
                .document
                .body()
                .or_else(|| {
                    node.children
                        .iter()
                        .copied()
                        .find(|&child| self.document.nodes[child].name() == "html")
                })
                .map_or(Value::Null, host_node),
            "getElementById" if id == 0 => Value::HostFunction(ID),
            "querySelector" if id == 0 || is_element => Value::HostFunction(QUERY),
            "querySelectorAll" if id == 0 || is_element => Value::HostFunction(QUERY_ALL),
            "createElement" if id == 0 => Value::HostFunction(CREATE_ELEMENT),
            "createTextNode" if id == 0 => Value::HostFunction(CREATE_TEXT),
            "textContent" => self
                .document
                .text_content(id)
                .map_or(Value::Null, Value::String),
            "nodeType" => Value::Number(match node.kind {
                Kind::Root => 9.0,
                Kind::Element { .. } => 1.0,
                Kind::Text(_) => 3.0,
            }),
            "nodeName" => match node.kind {
                Kind::Root => string("#document"),
                Kind::Element { .. } => Value::String(node.name().to_ascii_uppercase()),
                Kind::Text(_) => string("#text"),
            },
            "tagName" if is_element => Value::String(node.name().to_ascii_uppercase()),
            "ownerDocument" => {
                if id == 0 {
                    Value::Null
                } else {
                    host_node(0)
                }
            }
            "parentNode" => node.parent.map_or(Value::Null, host_node),
            "parentElement" => node
                .parent
                .filter(|&parent| !self.document.nodes[parent].name().is_empty())
                .map_or(Value::Null, host_node),
            "firstChild" => node
                .children
                .first()
                .copied()
                .map_or(Value::Null, host_node),
            "lastChild" => node.children.last().copied().map_or(Value::Null, host_node),
            "firstElementChild" if id == 0 || is_element => node
                .children
                .iter()
                .copied()
                .find(|&child| !self.document.nodes[child].name().is_empty())
                .map_or(Value::Null, host_node),
            "lastElementChild" if id == 0 || is_element => node
                .children
                .iter()
                .rev()
                .copied()
                .find(|&child| !self.document.nodes[child].name().is_empty())
                .map_or(Value::Null, host_node),
            "nextSibling" | "previousSibling" | "nextElementSibling" | "previousElementSibling" => {
                let elements_only = matches!(name, "nextElementSibling" | "previousElementSibling");
                if elements_only && id == 0 {
                    Value::Undefined
                } else {
                    let forward = matches!(name, "nextSibling" | "nextElementSibling");
                    self.sibling(id, node.parent, forward, elements_only)
                        .map_or(Value::Null, host_node)
                }
            }
            "children" if id == 0 || is_element => Value::HostObject(CHILDREN + id as u64),
            "childNodes" => Value::HostObject(CHILD_NODES + id as u64),
            "id" | "lang" if is_element => string(node.attribute(name).unwrap_or("")),
            "className" if is_element => string(node.attribute("class").unwrap_or("")),
            "style" if is_element => Value::HostObject(STYLE + id as u64),
            "getAttribute" if is_element => Value::HostFunction(GET_ATTRIBUTE),
            "hasAttribute" if is_element => Value::HostFunction(HAS_ATTRIBUTE),
            "setAttribute" if is_element => Value::HostFunction(SET_ATTRIBUTE),
            "removeAttribute" if is_element => Value::HostFunction(REMOVE_ATTRIBUTE),
            "appendChild" if is_element => Value::HostFunction(APPEND_CHILD),
            "insertBefore" if is_element => Value::HostFunction(INSERT_BEFORE),
            "removeChild" if is_element => Value::HostFunction(REMOVE_CHILD),
            "replaceChild" if is_element => Value::HostFunction(REPLACE_CHILD),
            "contains" => Value::HostFunction(CONTAINS),
            "append" if is_element => Value::HostFunction(APPEND),
            "prepend" if is_element => Value::HostFunction(PREPEND),
            "remove" if is_element => Value::HostFunction(REMOVE),
            "insertAdjacentHTML" if is_element => Value::HostFunction(INSERT_HTML),
            name if media::is_media_element(node.name()) => self
                .state
                .video_playback
                .get(&id)
                .copied()
                .unwrap_or_default()
                .property(name),
            _ => Value::Undefined,
        };
        Ok(value)
    }

    fn sibling(
        &self,
        id: NodeId,
        parent: Option<NodeId>,
        forward: bool,
        elements_only: bool,
    ) -> Option<NodeId> {
        let children = &self.document.nodes[parent?].children;
        let index = children.iter().position(|&child| child == id)?;
        let matches =
            |&child: &NodeId| !elements_only || !self.document.nodes[child].name().is_empty();
        if forward {
            children[index + 1..].iter().copied().find(matches)
        } else {
            children[..index].iter().rev().copied().find(matches)
        }
    }

    fn append(&mut self, parent: NodeId, value: &Value, front: bool) -> Result<(), String> {
        let node = match value {
            Value::HostObject(_) => node_argument(Some(value))?,
            value => self.document.create_text(value.to_js_string())?,
        };
        self.document.insert_child(parent, node, front)
    }

    fn collection_iter(&self, object: u64) -> Result<impl Iterator<Item = NodeId> + '_, String> {
        let (ids, elements_only) = if object >= LIST {
            let index = (object - LIST) as usize;
            (
                self.state
                    .lists
                    .get(index)
                    .ok_or("Invalid DOM collection")?
                    .as_slice(),
                false,
            )
        } else {
            let (id, elements_only) = if object >= CHILD_NODES {
                (object - CHILD_NODES, false)
            } else if object >= CHILDREN {
                (object - CHILDREN, true)
            } else {
                return Err("Invalid DOM collection".into());
            };
            let node = self
                .document
                .node(id as NodeId)
                .ok_or("Invalid DOM collection node")?;
            (node.children.as_slice(), elements_only)
        };
        Ok(ids
            .iter()
            .copied()
            .filter(move |&id| !elements_only || !self.document.nodes[id].name().is_empty()))
    }

    fn collection_item(&self, object: u64, index: usize) -> Result<Option<NodeId>, String> {
        Ok(self.collection_iter(object)?.nth(index))
    }

    fn save_collection(&mut self, nodes: Vec<NodeId>) -> Result<Value, String> {
        if nodes.len() > MAX_RETAINED_NODES {
            return Err("DOM collection limit exceeded".into());
        }
        // A ring: pages create a collection per query, and old ones are rarely kept.
        let slot = self.state.next_list % 1024;
        self.state.next_list += 1;
        if slot < self.state.lists.len() {
            self.state.retained_nodes -= self.state.lists[slot].len();
            if nodes.len() > MAX_RETAINED_NODES - self.state.retained_nodes {
                return Err("DOM collection limit exceeded".into());
            }
            self.state.retained_nodes += nodes.len();
            self.state.lists[slot] = nodes;
        } else {
            if nodes.len() > MAX_RETAINED_NODES - self.state.retained_nodes {
                return Err("DOM collection limit exceeded".into());
            }
            self.state.retained_nodes += nodes.len();
            self.state.lists.push(nodes);
        }
        Ok(Value::HostObject(LIST + slot as u64))
    }
}

fn node_constant(name: &str) -> Value {
    let number = match name {
        "ELEMENT_NODE" => 1.0,
        "ATTRIBUTE_NODE" => 2.0,
        "TEXT_NODE" => 3.0,
        "CDATA_SECTION_NODE" => 4.0,
        "PROCESSING_INSTRUCTION_NODE" => 7.0,
        "COMMENT_NODE" => 8.0,
        "DOCUMENT_NODE" => 9.0,
        "DOCUMENT_TYPE_NODE" => 10.0,
        "DOCUMENT_FRAGMENT_NODE" => 11.0,
        "DOCUMENT_POSITION_DISCONNECTED" => 1.0,
        "DOCUMENT_POSITION_PRECEDING" => 2.0,
        "DOCUMENT_POSITION_FOLLOWING" => 4.0,
        "DOCUMENT_POSITION_CONTAINS" => 8.0,
        "DOCUMENT_POSITION_CONTAINED_BY" => 16.0,
        "DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC" => 32.0,
        _ => return Value::Undefined,
    };
    Value::Number(number)
}

fn dom_constructor(name: &str) -> Option<u64> {
    match name {
        "Node" => Some(NODE_CTOR),
        "Element" => Some(ELEMENT_CTOR),
        "HTMLElement" => Some(HTML_ELEMENT_CTOR),
        "HTMLIFrameElement" => Some(IFRAME_CTOR),
        "HTMLMediaElement" => Some(media::MEDIA_CTOR),
        "HTMLVideoElement" => Some(media::VIDEO_CTOR),
        "HTMLAudioElement" => Some(media::AUDIO_CTOR),
        "Document" => Some(DOCUMENT_CTOR),
        "Text" => Some(TEXT_CTOR),
        "WebSocket" => Some(websocket::CONSTRUCTOR),
        "MediaSource" => Some(mse::CONSTRUCTOR),
        "SourceBuffer" => Some(mse::BUFFER_CONSTRUCTOR),
        "URL" => Some(mse::URL),
        _ => classes::constructor(name),
    }
}

/// Fills `bytes` from the operating system's random number generator.
fn fill_random(bytes: &mut [u8]) {
    unsafe extern "C" {
        fn arc4random_buf(buffer: *mut std::ffi::c_void, length: usize);
    }
    // SAFETY: the pointer and length describe the live, writable slice `bytes`.
    unsafe { arc4random_buf(bytes.as_mut_ptr().cast(), bytes.len()) };
}

fn style_property(name: &str) -> Option<String> {
    let mut property = String::new();
    for ch in name.chars() {
        if ch.is_ascii_uppercase() {
            property.push('-');
            property.push(ch.to_ascii_lowercase());
        } else {
            property.push(ch);
        }
    }
    let supported = matches!(
        property.as_str(),
        "display"
            | "font-size"
            | "font"
            | "line-height"
            | "color"
            | "background"
            | "background-color"
            | "opacity"
            | "font-family"
            | "font-weight"
            | "font-style"
            | "text-decoration"
            | "text-decoration-line"
            | "text-align"
            | "width"
            | "min-width"
            | "max-width"
            | "height"
            | "min-height"
            | "max-height"
            | "flex-direction"
            | "flex-flow"
            | "justify-content"
            | "align-items"
            | "align-self"
            | "flex-basis"
            | "flex-grow"
            | "flex-shrink"
            | "flex"
            | "row-gap"
            | "column-gap"
            | "gap"
            | "margin"
            | "padding"
            | "margin-top"
            | "margin-right"
            | "margin-bottom"
            | "margin-left"
            | "padding-top"
            | "padding-right"
            | "padding-bottom"
            | "padding-left"
    );
    supported.then_some(property)
}

fn style_value<'a>(text: &'a str, property: &str) -> &'a str {
    text.split(';')
        .filter_map(|part| part.split_once(':'))
        .filter(|(name, _)| name.trim().eq_ignore_ascii_case(property))
        .map(|(_, value)| value.trim())
        .next_back()
        .unwrap_or("")
}

fn node_argument(value: Option<&Value>) -> Result<NodeId, String> {
    match value {
        Some(Value::HostObject(id)) if (1..CHILDREN).contains(id) => Ok(*id as NodeId),
        _ => Err("Expected a DOM node".into()),
    }
}

fn event_index(object: u64) -> Result<usize, String> {
    object
        .checked_sub(EVENT_START)
        .map(|id| id as usize)
        .ok_or("Invalid event".into())
}

fn property_index(input: &str) -> Option<usize> {
    let index = input.parse::<usize>().ok()?;
    (!input.starts_with('+') && (input.len() == 1 || !input.starts_with('0'))).then_some(index)
}

fn preferred_languages() -> Vec<String> {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .unwrap_or_else(|| "en-US".into());
    let locale = locale
        .split(['.', '@'])
        .next()
        .unwrap_or("")
        .replace('_', "-");
    let language = locale.split('-').next().unwrap_or("");
    if !(2..=3).contains(&language.len())
        || !language.bytes().all(|byte| byte.is_ascii_alphabetic())
    {
        return vec!["en-US".into(), "en".into()];
    }
    if language.len() == locale.len() {
        vec![locale]
    } else {
        vec![locale.clone(), language.into()]
    }
}

fn host_node(id: NodeId) -> Value {
    Value::HostObject(id as u64)
}

fn string(value: &str) -> Value {
    Value::String(value.to_owned())
}

fn canvas2d_node(object: u64) -> Option<NodeId> {
    (canvas2d::CONTEXT..WEBGL)
        .contains(&object)
        .then(|| (object - canvas2d::CONTEXT) as NodeId)
}

fn new_canvas2d(node: &super::html::Node) -> canvas2d::Canvas2d {
    canvas2d::Canvas2d::new(
        canvas_dimension(node, "width", 300),
        canvas_dimension(node, "height", 150),
    )
}

fn canvas_dimension(node: &super::html::Node, name: &str, default: u32) -> u32 {
    node.attribute_ignore_ascii_case(name)
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(default)
}

#[cfg(test)]
mod library_tests;
#[cfg(test)]
mod tests_blob;
#[cfg(test)]
mod tests_dom;
#[cfg(test)]
mod tests_net;
#[cfg(test)]
mod tests_url;
#[cfg(test)]
mod tests_window;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_properties_use_live_form_state() {
        let page = br#"<form id='form' action='/auth' method='post'>
            <input id='account' name='before' value='markup' maxlength='1' readonly>
            <input id='password' name='password' type='password'>
            <input id='token' name='token' type='hidden' value='initial'>
            <button id='submit'>Continue</button>
            </form><p id='result'></p><script>
            let a = document.getElementById('account');
            let p = document.getElementById('password');
            let t = document.getElementById('token');
            let f = document.getElementById('form');
            let before = a.value;
            a.value = 'updated';
            a.setAttribute('value', 'new default');
            a.name = 'account';
            p.value = null;
            let wasEmpty = p.value === '';
            p.value = 'secret';
            t.value = 'updated token';
            let field = document.createElement('input');
            field.name = 'extra';
            field.value = 42;
            f.appendChild(field);
            document.getElementById('result').textContent =
                before + ':' + a.value + ':' + a.getAttribute('value') + ':' +
                a.getAttribute('name') + ':' + t.getAttribute('value') + ':' +
                wasEmpty + ':' + field.value;
            </script>"#;
        let mut document = Document::parse(page).unwrap();
        let scripts = document.scripts();
        let (_, errors) = run(&mut document, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        let result = document.by_id("result").unwrap();
        assert_eq!(
            document.text_content(result).as_deref(),
            Some("markup:updated:new default:account:updated token:true:42")
        );

        let submission = document
            .form_submission(document.by_id("submit").unwrap(), false)
            .unwrap();
        let mut fields = submission.fields.iter().map(|(name, _)| name.as_str());
        assert!(fields
            .by_ref()
            .eq(["account", "password", "token", "extra"]));
        let values = submission.fields.iter().map(|(_, value)| value.as_str());
        assert!(values.eq(["updated", "secret", "updated token", "42"]));
    }

    #[test]
    fn canvas_2d_draws_and_clears_pixels_after_resize() {
        let mut document = Document::parse(
            br#"
            <canvas id="image" width="3" height="2"></canvas>
            <script>
                let canvas = document.getElementById('image');
                let ctx = canvas.getContext('2d');
                ctx.fillStyle = 'red';
                ctx.fillRect(0, 0, 3, 2);
                canvas.setAttribute('width', '3');
                if (ctx !== canvas.getContext('2d') || ctx.canvas !== canvas ||
                    ctx.fillStyle !== '#000000' || canvas.getContext('webgl') !== null) {
                    throw 'incorrect canvas context state';
                }
                ctx.fillStyle = 'blue';
                ctx.fillStyle = 'invalid';
                ctx.fillRect(-1, 0, 3, 1);
                ctx.fillStyle = 'rgb(255, 0, 0)';
                ctx.fillRect(3, 2, -2, -1);
                ctx.clearRect(1, 0, 1, 2);
            </script>
        "#,
        )
        .unwrap();
        let scripts = document.scripts();
        let (state, errors) = run(&mut document, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        let id = document.by_id("image").unwrap();
        let (w, h, pixels) = state.canvas_pixels(id).unwrap();
        assert_eq!((w, h), (3, 2));
        assert_eq!(
            pixels,
            [
                [0, 0, 255, 255],
                [0; 4],
                [0; 4],
                [0; 4],
                [0; 4],
                [255, 0, 0, 255]
            ]
            .concat()
        );
    }

    #[test]
    fn webgl_resize_preserves_clear_color() {
        let mut doc = Document::parse(
            br#"<canvas id="c" width="2" height="2"></canvas><script>
            let canvas = document.getElementById("c");
            let gl = canvas.getContext("webgl");
            gl.clearColor(1, 0, 0, 1);
            canvas.width = 3;
            gl.clear(gl.COLOR_BUFFER_BIT);
        </script>"#,
        )
        .unwrap();
        let scripts = doc.scripts();
        let (state, errors) = run(&mut doc, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        let (width, height, pixels) = state.canvas_pixels(doc.by_id("c").unwrap()).unwrap();
        assert_eq!((width, height), (3, 2));
        assert!(pixels
            .chunks_exact(4)
            .all(|pixel| pixel == [255, 0, 0, 255]));
    }

    #[test]
    fn webgl_page_draws_triangle_from_float_buffer() {
        let mut doc = Document::parse(br#"<body><canvas id="c" width="8" height="8"></canvas><script>
            let gl = document.getElementById("c").getContext("webgl");
            let v = gl.createShader(gl.VERTEX_SHADER); gl.shaderSource(v, "attribute vec4 pos; void main(){gl_Position=pos;}"); gl.compileShader(v);
            let f = gl.createShader(gl.FRAGMENT_SHADER); gl.shaderSource(f, "void main(){gl_FragColor=vec4(1.,0.,0.,1.);}"); gl.compileShader(f);
            let p = gl.createProgram(); gl.attachShader(p,v); gl.attachShader(p,f); gl.linkProgram(p); gl.useProgram(p);
            let buffer = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER,buffer);
            gl.bufferData(gl.ARRAY_BUFFER,new Float32Array([-1,-1,1,-1,0,1]),gl.STATIC_DRAW);
            let pos = gl.getAttribLocation(p,"pos"); gl.vertexAttribPointer(pos,2,gl.FLOAT,false,0,0); gl.enableVertexAttribArray(pos);
            gl.drawArrays(gl.TRIANGLES,0,3);
        </script></body>"#).unwrap();
        let scripts = doc.scripts();
        let (state, errors) = run(&mut doc, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        let (_, _, pixels) = state.canvas_pixels(doc.by_id("c").unwrap()).unwrap();
        assert!(pixels.chunks_exact(4).any(|p| p == [255, 0, 0, 255]));
        assert!(pixels.chunks_exact(4).any(|p| p == [0, 0, 0, 0]));
    }

    #[test]
    fn webgl_shader_program_objects_are_context_owned() {
        let mut doc = Document::parse(br#"<body><canvas id="a"></canvas><canvas id="b"></canvas><p id="result"></p><script>
            let a = document.getElementById("a").getContext("webgl");
            let b = document.getElementById("b").getContext("webgl");
            let v = a.createShader(a.VERTEX_SHADER);
            let f = a.createShader(a.FRAGMENT_SHADER);
            a.shaderSource(v, "attribute vec4 pos; void main(){gl_Position=pos;}");
            a.shaderSource(f, "precision mediump float; void main(){gl_FragColor=vec4(1.,0.,0.,1.);}");
            a.compileShader(v); a.compileShader(f);
            let p = a.createProgram(); a.attachShader(p,v); a.attachShader(p,f); a.linkProgram(p);
            let bad = b.createShader(b.VERTEX_SHADER);
            b.shaderSource(bad, "attribute vec4 x; void main(){gl_Position=x*2.;}"); b.compileShader(bad);
            document.getElementById("result").textContent = a.getShaderParameter(v,a.COMPILE_STATUS) + ":" + a.getProgramParameter(p,a.LINK_STATUS) + ":" + a.getAttribLocation(p,"pos") + ":" + a.getAttribLocation(p,"missing") + ":" + b.getShaderParameter(v,b.COMPILE_STATUS) + ":" + b.getShaderParameter(bad,b.COMPILE_STATUS);
        </script></body>"#).unwrap();
        let scripts = doc.scripts();
        let (_, errors) = run(&mut doc, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            doc.text_content(doc.by_id("result").unwrap()).as_deref(),
            Some("true:true:0:-1:null:false")
        );
    }

    #[test]
    fn click_listeners_use_capture_target_and_bubble_order() {
        let mut doc = Document::parse(
            br#"<body><p id="result"></p><div id="parent">
            <button id="the-button">Click</button></div><script>
            let result = document.getElementById("result");
            let parent = document.getElementById("parent");
            let button = document.getElementById("the-button");
            let order = "";
            parent.addEventListener("click", (event) => { order += "capture "; }, true);
            button.onclick = (event) => {
                order += "target ";
                event.preventDefault();
            };
            parent.addEventListener("click", (event) => {
                result.textContent = order + event.currentTarget.id;
            });
            </script></body>"#,
        )
        .unwrap();
        let scripts = doc.scripts();
        let (mut state, errors) = run(&mut doc, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        let target = doc.by_id("the-button").unwrap();
        let (cancelled, errors) = state.dispatch_click(&mut doc, target, true);
        assert!(cancelled);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            doc.text_content(doc.by_id("result").unwrap()).as_deref(),
            Some("capture target parent")
        );
    }

    #[test]
    fn tree_methods_return_nodes_and_update_live_collections() {
        let mut doc = Document::parse(br#"<body><div id='p'><i id='a'></i><i id='b'></i></div><p id='result'></p><script>
            let p = document.getElementById('p');
            let a = document.getElementById('a');
            let b = document.getElementById('b');
            let c = document.createElement('i');
            let nodes = p.childNodes;
            let one = p.insertBefore(c, a) === c;
            let two = p.replaceChild(b, c) === c;
            let three = p.removeChild(a) === a;
            document.getElementById('result').textContent = one + ':' + two + ':' + three + ':' + nodes.length + ':' + p.contains(b) + ':' + p.contains(a) + ':' + document.contains(p);
        </script></body>"#).unwrap();
        let scripts = doc.scripts();
        let (_, errors) = run(&mut doc, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            doc.text_content(doc.by_id("result").unwrap()).as_deref(),
            Some("true:true:true:1:true:false:true")
        );
    }

    #[test]
    fn tree_navigation_distinguishes_nodes_from_elements_and_tracks_moves() {
        let mut doc = Document::parse(br#"<html><body><div id='p'><i id='a'></i>middle<i id='b'></i>end</div><div id='q'></div><p id='result'></p><script>
            let p = document.getElementById('p');
            let q = document.getElementById('q');
            let a = document.getElementById('a');
            let b = document.getElementById('b');
            let middle = a.nextSibling;
            let tail = p.lastChild;
            let nodes = middle.textContent === 'middle' && tail.textContent === 'end'
                && middle.nextSibling === b && b.previousSibling === middle
                && a.previousSibling === null && tail.nextSibling === null;
            let elements = p.lastElementChild === b && a.nextElementSibling === b
                && b.previousElementSibling === a && middle.previousElementSibling === a
                && tail.nextElementSibling === null;
            let parents = middle.parentElement === p && document.documentElement.parentElement === null
                && document.documentElement.parentNode === document;
            a.nextSibling = null;
            let readOnly = a.nextSibling === middle;
            q.appendChild(b);
            let moved = p.lastElementChild === a && a.nextElementSibling === null
                && b.parentElement === q && q.lastChild === b
                && b.previousSibling === null && b.previousElementSibling === null;
            q.removeChild(b);
            let detached = b.parentElement === null && b.nextSibling === null
                && q.lastChild === null && q.lastElementChild === null;
            document.getElementById('result').textContent =
                nodes + ':' + elements + ':' + parents + ':' + readOnly + ':' + moved + ':' + detached;
        </script></body></html>"#).unwrap();
        let scripts = doc.scripts();
        let (_, errors) = run(&mut doc, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            doc.text_content(doc.by_id("result").unwrap()).as_deref(),
            Some("true:true:true:true:true:true")
        );
    }

    #[test]
    fn insert_before_treats_explicit_undefined_as_null() {
        let mut doc = Document::parse(
            br#"<body><div id='p'><i id='a'></i></div><script>
            let p = document.getElementById('p');
            let b = document.createElement('b');
            p.insertBefore(b, undefined);
        </script></body>"#,
        )
        .unwrap();
        let scripts = doc.scripts();
        let (_, errors) = run(&mut doc, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        let p = doc.by_id("p").unwrap();
        let children = &doc.node(p).unwrap().children;
        assert_eq!(doc.node(children[1]).unwrap().name(), "b");
    }

    #[test]
    fn style_object_reflects_attribute_and_supported_properties() {
        let mut doc = Document::parse(br#"<body><div id='p' style='color: red; width: 10px'></div><p id='result'></p><script>
            let p = document.getElementById('p');
            let s = p.style;
            let a = s === p.style && s.color === 'red' && s.width === '10px';
            s.backgroundColor = 'blue';
            let b = s.backgroundColor === 'blue' && p.getAttribute('style') === 'color: red; width: 10px; background-color: blue;';
            p.setAttribute('style', 'color: green; font-size: 12px');
            let c = s.color === 'green' && s.fontSize === '12px' && s.width === '';
            s.cssText = 'width: 25px';
            let d = p.getAttribute('style') === 'width: 25px' && s.width === '25px';
            s.width = '';
            document.getElementById('result').textContent = a + ':' + b + ':' + c + ':' + d + ':' + s.width + ':' + ('color' in s) + ':' + ('WebkitAnimation' in s);
        </script></body>"#).unwrap();
        let scripts = doc.scripts();
        let (_, errors) = run(&mut doc, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            doc.text_content(doc.by_id("result").unwrap()).as_deref(),
            Some("true:true:true:true::true:false")
        );
    }

    #[test]
    fn owner_document_is_stable_for_attached_and_detached_nodes() {
        let mut doc = Document::parse(br#"<body><div id='p'></div><p id='result'></p><script>
            let p = document.getElementById('p');
            let child = document.createElement('span');
            let text = document.createTextNode('x');
            let a = document.ownerDocument === null && p.ownerDocument === document;
            let b = child.ownerDocument === document && text.ownerDocument === document;
            p.appendChild(child); child.appendChild(text); p.removeChild(child);
            document.getElementById('result').textContent = a + ':' + b + ':' + (child.ownerDocument === document) + ':' + (text.ownerDocument === document);
        </script></body>"#).unwrap();
        let scripts = doc.scripts();
        let (_, errors) = run(&mut doc, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            doc.text_content(doc.by_id("result").unwrap()).as_deref(),
            Some("true:true:true:true")
        );
    }

    #[test]
    fn dom_constructors_check_host_node_brands() {
        let mut doc = Document::parse(br#"<body><p id='result'></p><script>
            let iframe = document.createElement('iframe');
            let div = document.createElement('div');
            let text = document.createTextNode('x');
            document.getElementById('result').textContent =
              (iframe instanceof window.HTMLIFrameElement) + ':' + (div instanceof HTMLIFrameElement) + ':' +
              (div instanceof HTMLElement) + ':' + (div instanceof Element) + ':' + (div instanceof Node) + ':' +
              (text instanceof Text) + ':' + (text instanceof Element) + ':' + (document instanceof Document) + ':' +
              (document.activeElement === document.body) + ':' + ({} instanceof Node);
        </script></body>"#).unwrap();
        let scripts = doc.scripts();
        let (_, errors) = run(&mut doc, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            doc.text_content(doc.by_id("result").unwrap()).as_deref(),
            Some("true:false:true:true:true:true:false:true:true:false")
        );
    }

    #[test]
    fn microtasks_run_fifo_after_scripts_and_clicks() {
        let mut doc = Document::parse(
            br#"<body><button id='button'></button><p id='result'></p><script>
            let result = document.getElementById('result');
            let order = 'script';
            queueMicrotask(() => { order += ' A'; queueMicrotask(() => { order += ' C'; }); });
            window.queueMicrotask(() => { order += ' B'; });
            document.getElementById('button').onclick = () => {
                order += ' click';
                queueMicrotask(() => { result.textContent = order + ' task'; });
            };
        </script><script>result.textContent = order;</script></body>"#,
        )
        .unwrap();
        let scripts = doc.scripts();
        let (mut state, errors) = run(&mut doc, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        let result = doc.by_id("result").unwrap();
        assert_eq!(doc.text_content(result).as_deref(), Some("script A B C"));
        let button = doc.by_id("button").unwrap();
        let (_, errors) = state.dispatch_click(&mut doc, button, true);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            doc.text_content(result).as_deref(),
            Some("script A B C click task")
        );
    }

    #[test]
    fn timeouts_are_async_cancelled_and_checkpoint_microtasks() {
        let mut doc = Document::parse(br#"<body><p id='result'></p><script>
          let order = 'sync';
          let id = setTimeout(() => { order += ' cancelled'; }, 0);
          clearTimeout(id);
          setTimeout((arg) => { order += arg; queueMicrotask(() => { order += ' micro'; }); }, 0, ' first');
          setTimeout(() => { document.getElementById('result').textContent = order + ' second'; }, 0);
          document.getElementById('result').textContent = order;
        </script></body>"#).unwrap();
        let scripts = doc.scripts();
        let (mut state, errors) = run(&mut doc, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        let result = doc.by_id("result").unwrap();
        assert_eq!(doc.text_content(result).as_deref(), Some("sync"));
        assert!(state.next_timer_delay().is_some());
        assert!(state.run_due_timers(&mut doc));
        assert!(state.run_due_timers(&mut doc));
        assert_eq!(
            doc.text_content(result).as_deref(),
            Some("sync first micro second")
        );
        assert!(state.next_timer_delay().is_none());
    }

    #[test]
    fn future_timeout_waits_for_its_deadline() {
        let mut doc = Document::parse(
            br#"<body><p id='result'></p><script>
            setTimeout(() => { document.getElementById('result').textContent = 'done'; }, 60000);
        </script></body>"#,
        )
        .unwrap();
        let scripts = doc.scripts();
        let (mut state, errors) = run(&mut doc, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        assert!(!state.run_due_timers(&mut doc));
        assert!(state.next_timer_delay().unwrap() > Duration::from_secs(30));
        state.host.timers[0].due = Instant::now();
        assert!(state.run_due_timers(&mut doc));
        assert_eq!(
            doc.text_content(doc.by_id("result").unwrap()).as_deref(),
            Some("done")
        );
    }

    #[test]
    fn microtask_errors_do_not_stop_following_tasks_and_recursion_is_bounded() {
        let mut doc = Document::parse(
            br#"<body><p id='result'></p><script>
            queueMicrotask(() => { throw 'failure'; });
            queueMicrotask(() => { document.getElementById('result').textContent = 'ran'; });
            function repeat() { queueMicrotask(repeat); }
            queueMicrotask(repeat);
        </script></body>"#,
        )
        .unwrap();
        let scripts = doc.scripts();
        let (_, errors) = run(&mut doc, scripts);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[1].contains("Microtask execution limit"));
        assert_eq!(
            doc.text_content(doc.by_id("result").unwrap()).as_deref(),
            Some("ran")
        );
    }

    #[test]
    fn changes_the_same_document_from_multiple_scripts() {
        let mut doc = Document::parse(br#"
            <body><p id="status">pending</p>
            <script>let total = 2 + 3; document.getElementById("status").textContent = "Ready " + total;</script>
            <script>
                let link = document.createElement("a");
                link.setAttribute("href", "/ready");
                link.textContent = "Continue";
                document.body.appendChild(link);
            </script></body>
        "#).unwrap();
        let scripts = doc.scripts();
        let (_, errors) = run(&mut doc, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            doc.text_content(doc.by_id("status").unwrap()).as_deref(),
            Some("Ready 5")
        );
        let links = doc
            .query_selector_all(0, "body > a[href='/ready']")
            .unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(doc.text_content(links[0]).as_deref(), Some("Continue"));
    }
}
