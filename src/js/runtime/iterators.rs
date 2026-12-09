//! The iterator protocol and the built-in array and string iterators.

use super::*;

pub(super) struct IteratorRecord {
    pub(super) iterator: Value,
    pub(super) next: Value,
    /// Results are awaited (async iteration).
    asynchronous: bool,
    /// The values of a synchronous iterator used asynchronously are awaited too.
    sync_fallback: bool,
}

impl Evaluator<'_> {
    /// Reports whether iteration should go through `Symbol.iterator` rather than a fast path.
    pub(super) fn is_generic_iterable(&self, value: &Value) -> Result<bool, Error> {
        let Value::Object(id) = value else {
            return Ok(false);
        };
        Ok(!matches!(
            self.realm.objects[self.realm.check_object(*id)?].kind,
            ObjectKind::Uint8Array(_)
        ))
    }

    pub(super) fn get_iterator(&mut self, iterable: &Value) -> Result<IteratorRecord, Error> {
        let method = self.get_key(iterable, &Value::Symbol(3, None))?;
        if !self.is_callable(&method) {
            return Err(Error::type_error("value is not iterable"));
        }
        let iterator = self.invoke(method, iterable.clone(), &[])?;
        if !matches!(iterator, Value::Object(_) | Value::HostObject(_)) {
            return Err(Error::type_error("iterator must be an object"));
        }
        let next = self.get_property(&iterator, "next")?;
        Ok(IteratorRecord {
            iterator,
            next,
            asynchronous: false,
            sync_fallback: false,
        })
    }

    /// GetIterator(iterable, async): falls back to wrapping a synchronous iterator.
    pub(super) fn get_async_iterator(&mut self, iterable: &Value) -> Result<IteratorRecord, Error> {
        let method = self.get_key(iterable, &Value::Symbol(0, None))?;
        if matches!(method, Value::Undefined | Value::Null) {
            let mut record = self.get_iterator(iterable)?;
            record.asynchronous = true;
            record.sync_fallback = true;
            return Ok(record);
        }
        if !self.is_callable(&method) {
            return Err(Error::type_error("value is not async iterable"));
        }
        let iterator = self.invoke(method, iterable.clone(), &[])?;
        if !matches!(iterator, Value::Object(_) | Value::HostObject(_)) {
            return Err(Error::type_error("iterator must be an object"));
        }
        let next = self.get_property(&iterator, "next")?;
        Ok(IteratorRecord {
            iterator,
            next,
            asynchronous: true,
            sync_fallback: false,
        })
    }

    /// Advances an iterator, returning `None` when it is exhausted.
    pub(super) fn iterator_step(
        &mut self,
        record: &IteratorRecord,
    ) -> Result<Option<Value>, Error> {
        self.step()?;
        let mut result = self.invoke(record.next.clone(), record.iterator.clone(), &[])?;
        if record.asynchronous {
            result = self.await_value(result)?;
        }
        if !matches!(result, Value::Object(_) | Value::HostObject(_)) {
            return Err(Error::type_error("iterator result is not an object"));
        }
        if self.get_property(&result, "done")?.is_truthy() {
            return Ok(None);
        }
        let value = self.get_property(&result, "value")?;
        if record.sync_fallback {
            return self.await_value(value).map(Some);
        }
        Ok(Some(value))
    }

    /// Calls `return` on an iterator that is abandoned before it finishes.
    pub(super) fn iterator_close(&mut self, record: &IteratorRecord) -> Result<(), Error> {
        let method = self.get_property(&record.iterator, "return")?;
        if matches!(method, Value::Undefined | Value::Null) {
            return Ok(());
        }
        let mut result = self.invoke(method, record.iterator.clone(), &[])?;
        if record.asynchronous {
            result = self.await_value(result)?;
        }
        if !matches!(result, Value::Object(_) | Value::HostObject(_)) {
            return Err(Error::type_error("iterator return result is not an object"));
        }
        Ok(())
    }

    pub(super) fn iterate_to_vec(&mut self, iterable: Value) -> Result<Vec<Value>, Error> {
        let record = self.get_iterator(&iterable)?;
        let mut items = Vec::new();
        while let Some(item) = self.iterator_step(&record)? {
            if items.len() >= MAX_PROPERTIES {
                return Err(Error::limit("iterable items"));
            }
            items.push(item);
        }
        Ok(items)
    }

    pub(super) fn iter_result(&mut self, value: Value, done: bool) -> Result<Value, Error> {
        let result = self.realm.new_object(ObjectKind::Ordinary)?;
        self.define_data(&result, &Value::String("value".into()), value, true)?;
        self.define_data(
            &result,
            &Value::String("done".into()),
            Value::Bool(done),
            true,
        )?;
        Ok(result)
    }

    pub(super) fn call_iterator_native(
        &mut self,
        native: Native,
        this: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        let argument = args.first().cloned().unwrap_or(Value::Undefined);
        match native {
            Native::IteratorSelf | Native::AsyncIteratorSelf => Ok(this),
            Native::GeneratorNext => self.generator_resume(&this, task::Resume::Next(argument)),
            Native::GeneratorReturn => self.generator_resume(&this, task::Resume::Return(argument)),
            Native::GeneratorThrow => self.generator_resume(&this, task::Resume::Throw(argument)),
            Native::AsyncGeneratorNext => {
                self.async_generator_enqueue(this, task::Resume::Next(argument))
            }
            Native::AsyncGeneratorReturn => {
                self.async_generator_enqueue(this, task::Resume::Return(argument))
            }
            Native::AsyncGeneratorThrow => {
                self.async_generator_enqueue(this, task::Resume::Throw(argument))
            }
            Native::ArrayValues | Native::ArrayKeys | Native::ArrayEntries => {
                if matches!(this, Value::Null | Value::Undefined) {
                    return Err(Error::type_error("Array iterator requires an object"));
                }
                let mode = match native {
                    Native::ArrayKeys => 0,
                    Native::ArrayValues => 1,
                    _ => 2,
                };
                self.realm.new_object(ObjectKind::ArrayIterator {
                    target: this,
                    index: 0,
                    mode,
                    done: false,
                })
            }
            Native::ArrayIteratorNext => {
                let Value::Object(id) = &this else {
                    return Err(Error::type_error("not an array iterator"));
                };
                let index = self.realm.check_object(*id)?;
                let ObjectKind::ArrayIterator {
                    target,
                    index: position,
                    mode,
                    done,
                } = &self.realm.objects[index].kind
                else {
                    return Err(Error::type_error("not an array iterator"));
                };
                let (target, position, mode, done) = (target.clone(), *position, *mode, *done);
                if done {
                    return self.iter_result(Value::Undefined, true);
                }
                let length = self.length_of(&target)?;
                if position >= length {
                    if let ObjectKind::ArrayIterator { done, .. } =
                        &mut self.realm.objects[index].kind
                    {
                        *done = true;
                    }
                    return self.iter_result(Value::Undefined, true);
                }
                if let ObjectKind::ArrayIterator { index: stored, .. } =
                    &mut self.realm.objects[index].kind
                {
                    *stored = position + 1;
                }
                let value = match mode {
                    0 => Value::Number(position as f64),
                    1 => self.get_index(&target, position)?,
                    _ => {
                        let element = self.get_index(&target, position)?;
                        self.new_array(vec![Value::Number(position as f64), element])?
                    }
                };
                self.iter_result(value, false)
            }
            Native::StringIterate => {
                let text = match &this {
                    Value::Null | Value::Undefined => {
                        return Err(Error::type_error("String iterator requires a string"))
                    }
                    other => self.coerce_text(other)?,
                };
                self.realm
                    .new_object(ObjectKind::StringIterator { text, position: 0 })
            }
            Native::StringIteratorNext => {
                let Value::Object(id) = &this else {
                    return Err(Error::type_error("not a string iterator"));
                };
                let index = self.realm.check_object(*id)?;
                let ObjectKind::StringIterator { text, position } =
                    &mut self.realm.objects[index].kind
                else {
                    return Err(Error::type_error("not a string iterator"));
                };
                match text[*position..].chars().next() {
                    Some(ch) => {
                        *position += ch.len_utf8();
                        let value = Value::String(ch.to_string());
                        self.iter_result(value, false)
                    }
                    None => self.iter_result(Value::Undefined, true),
                }
            }
            other => Err(Error::type_error(format_args!(
                "{other:?} is not an iterator function"
            ))),
        }
    }
}
