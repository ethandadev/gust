//! Host objects and host functions behave like ordinary JavaScript functions and objects.

use gust_js::{Host, Realm, Value};
use std::collections::BTreeMap;

const ADD: u64 = 1;
const THING: u64 = 2;
const RECORD: u64 = 10;
const THING_PROTOTYPE: u64 = 11;
const INSTANCE: u64 = 12;

#[derive(Default)]
struct Lab {
    record: BTreeMap<String, Value>,
}

impl Lab {
    fn new() -> Self {
        let mut record = BTreeMap::new();
        record.insert("alpha".to_owned(), Value::Number(1.0));
        record.insert("beta".to_owned(), Value::String("two".into()));
        Self { record }
    }
}

impl Host for Lab {
    fn get_global(&mut self, name: &str) -> Result<Option<Value>, String> {
        Ok(match name {
            "add" => Some(Value::HostFunction(ADD)),
            "Thing" => Some(Value::HostFunction(THING)),
            "record" => Some(Value::HostObject(RECORD)),
            "instance" => Some(Value::HostObject(INSTANCE)),
            _ => None,
        })
    }

    fn call(&mut self, function: u64, receiver: Value, args: &[Value]) -> Result<Value, String> {
        match function {
            ADD => Ok(Value::Number(
                args.iter()
                    .map(|v| v.to_js_string().parse::<f64>().unwrap_or(0.0))
                    .sum(),
            )),
            // A method that echoes its receiver so tests can see what `this` was.
            3 => Ok(receiver),
            _ => Err("unknown function".into()),
        }
    }

    fn construct(&mut self, constructor: u64, _args: &[Value]) -> Result<Option<Value>, String> {
        Ok((constructor == THING).then_some(Value::HostObject(INSTANCE)))
    }

    fn get_function(&mut self, function: u64, name: &str) -> Result<Value, String> {
        Ok(match (function, name) {
            (THING, "prototype") => Value::HostObject(THING_PROTOTYPE),
            (ADD, "name") => Value::String("add".into()),
            (ADD, "length") => Value::Number(2.0),
            _ => Value::Undefined,
        })
    }

    fn has_instance(&mut self, constructor: u64, value: &Value) -> Result<Option<bool>, String> {
        Ok((constructor == THING).then_some(matches!(value, Value::HostObject(INSTANCE))))
    }

    fn get(&mut self, object: u64, name: &str) -> Result<Value, String> {
        Ok(match object {
            RECORD => self.record.get(name).cloned().unwrap_or(Value::Undefined),
            INSTANCE if name == "echo" => Value::HostFunction(3),
            _ => Value::Undefined,
        })
    }

    fn set(&mut self, object: u64, name: &str, value: Value) -> Result<(), String> {
        if object == RECORD {
            self.record.insert(name.to_owned(), value);
            Ok(())
        } else {
            Err("read only".into())
        }
    }

    fn has_property(&mut self, object: u64, name: &str) -> Result<bool, String> {
        Ok(match object {
            RECORD => self.record.contains_key(name),
            INSTANCE => name == "echo",
            _ => false,
        })
    }

    fn own_keys(&mut self, object: u64) -> Result<Option<Vec<String>>, String> {
        Ok(match object {
            RECORD => Some(self.record.keys().cloned().collect()),
            INSTANCE => Some(vec!["echo".to_owned()]),
            _ => None,
        })
    }
}

fn eval(source: &str) -> Value {
    match Realm::new().eval(source, &mut Lab::new()) {
        Ok(value) => value,
        Err(error) => panic!("{error}\n--- source ---\n{source}"),
    }
}

fn text(source: &str) -> String {
    eval(source).to_js_string()
}

#[test]
fn host_functions_have_call_apply_and_bind() {
    assert_eq!(eval("add.call(null, 1, 2)"), Value::Number(3.0));
    assert_eq!(eval("add.apply(null, [4, 5, 6])"), Value::Number(15.0));
    assert_eq!(eval("add.bind(null, 10)(5)"), Value::Number(15.0));
    assert_eq!(
        eval("Function.prototype.call.call(add, null, 7, 8)"),
        Value::Number(15.0)
    );
    assert_eq!(eval("Reflect.apply(add, null, [1, 1])"), Value::Number(2.0));
    assert_eq!(text("typeof add + typeof Thing"), "functionfunction");
    assert_eq!(text("[add.name, add.length].join()"), "add,2");
    assert_eq!(eval("add instanceof Function"), Value::Bool(true));
    assert_eq!(eval("instance.echo.call(7)"), Value::Number(7.0));
}

#[test]
fn host_objects_enumerate_like_objects() {
    assert_eq!(text("Object.keys(record).join()"), "alpha,beta");
    assert_eq!(
        text("var out = []; for (var k in record) out.push(k); out.join()"),
        "alpha,beta"
    );
    assert_eq!(text("Object.entries(record).join('|')"), "alpha,1|beta,two");
    assert_eq!(text("Object.values(record).join()"), "1,two");
    assert_eq!(
        text("JSON.stringify(record)"),
        r#"{"alpha":1,"beta":"two"}"#
    );
    assert_eq!(
        text("var copy = Object.assign({}, record); copy.alpha + copy.beta"),
        "1two"
    );
    assert_eq!(
        text("var s = { ...record }; Object.keys(s).join()"),
        "alpha,beta"
    );
    assert_eq!(
        text("Object.getOwnPropertyNames(record).join()"),
        "alpha,beta"
    );
}

#[test]
fn host_objects_answer_own_property_queries() {
    assert_eq!(eval("record.hasOwnProperty('alpha')"), Value::Bool(true));
    assert_eq!(eval("record.hasOwnProperty('missing')"), Value::Bool(false));
    assert_eq!(
        eval("Object.prototype.hasOwnProperty.call(record, 'beta')"),
        Value::Bool(true)
    );
    assert_eq!(eval("Object.hasOwn(record, 'alpha')"), Value::Bool(true));
    assert_eq!(
        eval("'alpha' in record && !('zeta' in record)"),
        Value::Bool(true)
    );
    assert_eq!(
        eval("record.zeta = 3; record.hasOwnProperty('zeta') && Object.keys(record).length === 3"),
        Value::Bool(true)
    );
    assert_eq!(text("var d = Object.getOwnPropertyDescriptor(record, 'alpha'); [d.value, d.enumerable, d.writable, d.configurable].join()"), "1,true,true,true");
}

#[test]
fn host_constructors_work_with_new_instanceof_and_prototype() {
    assert_eq!(eval("new Thing() instanceof Thing"), Value::Bool(true));
    assert_eq!(
        eval("instance instanceof Thing && !(record instanceof Thing)"),
        Value::Bool(true)
    );
    assert_eq!(
        eval("typeof Thing.prototype"),
        Value::String("object".into())
    );
}
