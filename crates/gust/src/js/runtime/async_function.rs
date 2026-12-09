//! Async function behavior; the bodies run as tasks (see `task.rs`).

#[cfg(test)]
mod tests {
    use crate::js::*;

    fn eval(realm: &mut Realm, source: &str) -> Value {
        realm.eval(source, &mut ()).expect("evaluate script")
    }

    fn drain(realm: &mut Realm) {
        let errors = realm.drain_jobs(&mut ());
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn suspends_for_settled_and_pending_values_in_registration_order() {
        let mut realm = Realm::new();
        assert_eq!(
            eval(
                &mut realm,
                r#"
                let trace = '';
                let resolve;
                let pending = new Promise(done => { resolve = done; });
                async function run() {
                    trace += 'a';
                    await 0;
                    let before = (trace += 'c'), value = await pending, after = (trace += value);
                    trace += 'f';
                    return await 'h';
                }
                queueMicrotask(() => { trace += 'b'; });
                run().then(value => { trace += value; });
                queueMicrotask(() => { trace += 'd'; });
                trace
                "#,
            ),
            Value::String("a".into())
        );
        drain(&mut realm);
        assert_eq!(eval(&mut realm, "trace"), Value::String("abcd".into()));
        eval(
            &mut realm,
            "resolve('e'); queueMicrotask(() => { trace += 'g'; });",
        );
        drain(&mut realm);
        assert_eq!(eval(&mut realm, "trace"), Value::String("abcdefgh".into()));
    }

    #[test]
    fn asynchronous_functions_adopt_values_and_reject_with_the_original_reason() {
        let mut realm = Realm::new();
        eval(
            &mut realm,
            r#"
            let rejected = {};
            let trace = '';
            let read = async input => await input;
            async function fail(value) {
                await value;
                trace += 'unreachable';
            }
            let receiver = {value: 'x', get: async function () {
                let value = await this.value;
                return value + arguments[0];
            }};
            fail(Promise.reject(rejected)).catch(reason => { trace += reason === rejected; });
            receiver.get('y').then(value => { trace += value; });
            read({then: resolve => resolve('z')}).then(value => { trace += value; });
            "#,
        );
        drain(&mut realm);
        assert_eq!(eval(&mut realm, "trace"), Value::String("truexyz".into()));
        eval(
            &mut realm,
            "try { new read(); } catch (error) { trace += error.name; }",
        );
        assert_eq!(
            eval(&mut realm, "trace"),
            Value::String("truexyzTypeError".into())
        );
    }

    #[test]
    fn catches_thrown_errors_before_and_after_resuming() {
        let mut realm = Realm::new();
        assert_eq!(
            eval(
                &mut realm,
                r#"
                let trace = '';
                async function throwFirst() { throw 'before'; }
                async function throwLater() { await 0; throw 'after'; }
                throwFirst().catch(reason => { trace += reason; });
                throwLater().catch(reason => { trace += reason; });
                trace
                "#,
            ),
            Value::String(String::new())
        );
        drain(&mut realm);
        assert_eq!(
            eval(&mut realm, "trace"),
            Value::String("beforeafter".into())
        );
    }

    #[test]
    fn awaits_host_completed_imports_and_exported_async_functions() {
        let mut realm = Realm::new();
        let entry = "https://example.test/path/page";
        let module = "https://example.test/path/task.js";
        realm
            .eval_with_url(
                r#"
                let result = 0;
                (async () => {
                    const module = await import('./task.js');
                    const value = await module.load();
                    result = value;
                })();
                "#,
                entry,
                &mut (),
            )
            .unwrap();
        drain(&mut realm);
        assert_eq!(eval(&mut realm, "result"), Value::Number(0.0));
        let request = realm.take_dynamic_import_requests().remove(0);
        assert_eq!(request.referrer, entry);
        assert_eq!(request.specifier, "./task.js");
        realm
            .complete_dynamic_import(
                request.id,
                Ok((module, "export async function load() { return await 42; }")),
                &mut (),
                &mut |_, _| panic!("unexpected static import"),
            )
            .unwrap();
        assert_eq!(eval(&mut realm, "result"), Value::Number(0.0));
        drain(&mut realm);
        assert_eq!(eval(&mut realm, "result"), Value::Number(42.0));
    }

    #[test]
    fn await_works_in_any_expression_position() {
        let mut realm = Realm::new();
        eval(
            &mut realm,
            r#"
            var trace = [];
            async function test() {
                var a = 1 + await 2;
                try { await Promise.reject('x'); } catch (e) { trace.push('caught' + e); } finally { trace.push('fin'); }
                for (var i = 0; i < 2; i++) { trace.push(await i); }
                return (await await 3) + a;
            }
            test().then(v => trace.push(v));
            "#,
        );
        drain(&mut realm);
        assert_eq!(
            eval(&mut realm, "trace.join()"),
            Value::String("caughtx,fin,0,1,6".into())
        );
        assert_eq!(
            eval(&mut realm, "let async = x => x; async(3)"),
            Value::Number(3.0)
        );
    }
}
