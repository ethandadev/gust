use super::*;

pub(super) struct AsyncContinuation {
    execution: AsyncExecution,
    destination: AwaitDestination,
}

struct AsyncExecution {
    function: Rc<Function>,
    frame: Frame,
    promise: ObjectId,
    statement: usize,
    binding: usize,
}

enum AwaitDestination {
    Discard,
    Initialize(EnvironmentId, String),
    Return,
}

impl<H: Host + ?Sized> Evaluator<'_, H> {
    pub(super) fn call_async(
        &mut self,
        closure: Closure,
        receiver: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        let promise = self.new_promise()?;
        let result = self
            .function_frame(&closure, receiver, args)
            .and_then(|frame| {
                // The continuation keeps this environment after the call returns.
                self.realm.capture(frame.env);
                self.advance_async(AsyncExecution {
                    function: closure.function,
                    frame,
                    promise,
                    statement: 0,
                    binding: 0,
                })
            });
        self.reject_async_on_error(promise, result)?;
        Ok(Value::Object(promise))
    }

    pub(super) fn resume_async(
        &mut self,
        continuation: AsyncContinuation,
        rejected: bool,
        value: Value,
    ) -> Result<(), Error> {
        let AsyncContinuation {
            execution,
            destination,
        } = continuation;
        let promise = execution.promise;
        if rejected {
            return self.settle_promise(promise, true, value);
        }
        let result = (|| {
            match destination {
                AwaitDestination::Discard => {}
                AwaitDestination::Initialize(env, name) => self.initialize(env, &name, value)?,
                AwaitDestination::Return => return self.resolve_promise(promise, value),
            }
            self.advance_async(execution)
        })();
        self.reject_async_on_error(promise, result)
    }

    fn reject_async_on_error(
        &mut self,
        promise: ObjectId,
        result: Result<(), Error>,
    ) -> Result<(), Error> {
        if let Err(error) = result {
            let reason = self.exception_value(error)?;
            self.settle_promise(promise, true, reason)?;
        }
        Ok(())
    }

    fn advance_async(&mut self, mut execution: AsyncExecution) -> Result<(), Error> {
        let function = Rc::clone(&execution.function);
        while let Some(statement) = function.body.get(execution.statement) {
            match statement {
                Stmt::Expr(Expr {
                    kind: ExprKind::Await(operand),
                    ..
                }) => {
                    self.step()?;
                    execution.statement += 1;
                    return self.suspend_async(execution, operand, AwaitDestination::Discard);
                }
                Stmt::Return(Some(Expr {
                    kind: ExprKind::Await(operand),
                    ..
                })) => {
                    self.step()?;
                    return self.suspend_async(execution, operand, AwaitDestination::Return);
                }
                Stmt::Declare(mode, bindings) => {
                    if execution.binding == 0 {
                        self.step()?;
                    }
                    let env = if *mode == Declaration::Var {
                        self.realm.environments[execution.frame.env].variables
                    } else {
                        execution.frame.env
                    };
                    while let Some((name, initializer)) = bindings.get(execution.binding) {
                        execution.binding += 1;
                        let value = match initializer {
                            Some(Expr {
                                kind: ExprKind::Await(operand),
                                ..
                            }) => {
                                let destination = AwaitDestination::Initialize(env, name.clone());
                                return self.suspend_async(execution, operand, destination);
                            }
                            Some(expr) => self.expression(expr, &execution.frame)?,
                            None if *mode == Declaration::Var => continue,
                            None => Value::Undefined,
                        };
                        self.initialize(env, name, value)?;
                    }
                    execution.binding = 0;
                }
                statement => {
                    if let Completion::Return(value) =
                        self.statement(statement, &execution.frame)?
                    {
                        return self.resolve_promise(execution.promise, value);
                    }
                }
            }
            execution.statement += 1;
        }
        self.resolve_promise(execution.promise, Value::Undefined)
    }

    fn suspend_async(
        &mut self,
        execution: AsyncExecution,
        operand: &Expr,
        destination: AwaitDestination,
    ) -> Result<(), Error> {
        self.step()?;
        let value = self.expression(operand, &execution.frame)?;
        self.await_promise(
            value,
            AsyncContinuation {
                execution,
                destination,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn unsupported_await_positions_are_syntax_errors() {
        let mut realm = Realm::new();
        for source in [
            "async function test() { return 1 + await 2; }",
            "async function test() { try { await 2; } finally {} }",
            "async function test() { return await await 2; }",
        ] {
            let error = realm.eval(source, &mut ()).unwrap_err();
            assert!(matches!(error.kind, Failure::Syntax), "{error}");
        }
        assert_eq!(
            eval(&mut realm, "let async = x => x; async(3)"),
            Value::Number(3.0)
        );
    }
}
