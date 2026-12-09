use std::cell::{Cell, RefCell};

use super::*;

const MAX_JOBS_PER_CHECKPOINT: usize = 4096;
const MAX_REPORTED_JOB_ERRORS: usize = 16;

pub(super) enum PromiseState {
    Pending(Vec<Reaction>),
    Settled(Rc<Outcome>),
}

pub(super) enum Reaction {
    /// Resumes a suspended async function or async generator body.
    Task(task::TaskId),
    /// Settles the return request of a completed async generator.
    AsyncGeneratorReturn(ObjectId),
    Then {
        fulfilled: Option<Value>,
        rejected: Option<Value>,
        target: ObjectId,
    },
    /// A `then` whose result promise was made by a subclass constructor.
    ThenCapability {
        fulfilled: Option<Value>,
        rejected: Option<Value>,
        resolve: Value,
        reject: Value,
    },
}

/// A promise together with the functions that settle it (a PromiseCapability record).
pub(super) struct Capability {
    promise: Value,
    resolve: Value,
    reject: Value,
}

pub(super) struct Outcome {
    rejected: bool,
    value: Value,
}

#[derive(Clone)]
pub(super) enum PromiseCallback {
    Resolve(PromiseResolver),
    Finally {
        cleanup: Value,
        constructor: Value,
        rejected: bool,
    },
    /// The executor handed to a subclass constructor to capture its resolving functions.
    Executor(Rc<RefCell<(Value, Value)>>),
    Restore(Rc<Outcome>),
    Collect {
        array: Value,
        index: usize,
        remaining: Rc<Cell<usize>>,
        done: Rc<Cell<bool>>,
        resolve: Value,
    },
}

#[derive(Clone)]
pub(super) struct PromiseResolver {
    target: ObjectId,
    used: Rc<Cell<bool>>,
    reject: bool,
}

pub(super) enum PromiseJob {
    React(Reaction, Rc<Outcome>),
    Assimilate {
        target: ObjectId,
        receiver: Value,
        then: Value,
    },
    Microtask(Value),
}

pub(super) fn install(
    realm: u64,
    object_prototype: ObjectId,
    objects: &mut Vec<Object>,
) -> ObjectId {
    fn add(object: &mut Object, name: &str, value: Value) {
        object.properties.insert(name.into(), value);
        object.property_order.push(name.into());
        object.non_enumerable.insert(name.into());
    }

    let builtin = |builtin: Builtin| {
        Value::Object(ObjectId {
            realm,
            index: builtin as usize,
        })
    };
    let id = ObjectId {
        realm,
        index: objects.len(),
    };
    let mut prototype = Object::new(ObjectKind::Ordinary);
    prototype.prototype = Some(object_prototype);
    add(&mut prototype, "constructor", builtin(Builtin::Promise));
    add(&mut prototype, "then", builtin(Builtin::PromiseThen));
    add(&mut prototype, "catch", builtin(Builtin::PromiseCatch));
    add(&mut prototype, "finally", builtin(Builtin::PromiseFinally));
    objects.push(prototype);

    let constructor = &mut objects[Builtin::Promise as usize];
    add(constructor, "prototype", Value::Object(id));
    constructor.non_configurable.insert("prototype".into());
    constructor.non_writable.insert("prototype".into());
    add(constructor, "resolve", builtin(Builtin::PromiseResolve));
    add(constructor, "reject", builtin(Builtin::PromiseReject));
    add(constructor, "all", builtin(Builtin::PromiseAll));
    add(constructor, "race", builtin(Builtin::PromiseRace));
    id
}

impl Realm {
    /// Runs queued microtasks in FIFO order at a host task boundary.
    pub fn drain_jobs(&mut self, host: &mut impl Host) -> Vec<Error> {
        crate::stack::with_large_stack(|| self.drain_jobs_on_engine_stack(host))
    }

    fn drain_jobs_on_engine_stack(&mut self, host: &mut impl Host) -> Vec<Error> {
        let mut evaluator = Evaluator::new(self, host);
        let mut errors = Vec::new();
        let mut checkpoint_steps = MAX_STEPS;
        for _ in 0..MAX_JOBS_PER_CHECKPOINT {
            if evaluator.realm.jobs.is_empty() {
                return errors;
            }
            if checkpoint_steps == 0 {
                break;
            }
            let job = evaluator.realm.jobs.pop_front().expect("checked above");
            evaluator.steps = MAX_STEPS;
            let result = evaluator.run_promise_job(job);
            checkpoint_steps = checkpoint_steps.saturating_sub(MAX_STEPS - evaluator.steps + 1);
            if let Err(error) = result {
                if !error.catchable() {
                    errors.push(error);
                    return errors;
                }
                if errors.len() < MAX_REPORTED_JOB_ERRORS {
                    errors.push(error);
                }
            }
        }
        if !evaluator.realm.jobs.is_empty() {
            errors.push(Error::limit("Microtask execution limit"));
        }
        errors
    }

    fn enqueue_promise_job(&mut self, job: PromiseJob) -> Result<(), Error> {
        self.reserve_promise_job()?;
        self.jobs.push_back(job);
        Ok(())
    }

    fn reserve_promise_job(&self) -> Result<(), Error> {
        if self.jobs.len() + self.pending_promise_reactions >= MAX_OBJECTS {
            return Err(Error::limit("microtask queue"));
        }
        Ok(())
    }
}

impl Evaluator<'_> {
    pub(super) fn exception_value(&mut self, error: Error) -> Result<Value, Error> {
        match error.kind {
            Failure::Thrown(value) => Ok(value),
            Failure::Runtime(name) => {
                let builtin = match name {
                    "TypeError" | "TypeErrorSilent" => Builtin::TypeError,
                    "ReferenceError" => Builtin::ReferenceError,
                    "RangeError" => Builtin::RangeError,
                    "SyntaxError" => Builtin::SyntaxError,
                    "URIError" => Builtin::URIError,
                    "EvalError" => Builtin::EvalError,
                    _ => Builtin::Error,
                };
                let message = error.message.clone();
                let value =
                    self.call_builtin(builtin, Value::Undefined, &[Value::String(error.message)])?;
                self.apply_pending_trace(&value, &message)?;
                if name == "HostError" {
                    self.set_property(&value, "name", Value::String(name.into()))?;
                }
                Ok(value)
            }
            _ => Err(error),
        }
    }

    pub(super) fn new_promise(&mut self) -> Result<ObjectId, Error> {
        let value = self
            .realm
            .new_object(ObjectKind::Promise(PromiseState::Pending(Vec::new())))?;
        let Value::Object(id) = value else {
            unreachable!();
        };
        self.realm.objects[id.index].prototype = Some(self.realm.promise_prototype);
        Ok(id)
    }

    fn promise_state(&mut self, id: ObjectId) -> &mut PromiseState {
        let ObjectKind::Promise(state) = &mut self.realm.objects[id.index].kind else {
            unreachable!();
        };
        state
    }

    fn promise_id(&self, value: &Value) -> Result<Option<ObjectId>, Error> {
        let Value::Object(id) = value else {
            return Ok(None);
        };
        let index = self.realm.check_object(*id)?;
        Ok(matches!(self.realm.objects[index].kind, ObjectKind::Promise(_)).then_some(*id))
    }

    fn new_promise_callback(&mut self, callback: PromiseCallback) -> Result<Value, Error> {
        self.realm.new_object(ObjectKind::PromiseCallback(callback))
    }

    fn resolver_pair(&mut self, target: ObjectId) -> Result<[Value; 2], Error> {
        let used = Rc::new(Cell::new(false));
        let resolve = self.new_promise_callback(PromiseCallback::Resolve(PromiseResolver {
            target,
            used: Rc::clone(&used),
            reject: false,
        }))?;
        let reject = self.new_promise_callback(PromiseCallback::Resolve(PromiseResolver {
            target,
            used,
            reject: true,
        }))?;
        Ok([resolve, reject])
    }

    /// NewPromiseCapability(C): a promise made by constructor `c` and its resolving functions.
    fn new_promise_capability(&mut self, c: &Value) -> Result<Capability, Error> {
        if *c == self.realm.builtin(Builtin::Promise) {
            let target = self.new_promise()?;
            let [resolve, reject] = self.resolver_pair(target)?;
            return Ok(Capability {
                promise: Value::Object(target),
                resolve,
                reject,
            });
        }
        if !self.is_constructor(c) {
            return Err(Error::type_error(
                "Promise capability requires a constructor",
            ));
        }
        let slots = Rc::new(RefCell::new((Value::Undefined, Value::Undefined)));
        let executor = self.new_promise_callback(PromiseCallback::Executor(Rc::clone(&slots)))?;
        let promise = self.construct(c.clone(), &[executor])?;
        let (resolve, reject) = slots.borrow().clone();
        if self.type_name(&resolve)? != "function" || self.type_name(&reject)? != "function" {
            return Err(Error::type_error(
                "Promise resolve or reject function is not callable",
            ));
        }
        Ok(Capability {
            promise,
            resolve,
            reject,
        })
    }

    /// SpeciesConstructor(object, default).
    fn species_constructor(&mut self, object: &Value, default: Value) -> Result<Value, Error> {
        let constructor = self.get_property(object, "constructor")?;
        if constructor == Value::Undefined {
            return Ok(default);
        }
        if !matches!(constructor, Value::Object(_)) {
            return Err(Error::type_error("constructor is not an object"));
        }
        let species = Value::Symbol(8, Some("Symbol.species".into()));
        let species = self.get_key(&constructor, &species)?;
        if matches!(species, Value::Undefined | Value::Null) {
            return Ok(default);
        }
        if !self.is_constructor(&species) {
            return Err(Error::type_error(
                "object.constructor[Symbol.species] is not a constructor",
            ));
        }
        Ok(species)
    }

    pub(super) fn construct_promise(&mut self, args: &[Value]) -> Result<Value, Error> {
        let executor = args.first().cloned().unwrap_or(Value::Undefined);
        if self.type_name(&executor)? != "function" {
            return Err(Error::type_error("Promise executor is not callable"));
        }
        let target = self.new_promise()?;
        let pair = self.resolver_pair(target)?;
        self.invoke_with_rejection(executor, Value::Undefined, &pair)?;
        Ok(Value::Object(target))
    }

    fn invoke_with_rejection(
        &mut self,
        callable: Value,
        receiver: Value,
        pair: &[Value; 2],
    ) -> Result<(), Error> {
        if let Err(error) = self.invoke(callable, receiver, pair) {
            if !error.catchable() {
                return Err(error);
            }
            let reject = self.exception_value(error)?;
            self.invoke(pair[1].clone(), Value::Undefined, &[reject])?;
        }
        Ok(())
    }

    pub(super) fn call_promise_callback(
        &mut self,
        callback: &PromiseCallback,
        args: &[Value],
    ) -> Result<Value, Error> {
        let value = args.first().cloned().unwrap_or(Value::Undefined);
        match callback {
            PromiseCallback::Resolve(resolver) => {
                if !resolver.used.replace(true) {
                    if resolver.reject {
                        self.settle_promise(resolver.target, true, value)?;
                    } else {
                        self.resolve_promise(resolver.target, value)?;
                    }
                }
                Ok(Value::Undefined)
            }
            PromiseCallback::Executor(slots) => {
                let mut slots = slots.borrow_mut();
                if slots.0 != Value::Undefined || slots.1 != Value::Undefined {
                    return Err(Error::type_error(
                        "Promise executor has already been called",
                    ));
                }
                *slots = (value, args.get(1).cloned().unwrap_or(Value::Undefined));
                Ok(Value::Undefined)
            }
            PromiseCallback::Finally {
                cleanup,
                constructor,
                rejected,
            } => {
                let result = self.invoke(cleanup.clone(), Value::Undefined, &[])?;
                self.realm.account_for("", &value)?;
                let settled = self.call_promise_builtin(
                    Builtin::PromiseResolve,
                    constructor.clone(),
                    &[result],
                )?;
                let restore =
                    self.new_promise_callback(PromiseCallback::Restore(Rc::new(Outcome {
                        rejected: *rejected,
                        value,
                    })))?;
                let then = self.get_property(&settled, "then")?;
                self.invoke(then, settled, &[restore])
            }
            PromiseCallback::Restore(outcome) => {
                if outcome.rejected {
                    Err(Error::thrown(
                        outcome.value.clone(),
                        outcome.value.to_js_string(),
                    ))
                } else {
                    Ok(outcome.value.clone())
                }
            }
            PromiseCallback::Collect {
                array,
                index,
                remaining,
                done,
                resolve,
            } => {
                if !done.replace(true) {
                    self.set_property(array, &index.to_string(), value)?;
                    self.finish_promise_item(remaining, resolve, array)?;
                }
                Ok(Value::Undefined)
            }
        }
    }

    fn finish_promise_item(
        &mut self,
        remaining: &Cell<usize>,
        resolve: &Value,
        array: &Value,
    ) -> Result<(), Error> {
        let count = remaining.get() - 1;
        remaining.set(count);
        if count == 0 {
            self.invoke(
                resolve.clone(),
                Value::Undefined,
                std::slice::from_ref(array),
            )?;
        }
        Ok(())
    }

    fn aggregate_promise(
        &mut self,
        receiver: Value,
        iterable: Value,
        race: bool,
    ) -> Result<Value, Error> {
        let Capability {
            promise,
            resolve,
            reject,
        } = self.new_promise_capability(&receiver)?;
        let result = (|| {
            let resolve_item = self.get_property(&receiver, "resolve")?;
            if self.type_name(&resolve_item)? != "function" {
                return Err(Error::type_error("Promise.resolve is not callable"));
            }
            let items = self.spread_values(iterable)?;
            if items.len() > MAX_PROPERTIES {
                return Err(Error::limit("Promise iterable items"));
            }
            let array = if race {
                Value::Undefined
            } else {
                self.realm.new_object(ObjectKind::Array {
                    length: items.len() as u32,
                })?
            };
            let remaining = Rc::new(Cell::new(items.len() + 1));
            for (index, item) in items.into_iter().enumerate() {
                let next = self.invoke(resolve_item.clone(), receiver.clone(), &[item])?;
                let then = self.get_property(&next, "then")?;
                let fulfilled = if race {
                    resolve.clone()
                } else {
                    self.new_promise_callback(PromiseCallback::Collect {
                        array: array.clone(),
                        index,
                        remaining: Rc::clone(&remaining),
                        done: Rc::new(Cell::new(false)),
                        resolve: resolve.clone(),
                    })?
                };
                self.invoke(then, next, &[fulfilled, reject.clone()])?;
            }
            if !race {
                self.finish_promise_item(&remaining, &resolve, &array)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            let reason = self.exception_value(error)?;
            self.invoke(reject, Value::Undefined, &[reason])?;
        }
        Ok(promise)
    }

    pub(super) fn resolve_promise(&mut self, target: ObjectId, value: Value) -> Result<(), Error> {
        if value == Value::Object(target) {
            let error =
                self.exception_value(Error::type_error("Promise cannot resolve to itself"))?;
            return self.settle_promise(target, true, error);
        }
        if matches!(
            value,
            Value::Object(_)
                | Value::HostObject(_)
                | Value::HostFunction(_)
                | Value::Float32Array(_)
        ) {
            let then = match self.get_property(&value, "then") {
                Ok(then) => then,
                Err(error) => {
                    let reason = self.exception_value(error)?;
                    return self.settle_promise(target, true, reason);
                }
            };
            if self.type_name(&then)? == "function" {
                return self.realm.enqueue_promise_job(PromiseJob::Assimilate {
                    target,
                    receiver: value,
                    then,
                });
            }
        }
        self.settle_promise(target, false, value)
    }

    pub(super) fn settle_promise(
        &mut self,
        id: ObjectId,
        rejected: bool,
        value: Value,
    ) -> Result<(), Error> {
        if matches!(self.promise_state(id), PromiseState::Settled(_)) {
            return Ok(());
        }
        self.realm.account_for("", &value)?;
        let outcome = Rc::new(Outcome { rejected, value });
        let old = std::mem::replace(
            self.promise_state(id),
            PromiseState::Settled(outcome.clone()),
        );
        let PromiseState::Pending(reactions) = old else {
            unreachable!();
        };
        self.realm.pending_promise_reactions -= reactions.len();
        self.realm.jobs.extend(
            reactions
                .into_iter()
                .map(|reaction| PromiseJob::React(reaction, Rc::clone(&outcome))),
        );
        Ok(())
    }

    fn run_promise_job(&mut self, job: PromiseJob) -> Result<(), Error> {
        match job {
            PromiseJob::React(Reaction::Task(task), outcome) => {
                self.task_settled(task, outcome.rejected, outcome.value.clone())
            }
            PromiseJob::React(Reaction::AsyncGeneratorReturn(generator), outcome) => self
                .async_generator_return_settled(generator, outcome.rejected, outcome.value.clone()),
            PromiseJob::React(
                Reaction::Then {
                    fulfilled,
                    rejected,
                    target,
                },
                outcome,
            ) => {
                let handler = if outcome.rejected {
                    rejected
                } else {
                    fulfilled
                };
                if let Some(handler) = handler {
                    match self.invoke(
                        handler,
                        Value::Undefined,
                        std::slice::from_ref(&outcome.value),
                    ) {
                        Ok(value) => self.resolve_promise(target, value),
                        Err(error) => {
                            let reason = self.exception_value(error)?;
                            self.settle_promise(target, true, reason)
                        }
                    }
                } else if outcome.rejected {
                    self.settle_promise(target, true, outcome.value.clone())
                } else {
                    self.resolve_promise(target, outcome.value.clone())
                }
            }
            PromiseJob::React(
                Reaction::ThenCapability {
                    fulfilled,
                    rejected,
                    resolve,
                    reject,
                },
                outcome,
            ) => {
                let handler = if outcome.rejected {
                    rejected
                } else {
                    fulfilled
                };
                let value = outcome.value.clone();
                let Some(handler) = handler else {
                    let settle = if outcome.rejected { reject } else { resolve };
                    return self.invoke(settle, Value::Undefined, &[value]).map(drop);
                };
                match self.invoke(handler, Value::Undefined, &[value]) {
                    Ok(value) => self.invoke(resolve, Value::Undefined, &[value]).map(drop),
                    Err(error) => {
                        let reason = self.exception_value(error)?;
                        self.invoke(reject, Value::Undefined, &[reason]).map(drop)
                    }
                }
            }
            PromiseJob::Assimilate {
                target,
                receiver,
                then,
            } => {
                let pair = self.resolver_pair(target)?;
                self.invoke_with_rejection(then, receiver, &pair)
            }
            PromiseJob::Microtask(callback) => {
                self.invoke(callback, Value::Undefined, &[])?;
                Ok(())
            }
        }
    }

    /// Subscribes `reaction` to the settlement of `Promise.resolve(value)`.
    pub(super) fn await_promise(&mut self, value: Value, reaction: Reaction) -> Result<(), Error> {
        let constructor = self.realm.builtin(Builtin::Promise);
        let promise = self.call_promise_builtin(Builtin::PromiseResolve, constructor, &[value])?;
        let source = self.promise_id(&promise)?.expect("Promise.resolve result");
        self.subscribe_promise(source, reaction)
    }

    fn subscribe_promise(&mut self, source: ObjectId, reaction: Reaction) -> Result<(), Error> {
        self.realm.reserve_promise_job()?;
        match self.promise_state(source) {
            PromiseState::Pending(reactions) => {
                reactions.push(reaction);
                self.realm.pending_promise_reactions += 1;
                Ok(())
            }
            PromiseState::Settled(outcome) => {
                let outcome = Rc::clone(outcome);
                self.realm
                    .enqueue_promise_job(PromiseJob::React(reaction, outcome))
            }
        }
    }

    fn promise_handler(&self, candidate: Value) -> Result<Option<Value>, Error> {
        Ok((self.type_name(&candidate)? == "function").then_some(candidate))
    }

    pub(super) fn call_promise_builtin(
        &mut self,
        builtin: Builtin,
        receiver: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        let first = args.first().cloned().unwrap_or(Value::Undefined);
        match builtin {
            Builtin::Promise => Err(Error::type_error("Promise requires new")),
            Builtin::PromiseResolve
            | Builtin::PromiseReject
            | Builtin::PromiseAll
            | Builtin::PromiseRace => {
                if !matches!(receiver, Value::Object(_) | Value::HostFunction(_)) {
                    return Err(Error::type_error("Promise method called on a non-object"));
                }
                if matches!(builtin, Builtin::PromiseAll | Builtin::PromiseRace) {
                    return self.aggregate_promise(
                        receiver,
                        first,
                        builtin == Builtin::PromiseRace,
                    );
                }
                let reject = builtin == Builtin::PromiseReject;
                if !reject
                    && self.promise_id(&first)?.is_some()
                    && self.get_property(&first, "constructor")? == receiver
                {
                    return Ok(first);
                }
                if receiver == self.realm.builtin(Builtin::Promise) {
                    let target = self.new_promise()?;
                    if reject {
                        self.settle_promise(target, true, first)?;
                    } else {
                        self.resolve_promise(target, first)?;
                    }
                    return Ok(Value::Object(target));
                }
                let capability = self.new_promise_capability(&receiver)?;
                let settle = if reject {
                    capability.reject
                } else {
                    capability.resolve
                };
                self.invoke(settle, Value::Undefined, &[first])?;
                Ok(capability.promise)
            }
            Builtin::PromiseThen => {
                let source = self
                    .promise_id(&receiver)?
                    .ok_or_else(|| Error::type_error("Promise.then requires a Promise"))?;
                let fulfilled = self.promise_handler(first)?;
                let rejected =
                    self.promise_handler(args.get(1).cloned().unwrap_or(Value::Undefined))?;
                self.realm.reserve_promise_job()?;
                let default = self.realm.builtin(Builtin::Promise);
                let constructor = self.species_constructor(&receiver, default.clone())?;
                if constructor != default {
                    let capability = self.new_promise_capability(&constructor)?;
                    self.subscribe_promise(
                        source,
                        Reaction::ThenCapability {
                            fulfilled,
                            rejected,
                            resolve: capability.resolve,
                            reject: capability.reject,
                        },
                    )?;
                    return Ok(capability.promise);
                }
                let target = self.new_promise()?;
                self.subscribe_promise(
                    source,
                    Reaction::Then {
                        fulfilled,
                        rejected,
                        target,
                    },
                )?;
                Ok(Value::Object(target))
            }
            Builtin::PromiseCatch => {
                let then = self.get_property(&receiver, "then")?;
                self.invoke(then, receiver, &[Value::Undefined, first])
            }
            Builtin::PromiseFinally => {
                if !matches!(receiver, Value::Object(_) | Value::HostFunction(_)) {
                    return Err(Error::type_error(
                        "Promise.prototype.finally called on a non-object",
                    ));
                }
                let default = self.realm.builtin(Builtin::Promise);
                let constructor = self.species_constructor(&receiver, default)?;
                let (fulfilled, rejected) = if self.type_name(&first)? == "function" {
                    (
                        self.new_promise_callback(PromiseCallback::Finally {
                            cleanup: first.clone(),
                            constructor: constructor.clone(),
                            rejected: false,
                        })?,
                        self.new_promise_callback(PromiseCallback::Finally {
                            cleanup: first,
                            constructor,
                            rejected: true,
                        })?,
                    )
                } else {
                    (first.clone(), first)
                };
                let then = self.get_property(&receiver, "then")?;
                self.invoke(then, receiver, &[fulfilled, rejected])
            }
            Builtin::QueueMicrotask => {
                if self.type_name(&first)? != "function" {
                    return Err(Error::type_error("queueMicrotask callback is not callable"));
                }
                self.realm
                    .enqueue_promise_job(PromiseJob::Microtask(first))?;
                Ok(Value::Undefined)
            }
            _ => unreachable!(),
        }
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
    fn promise_jobs_run_at_checkpoints_in_registration_order() {
        let mut realm = Realm::new();
        assert_eq!(
            eval(
                &mut realm,
                r#"
                let trace = '';
                let settle;
                let pending = new Promise((resolve) => { settle = resolve; });
                pending.then(value => { trace += value; return 'd'; })
                    .then(value => { trace += value; });
                queueMicrotask(() => { trace += 'a'; });
                settle('b');
                settle('ignored');
                queueMicrotask(() => { trace += 'c'; });
                trace
                "#,
            ),
            Value::String(String::new())
        );
        drain(&mut realm);
        assert_eq!(eval(&mut realm, "trace"), Value::String("abcd".into()));
    }

    #[test]
    fn promise_assimilates_thenables_and_handles_rejections() {
        let mut realm = Realm::new();
        eval(
            &mut realm,
            r#"
            let trace = '';
            let thenable = {
                then: function (resolve, reject) {
                    trace += 'then';
                    resolve(8);
                    reject('ignored');
                    throw 'also ignored';
                }
            };
            Promise.resolve(thenable).then(value => { trace += value; throw 'broken'; })
                .catch(reason => { trace += reason; });
            let chained;
            chained = Promise.resolve().then(() => chained);
            chained.catch(error => { trace += error instanceof TypeError ? ' cycle' : 'bad'; });
            let p = Promise.resolve();
            if (p instanceof Promise && Promise.resolve(p) === p) trace += 'identity ';
            "#,
        );
        drain(&mut realm);
        assert_eq!(
            eval(&mut realm, "trace"),
            Value::String("identity then8 cyclebroken".into())
        );
    }

    #[test]
    fn promise_combinators_and_finally_adopt_asynchronous_results() {
        let mut realm = Realm::new();
        eval(
            &mut realm,
            r#"
            let settle, first, winner, preserved, replaced;
            let pending = new Promise(resolve => { settle = resolve; });
            Promise.all([pending, 2]).then(value => { first = value; });
            Promise.race([pending, 2]).then(value => { winner = value; });
            Promise.reject('keep').finally(() => pending).catch(e => { preserved = e; });
            Promise.resolve(1).finally(() => Promise.reject('replace'))
                .catch(e => { replaced = e; });
            "#,
        );
        drain(&mut realm);
        assert_eq!(
            eval(
                &mut realm,
                "winner === 2 && first === undefined && preserved === undefined && replaced === 'replace'"
            ),
            Value::Bool(true)
        );
        eval(&mut realm, "settle(1)");
        drain(&mut realm);
        assert_eq!(
            eval(
                &mut realm,
                "first[0] === 1 && first[1] === 2 && preserved === 'keep'"
            ),
            Value::Bool(true)
        );
    }

    #[test]
    fn checkpoint_limits_preserve_queued_work() {
        let mut realm = Realm::new();
        eval(
            &mut realm,
            &format!(
                "let count = 0; const increment = () => {{ count++; }}; for (let i = 0; i < {}; i++) queueMicrotask(increment);",
                MAX_JOBS_PER_CHECKPOINT + 1
            ),
        );
        let errors = realm.drain_jobs(&mut ());
        assert_eq!(errors.len(), 1);
        assert!(errors[0].to_string().contains("Microtask execution limit"));
        assert_eq!(
            eval(&mut realm, "count"),
            Value::Number(MAX_JOBS_PER_CHECKPOINT as f64)
        );
        drain(&mut realm);
        assert_eq!(
            eval(&mut realm, "count"),
            Value::Number((MAX_JOBS_PER_CHECKPOINT + 1) as f64)
        );
    }

    #[test]
    fn promise_and_global_alias_share_microtasks() {
        struct GlobalHost;

        impl Host for GlobalHost {
            fn is_global_object(&self, object: u64) -> bool {
                object == 1
            }

            fn get_global(&mut self, name: &str) -> Result<Option<Value>, String> {
                Ok((name == "window").then_some(Value::HostObject(1)))
            }
        }

        let mut realm = Realm::new();
        let mut host = GlobalHost;
        assert_eq!(
            realm
                .eval(
                    "let order = ''; window.queueMicrotask(() => { order += 'a'; }); window.Promise.resolve().then(() => { order += 'b'; }); queueMicrotask(() => { order += 'c'; }); window.Promise === Promise",
                    &mut host,
                )
                .unwrap(),
            Value::Bool(true)
        );
        assert!(realm.drain_jobs(&mut host).is_empty());
        assert_eq!(eval(&mut realm, "order"), Value::String("abc".into()));
    }
}
