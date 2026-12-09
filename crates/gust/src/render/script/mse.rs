use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::render::mse::{ReadyState, SourceBuffer, SourceBufferError};

pub(super) const CONSTRUCTOR: u64 = 70;
pub(super) const BUFFER_CONSTRUCTOR: u64 = 71;
pub(super) const URL: u64 = 72;
const IS_TYPE_SUPPORTED: u64 = 73;
const CREATE_OBJECT_URL: u64 = 74;
const REVOKE_OBJECT_URL: u64 = 75;
const ADD_SOURCE_BUFFER: u64 = 76;
pub(super) const APPEND_BUFFER: u64 = 77;
const END_OF_STREAM: u64 = 78;

const SOURCE_START: u64 = WINDOW + 2048;
const BUFFER_START: u64 = SOURCE_START + MAX_SOURCES as u64;
const LIST_START: u64 = BUFFER_START + MAX_SOURCES as u64;
const MAX_SOURCES: usize = 4;
const MAX_EVENTS: usize = 4096;

static NEXT_URL: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
struct Source {
    url: Option<String>,
    attachment: Option<(NodeId, String)>,
    used: bool,
    open: bool,
    buffer: Option<SourceBuffer>,
    updating: bool,
}

struct Task {
    source: usize,
    name: &'static str,
}

#[derive(Default)]
pub(super) struct Sources {
    entries: Vec<Source>,
    tasks: VecDeque<Task>,
    scheduled_events: usize,
}

impl Sources {
    pub(super) fn construct(&mut self) -> Result<Value, String> {
        if self.entries.len() == MAX_SOURCES {
            return Err("QuotaExceededError: MediaSource limit reached".into());
        }
        let object = SOURCE_START + self.entries.len() as u64;
        self.entries.push(Source::default());
        Ok(Value::HostObject(object))
    }

    fn index(&self, object: u64, start: u64) -> Option<usize> {
        let index = object.checked_sub(start)?;
        (index < self.entries.len() as u64).then_some(index as usize)
    }

    fn buffer_index(&self, object: u64) -> Option<usize> {
        self.index(object, BUFFER_START)
            .filter(|&index| self.entries[index].buffer.is_some())
    }

    pub(super) fn has_target(&self, object: u64) -> bool {
        self.index(object, SOURCE_START).is_some() || self.index(object, BUFFER_START).is_some()
    }

    pub(super) fn instance(&self, constructor: u64, value: &Value) -> Option<bool> {
        let start = match constructor {
            CONSTRUCTOR => SOURCE_START,
            BUFFER_CONSTRUCTOR => BUFFER_START,
            _ => return None,
        };
        Some(matches!(value, Value::HostObject(object) if self.index(*object, start).is_some()))
    }

    pub(super) fn get(&self, object: u64, name: &str) -> Option<Value> {
        let value = if let Some(index) = self.index(object, SOURCE_START) {
            let source = &self.entries[index];
            match name {
                "readyState" if !source.open => string("closed"),
                "readyState"
                    if source.buffer.as_ref().map(SourceBuffer::ready_state)
                        == Some(ReadyState::Ended) =>
                {
                    string("ended")
                }
                "readyState" => string("open"),
                "sourceBuffers" | "activeSourceBuffers" => {
                    Value::HostObject(LIST_START + index as u64)
                }
                "addSourceBuffer" => Value::HostFunction(ADD_SOURCE_BUFFER),
                "endOfStream" => Value::HostFunction(END_OF_STREAM),
                "onsourceopen" | "onsourceended" | "onsourceclose" => Value::Null,
                _ => event_target_property(name),
            }
        } else if let Some(index) = self.index(object, BUFFER_START) {
            match name {
                "updating" => Value::Bool(self.entries[index].updating),
                "appendBuffer" => Value::HostFunction(APPEND_BUFFER),
                "onupdatestart" | "onupdate" | "onupdateend" => Value::Null,
                _ => event_target_property(name),
            }
        } else if let Some(index) = self.index(object, LIST_START) {
            let present = self.entries[index].buffer.is_some();
            match name {
                "length" => Value::Number(if present { 1.0 } else { 0.0 }),
                "0" if present => Value::HostObject(BUFFER_START + index as u64),
                _ => Value::Undefined,
            }
        } else {
            return None;
        };
        Some(value)
    }

    pub(super) fn is_read_only(&self, object: u64, name: &str) -> bool {
        match name {
            "readyState" | "sourceBuffers" | "activeSourceBuffers" => {
                self.index(object, SOURCE_START).is_some()
            }
            "updating" => self.index(object, BUFFER_START).is_some(),
            "length" | "0" => self.index(object, LIST_START).is_some(),
            _ => false,
        }
    }

    pub(super) fn sync_video(&mut self, video: NodeId, url: Option<&str>) {
        if let Some(index) = self.attached_index(video) {
            let source = &mut self.entries[index];
            if source
                .attachment
                .as_ref()
                .map(|(_, current)| current.as_str())
                == url
            {
                return;
            }
            source.attachment = None;
            source.open = false;
            source.buffer = None;
            source.updating = false;
            self.tasks.retain(|task| task.source != index);
            if self.can_schedule(1) {
                self.schedule(index, "sourceclose");
            }
        }
        let Some(url) = url else {
            return;
        };
        if !self.can_schedule(1) {
            return;
        }
        if let Some(index) = self
            .entries
            .iter()
            .position(|source| !source.used && source.url.as_deref() == Some(url))
        {
            let source = &mut self.entries[index];
            source.used = true;
            source.attachment = Some((video, url.to_owned()));
            self.schedule(index, "sourceopen");
        }
    }

    fn attached_index(&self, video: NodeId) -> Option<usize> {
        self.entries.iter().position(|source| {
            source
                .attachment
                .as_ref()
                .is_some_and(|(node, _)| *node == video)
        })
    }

    fn video_source(&self, document: &Document, video: NodeId) -> Option<usize> {
        let index = self.attached_index(video)?;
        let actual = document.node(video)?.attribute("src")?;
        let (_, attached) = self.entries[index].attachment.as_ref()?;
        (actual == attached).then_some(index)
    }

    fn can_schedule(&self, count: usize) -> bool {
        count <= MAX_EVENTS - self.scheduled_events
    }

    fn schedule(&mut self, source: usize, name: &'static str) {
        self.scheduled_events += 1;
        self.tasks.push_back(Task { source, name });
    }

    pub(super) fn call(
        &mut self,
        method: u64,
        receiver: Value,
        args: &[Value],
    ) -> Result<Value, String> {
        match method {
            CONSTRUCTOR | BUFFER_CONSTRUCTOR | URL => return Err("Illegal constructor".into()),
            IS_TYPE_SUPPORTED => return Ok(Value::Bool(type_supported(args.first()))),
            CREATE_OBJECT_URL => {
                let index = args
                    .first()
                    .and_then(|value| self.source_receiver(value).ok())
                    .ok_or("TypeError: URL.createObjectURL requires a MediaSource")?;
                let source = &mut self.entries[index];
                let url = source.url.get_or_insert_with(|| {
                    format!(
                        "blob:null/{:016x}",
                        NEXT_URL.fetch_add(1, Ordering::Relaxed)
                    )
                });
                return Ok(string(url));
            }
            REVOKE_OBJECT_URL => {
                if let Some(url) = args.first() {
                    let url = url.to_js_string();
                    if let Some(source) = self
                        .entries
                        .iter_mut()
                        .find(|source| source.url.as_deref() == Some(&url))
                    {
                        source.url = None;
                    }
                }
                return Ok(Value::Undefined);
            }
            _ => {}
        }

        let index = self.source_receiver(&receiver)?;
        let source = &mut self.entries[index];
        if !source.open
            || source.updating
            || source.buffer.as_ref().map(SourceBuffer::ready_state) == Some(ReadyState::Ended)
        {
            return Err("InvalidStateError: MediaSource is unavailable".into());
        }
        match method {
            ADD_SOURCE_BUFFER => {
                if !type_supported(args.first()) {
                    return Err("NotSupportedError: Unsupported MediaSource type".into());
                }
                if source.buffer.is_some() {
                    return Err("QuotaExceededError: Only one SourceBuffer is supported".into());
                }
                source.buffer = Some(SourceBuffer::default());
                Ok(Value::HostObject(BUFFER_START + index as u64))
            }
            END_OF_STREAM => {
                if !matches!(args.first(), None | Some(Value::Undefined)) {
                    return Err(
                        "NotSupportedError: endOfStream error states are unavailable".into(),
                    );
                }
                if self.scheduled_events == MAX_EVENTS {
                    return Err("QuotaExceededError: MediaSource event limit reached".into());
                }
                source
                    .buffer
                    .as_mut()
                    .ok_or("InvalidStateError: No SourceBuffer")?
                    .end_of_stream()
                    .map_err(buffer_error)?;
                self.schedule(index, "sourceended");
                Ok(Value::Undefined)
            }
            _ => Err("Invalid MediaSource method".into()),
        }
    }

    fn source_receiver(&self, value: &Value) -> Result<usize, String> {
        if let Value::HostObject(object) = value {
            if let Some(index) = self.index(*object, SOURCE_START) {
                return Ok(index);
            }
        }
        Err("TypeError: Invalid MediaSource receiver".into())
    }

    pub(super) fn append(&mut self, receiver: Value, bytes: &[u8]) -> Result<Value, String> {
        let Value::HostObject(object) = receiver else {
            return Err("TypeError: Invalid SourceBuffer receiver".into());
        };
        let index = self
            .buffer_index(object)
            .ok_or("InvalidStateError: SourceBuffer is unavailable")?;
        if !self.can_schedule(3) {
            return Err("QuotaExceededError: MediaSource event limit reached".into());
        }
        let source = &mut self.entries[index];
        if source.updating {
            return Err("InvalidStateError: SourceBuffer is updating".into());
        }
        source
            .buffer
            .as_mut()
            .unwrap()
            .append(bytes)
            .map_err(buffer_error)?;
        source.updating = true;
        self.schedule(index, "updatestart");
        self.schedule(index, "update");
        self.schedule(index, "updateend");
        Ok(Value::Undefined)
    }

    fn next_event(&mut self) -> Option<(u64, &'static str)> {
        let Task { source, name } = self.tasks.pop_front()?;
        let start = match name {
            "sourceopen" => {
                self.entries[source].open = true;
                SOURCE_START
            }
            "update" => {
                self.entries[source].updating = false;
                BUFFER_START
            }
            "updatestart" | "updateend" => BUFFER_START,
            _ => SOURCE_START,
        };
        Some((start + source as u64, name))
    }
}

pub(super) fn checkpoint(realm: &mut Realm, host: &mut DocumentHost<'_>, errors: &mut Vec<String>) {
    while let Some((target, name)) = host.state.mse.next_event() {
        let index = host.state.events.len();
        host.state.events.push(Event {
            name,
            target,
            current: None,
            phase: 0,
            trusted: true,
            cancelled: false,
            stopped: false,
            immediate: false,
        });
        let mut dispatch = DomDispatch {
            index,
            runtime: realm,
            errors: Vec::new(),
        };
        dispatch.invoke(host, target, 2, true);
        if !host.state.events[index].immediate {
            dispatch.invoke(host, target, 2, false);
        }
        host.state.events[index].phase = 0;
        host.state.events[index].current = None;
        errors.extend(dispatch.errors);
        errors.extend(
            realm
                .drain_jobs(host)
                .into_iter()
                .map(|error| error.to_string()),
        );
    }
}

impl ScriptState {
    pub(crate) fn media_source_for_video(&self, document: &Document, node: NodeId) -> Option<u64> {
        self.host
            .mse
            .video_source(document, node)
            .map(|index| SOURCE_START + index as u64)
    }

    pub(crate) fn media_bytes_for_video(&self, document: &Document, node: NodeId) -> Option<&[u8]> {
        let index = self.host.mse.video_source(document, node)?;
        self.host.mse.entries[index].buffer.as_ref()?.media_bytes()
    }
}

pub(super) fn get_function(function: u64, name: &str) -> Value {
    match (function, name) {
        (CONSTRUCTOR, "isTypeSupported") => Value::HostFunction(IS_TYPE_SUPPORTED),
        (URL, "createObjectURL") => Value::HostFunction(CREATE_OBJECT_URL),
        (URL, "revokeObjectURL") => Value::HostFunction(REVOKE_OBJECT_URL),
        _ => Value::Undefined,
    }
}

pub(super) fn handles_method(method: u64) -> bool {
    (CONSTRUCTOR..=END_OF_STREAM).contains(&method)
}

fn event_target_property(name: &str) -> Value {
    match name {
        "addEventListener" => Value::HostFunction(ADD_LISTENER),
        "removeEventListener" => Value::HostFunction(REMOVE_LISTENER),
        _ => Value::Undefined,
    }
}

fn type_supported(value: Option<&Value>) -> bool {
    let Some(Value::String(value)) = value else {
        return false;
    };
    value
        .split(';')
        .next()
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("video/mp4"))
        && !media::can_play_type(value).is_empty()
}

fn buffer_error(error: SourceBufferError) -> String {
    match error {
        SourceBufferError::InvalidState => "InvalidStateError: SourceBuffer has ended",
        SourceBufferError::QuotaExceeded => "QuotaExceededError: SourceBuffer size limit reached",
        SourceBufferError::InvalidBox | SourceBufferError::UnexpectedBox => {
            "NotSupportedError: Invalid fragmented MP4 box"
        }
        SourceBufferError::IncompleteStream => "InvalidStateError: Incomplete fragmented MP4",
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blob_video_uses_only_finished_source_buffer_bytes() {
        let init: &[u8] = b"\0\0\0\x10ftypisom\0\0\0\0\0\0\0\x2cmoov\0\0\0\x0cmvhd\0\0\0\0\0\0\0\x0ctrak\0\0\0\0\0\0\0\x0cmvex\0\0\0\0";
        let media: &[u8] =
            b"\0\0\0\x20moof\0\0\0\x0cmfhd\0\0\0\0\0\0\0\x0ctraf\0\0\0\0\0\0\0\x09mdat\x01";
        let source = br#"
            <video id="video" controls></video><video id="other"></video><p id="log"></p>
            <script>
            let video = document.getElementById('video');
            let other = document.getElementById('other');
            let log = document.getElementById('log');
            let source = new MediaSource();
            const url = URL.createObjectURL(source);
            video.src = url;
            log.textContent = source.readyState + ':' + (video.getAttribute('src') === url);
            queueMicrotask(() => { log.textContent += ':job:' + source.readyState; });
            source.addEventListener('sourceopen', e => {
                URL.revokeObjectURL(url);
                other.setAttribute('src', url);
                log.textContent += ':' + e.type + ':' + e.isTrusted + ':' + source.readyState;
                let buffer = source.addSourceBuffer('video/mp4; codecs="avc1.42E01E"');
                log.textContent += ':' + (source.sourceBuffers[0] === buffer);
                let appendedMedia = false;
                buffer.onupdatestart = () => { log.textContent += ':start:' + buffer.updating; };
                buffer.onupdateend = () => {
                    log.textContent += ':end:' + buffer.updating;
                    if (appendedMedia) {
                        source.endOfStream();
                    } else {
                        appendedMedia = true;
                        buffer.appendBuffer(new Uint8Array(MEDIA).buffer);
                    }
                };
                let bytes = new Uint8Array(INIT);
                buffer.appendBuffer(new Uint8Array(bytes.buffer, 1, bytes.length - 2));
                log.textContent += ':append:' + buffer.updating;
            });
            source.onsourceended = () => { log.textContent += ':' + source.readyState; };
            source.onsourceclose = () => { log.textContent += ':' + source.readyState; };
            video.onclick = () => { video.src = '/replacement.mp4'; };
            </script>"#;
        let source = String::from_utf8(source.to_vec())
            .unwrap()
            .replace("INIT", &format!("{:?}", [&[0xff], init, &[0xfe]].concat()))
            .replace("MEDIA", &format!("{media:?}"));
        let mut document = Document::parse(source.as_bytes()).unwrap();
        let scripts = document.scripts();
        let (mut script, errors) = run(&mut document, scripts);
        assert!(errors.is_empty(), "{errors:?}");
        let video = document.by_id("video").unwrap();
        let other = document.by_id("other").unwrap();
        let log = document.by_id("log").unwrap();
        assert_eq!(
            document.text_content(log).as_deref(),
            Some("closed:true:job:closed:sourceopen:true:open:true:append:true:start:true:end:false:start:true:end:false:ended"),
        );
        assert!(script.media_source_for_video(&document, video).is_some());
        assert_eq!(
            script.media_bytes_for_video(&document, video),
            Some([init, media].concat().as_slice())
        );
        assert_eq!(script.media_source_for_video(&document, other), None);
        assert!(script
            .dispatch_click(&mut document, video, true)
            .1
            .is_empty());
        assert_eq!(script.media_bytes_for_video(&document, video), None);
        assert!(document
            .text_content(log)
            .unwrap()
            .ends_with(":ended:closed"));
    }
}
