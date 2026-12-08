use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use super::dom::{Document, NodeId, PageScript};
use super::html::Kind;
use crate::js::{Host, Realm, Value};

const WEBGL: u64 = 1 << 40;
const GL_OBJECT: u64 = 1 << 48;
const WINDOW: u64 = 1 << 63;
const CONSOLE: u64 = WINDOW + 1;
const NAVIGATOR: u64 = WINDOW + 2;
const LANGUAGES: u64 = WINDOW + 3;
const EVENT_START: u64 = WINDOW + 4096;
const CHILDREN: u64 = 1 << 32;
const CHILD_NODES: u64 = 1 << 33;
const LIST: u64 = 1 << 34;
const LAST_COLLECTION: u64 = LIST + 1023;
const STYLE: u64 = 1 << 36;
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
const QUEUE_MICROTASK: u64 = 47;
const SET_TIMEOUT: u64 = 48;
const CLEAR_TIMEOUT: u64 = 49;
const NODE_CTOR: u64 = 50;
const ELEMENT_CTOR: u64 = 51;
const HTML_ELEMENT_CTOR: u64 = 52;
const IFRAME_CTOR: u64 = 53;
const DOCUMENT_CTOR: u64 = 54;
const TEXT_CTOR: u64 = 55;

const MAX_RETAINED_NODES: usize = 100_000;
const MAX_EXPANDOS: usize = 4096;
const MAX_EVENTS: usize = 4096;
const MAX_LISTENERS: usize = 4096;
const MAX_MICROTASKS: usize = 1024;
const MAX_TIMERS: usize = 1024;

pub struct ScriptState {
    realm: Realm,
    host: HostState,
}

#[derive(Clone)]
struct Listener {
    target: u64,
    name: String,
    callback: Value,
    capture: bool,
}

struct Event {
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
    webgl: HashMap<NodeId, crate::webgl::WebGlSurface>,
    clear_colors: HashMap<NodeId, [f64; 4]>,
    programs: HashMap<NodeId, crate::gl_program::ProgramState>,
    gl_objects: Vec<(NodeId, u8, u32)>,
    buffers: HashMap<NodeId, crate::gl_buffer::BufferState>,
    microtasks: VecDeque<Value>,
    timers: Vec<Timer>,
    next_timer_id: u32,
}

pub fn run(document: &mut Document, sources: Vec<PageScript>) -> (ScriptState, Vec<String>) {
    let mut state = ScriptState {
        realm: Realm::new(),
        host: HostState {
            lists: Vec::new(),
            retained_nodes: 0,
            expandos: HashMap::new(),
            languages: preferred_languages(),
            listeners: Vec::new(),
            events: Vec::new(),
            webgl: HashMap::new(),
            clear_colors: HashMap::new(),
            programs: HashMap::new(),
            gl_objects: Vec::new(),
            buffers: HashMap::new(),
            microtasks: VecDeque::new(),
            timers: Vec::new(),
            next_timer_id: 1,
        },
    };
    let mut host = DocumentHost {
        document,
        state: &mut state.host,
    };
    let mut errors = Vec::new();
    for script in sources {
        let source = match script {
            PageScript::Inline(source)
            | PageScript::External {
                source: Some(source),
                ..
            } => source,
            PageScript::External { source: None, .. } => continue,
        };
        if let Err(error) = state.realm.eval(&source, &mut host) {
            errors.push(error.to_string());
        }
        flush_microtasks(&mut state.realm, &mut host, &mut errors);
    }
    (state, errors)
}

impl ScriptState {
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
        let surface = self.host.webgl.get(&id)?;
        Some((surface.width(), surface.height(), surface.read_rgba().ok()?))
    }

    pub fn has_click_handlers(&self) -> bool {
        self.host
            .listeners
            .iter()
            .any(|listener| listener.name == "click")
            || self.host.expandos.iter().any(|((_, name), value)| {
                name == "onclick" && matches!(value, Value::Object(_) | Value::HostFunction(_))
            })
    }

    pub fn dispatch_click(
        &mut self,
        document: &mut Document,
        target: NodeId,
        trusted: bool,
    ) -> (bool, Vec<String>) {
        if document.node(target).is_none() || self.host.events.len() >= MAX_EVENTS {
            return (false, Vec::new());
        }
        let target = target as u64;
        let mut ancestors = Vec::new();
        let mut parent = document.node(target as NodeId).and_then(|node| node.parent);
        while let Some(id) = parent {
            ancestors.push(id as u64);
            parent = document.node(id).and_then(|node| node.parent);
        }
        if ancestors.last() == Some(&0) {
            ancestors.push(WINDOW);
        }
        let index = self.host.events.len();
        self.host.events.push(Event {
            target,
            current: None,
            phase: 0,
            trusted,
            cancelled: false,
            stopped: false,
            immediate: false,
        });
        let mut host = DocumentHost {
            document,
            state: &mut self.host,
        };
        let mut dispatch = ClickDispatch {
            index,
            runtime: &mut self.realm,
            errors: Vec::new(),
        };

        for &ancestor in ancestors.iter().rev() {
            dispatch.invoke(&mut host, ancestor, 1, true);
            if host.state.events[index].stopped {
                break;
            }
        }
        if !host.state.events[index].stopped {
            dispatch.invoke(&mut host, target, 2, true);
            if !host.state.events[index].immediate {
                dispatch.invoke(&mut host, target, 2, false);
            }
        }
        if !host.state.events[index].stopped {
            for ancestor in ancestors {
                dispatch.invoke(&mut host, ancestor, 3, false);
                if host.state.events[index].stopped {
                    break;
                }
            }
        }
        let event = &mut host.state.events[index];
        event.phase = 0;
        event.current = None;
        let cancelled = event.cancelled;
        flush_microtasks(dispatch.runtime, &mut host, &mut dispatch.errors);
        (cancelled, dispatch.errors)
    }
}

struct ClickDispatch<'a> {
    index: usize,
    runtime: &'a mut Realm,
    errors: Vec<String>,
}

impl ClickDispatch<'_> {
    fn invoke(&mut self, host: &mut DocumentHost<'_>, target: u64, phase: u8, capture: bool) {
        let event = &mut host.state.events[self.index];
        event.phase = phase;
        event.current = Some(target);
        let event_object = [Value::HostObject(EVENT_START + self.index as u64)];
        let callbacks: Vec<_> = host
            .state
            .listeners
            .iter()
            .filter(|item| item.target == target && item.name == "click" && item.capture == capture)
            .cloned()
            .collect();
        for listener in callbacks {
            if host.state.events[self.index].immediate {
                return;
            }
            if host.state.listeners.iter().any(|item| {
                item.target == target
                    && item.name == "click"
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
                .get(&(target, "onclick".into()))
                .cloned()
            {
                if matches!(callback, Value::Object(_) | Value::HostFunction(_)) {
                    match self.runtime.call(
                        callback,
                        Value::HostObject(target),
                        &event_object,
                        host,
                    ) {
                        Ok(Value::Bool(false)) => host.state.events[self.index].cancelled = true,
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

fn flush_microtasks(realm: &mut Realm, host: &mut DocumentHost<'_>, errors: &mut Vec<String>) {
    for _ in 0..MAX_MICROTASKS {
        let Some(callback) = host.state.microtasks.pop_front() else {
            return;
        };
        if let Err(error) = realm.call(callback, Value::Undefined, &[], host) {
            errors.push(error.to_string());
        }
    }
    if !host.state.microtasks.is_empty() {
        host.state.microtasks.clear();
        errors.push("Microtask execution limit exceeded".into());
    }
}

impl Host for DocumentHost<'_> {
    fn has_instance(&mut self, constructor: u64, value: &Value) -> Result<Option<bool>, String> {
        if !(NODE_CTOR..=TEXT_CTOR).contains(&constructor) {
            return Ok(None);
        }
        let node = match value {
            Value::HostObject(id) if *id < CHILDREN => self.document.node(*id as NodeId),
            _ => None,
        };
        Ok(Some(node.is_some_and(|node| match constructor {
            NODE_CTOR => true,
            ELEMENT_CTOR | HTML_ELEMENT_CTOR => matches!(node.kind, Kind::Element { .. }),
            IFRAME_CTOR => node.name() == "iframe",
            DOCUMENT_CTOR => matches!(node.kind, Kind::Root),
            TEXT_CTOR => matches!(node.kind, Kind::Text(_)),
            _ => false,
        })))
    }

    fn get_global(&mut self, name: &str) -> Result<Option<Value>, String> {
        if let Some(constructor) = dom_constructor(name) {
            return Ok(Some(Value::HostFunction(constructor)));
        }
        if let Some(method) = match name {
            "queueMicrotask" => Some(QUEUE_MICROTASK),
            "setTimeout" => Some(SET_TIMEOUT),
            "clearTimeout" => Some(CLEAR_TIMEOUT),
            _ => None,
        } {
            return Ok(Some(Value::HostFunction(method)));
        }
        let id = match name {
            "document" => 0,
            "window" | "self" => WINDOW,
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
        if object == WINDOW {
            if let Some(constructor) = dom_constructor(name) {
                return Ok(Value::HostFunction(constructor));
            }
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
                "queueMicrotask" => Value::HostFunction(QUEUE_MICROTASK),
                "setTimeout" => Value::HostFunction(SET_TIMEOUT),
                "clearTimeout" => Value::HostFunction(CLEAR_TIMEOUT),
                "document" => Value::HostObject(0),
                "window" | "self" => Value::HostObject(WINDOW),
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
                _ => Value::Undefined,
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
        if let Some(node) = self.document.node(object as NodeId) {
            match name {
                "textContent" => {
                    let text = if matches!(value, Value::Null) {
                        String::new()
                    } else {
                        value.to_js_string()
                    };
                    return self.document.set_text_content(object as NodeId, text);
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

    fn call(&mut self, method: u64, receiver: Value, args: &[Value]) -> Result<Value, String> {
        if (NODE_CTOR..=TEXT_CTOR).contains(&method) {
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
        if method == QUEUE_MICROTASK {
            let callback = args
                .first()
                .filter(|value| matches!(value, Value::Object(_) | Value::HostFunction(_)))
                .ok_or("Expected a microtask callback")?;
            if self.state.microtasks.len() >= MAX_MICROTASKS {
                return Err("Microtask queue limit exceeded".into());
            }
            self.state.microtasks.push_back(callback.clone());
            return Ok(Value::Undefined);
        }
        if method == LOG {
            return Ok(Value::Undefined);
        }
        let Value::HostObject(receiver) = receiver else {
            return Err("Invalid receiver for DOM method".into());
        };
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
            if node.name() != "canvas"
                || !matches!(args.first(), Some(Value::String(s)) if s == "webgl" || s == "experimental-webgl")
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
                PREVENT_DEFAULT => event.cancelled = true,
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
            SET_ATTRIBUTE => {
                if node.name() == "canvas"
                    && matches!(arg(0).to_ascii_lowercase().as_str(), "width" | "height")
                {
                    self.state.webgl.remove(&id);
                }
                self.document.set_attribute(id, &arg(0), arg(1))?;
                Value::Undefined
            }
            REMOVE_ATTRIBUTE => {
                let resize = node.name() == "canvas"
                    && matches!(arg(0).to_ascii_lowercase().as_str(), "width" | "height");
                self.document.remove_attribute(id, &arg(0));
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
                }))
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
                    .unwrap_or(Value::Null))
            }
            GET_SHADER_INFO_LOG => {
                return Ok(first_shader
                    .and_then(|id| state.shader_info_log(id))
                    .map_or(Value::Null, string))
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
                    .map_or(Value::Null, Value::Bool))
            }
            GET_PROGRAM_INFO_LOG => {
                return Ok(first_program
                    .and_then(|id| state.program_info_log(id))
                    .map_or(Value::Null, string))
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
                ))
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
            "type" => string("click"),
            "target" => Value::HostObject(event.target),
            "currentTarget" => event.current.map_or(Value::Null, Value::HostObject),
            "eventPhase" => Value::Number(f64::from(event.phase)),
            "bubbles" | "cancelable" => Value::Bool(true),
            "isTrusted" => Value::Bool(event.trusted),
            "defaultPrevented" => Value::Bool(event.cancelled),
            "preventDefault" => Value::HostFunction(PREVENT_DEFAULT),
            "stopPropagation" => Value::HostFunction(STOP_PROPAGATION),
            "stopImmediatePropagation" => Value::HostFunction(STOP_IMMEDIATE),
            _ => Value::Undefined,
        })
    }

    fn listener(&mut self, target: u64, add: bool, args: &[Value]) -> Result<Value, String> {
        if target != WINDOW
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
        if !self.state.webgl.contains_key(&id) {
            return;
        }
        let node = &self.document.nodes[id];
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
            "firstChild" => node
                .children
                .first()
                .copied()
                .map_or(Value::Null, host_node),
            "firstElementChild" if id == 0 || is_element => node
                .children
                .iter()
                .copied()
                .find(|&child| !self.document.nodes[child].name().is_empty())
                .map_or(Value::Null, host_node),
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
            _ => Value::Undefined,
        };
        Ok(value)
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
        if nodes.len() > MAX_RETAINED_NODES - self.state.retained_nodes
            || self.state.lists.len() >= 1024
        {
            return Err("DOM collection limit exceeded".into());
        }
        let id = LIST + self.state.lists.len() as u64;
        self.state.retained_nodes += nodes.len();
        self.state.lists.push(nodes);
        Ok(Value::HostObject(id))
    }
}

fn dom_constructor(name: &str) -> Option<u64> {
    match name {
        "Node" => Some(NODE_CTOR),
        "Element" => Some(ELEMENT_CTOR),
        "HTMLElement" => Some(HTML_ELEMENT_CTOR),
        "HTMLIFrameElement" => Some(IFRAME_CTOR),
        "Document" => Some(DOCUMENT_CTOR),
        "Text" => Some(TEXT_CTOR),
        _ => None,
    }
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

fn canvas_dimension(node: &super::html::Node, name: &str, default: u32) -> u32 {
    node.attribute_ignore_ascii_case(name)
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;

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
