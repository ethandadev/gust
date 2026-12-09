//! `ArrayBuffer` and the integer/float typed arrays.
//!
//! A typed array is an `ObjectKind::TypedArray(ByteView)`: a window of `length` elements of
//! one `ElemKind` starting `offset` bytes into an `ArrayBuffer` object. Element reads and
//! writes go through [`ElemKind::read`] / [`ElemKind::write`] (little-endian, the byte order
//! of every platform Gust runs on). The prototype methods live in `prelude.js`.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ElemKind {
    Int8,
    Uint8,
    Uint8Clamped,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Float32,
    Float64,
    BigInt64,
    BigUint64,
}

impl ElemKind {
    pub(super) const ALL: [ElemKind; 11] = [
        Self::Int8,
        Self::Uint8,
        Self::Uint8Clamped,
        Self::Int16,
        Self::Uint16,
        Self::Int32,
        Self::Uint32,
        Self::Float32,
        Self::Float64,
        Self::BigInt64,
        Self::BigUint64,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Int8 => "Int8Array",
            Self::Uint8 => "Uint8Array",
            Self::Uint8Clamped => "Uint8ClampedArray",
            Self::Int16 => "Int16Array",
            Self::Uint16 => "Uint16Array",
            Self::Int32 => "Int32Array",
            Self::Uint32 => "Uint32Array",
            Self::Float32 => "Float32Array",
            Self::Float64 => "Float64Array",
            Self::BigInt64 => "BigInt64Array",
            Self::BigUint64 => "BigUint64Array",
        }
    }

    pub(super) fn size(self) -> usize {
        match self {
            Self::Int8 | Self::Uint8 | Self::Uint8Clamped => 1,
            Self::Int16 | Self::Uint16 => 2,
            Self::Int32 | Self::Uint32 | Self::Float32 => 4,
            Self::Float64 | Self::BigInt64 | Self::BigUint64 => 8,
        }
    }

    /// True for the element types whose values are BigInts.
    pub(super) fn is_bigint(self) -> bool {
        matches!(self, Self::BigInt64 | Self::BigUint64)
    }

    pub(super) fn builtin(self) -> Builtin {
        match self {
            Self::Int8 => Builtin::Int8Array,
            Self::Uint8 => Builtin::Uint8Array,
            Self::Uint8Clamped => Builtin::Uint8ClampedArray,
            Self::Int16 => Builtin::Int16Array,
            Self::Uint16 => Builtin::Uint16Array,
            Self::Int32 => Builtin::Int32Array,
            Self::Uint32 => Builtin::Uint32Array,
            Self::Float32 => Builtin::Float32Array,
            Self::Float64 => Builtin::Float64Array,
            Self::BigInt64 => Builtin::BigInt64Array,
            Self::BigUint64 => Builtin::BigUint64Array,
        }
    }

    pub(super) fn of_builtin(builtin: Builtin) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.builtin() as usize == builtin as usize)
    }

    /// Decodes one element from exactly `self.size()` bytes.
    pub(super) fn read(self, bytes: &[u8]) -> f64 {
        match self {
            Self::Int8 => f64::from(bytes[0] as i8),
            Self::Uint8 | Self::Uint8Clamped => f64::from(bytes[0]),
            Self::Int16 => f64::from(i16::from_le_bytes([bytes[0], bytes[1]])),
            Self::Uint16 => f64::from(u16::from_le_bytes([bytes[0], bytes[1]])),
            Self::Int32 => f64::from(i32::from_le_bytes(bytes[..4].try_into().unwrap())),
            Self::Uint32 => f64::from(u32::from_le_bytes(bytes[..4].try_into().unwrap())),
            Self::Float32 => f64::from(f32::from_le_bytes(bytes[..4].try_into().unwrap())),
            Self::Float64 => f64::from_le_bytes(bytes[..8].try_into().unwrap()),
            Self::BigInt64 | Self::BigUint64 => unreachable!("BigInt elements use read_value"),
        }
    }

    /// Decodes one element as a script value.
    pub(super) fn read_value(self, bytes: &[u8]) -> Value {
        let bits = || u64::from_le_bytes(bytes[..8].try_into().unwrap());
        match self {
            Self::BigInt64 => Value::BigInt(Rc::new(crate::BigInt::from_i64(bits() as i64))),
            Self::BigUint64 => Value::BigInt(Rc::new(crate::BigInt::from_u64(bits()))),
            _ => Value::Number(self.read(bytes)),
        }
    }

    /// Encodes a converted element (a number for numeric kinds, a BigInt for BigInt kinds).
    pub(super) fn write_value(self, out: &mut [u8], value: &Value) {
        match value {
            Value::BigInt(big) => out[..8].copy_from_slice(&big.to_u64_wrapping().to_le_bytes()),
            other => self.write(out, other.number()),
        }
    }

    /// Encodes `value` (already converted with ToNumber) into exactly `self.size()` bytes.
    pub(super) fn write(self, out: &mut [u8], value: f64) {
        let wrapped = |bits: i32| -> u64 {
            if value.is_finite() {
                value.trunc().rem_euclid(2f64.powi(bits)) as u64
            } else {
                0
            }
        };
        match self {
            Self::Int8 | Self::Uint8 => out[0] = wrapped(8) as u8,
            Self::Uint8Clamped => {
                out[0] = if value.is_nan() {
                    0
                } else {
                    value.clamp(0.0, 255.0).round_ties_even() as u8
                }
            }
            Self::Int16 | Self::Uint16 => {
                out[..2].copy_from_slice(&(wrapped(16) as u16).to_le_bytes())
            }
            Self::Int32 | Self::Uint32 => {
                out[..4].copy_from_slice(&(wrapped(32) as u32).to_le_bytes())
            }
            Self::Float32 => out[..4].copy_from_slice(&(value as f32).to_le_bytes()),
            Self::Float64 => out[..8].copy_from_slice(&value.to_le_bytes()),
            Self::BigInt64 | Self::BigUint64 => unreachable!("BigInt elements use write_value"),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ByteView {
    pub(super) buffer: ObjectId,
    /// Offset into the buffer, in bytes.
    pub(super) offset: usize,
    /// Length in elements.
    pub(super) length: usize,
    pub(super) kind: ElemKind,
}

impl ByteView {
    pub(super) fn byte_length(self) -> usize {
        self.length * self.kind.size()
    }
}

pub(super) fn initialize(
    realm: u64,
    global: &mut Environment,
    objects: &mut Vec<Object>,
    object_prototype: ObjectId,
) {
    // `%TypedArray%.prototype`: the shared parent of every element type's prototype. The
    // prelude hangs the generic array methods off it.
    let shared_id = ObjectId {
        realm,
        index: objects.len(),
    };
    let mut shared = Object::new(ObjectKind::Ordinary);
    shared.prototype = Some(object_prototype);
    objects.push(shared);
    let constructors: Vec<(&str, Builtin, Option<ElemKind>)> =
        std::iter::once(("ArrayBuffer", Builtin::ArrayBuffer, None))
            .chain(
                ElemKind::ALL
                    .into_iter()
                    .map(|kind| (kind.name(), kind.builtin(), Some(kind))),
            )
            .collect();
    for (name, builtin, kind) in constructors {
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
        prototype.prototype = Some(if kind.is_some() {
            shared_id
        } else {
            object_prototype
        });
        prototype
            .properties
            .insert("constructor".into(), constructor);
        prototype.non_enumerable.insert("constructor".into());
        prototype.property_order.push("constructor".into());
        if let Some(kind) = kind {
            let size = Value::Number(kind.size() as f64);
            prototype
                .properties
                .insert("BYTES_PER_ELEMENT".into(), size);
            prototype.non_enumerable.insert("BYTES_PER_ELEMENT".into());
            prototype.non_writable.insert("BYTES_PER_ELEMENT".into());
            prototype
                .non_configurable
                .insert("BYTES_PER_ELEMENT".into());
            prototype.property_order.push("BYTES_PER_ELEMENT".into());
        }
        objects.push(prototype);
        let constructor = &mut objects[builtin as usize];
        constructor
            .properties
            .insert("prototype".into(), Value::Object(prototype_id));
        constructor.non_enumerable.insert("prototype".into());
        constructor.non_writable.insert("prototype".into());
        constructor.non_configurable.insert("prototype".into());
        if let Some(kind) = kind {
            constructor.properties.insert(
                "BYTES_PER_ELEMENT".into(),
                Value::Number(kind.size() as f64),
            );
            constructor
                .non_enumerable
                .insert("BYTES_PER_ELEMENT".into());
            constructor.non_writable.insert("BYTES_PER_ELEMENT".into());
            constructor
                .non_configurable
                .insert("BYTES_PER_ELEMENT".into());
        }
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
                ObjectKind::TypedArray(view) => return Ok(self.byte_view(*view).to_vec()),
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
        &bytes[view.offset..view.offset + view.byte_length()]
    }

    /// Element `index` of a view as a number. `index` must be below `view.length` and the view
    /// must not hold BigInts.
    pub(super) fn view_element(&self, view: ByteView, index: usize) -> f64 {
        let size = view.kind.size();
        let bytes = self.byte_view(view);
        view.kind.read(&bytes[index * size..(index + 1) * size])
    }

    /// Element `index` of a view as a script value (a number or a BigInt).
    pub(super) fn view_value(&self, view: ByteView, index: usize) -> Value {
        let size = view.kind.size();
        let bytes = self.byte_view(view);
        view.kind
            .read_value(&bytes[index * size..(index + 1) * size])
    }

    /// A view as a `Float32Array` value for hosts that expect one, if it is a `Float32Array`.
    pub(super) fn float32_for_host(&self, value: &Value) -> Option<Value> {
        let Value::Object(id) = value else {
            return None;
        };
        let object = self.objects.get(id.index)?;
        let ObjectKind::TypedArray(view) = object.kind else {
            return None;
        };
        if view.kind != ElemKind::Float32 {
            return None;
        }
        let values = (0..view.length)
            .map(|index| self.view_element(view, index) as f32)
            .collect();
        Some(Value::Float32Array(Rc::new(RefCell::new(values))))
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

    /// A new `ArrayBuffer` object holding `bytes`.
    pub(super) fn buffer_from_bytes(&mut self, bytes: Vec<u8>) -> Result<Value, Error> {
        let length = bytes.len();
        self.new_buffer(length, || Ok(bytes)).map(Value::Object)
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

impl Evaluator<'_> {
    pub(super) fn construct_buffer(
        &mut self,
        builtin: Builtin,
        args: &[Value],
    ) -> Result<Value, Error> {
        let first = args.first().unwrap_or(&Value::Undefined);
        let Some(kind) = ElemKind::of_builtin(builtin) else {
            let length = to_index(first)?;
            return self
                .realm
                .new_buffer(length, || Ok(vec![0; length]))
                .map(Value::Object);
        };
        let size = kind.size();

        if self.realm.objects.len() >= MAX_OBJECTS {
            return Err(Error::limit("object count"));
        }

        // `new T(buffer, byteOffset, length)`: a window onto an existing buffer.
        if let Value::Object(id) = first {
            let index = self.realm.check_object(*id)?;
            if let ObjectKind::ArrayBuffer(bytes) = &self.realm.objects[index].kind {
                let total = bytes.len();
                let offset = to_index(args.get(1).unwrap_or(&Value::Undefined))?;
                if offset % size != 0 {
                    return Err(Error::range(
                        "start offset of the typed array must be a multiple of its element size",
                    ));
                }
                let remaining = total
                    .checked_sub(offset)
                    .ok_or_else(|| Error::range("typed array offset is outside its buffer"))?;
                let length = match args.get(2) {
                    None | Some(Value::Undefined) => {
                        if remaining % size != 0 {
                            return Err(Error::range(
                                "byte length of the typed array must be a multiple of its element size",
                            ));
                        }
                        remaining / size
                    }
                    Some(value) => to_index(value)?,
                };
                if length
                    .checked_mul(size)
                    .is_none_or(|bytes| bytes > remaining)
                {
                    return Err(Error::range("typed array length exceeds its buffer"));
                }
                let view = ByteView {
                    buffer: *id,
                    offset,
                    length,
                    kind,
                };
                return self
                    .realm
                    .new_binary_object(builtin, ObjectKind::TypedArray(view))
                    .map(Value::Object);
            }
        }

        // Everything else copies into a fresh buffer.
        let values: Option<Vec<Value>> = match first {
            Value::Object(id) => {
                let index = self.realm.check_object(*id)?;
                if let ObjectKind::TypedArray(source) = self.realm.objects[index].kind {
                    if source.length > MAX_PROPERTIES {
                        return Err(Error::limit("typed array input length"));
                    }
                    Some(
                        (0..source.length)
                            .map(|i| self.realm.view_value(source, i))
                            .collect(),
                    )
                } else if matches!(
                    self.realm.objects[index].kind,
                    ObjectKind::Array { .. }
                        | ObjectKind::Set { .. }
                        | ObjectKind::MapCollection { .. }
                ) {
                    Some(self.spread_values(first.clone())?)
                } else {
                    let method = self.get_key(first, &Value::Symbol(3, None))?;
                    if self.is_callable(&method) {
                        Some(self.spread_values(first.clone())?)
                    } else {
                        let length = to_index(&self.get_property(first, "length")?)?;
                        if length > MAX_PROPERTIES {
                            return Err(Error::limit("typed array input length"));
                        }
                        let mut values = Vec::with_capacity(length);
                        for index in 0..length {
                            self.step()?;
                            values.push(self.get_property(first, &index.to_string())?);
                        }
                        Some(values)
                    }
                }
            }
            Value::Float32Array(_) | Value::HostObject(_) => {
                Some(self.spread_values(first.clone())?)
            }
            _ => None,
        };
        // Convert every element up front (this can run script and can throw).
        let values = match values {
            Some(values) => {
                let mut converted = Vec::with_capacity(values.len());
                for value in &values {
                    self.step()?;
                    converted.push(self.coerce_element(kind, value)?);
                }
                Some(converted)
            }
            None => None,
        };
        let length = match &values {
            Some(values) => values.len(),
            None => to_index(first)?,
        };
        let byte_length = length
            .checked_mul(size)
            .ok_or_else(|| Error::range("invalid typed array length"))?;
        self.reserve_view_and_buffer()?;
        let buffer = self.realm.new_buffer(byte_length, || {
            let mut bytes = vec![0; byte_length];
            if let Some(values) = &values {
                for (i, value) in values.iter().enumerate() {
                    kind.write_value(&mut bytes[i * size..(i + 1) * size], value);
                }
            }
            Ok(bytes)
        })?;
        let view = ByteView {
            buffer,
            offset: 0,
            length,
            kind,
        };
        self.realm
            .new_binary_object(builtin, ObjectKind::TypedArray(view))
            .map(Value::Object)
    }

    /// Converts a script value to what an element of `kind` stores: a number (`ToNumber`) or,
    /// for the BigInt array types, a BigInt (`ToBigInt`).
    fn coerce_element(&mut self, kind: ElemKind, value: &Value) -> Result<Value, Error> {
        if kind.is_bigint() {
            Ok(Value::BigInt(self.coerce_bigint(value)?))
        } else {
            Ok(Value::Number(self.coerce_number(value)?))
        }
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
            let element = self.coerce_element(view.kind, value)?;
            if let Some(index) = view_index(view, key) {
                let size = view.kind.size();
                let ObjectKind::ArrayBuffer(bytes) =
                    &mut self.realm.objects[view.buffer.index].kind
                else {
                    unreachable!("a byte view always refers to an ArrayBuffer");
                };
                let start = view.offset + index * size;
                view.kind
                    .write_value(&mut bytes[start..start + size], &element);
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
