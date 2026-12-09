//! Native standard-library functions: the table, installation and conversions.

use super::*;

macro_rules! natives {
    ($($variant:ident($path:literal, $arity:literal),)*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub(super) enum Native {
            $($variant,)*
        }

        impl Native {
            pub(super) const ALL: &'static [(Native, &'static str, u8)] =
                &[$((Native::$variant, $path, $arity),)*];
        }
    };
}

natives! {
    // Object
    ObjectValues("Object.values", 1),
    ObjectEntries("Object.entries", 1),
    ObjectFromEntries("Object.fromEntries", 1),
    ObjectFreeze("Object.freeze", 1),
    ObjectIsFrozen("Object.isFrozen", 1),
    ObjectSeal("Object.seal", 1),
    ObjectIsSealed("Object.isSealed", 1),
    ObjectPreventExtensions("Object.preventExtensions", 1),
    ObjectIsExtensible("Object.isExtensible", 1),
    ObjectIs("Object.is", 2),
    ObjectDefineProperties("Object.defineProperties", 2),
    ObjectHasOwn("Object.hasOwn", 2),
    ObjectGetOwnPropertyDescriptors("Object.getOwnPropertyDescriptors", 1),
    ObjectProtoIsPrototypeOf("Object.prototype.isPrototypeOf", 1),
    ObjectProtoPropertyIsEnumerable("Object.prototype.propertyIsEnumerable", 1),
    ObjectProtoToString("Object.prototype.toString", 0),
    ObjectProtoToLocaleString("Object.prototype.toLocaleString", 0),
    ObjectProtoValueOf("Object.prototype.valueOf", 0),
    FunctionApply("Function.prototype.apply", 2),
    FunctionToString("Function.prototype.toString", 0),
    // Array
    ArrayJoin("Array.prototype.join", 1),
    ArraySlice("Array.prototype.slice", 2),
    ArraySplice("Array.prototype.splice", 2),
    ArrayIndexOf("Array.prototype.indexOf", 1),
    ArrayLastIndexOf("Array.prototype.lastIndexOf", 1),
    ArrayReverse("Array.prototype.reverse", 0),
    ArraySort("Array.prototype.sort", 1),
    ArrayShift("Array.prototype.shift", 0),
    ArrayUnshift("Array.prototype.unshift", 1),
    ArrayFill("Array.prototype.fill", 1),
    ArrayToString("Array.prototype.toString", 0),
    ArrayOf("Array.of", 0),
    ArrayFrom("Array.from", 1),
    ArrayPush("Array.prototype.push", 1),
    ArrayPop("Array.prototype.pop", 0),
    ArrayConcat("Array.prototype.concat", 1),
    ArrayForEach("Array.prototype.forEach", 1),
    ArrayMap("Array.prototype.map", 1),
    ArrayFilter("Array.prototype.filter", 1),
    ArraySome("Array.prototype.some", 1),
    ArrayEvery("Array.prototype.every", 1),
    ArrayFind("Array.prototype.find", 1),
    ArrayFindIndex("Array.prototype.findIndex", 1),
    ArrayFindLast("Array.prototype.findLast", 1),
    ArrayFindLastIndex("Array.prototype.findLastIndex", 1),
    ArrayReduce("Array.prototype.reduce", 1),
    ArrayReduceRight("Array.prototype.reduceRight", 1),
    ArrayIncludes("Array.prototype.includes", 1),
    ArrayAt("Array.prototype.at", 1),
    ArrayFlat("Array.prototype.flat", 0),
    ArrayFlatMap("Array.prototype.flatMap", 1),
    ArrayCopyWithin("Array.prototype.copyWithin", 2),
    ArrayValues("Array.prototype.values", 0),
    ArrayKeys("Array.prototype.keys", 0),
    ArrayEntries("Array.prototype.entries", 0),
    ArrayIteratorNext("%ArrayIteratorPrototype%.next", 0),
    StringIterate("String.prototype.@@iterator", 0),
    StringIteratorNext("%StringIteratorPrototype%.next", 0),
    IteratorSelf("%IteratorPrototype%.@@iterator", 0),
    AsyncIteratorSelf("%AsyncIteratorPrototype%.@@asyncIterator", 0),
    GeneratorNext("%GeneratorPrototype%.next", 1),
    GeneratorReturn("%GeneratorPrototype%.return", 1),
    GeneratorThrow("%GeneratorPrototype%.throw", 1),
    AsyncGeneratorNext("%AsyncGeneratorPrototype%.next", 1),
    AsyncGeneratorReturn("%AsyncGeneratorPrototype%.return", 1),
    AsyncGeneratorThrow("%AsyncGeneratorPrototype%.throw", 1),
    // String
    StringCharAt("String.prototype.charAt", 1),
    StringCharCodeAt("String.prototype.charCodeAt", 1),
    StringCodePointAt("String.prototype.codePointAt", 1),
    StringLastIndexOf("String.prototype.lastIndexOf", 1),
    StringSubstring("String.prototype.substring", 2),
    StringSubstr("String.prototype.substr", 2),
    StringTrimStart("String.prototype.trimStart", 0),
    StringTrimEnd("String.prototype.trimEnd", 0),
    StringStartsWith("String.prototype.startsWith", 1),
    StringEndsWith("String.prototype.endsWith", 1),
    StringIncludes("String.prototype.includes", 1),
    StringRepeat("String.prototype.repeat", 1),
    StringPadStart("String.prototype.padStart", 1),
    StringPadEnd("String.prototype.padEnd", 1),
    StringConcat("String.prototype.concat", 1),
    StringLocaleCompare("String.prototype.localeCompare", 1),
    StringNormalize("String.prototype.normalize", 0),
    StringAt("String.prototype.at", 1),
    StringReplace("String.prototype.replace", 2),
    StringReplaceAll("String.prototype.replaceAll", 2),
    StringToString("String.prototype.toString", 0),
    StringValueOf("String.prototype.valueOf", 0),
    StringToLocaleUpperCase("String.prototype.toLocaleUpperCase", 0),
    StringToLocaleLowerCase("String.prototype.toLocaleLowerCase", 0),
    StringFromCharCode("String.fromCharCode", 1),
    StringFromCodePoint("String.fromCodePoint", 1),
    // Number and Boolean
    NumberIsInteger("Number.isInteger", 1),
    NumberIsFinite("Number.isFinite", 1),
    NumberIsNaN("Number.isNaN", 1),
    NumberIsSafeInteger("Number.isSafeInteger", 1),
    NumberProtoToFixed("Number.prototype.toFixed", 1),
    NumberProtoToPrecision("Number.prototype.toPrecision", 1),
    NumberProtoToExponential("Number.prototype.toExponential", 1),
    NumberProtoValueOf("Number.prototype.valueOf", 0),
    NumberProtoToLocaleString("Number.prototype.toLocaleString", 0),
    BooleanProtoToString("Boolean.prototype.toString", 0),
    BooleanProtoValueOf("Boolean.prototype.valueOf", 0),
    SymbolProtoToString("Symbol.prototype.toString", 0),
    SymbolProtoValueOf("Symbol.prototype.valueOf", 0),
    BigIntAsIntN("BigInt.asIntN", 2),
    BigIntAsUintN("BigInt.asUintN", 2),
    BigIntProtoToString("BigInt.prototype.toString", 0),
    BigIntProtoValueOf("BigInt.prototype.valueOf", 0),
    BigIntProtoToLocaleString("BigInt.prototype.toLocaleString", 0),
    // Globals
    Eval("eval", 1),
    ParseInt("parseInt", 2),
    ParseFloat("parseFloat", 1),
    IsNaN("isNaN", 1),
    IsFinite("isFinite", 1),
    EncodeUriComponent("encodeURIComponent", 1),
    DecodeUriComponent("decodeURIComponent", 1),
    EncodeUri("encodeURI", 1),
    DecodeUri("decodeURI", 1),
    Escape("escape", 1),
    Unescape("unescape", 1),
    // Math
    MathAbs("Math.abs", 1),
    MathCeil("Math.ceil", 1),
    MathRound("Math.round", 1),
    MathTrunc("Math.trunc", 1),
    MathSign("Math.sign", 1),
    MathSqrt("Math.sqrt", 1),
    MathCbrt("Math.cbrt", 1),
    MathPow("Math.pow", 2),
    MathExp("Math.exp", 1),
    MathExpm1("Math.expm1", 1),
    MathLog2("Math.log2", 1),
    MathLog10("Math.log10", 1),
    MathLog1p("Math.log1p", 1),
    MathSin("Math.sin", 1),
    MathCos("Math.cos", 1),
    MathTan("Math.tan", 1),
    MathAsin("Math.asin", 1),
    MathAcos("Math.acos", 1),
    MathAtan("Math.atan", 1),
    MathAtan2("Math.atan2", 2),
    MathSinh("Math.sinh", 1),
    MathCosh("Math.cosh", 1),
    MathTanh("Math.tanh", 1),
    MathAsinh("Math.asinh", 1),
    MathAcosh("Math.acosh", 1),
    MathAtanh("Math.atanh", 1),
    MathMax("Math.max", 2),
    MathHypot("Math.hypot", 2),
    MathFround("Math.fround", 1),
    MathImul("Math.imul", 2),
    // JSON
    JsonStringify("JSON.stringify", 3),
    // Reflect
    ReflectApply("Reflect.apply", 3),
    ReflectConstruct("Reflect.construct", 2),
    ReflectDefineProperty("Reflect.defineProperty", 3),
    ReflectDeleteProperty("Reflect.deleteProperty", 2),
    ReflectGet("Reflect.get", 2),
    ReflectGetOwnPropertyDescriptor("Reflect.getOwnPropertyDescriptor", 2),
    ReflectGetPrototypeOf("Reflect.getPrototypeOf", 1),
    ReflectHas("Reflect.has", 2),
    ReflectIsExtensible("Reflect.isExtensible", 1),
    ReflectOwnKeys("Reflect.ownKeys", 1),
    ReflectPreventExtensions("Reflect.preventExtensions", 1),
    ReflectSet("Reflect.set", 3),
    ReflectSetPrototypeOf("Reflect.setPrototypeOf", 2),
    // RegExp
    RegExpExec("RegExp.prototype.exec", 1),
    RegExpTest("RegExp.prototype.test", 1),
    RegExpToString("RegExp.prototype.toString", 0),
    RegExpMatch("RegExp.prototype.@@match", 1),
    RegExpMatchAll("RegExp.prototype.@@matchAll", 1),
    RegExpReplace("RegExp.prototype.@@replace", 2),
    RegExpSearch("RegExp.prototype.@@search", 1),
    RegExpSplit("RegExp.prototype.@@split", 2),
    StringMatch("String.prototype.match", 1),
    StringMatchAll("String.prototype.matchAll", 1),
    StringSearch("String.prototype.search", 1),
    // Date
    DateUTC("Date.UTC", 7),
    DateParse("Date.parse", 1),
    DateGetFullYear("Date.prototype.getFullYear", 0),
    DateGetMonth("Date.prototype.getMonth", 0),
    DateGetDate("Date.prototype.getDate", 0),
    DateGetDay("Date.prototype.getDay", 0),
    DateGetHours("Date.prototype.getHours", 0),
    DateGetMinutes("Date.prototype.getMinutes", 0),
    DateGetSeconds("Date.prototype.getSeconds", 0),
    DateGetMilliseconds("Date.prototype.getMilliseconds", 0),
    DateGetUTCFullYear("Date.prototype.getUTCFullYear", 0),
    DateGetUTCMonth("Date.prototype.getUTCMonth", 0),
    DateGetUTCDate("Date.prototype.getUTCDate", 0),
    DateGetUTCDay("Date.prototype.getUTCDay", 0),
    DateGetUTCHours("Date.prototype.getUTCHours", 0),
    DateGetUTCMinutes("Date.prototype.getUTCMinutes", 0),
    DateGetUTCSeconds("Date.prototype.getUTCSeconds", 0),
    DateGetUTCMilliseconds("Date.prototype.getUTCMilliseconds", 0),
    DateGetTime("Date.prototype.getTime", 0),
    DateValueOf("Date.prototype.valueOf", 0),
    DateGetYear("Date.prototype.getYear", 0),
    DateGetTimezoneOffset("Date.prototype.getTimezoneOffset", 0),
    DateSetTime("Date.prototype.setTime", 1),
    DateSetYear("Date.prototype.setYear", 1),
    DateSetMilliseconds("Date.prototype.setMilliseconds", 1),
    DateSetSeconds("Date.prototype.setSeconds", 2),
    DateSetMinutes("Date.prototype.setMinutes", 3),
    DateSetHours("Date.prototype.setHours", 4),
    DateSetDate("Date.prototype.setDate", 1),
    DateSetMonth("Date.prototype.setMonth", 2),
    DateSetFullYear("Date.prototype.setFullYear", 3),
    DateSetUTCMilliseconds("Date.prototype.setUTCMilliseconds", 1),
    DateSetUTCSeconds("Date.prototype.setUTCSeconds", 2),
    DateSetUTCMinutes("Date.prototype.setUTCMinutes", 3),
    DateSetUTCHours("Date.prototype.setUTCHours", 4),
    DateSetUTCDate("Date.prototype.setUTCDate", 1),
    DateSetUTCMonth("Date.prototype.setUTCMonth", 2),
    DateSetUTCFullYear("Date.prototype.setUTCFullYear", 3),
    DateToISOString("Date.prototype.toISOString", 0),
    DateToJSON("Date.prototype.toJSON", 1),
    DateToString("Date.prototype.toString", 0),
    DateToDateString("Date.prototype.toDateString", 0),
    DateToTimeString("Date.prototype.toTimeString", 0),
    DateToUTCString("Date.prototype.toUTCString", 0),
    DateToLocaleString("Date.prototype.toLocaleString", 0),
    DateToLocaleDateString("Date.prototype.toLocaleDateString", 0),
    DateToLocaleTimeString("Date.prototype.toLocaleTimeString", 0),
    DateToPrimitive("Date.prototype.@@toPrimitive", 1),
    ProxyRevocable("Proxy.revocable", 2),
    // Hook used by the JavaScript prelude; removed from the global scope afterwards.
    InternalDefineGlobal("__gustDefineGlobal", 2),
    InternalCaptureStack("__gustCaptureStack", 2),
    InternalUtf8Encode("__gustUtf8Encode", 1),
    InternalUtf8Decode("__gustUtf8Decode", 3),
    InternalTimeZone("__gustTimeZone", 0),
    InternalZoneAbbr("__gustZoneAbbr", 1),
    InternalDynamicFunction("__gustDynamicFunction", 2),
}

impl Native {
    pub(super) fn name(self, path: &str) -> &str {
        path.rsplit('.').next().unwrap_or(path)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Hint {
    Default,
    Number,
    String,
}

impl Realm {
    /// Creates the native function objects and wires them into prototypes and globals.
    /// Defines a non-enumerable data property keyed by a well-known symbol.
    fn symbol_data(
        &mut self,
        target: ObjectId,
        id: u64,
        description: &str,
        value: Value,
        writable: bool,
    ) {
        let key = Value::Symbol(id, Some(description.into()));
        let name = self.property_name(&key);
        let object = &mut self.objects[target.index];
        if !object.properties.contains_key(&name) {
            object.property_order.push(name.clone());
        }
        object.properties.insert(name.clone(), value);
        object.non_enumerable.insert(name.clone());
        if !writable {
            object.non_writable.insert(name);
        }
    }

    pub(super) fn install_natives(&mut self) {
        let realm = self.id;
        let object_prototype = ObjectId {
            realm,
            index: Builtin::ALL.len(),
        };
        let function_prototype = self.push_plain_object(Some(object_prototype));
        self.function_prototype = Some(function_prototype);
        for index in 0..Builtin::ALL.len() {
            if matches!(self.objects[index].kind, ObjectKind::Builtin(_)) {
                self.objects[index].prototype = Some(function_prototype);
            }
        }
        // Constructors that need a `prototype` object of their own.
        let mut roots: HashMap<&'static str, ObjectId> = HashMap::new();
        {
            let proxy = ObjectId {
                realm,
                index: Builtin::Proxy as usize,
            };
            roots.insert("Proxy", proxy);
            self.global_binding("Proxy", Value::Object(proxy));
        }
        for (name, builtin) in [
            ("Object", Builtin::Object),
            ("Array", Builtin::Array),
            ("String", Builtin::String),
            ("Number", Builtin::Number),
            ("Boolean", Builtin::Boolean),
            ("Symbol", Builtin::Symbol),
            ("BigInt", Builtin::BigInt),
            ("Function", Builtin::FunctionConstructor),
            ("Map", Builtin::MapConstructor),
            ("Set", Builtin::Set),
            ("Date", Builtin::Date),
            ("RegExp", Builtin::RegExp),
            ("WeakMap", Builtin::WeakMap),
            ("WeakSet", Builtin::WeakSet),
        ] {
            let id = ObjectId {
                realm,
                index: builtin as usize,
            };
            roots.insert(name, id);
            self.global_binding(name, Value::Object(id));
            let has_prototype = self.objects[id.index].properties.contains_key("prototype");
            if has_prototype {
                self.objects[id.index]
                    .non_enumerable
                    .insert("prototype".into());
                self.objects[id.index]
                    .non_writable
                    .insert("prototype".into());
                self.objects[id.index]
                    .non_configurable
                    .insert("prototype".into());
            } else {
                let prototype = if builtin == Builtin::FunctionConstructor {
                    function_prototype
                } else {
                    self.push_plain_object(Some(object_prototype))
                };
                self.objects[id.index]
                    .properties
                    .insert("prototype".into(), Value::Object(prototype));
                self.objects[id.index]
                    .non_enumerable
                    .insert("prototype".into());
                self.objects[id.index]
                    .non_writable
                    .insert("prototype".into());
                self.objects[id.index]
                    .non_configurable
                    .insert("prototype".into());
                let constructor = &mut self.objects[prototype.index];
                constructor
                    .properties
                    .insert("constructor".into(), Value::Object(id));
                constructor.property_order.push("constructor".into());
                constructor.non_enumerable.insert("constructor".into());
            }
        }
        let prototype_of = |realm: &Realm, name: &str| -> ObjectId {
            match realm.objects[roots[name].index].properties.get("prototype") {
                Some(Value::Object(id)) => *id,
                _ => unreachable!("prototype installed above"),
            }
        };
        self.string_prototype = Some(prototype_of(self, "String"));
        self.number_prototype = Some(prototype_of(self, "Number"));
        self.boolean_prototype = Some(prototype_of(self, "Boolean"));
        self.symbol_prototype = Some(prototype_of(self, "Symbol"));
        self.bigint_prototype = Some(prototype_of(self, "BigInt"));
        roots.insert("Object.prototype", object_prototype);
        let iterator_prototype = self.push_plain_object(Some(object_prototype));
        roots.insert("%IteratorPrototype%", iterator_prototype);
        for (name, tag) in [
            ("%ArrayIteratorPrototype%", "Array Iterator"),
            ("%StringIteratorPrototype%", "String Iterator"),
        ] {
            let prototype = self.push_plain_object(Some(iterator_prototype));
            roots.insert(name, prototype);
            self.symbol_data(
                prototype,
                11,
                "Symbol.toStringTag",
                Value::String(tag.into()),
                false,
            );
        }
        let async_iterator_prototype = self.push_plain_object(Some(object_prototype));
        roots.insert("%AsyncIteratorPrototype%", async_iterator_prototype);
        let generator_prototype = self.push_plain_object(Some(iterator_prototype));
        roots.insert("%GeneratorPrototype%", generator_prototype);
        let async_generator_prototype = self.push_plain_object(Some(async_iterator_prototype));
        roots.insert("%AsyncGeneratorPrototype%", async_generator_prototype);
        let generator_function_prototype = self.push_plain_object(Some(function_prototype));
        roots.insert(
            "%GeneratorFunction.prototype%",
            generator_function_prototype,
        );
        let async_generator_function_prototype = self.push_plain_object(Some(function_prototype));
        roots.insert(
            "%AsyncGeneratorFunction.prototype%",
            async_generator_function_prototype,
        );
        let async_function_prototype = self.push_plain_object(Some(function_prototype));
        roots.insert("%AsyncFunction.prototype%", async_function_prototype);
        self.symbol_data(
            async_function_prototype,
            11,
            "Symbol.toStringTag",
            Value::String("AsyncFunction".into()),
            false,
        );
        for (prototype, tag, function_prototype_object) in [
            (
                generator_prototype,
                "Generator",
                generator_function_prototype,
            ),
            (
                async_generator_prototype,
                "AsyncGenerator",
                async_generator_function_prototype,
            ),
        ] {
            for (object, text) in [
                (prototype, tag),
                (
                    function_prototype_object,
                    if tag == "Generator" {
                        "GeneratorFunction"
                    } else {
                        "AsyncGeneratorFunction"
                    },
                ),
            ] {
                self.symbol_data(
                    object,
                    11,
                    "Symbol.toStringTag",
                    Value::String(text.into()),
                    false,
                );
            }
            for (owner, key, target) in [
                (function_prototype_object, "prototype", prototype),
                (prototype, "constructor", function_prototype_object),
            ] {
                let object = &mut self.objects[owner.index];
                object.properties.insert(key.into(), Value::Object(target));
                object.property_order.push(key.into());
                object.non_enumerable.insert(key.into());
                object.non_writable.insert(key.into());
            }
        }
        for (builtin, name, length) in [
            (Builtin::Object, "Object", 1.0),
            (Builtin::FunctionConstructor, "Function", 1.0),
            (Builtin::Array, "Array", 1.0),
            (Builtin::String, "String", 1.0),
            (Builtin::Number, "Number", 1.0),
            (Builtin::Boolean, "Boolean", 1.0),
            (Builtin::Symbol, "Symbol", 0.0),
            (Builtin::BigInt, "BigInt", 1.0),
            (Builtin::MapConstructor, "Map", 0.0),
            (Builtin::Set, "Set", 0.0),
            (Builtin::WeakMap, "WeakMap", 0.0),
            (Builtin::WeakSet, "WeakSet", 0.0),
            (Builtin::Proxy, "Proxy", 2.0),
            (Builtin::RegExp, "RegExp", 2.0),
            (Builtin::Date, "Date", 7.0),
            (Builtin::Error, "Error", 1.0),
            (Builtin::TypeError, "TypeError", 1.0),
            (Builtin::ReferenceError, "ReferenceError", 1.0),
            (Builtin::RangeError, "RangeError", 1.0),
            (Builtin::SyntaxError, "SyntaxError", 1.0),
            (Builtin::URIError, "URIError", 1.0),
            (Builtin::EvalError, "EvalError", 1.0),
        ] {
            let object = &mut self.objects[builtin as usize];
            for (key, value) in [
                ("length", Value::Number(length)),
                ("name", Value::String(name.into())),
            ] {
                if !object.properties.contains_key(key) {
                    object.properties.insert(key.into(), value);
                    object.property_order.push(key.into());
                    object.non_enumerable.insert(key.into());
                    object.non_writable.insert(key.into());
                }
            }
        }
        // Namespace objects.
        let reflect = self.push_plain_object(Some(object_prototype));
        self.global_binding("Reflect", Value::Object(reflect));
        roots.insert("Reflect", reflect);
        roots.insert(
            "Math",
            ObjectId {
                realm,
                index: Builtin::Math as usize,
            },
        );
        roots.insert(
            "JSON",
            ObjectId {
                realm,
                index: Builtin::Json as usize,
            },
        );
        let global_this = self.push_plain_object(Some(object_prototype));
        self.objects[global_this.index].kind = ObjectKind::GlobalObject;
        self.global_binding("globalThis", Value::Object(global_this));
        self.global_object = Some(global_this);

        for (native, path, arity) in Native::ALL {
            let object = self.push_object(ObjectKind::Native(*native), Some(function_prototype));
            let name = native.name(path);
            {
                let function = &mut self.objects[object.index];
                for (key, value) in [
                    ("name", Value::String(name.to_owned())),
                    ("length", Value::Number(f64::from(*arity))),
                ] {
                    function.properties.insert(key.into(), value);
                    function.property_order.push(key.into());
                    function.non_enumerable.insert(key.into());
                    function.non_writable.insert(key.into());
                }
            }
            let (owner, property) = match path.rsplit_once('.') {
                None => {
                    self.global_binding(path, Value::Object(object));
                    continue;
                }
                Some(split) => split,
            };
            let symbol_id = match property {
                "@@iterator" => Some((3, "Symbol.iterator")),
                "@@asyncIterator" => Some((0, "Symbol.asyncIterator")),
                "@@toPrimitive" => Some((10, "Symbol.toPrimitive")),
                "@@match" => Some((4, "Symbol.match")),
                "@@matchAll" => Some((5, "Symbol.matchAll")),
                "@@replace" => Some((6, "Symbol.replace")),
                "@@search" => Some((7, "Symbol.search")),
                "@@split" => Some((9, "Symbol.split")),
                _ => None,
            };
            // Resolve "A.prototype" style owners through the registered roots.
            let target = if let Some(base) = owner.strip_suffix(".prototype") {
                match roots.get(base) {
                    Some(root) => match self.objects[root.index].properties.get("prototype") {
                        Some(Value::Object(prototype)) => *prototype,
                        _ => continue,
                    },
                    None => continue,
                }
            } else {
                match roots.get(owner) {
                    Some(root) => *root,
                    None => continue,
                }
            };
            if let Some((symbol, symbol_name)) = symbol_id {
                let function = &mut self.objects[object.index];
                function
                    .properties
                    .insert("name".into(), Value::String(format!("[{symbol_name}]")));
                self.symbol_data(target, symbol, symbol_name, Value::Object(object), true);
                continue;
            }
            let target = &mut self.objects[target.index];
            if !target.properties.contains_key(property) {
                target.property_order.push(property.into());
            }
            target
                .properties
                .insert(property.into(), Value::Object(object));
            target.non_enumerable.insert(property.into());
        }
        // Number and Math constants.
        let number = roots["Number"];
        for (key, value) in [
            ("MAX_SAFE_INTEGER", 9007199254740991.0),
            ("MIN_SAFE_INTEGER", -9007199254740991.0),
            ("EPSILON", f64::EPSILON),
            ("MAX_VALUE", f64::MAX),
            ("MIN_VALUE", 5e-324),
            ("POSITIVE_INFINITY", f64::INFINITY),
            ("NEGATIVE_INFINITY", f64::NEG_INFINITY),
            ("NaN", f64::NAN),
        ] {
            self.define_constant(number, key, Value::Number(value));
        }
        let math = roots["Math"];
        for (key, value) in [
            ("PI", std::f64::consts::PI),
            ("E", std::f64::consts::E),
            ("LN10", std::f64::consts::LN_10),
            ("LOG2E", std::f64::consts::LOG2_E),
            ("LOG10E", std::f64::consts::LOG10_E),
            ("SQRT2", std::f64::consts::SQRT_2),
            ("SQRT1_2", std::f64::consts::FRAC_1_SQRT_2),
        ] {
            self.define_constant(math, key, Value::Number(value));
        }
        // Aliases shared between constructors and globals.
        for (alias, source) in [
            ("Number.parseInt", "parseInt"),
            ("Number.parseFloat", "parseFloat"),
        ] {
            let (owner, key) = alias.split_once('.').expect("alias path");
            let global = self
                .global_object
                .and_then(|global| self.objects[global.index].properties.get(source).cloned());
            let binding = self.environments[0]
                .bindings
                .get(source)
                .and_then(|binding| binding.value.clone());
            if let Some(value) = global.or(binding) {
                self.define_constant(roots[owner], key, value);
            }
        }
        // Array.prototype[Symbol.iterator] is the same function as Array.prototype.values.
        let values = self.objects[roots["Array"].index]
            .properties
            .get("prototype")
            .cloned()
            .and_then(|prototype| match prototype {
                Value::Object(id) => self.objects[id.index].properties.get("values").cloned(),
                _ => None,
            });
        if let (Some(values), Some(Value::Object(prototype))) = (
            values,
            self.objects[roots["Array"].index]
                .properties
                .get("prototype")
                .cloned(),
        ) {
            self.symbol_data(prototype, 3, "Symbol.iterator", values, true);
        }
        let mut intrinsics: HashMap<&'static str, ObjectId> = HashMap::new();
        for (name, key) in [
            ("Date", "Date.prototype"),
            ("Map", "Map.prototype"),
            ("Set", "Set.prototype"),
            ("RegExp", "RegExp.prototype"),
            ("WeakMap", "WeakMap.prototype"),
            ("WeakSet", "WeakSet.prototype"),
            ("Number", "Number.prototype"),
            ("Boolean", "Boolean.prototype"),
            ("String", "String.prototype"),
            ("BigInt", "BigInt.prototype"),
        ] {
            if let Some(Value::Object(prototype)) =
                self.objects[roots[name].index].properties.get("prototype")
            {
                intrinsics.insert(key, *prototype);
            }
        }
        for name in [
            "%IteratorPrototype%",
            "%ArrayIteratorPrototype%",
            "%StringIteratorPrototype%",
            "%AsyncIteratorPrototype%",
            "%GeneratorPrototype%",
            "%AsyncGeneratorPrototype%",
            "%GeneratorFunction.prototype%",
            "%AsyncGeneratorFunction.prototype%",
            "%AsyncFunction.prototype%",
        ] {
            intrinsics.insert(name, roots[name]);
        }
        self.intrinsics = intrinsics;
        for (root, on_prototype, tag) in [
            ("Map", true, "Map"),
            ("Set", true, "Set"),
            ("WeakMap", true, "WeakMap"),
            ("WeakSet", true, "WeakSet"),
            ("Symbol", true, "Symbol"),
            ("BigInt", true, "BigInt"),
            ("Reflect", false, "Reflect"),
            ("Math", false, "Math"),
            ("JSON", false, "JSON"),
        ] {
            let owner = if on_prototype {
                match self.objects[roots[root].index].properties.get("prototype") {
                    Some(Value::Object(id)) => *id,
                    _ => continue,
                }
            } else {
                roots[root]
            };
            self.symbol_data(
                owner,
                11,
                "Symbol.toStringTag",
                Value::String(tag.into()),
                false,
            );
        }
        if let Some(&prototype) = self.intrinsics.get("Date.prototype") {
            let object = &mut self.objects[prototype.index];
            if let Some(function) = object.properties.get("toUTCString").cloned() {
                object.properties.insert("toGMTString".into(), function);
                object.property_order.push("toGMTString".into());
                object.non_enumerable.insert("toGMTString".into());
            }
        }
        // Older builtin implementations exposed as ordinary properties.
        let aliases: &[(&str, &str, Builtin)] = &[
            ("String.prototype", "slice", Builtin::StringSlice),
            ("String.prototype", "trim", Builtin::StringTrim),
            ("String.prototype", "indexOf", Builtin::StringIndexOf),
            (
                "String.prototype",
                "toLowerCase",
                Builtin::StringToLowerCase,
            ),
            (
                "String.prototype",
                "toUpperCase",
                Builtin::StringToUpperCase,
            ),
            ("String.prototype", "split", Builtin::Split),
            ("Number.prototype", "toString", Builtin::NumberToString),
            ("Map.prototype", "get", Builtin::MapGet),
            ("Map.prototype", "set", Builtin::MapSet),
            ("Map.prototype", "has", Builtin::MapHas),
            ("Map.prototype", "delete", Builtin::MapDelete),
            ("Map.prototype", "clear", Builtin::MapClear),
            ("Map.prototype", "entries", Builtin::MapEntries),
            ("Map.prototype", "keys", Builtin::MapKeys),
            ("Map.prototype", "values", Builtin::MapValues),
            ("Map.prototype", "forEach", Builtin::MapForEach),
            ("Set.prototype", "add", Builtin::SetAdd),
            ("Set.prototype", "has", Builtin::SetHas),
            ("Set.prototype", "delete", Builtin::SetDelete),
            ("Set.prototype", "clear", Builtin::SetClear),
            ("Set.prototype", "values", Builtin::SetValues),
            ("Set.prototype", "keys", Builtin::SetValues),
            ("Set.prototype", "forEach", Builtin::SetForEach),
            ("WeakMap.prototype", "get", Builtin::WeakGet),
            ("WeakMap.prototype", "set", Builtin::WeakSetEntry),
            ("WeakMap.prototype", "has", Builtin::WeakHas),
            ("WeakMap.prototype", "delete", Builtin::WeakDelete),
            ("WeakSet.prototype", "add", Builtin::WeakAdd),
            ("WeakSet.prototype", "has", Builtin::WeakHas),
            ("WeakSet.prototype", "delete", Builtin::WeakDelete),
            ("Function.prototype", "call", Builtin::FunctionCall),
            ("Function.prototype", "bind", Builtin::FunctionBind),
            ("Object", "keys", Builtin::ObjectKeys),
            ("Object", "assign", Builtin::ObjectAssign),
            ("Object", "create", Builtin::ObjectCreate),
            ("Object", "getPrototypeOf", Builtin::ObjectGetPrototypeOf),
            ("Object", "setPrototypeOf", Builtin::ObjectSetPrototypeOf),
            ("Object", "defineProperty", Builtin::ObjectDefineProperty),
            (
                "Object",
                "getOwnPropertyNames",
                Builtin::ObjectGetOwnPropertyNames,
            ),
            (
                "Object",
                "getOwnPropertyDescriptor",
                Builtin::ObjectGetOwnPropertyDescriptor,
            ),
            (
                "Object",
                "getOwnPropertySymbols",
                Builtin::ObjectGetOwnPropertySymbols,
            ),
            ("Array", "isArray", Builtin::ArrayIsArray),
            ("Symbol", "for", Builtin::SymbolFor),
            ("Symbol", "keyFor", Builtin::SymbolKeyFor),
            ("Math", "floor", Builtin::MathFloor),
            ("Math", "log", Builtin::MathLog),
            ("Math", "min", Builtin::MathMin),
            ("Math", "clz32", Builtin::MathClz32),
            ("Math", "random", Builtin::MathRandom),
            ("Date", "now", Builtin::DateNow),
        ];
        for (owner, key, builtin) in aliases {
            let target = match owner.strip_suffix(".prototype") {
                Some(base) => match self.objects[roots[base].index].properties.get("prototype") {
                    Some(Value::Object(prototype)) => *prototype,
                    _ => continue,
                },
                None => roots[owner],
            };
            let value = Value::Object(ObjectId {
                realm,
                index: *builtin as usize,
            });
            let object = &mut self.objects[target.index];
            if !object.properties.contains_key(*key) {
                object.property_order.push((*key).into());
            }
            object.properties.insert((*key).into(), value);
            object.non_enumerable.insert((*key).into());
        }
        self.name_builtin_functions(&roots);
    }

    /// Gives the older `Builtin` functions their `name` and `length` own properties.
    fn name_builtin_functions(&mut self, roots: &HashMap<&'static str, ObjectId>) {
        const TABLE: &[(&str, u32)] = &[
            ("Promise", 1),
            ("ArrayBuffer", 1),
            ("queueMicrotask", 1),
            ("Object.keys", 1),
            ("Object.assign", 2),
            ("Object.create", 2),
            ("Object.getPrototypeOf", 1),
            ("Object.setPrototypeOf", 2),
            ("Object.defineProperty", 3),
            ("Object.getOwnPropertyNames", 1),
            ("Object.getOwnPropertyDescriptor", 2),
            ("Object.getOwnPropertySymbols", 1),
            ("Object.prototype.hasOwnProperty", 1),
            ("Array.isArray", 1),
            ("String.prototype.slice", 2),
            ("String.prototype.trim", 0),
            ("String.prototype.indexOf", 1),
            ("String.prototype.toLowerCase", 0),
            ("String.prototype.toUpperCase", 0),
            ("String.prototype.split", 2),
            ("Number.prototype.toString", 1),
            ("Math.floor", 1),
            ("Math.log", 1),
            ("Math.min", 2),
            ("Math.clz32", 1),
            ("Math.random", 0),
            ("JSON.parse", 2),
            ("Symbol.for", 1),
            ("Symbol.keyFor", 1),
            ("Map.prototype.get", 1),
            ("Map.prototype.set", 2),
            ("Map.prototype.has", 1),
            ("Map.prototype.delete", 1),
            ("Map.prototype.clear", 0),
            ("Map.prototype.entries", 0),
            ("Map.prototype.keys", 0),
            ("Map.prototype.values", 0),
            ("Map.prototype.forEach", 1),
            ("Set.prototype.add", 1),
            ("Set.prototype.has", 1),
            ("Set.prototype.delete", 1),
            ("Set.prototype.clear", 0),
            ("Set.prototype.values", 0),
            ("Set.prototype.keys", 0),
            ("Set.prototype.forEach", 1),
            ("Promise.resolve", 1),
            ("Promise.reject", 1),
            ("Promise.all", 1),
            ("Promise.race", 1),
            ("Promise.prototype.then", 2),
            ("Promise.prototype.catch", 1),
            ("Promise.prototype.finally", 1),
            ("Date.now", 0),
            ("Function.prototype.call", 1),
            ("Function.prototype.bind", 1),
            ("Error.prototype.toString", 0),
            ("WeakMap.prototype.get", 1),
            ("WeakMap.prototype.set", 2),
            ("WeakMap.prototype.has", 1),
            ("WeakMap.prototype.delete", 1),
            ("WeakSet.prototype.add", 1),
            ("WeakSet.prototype.has", 1),
            ("WeakSet.prototype.delete", 1),
        ];
        for (path, length) in TABLE {
            let (owner, key) = path.rsplit_once('.').unwrap_or(("", path));
            let value = if owner.is_empty() {
                self.environments[0]
                    .bindings
                    .get(key)
                    .and_then(|binding| binding.value.clone())
            } else {
                let root = |name: &str| {
                    roots.get(name).copied().or_else(|| {
                        match self.environments[0].bindings.get(name)?.value {
                            Some(Value::Object(id)) => Some(id),
                            _ => None,
                        }
                    })
                };
                let target = match owner.strip_suffix(".prototype") {
                    Some(base) => root(base).and_then(|root| {
                        match self.objects[root.index].properties.get("prototype") {
                            Some(Value::Object(prototype)) => Some(*prototype),
                            _ => None,
                        }
                    }),
                    None => root(owner),
                };
                target.and_then(|target| self.objects[target.index].properties.get(key).cloned())
            };
            let Some(Value::Object(id)) = value else {
                continue;
            };
            let function = &mut self.objects[id.index];
            if !matches!(function.kind, ObjectKind::Builtin(_)) {
                continue;
            }
            for (name, value) in [
                ("name", Value::String(key.to_owned())),
                ("length", Value::Number(f64::from(*length))),
            ] {
                if function.properties.contains_key(name) {
                    continue;
                }
                function.properties.insert(name.into(), value);
                function.property_order.push(name.into());
                function.non_enumerable.insert(name.into());
                function.non_writable.insert(name.into());
            }
        }
    }

    fn define_constant(&mut self, target: ObjectId, key: &str, value: Value) {
        let object = &mut self.objects[target.index];
        if !object.properties.contains_key(key) {
            object.property_order.push(key.into());
        }
        object.properties.insert(key.into(), value);
        object.non_enumerable.insert(key.into());
        object.non_writable.insert(key.into());
        object.non_configurable.insert(key.into());
    }

    fn push_plain_object(&mut self, prototype: Option<ObjectId>) -> ObjectId {
        self.push_object(ObjectKind::Ordinary, prototype)
    }

    fn push_object(&mut self, kind: ObjectKind, prototype: Option<ObjectId>) -> ObjectId {
        let id = ObjectId {
            realm: self.id,
            index: self.objects.len(),
        };
        let mut object = Object::new(kind);
        object.prototype = prototype;
        self.objects.push(object);
        id
    }
}

// The abstract conversions below (ToPrimitive, ToNumber, ...) are named `coerce_*`
// rather than `to_*`: they take `&mut self` because they can run user code.
impl Evaluator<'_> {
    pub(super) fn coerce_primitive(&mut self, value: &Value, hint: Hint) -> Result<Value, Error> {
        if !matches!(value, Value::Object(_)) {
            return Ok(value.clone());
        }
        let exotic = self.get_key(value, &Value::Symbol(10, None))?;
        if !matches!(exotic, Value::Undefined | Value::Null) {
            let name = match hint {
                Hint::Default => "default",
                Hint::Number => "number",
                Hint::String => "string",
            };
            let result = self.invoke(exotic, value.clone(), &[Value::String(name.into())])?;
            if matches!(result, Value::Object(_) | Value::HostObject(_)) {
                return Err(Error::type_error(
                    "Symbol.toPrimitive must return a primitive",
                ));
            }
            return Ok(result);
        }
        let order: [&str; 2] = if hint == Hint::String {
            ["toString", "valueOf"]
        } else {
            ["valueOf", "toString"]
        };
        for name in order {
            let method = self.get_property(value, name)?;
            if self.type_name(&method)? == "function" {
                let result = self.invoke(method, value.clone(), &[])?;
                if !matches!(result, Value::Object(_) | Value::HostObject(_)) {
                    return Ok(result);
                }
            }
        }
        Err(Error::type_error(
            "cannot convert object to primitive value",
        ))
    }

    pub(super) fn coerce_number(&mut self, value: &Value) -> Result<f64, Error> {
        match value {
            Value::Symbol(..) => Err(Error::type_error("cannot convert a symbol to a number")),
            Value::BigInt(_) => Err(Error::type_error(
                "Cannot convert a BigInt value to a number",
            )),
            Value::Object(_) => {
                let primitive = self.coerce_primitive(value, Hint::Number)?;
                self.coerce_number(&primitive)
            }
            other => Ok(other.number()),
        }
    }

    pub(super) fn coerce_text(&mut self, value: &Value) -> Result<String, Error> {
        match value {
            Value::String(text) => Ok(text.clone()),
            other => self.string_conversion(other.clone()),
        }
    }

    pub(super) fn coerce_integer(&mut self, value: &Value) -> Result<f64, Error> {
        let number = self.coerce_number(value)?;
        Ok(if number.is_nan() { 0.0 } else { number.trunc() })
    }

    /// Resolves a relative index argument against a length, defaulting when undefined.
    pub(super) fn relative_index(
        &mut self,
        value: Option<&Value>,
        length: f64,
        default: f64,
    ) -> Result<f64, Error> {
        match value {
            None | Some(Value::Undefined) => Ok(default),
            Some(value) => {
                let relative = self.coerce_integer(value)?;
                Ok(if relative < 0.0 {
                    (length + relative).max(0.0)
                } else {
                    relative.min(length)
                })
            }
        }
    }

    pub(super) fn is_callable(&self, value: &Value) -> bool {
        self.type_name(value).is_ok_and(|name| name == "function")
    }

    /// ToPropertyKey: symbols stay symbols, everything else becomes a string.
    pub(super) fn coerce_property_key(&mut self, value: &Value) -> Result<Value, Error> {
        match value {
            Value::Symbol(..) => Ok(value.clone()),
            Value::Object(_) | Value::HostObject(_) => {
                let primitive = self.coerce_primitive(value, Hint::String)?;
                self.coerce_property_key(&primitive)
            }
            other => Ok(Value::String(other.to_js_string())),
        }
    }

    pub(super) fn length_of(&mut self, value: &Value) -> Result<u64, Error> {
        if let Value::Object(id) = value {
            if let ObjectKind::Array { length } =
                self.realm.objects[self.realm.check_object(*id)?].kind
            {
                return Ok(u64::from(length));
            }
        }
        let length = self.get_property(value, "length")?;
        let number = self.coerce_integer(&length)?;
        Ok(number.clamp(0.0, 9007199254740991.0) as u64)
    }

    pub(super) fn get_index(&mut self, value: &Value, index: u64) -> Result<Value, Error> {
        if let Value::Object(id) = value {
            let object = &self.realm.objects[self.realm.check_object(*id)?];
            if matches!(object.kind, ObjectKind::Array { .. }) {
                if let Some(found) = object.properties.get(&index.to_string()) {
                    if !object.accessors.contains_key(&index.to_string()) {
                        return Ok(found.clone());
                    }
                }
            }
        }
        self.get_property(value, &index.to_string())
    }

    pub(super) fn has_index(&mut self, value: &Value, index: u64) -> Result<bool, Error> {
        match value {
            Value::Object(_) | Value::HostObject(_) | Value::Float32Array(_) => {
                self.has_property(value, &index.to_string())
            }
            Value::String(text) => Ok(index < text.encode_utf16().count() as u64),
            _ => Ok(false),
        }
    }

    pub(super) fn set_index(
        &mut self,
        value: &Value,
        index: u64,
        item: Value,
    ) -> Result<(), Error> {
        self.set_property(value, &index.to_string(), item)
    }

    pub(super) fn new_array(&mut self, items: Vec<Value>) -> Result<Value, Error> {
        if items.len() > MAX_PROPERTIES {
            return Err(Error::limit("array length"));
        }
        let array = self.realm.new_object(ObjectKind::Array {
            length: items.len() as u32,
        })?;
        let Value::Object(id) = &array else {
            unreachable!()
        };
        let mut bytes = 0usize;
        for item in &items {
            if let Value::String(text) = item {
                bytes = bytes.saturating_add(text.len());
            }
        }
        if self.realm.stored_bytes.saturating_add(bytes) > MAX_STORAGE_BYTES {
            return Err(Error::limit("storage size"));
        }
        self.realm.stored_bytes += bytes;
        let object = &mut self.realm.objects[id.index];
        for (index, item) in items.into_iter().enumerate() {
            let key = index.to_string();
            object.property_order.push(key.clone());
            object.properties.insert(key, item);
        }
        Ok(array)
    }

    /// Reads the elements of an array-like into a vector, bounded by the property limit.
    pub(super) fn list_from_array_like(&mut self, value: &Value) -> Result<Vec<Value>, Error> {
        if matches!(value, Value::Undefined | Value::Null) {
            return Ok(Vec::new());
        }
        if !matches!(value, Value::Object(_) | Value::HostObject(_)) {
            return Err(Error::type_error("argument list must be an object"));
        }
        let length = self.length_of(value)?;
        if length as usize > MAX_PROPERTIES {
            return Err(Error::limit("call arguments"));
        }
        let mut items = Vec::with_capacity(length as usize);
        for index in 0..length {
            items.push(self.get_index(value, index)?);
        }
        Ok(items)
    }
}
