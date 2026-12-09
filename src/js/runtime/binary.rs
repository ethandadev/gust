use super::*;

#[derive(Clone, Copy)]
pub(super) struct ByteView {
    pub(super) buffer: ObjectId,
    pub(super) offset: usize,
    pub(super) length: usize,
}

pub(super) fn initialize(
    realm: u64,
    global: &mut Environment,
    objects: &mut Vec<Object>,
    object_prototype: ObjectId,
) {
    for (name, builtin) in [
        ("ArrayBuffer", Builtin::ArrayBuffer),
        ("Uint8Array", Builtin::Uint8Array),
    ] {
        let constructor = Value::Object(ObjectId {
            realm,
            index: builtin as usize,
        });
        global.bindings.insert(
            name.into(),
            Binding {
                value: Some(constructor.clone()),
                mode: Declaration::Var,
            },
        );
        let prototype_id = ObjectId {
            realm,
            index: objects.len(),
        };
        let mut prototype = Object::new(ObjectKind::Ordinary);
        prototype.prototype = Some(object_prototype);
        prototype
            .properties
            .insert("constructor".into(), constructor);
        prototype.non_enumerable.insert("constructor".into());
        prototype.property_order.push("constructor".into());
        objects.push(prototype);
        let constructor = &mut objects[builtin as usize];
        constructor
            .properties
            .insert("prototype".into(), Value::Object(prototype_id));
        constructor.non_enumerable.insert("prototype".into());
        constructor.non_writable.insert("prototype".into());
        constructor.non_configurable.insert("prototype".into());
    }
}

impl Realm {
    pub(super) fn buffer_source(&self, value: &Value) -> Result<Vec<u8>, Error> {
        if let Value::Float32Array(data) = value {
            return Ok(data
                .borrow()
                .iter()
                .flat_map(|value| value.to_ne_bytes())
                .collect());
        }
        if let Value::Object(id) = value {
            let index = self.check_object(*id)?;
            match &self.objects[index].kind {
                ObjectKind::ArrayBuffer(bytes) => return Ok(bytes.clone()),
                ObjectKind::Uint8Array(view) => return Ok(self.byte_view(*view).to_vec()),
                _ => {}
            }
        }
        Err(Error::type_error(
            "argument must be an ArrayBuffer or a typed array",
        ))
    }

    pub(super) fn byte_view(&self, view: ByteView) -> &[u8] {
        let ObjectKind::ArrayBuffer(bytes) = &self.objects[view.buffer.index].kind else {
            unreachable!("a byte view always refers to an ArrayBuffer");
        };
        &bytes[view.offset..view.offset + view.length]
    }

    fn new_binary_object(&mut self, builtin: Builtin, kind: ObjectKind) -> Result<ObjectId, Error> {
        let Value::Object(prototype) = self.objects[builtin as usize].properties["prototype"]
        else {
            unreachable!("binary constructors have a prototype");
        };
        let Value::Object(id) = self.new_object(kind)? else {
            unreachable!("new_object creates an object");
        };
        self.objects[id.index].prototype = Some(prototype);
        Ok(id)
    }

    fn new_buffer(
        &mut self,
        length: usize,
        contents: impl FnOnce() -> Result<Vec<u8>, Error>,
    ) -> Result<ObjectId, Error> {
        if self.objects.len() >= MAX_OBJECTS {
            return Err(Error::limit("object count"));
        }
        if self.stored_bytes.saturating_add(length) > MAX_STORAGE_BYTES {
            return Err(Error::limit("stored values"));
        }
        let id =
            self.new_binary_object(Builtin::ArrayBuffer, ObjectKind::ArrayBuffer(contents()?))?;
        self.stored_bytes += length;
        Ok(id)
    }
}

impl<H: Host + ?Sized> Evaluator<'_, H> {
    pub(super) fn construct_buffer(
        &mut self,
        builtin: Builtin,
        args: &[Value],
    ) -> Result<Value, Error> {
        let first = args.first().unwrap_or(&Value::Undefined);
        if matches!(builtin, Builtin::ArrayBuffer) {
            let length = to_index(first)?;
            return self
                .realm
                .new_buffer(length, || Ok(vec![0; length]))
                .map(Value::Object);
        }

        if self.realm.objects.len() >= MAX_OBJECTS {
            return Err(Error::limit("object count"));
        }

        let mut backing = None;
        if let Value::Object(id) = first {
            let index = self.realm.check_object(*id)?;
            if let ObjectKind::ArrayBuffer(bytes) = &self.realm.objects[index].kind {
                let offset = to_index(args.get(1).unwrap_or(&Value::Undefined))?;
                let remaining = bytes
                    .len()
                    .checked_sub(offset)
                    .ok_or_else(|| Error::range("typed array offset is outside its buffer"))?;
                let length = match args.get(2) {
                    None | Some(Value::Undefined) => remaining,
                    Some(value) => to_index(value)?,
                };
                if length > remaining {
                    return Err(Error::range("typed array length exceeds its buffer"));
                }
                backing = Some(ByteView {
                    buffer: *id,
                    offset,
                    length,
                });
            } else if let ObjectKind::Uint8Array(view) = self.realm.objects[index].kind {
                let length = view.length;
                if self.realm.stored_bytes.saturating_add(length) > MAX_STORAGE_BYTES {
                    return Err(Error::limit("stored values"));
                }
                self.reserve_view_and_buffer()?;
                let contents = self.realm.byte_view(view).to_vec();
                let buffer = self.realm.new_buffer(length, || Ok(contents))?;
                backing = Some(ByteView {
                    buffer,
                    offset: 0,
                    length,
                });
            }
        }

        let view = match backing {
            Some(view) => view,
            None => {
                let (length, contents) = match first {
                    Value::Object(id) => {
                        let index = self.realm.check_object(*id)?;
                        let values = match self.realm.objects[index].kind {
                            ObjectKind::Array { .. }
                            | ObjectKind::Set { .. }
                            | ObjectKind::MapCollection { .. } => {
                                self.spread_values(first.clone())?
                            }
                            _ => {
                                let length = to_index(&self.get_property(first, "length")?)?;
                                if length > MAX_PROPERTIES {
                                    return Err(Error::limit("typed array input length"));
                                }
                                let mut values = Vec::with_capacity(length);
                                for index in 0..length {
                                    self.step()?;
                                    values.push(self.get_property(first, &index.to_string())?);
                                }
                                values
                            }
                        };
                        (values.len(), Some(values))
                    }
                    Value::Float32Array(_) | Value::HostObject(_) => {
                        let values = self.spread_values(first.clone())?;
                        (values.len(), Some(values))
                    }
                    _ => (to_index(first)?, None),
                };
                self.reserve_view_and_buffer()?;
                let buffer = self.realm.new_buffer(length, || match contents {
                    Some(values) => values.iter().map(to_uint8).collect(),
                    None => Ok(vec![0; length]),
                })?;
                ByteView {
                    buffer,
                    offset: 0,
                    length,
                }
            }
        };
        self.realm
            .new_binary_object(Builtin::Uint8Array, ObjectKind::Uint8Array(view))
            .map(Value::Object)
    }

    fn reserve_view_and_buffer(&self) -> Result<(), Error> {
        if self.realm.objects.len() + 2 > MAX_OBJECTS {
            return Err(Error::limit("object count"));
        }
        Ok(())
    }

    pub(super) fn set_byte_view_property(
        &mut self,
        view: ByteView,
        key: &str,
        value: &Value,
    ) -> Result<bool, Error> {
        if is_numeric_key(key) {
            let value = to_uint8(value)?;
            if let Some(index) = view_index(view, key) {
                let ObjectKind::ArrayBuffer(bytes) =
                    &mut self.realm.objects[view.buffer.index].kind
                else {
                    unreachable!("a byte view always refers to an ArrayBuffer");
                };
                bytes[view.offset + index] = value;
            }
            return Ok(true);
        }
        Ok(matches!(
            key,
            "buffer" | "byteLength" | "byteOffset" | "length"
        ))
    }
}

pub(super) fn view_index(view: ByteView, key: &str) -> Option<usize> {
    array_index(key)
        .map(|index| index as usize)
        .filter(|index| *index < view.length)
}

pub(super) fn view_keys(view: ByteView) -> Result<Vec<String>, Error> {
    if view.length > MAX_PROPERTIES {
        return Err(Error::limit("enumerated keys"));
    }
    Ok((0..view.length).map(|index| index.to_string()).collect())
}

pub(super) fn is_numeric_key(key: &str) -> bool {
    array_index(key).is_some()
        || key == "-0"
        || super::super::number_string(super::super::string_number(key)) == key
}

fn to_index(value: &Value) -> Result<usize, Error> {
    if matches!(value, Value::Symbol(..)) {
        return Err(Error::type_error("cannot convert a Symbol to a number"));
    }
    let number = value.number().trunc();
    if number.is_nan() {
        return Ok(0);
    }
    if !(0.0..=9_007_199_254_740_991.0).contains(&number) {
        return Err(Error::range("invalid buffer index"));
    }
    Ok(number as usize)
}

fn to_uint8(value: &Value) -> Result<u8, Error> {
    if matches!(value, Value::Symbol(..)) {
        return Err(Error::type_error("cannot convert a Symbol to a number"));
    }
    Ok(value.number().trunc().rem_euclid(256.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_share_storage_and_copy_on_typed_array_construction() {
        let mut realm = Realm::new();
        let result = realm
            .eval(
                r#"
                let buffer = new ArrayBuffer(4);
                let all = new Uint8Array(buffer);
                let middle = new Uint8Array(buffer, 1, 2);
                middle[0] = 257;
                middle[1] = -2;
                middle[2] = 99;
                middle[-1] = 99;
                let copied = new Uint8Array(middle);
                all[1] = 42;
                buffer.byteLength = 9;
                middle.byteOffset = 0;
                buffer instanceof ArrayBuffer && middle instanceof Uint8Array &&
                    ArrayBuffer.isView(middle) && !ArrayBuffer.isView(buffer) &&
                    buffer.byteLength === 4 && middle.buffer === buffer &&
                    middle.length === 2 && middle.byteLength === 2 && middle.byteOffset === 1 &&
                    middle[0] === 42 && all[2] === 254 && all[3] === 0 &&
                    !(-1 in middle) && !(2 in middle) && (0 in middle) &&
                    copied[0] === 1 && copied[1] === 254 && copied.buffer !== buffer &&
                    !(delete middle[0]) && Object.keys(middle).length === 2
                "#,
                &mut (),
            )
            .unwrap();
        assert_eq!(result, Value::Bool(true));
    }

    #[test]
    fn constructors_require_new_and_validate_ranges() {
        for source in [
            "ArrayBuffer(4)",
            "Uint8Array(4)",
            "new ArrayBuffer(-1)",
            "new Uint8Array(new ArrayBuffer(2), 3)",
            "new Uint8Array(new ArrayBuffer(2), 1, 2)",
        ] {
            assert!(Realm::new().eval(source, &mut ()).is_err(), "{source}");
        }
        assert_eq!(
            Realm::new()
                .eval("new Uint8Array([300, -3, 17.5])[1]", &mut ())
                .unwrap(),
            Value::Number(253.0)
        );
    }

    #[test]
    fn host_buffer_source_receives_owned_view_bytes() {
        #[derive(Default)]
        struct TestHost(Vec<Vec<u8>>);

        impl Host for TestHost {
            fn get_global(&mut self, name: &str) -> Result<Option<Value>, String> {
                Ok((name == "save").then_some(Value::HostFunction(1)))
            }

            fn buffer_source_argument(&self, function: u64) -> Option<usize> {
                (function == 1).then_some(0)
            }

            fn call_with_buffer_source(
                &mut self,
                _: u64,
                _: Value,
                _: &[Value],
                bytes: Vec<u8>,
            ) -> Result<Value, String> {
                self.0.push(bytes);
                Ok(Value::Undefined)
            }
        }

        let mut host = TestHost::default();
        let mut realm = Realm::new();
        realm
            .eval(
                r#"
                const bytes = new Uint8Array([9, 1, 2, 9]);
                save(new Uint8Array(bytes.buffer, 1, 2));
                bytes[1] = 8;
                save(bytes.buffer);
                "#,
                &mut host,
            )
            .unwrap();
        assert_eq!(host.0, [vec![1, 2], vec![9, 8, 2, 9]]);
        assert!(realm
            .eval("save([1, 2])", &mut host)
            .unwrap_err()
            .to_string()
            .starts_with("TypeError"));
        assert_eq!(host.0.len(), 2);
    }
}
