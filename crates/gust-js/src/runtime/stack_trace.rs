//! `Error.stack`: V8-style `    at name (url:line:column)` frames.
//!
//! Every closure call pushes a [`TraceFrame`]; evaluating a call or `new` records the byte
//! offset of the call site in the frame that makes it. Capturing a trace walks the frames
//! innermost first, skips the frames the caller asked to hide (`Error.captureStackTrace`'s
//! `constructorOpt`) and the standard library's own prelude frames, and honours
//! `Error.stackTraceLimit`.

use super::*;

/// Frames to leave out of a captured trace, counted from the innermost.
pub(super) enum SkipFrames {
    None,
    /// Omit this many frames.
    Count(usize),
    /// Omit every frame down to and including the innermost call of this function.
    Through(Value),
}

impl Evaluator<'_> {
    /// Records the call site now executing in the innermost frame.
    pub(super) fn mark_position(&mut self, pos: u32) {
        if let Some(frame) = self.trace.last_mut() {
            frame.pos = pos;
        }
    }

    /// The current trace as `at ...` lines, innermost first.
    fn trace_lines(&self, skip: &SkipFrames, limit: usize) -> Vec<String> {
        let mut frames: Vec<&TraceFrame> = self.trace.iter().rev().collect();
        match skip {
            SkipFrames::None => {}
            SkipFrames::Count(count) => {
                frames.drain(..(*count).min(frames.len()));
            }
            SkipFrames::Through(callee) => {
                match frames.iter().position(|frame| &frame.callee == callee) {
                    Some(index) => {
                        frames.drain(..=index);
                    }
                    None => frames.clear(),
                }
            }
        }
        frames
            .into_iter()
            .filter(|frame| &*frame.source.url != PRELUDE_URL)
            .take(limit)
            .map(|frame| {
                let (line, column) = frame.source.line_column(frame.pos as usize);
                let url: &str = if frame.source.url.is_empty() {
                    "<anonymous>"
                } else {
                    &frame.source.url
                };
                let location = format!("{url}:{line}:{column}");
                match frame.function.as_ref().and_then(|f| f.name.as_deref()) {
                    Some(name) => format!("    at {name} ({location})"),
                    None => format!("    at {location}"),
                }
            })
            .collect()
    }

    fn stack_limit(&self) -> Option<usize> {
        match self.realm.objects[Builtin::Error as usize]
            .properties
            .get("stackTraceLimit")
        {
            Some(Value::Number(limit)) if limit.is_nan() => Some(0),
            Some(Value::Number(limit)) => Some(limit.clamp(0.0, 200.0) as usize),
            _ => None,
        }
    }

    /// Remembers where an engine-raised error (TypeError, ReferenceError, ...) came from. The
    /// error is turned into a JavaScript object only when something catches it, by which time
    /// the frames that raised it are gone, so the first frame it leaves captures the trace.
    pub(super) fn note_failure(&mut self, error: &Error) {
        if !matches!(error.kind, Failure::Runtime(_)) {
            return;
        }
        if self
            .pending_trace
            .as_ref()
            .is_some_and(|(message, _)| *message == error.message)
        {
            return;
        }
        if let Some(limit) = self.stack_limit() {
            let lines = self.trace_lines(&SkipFrames::None, limit);
            self.pending_trace = Some((error.message.clone(), lines));
        }
    }

    /// Gives a freshly materialized engine error the trace captured where it was raised.
    pub(super) fn apply_pending_trace(
        &mut self,
        object: &Value,
        message: &str,
    ) -> Result<(), Error> {
        let Some((pending, lines)) = self.pending_trace.take() else {
            return Ok(());
        };
        if pending != message {
            return Ok(());
        }
        self.define_stack(object, lines)
    }

    /// Defines the own, non-enumerable `stack` data property of `object`.
    pub(super) fn attach_stack(&mut self, object: &Value, skip: SkipFrames) -> Result<(), Error> {
        let Some(limit) = self.stack_limit() else {
            return Ok(());
        };
        let lines = self.trace_lines(&skip, limit);
        self.define_stack(object, lines)
    }

    fn define_stack(&mut self, object: &Value, lines: Vec<String>) -> Result<(), Error> {
        let Value::Object(id) = object else {
            return Ok(());
        };
        let name = self.get_property(object, "name")?;
        let message = self.get_property(object, "message")?;
        let name = if name == Value::Undefined {
            "Error".to_owned()
        } else {
            name.to_js_string()
        };
        let message = if message == Value::Undefined {
            String::new()
        } else {
            message.to_js_string()
        };
        let mut text = match (name.is_empty(), message.is_empty()) {
            (true, _) => message,
            (false, true) => name,
            (false, false) => format!("{name}: {message}"),
        };
        for line in lines {
            text.push('\n');
            text.push_str(&line);
        }
        let index = self.realm.check_object(*id)?;
        let object_data = &mut self.realm.objects[index];
        let exists = object_data.properties.contains_key("stack");
        if (!exists && !object_data.extensible)
            || (exists
                && (object_data.non_writable.contains("stack")
                    || object_data.accessors.contains_key("stack")))
        {
            return Ok(());
        }
        if !exists {
            object_data.property_order.push("stack".into());
        }
        object_data
            .properties
            .insert("stack".into(), Value::String(text));
        object_data.non_enumerable.insert("stack".into());
        Ok(())
    }
}
