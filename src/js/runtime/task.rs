//! Suspendable function bodies.
//!
//! Generator, async function and async generator bodies run as tasks on their own
//! coroutine stacks. A task owns an evaluator whose realm and host pointers are
//! refreshed on every resume, so a body may be resumed from any later call.

use super::coroutine::Coroutine;
use super::promise::Reaction;
use super::*;

const MAX_LIVE_TASKS: usize = 2048;
const COROUTINE_RESERVE: usize = 96 * 1024;

pub(super) type TaskId = usize;

/// How a suspended body is resumed.
pub(super) enum Resume {
    Next(Value),
    Throw(Value),
    Return(Value),
}

/// Why a body handed control back.
pub(super) enum Suspend {
    Yield(Value),
    /// An iterator result object produced by `yield*`, passed through unchanged.
    YieldResult(Value),
    Await(Value),
    Done(Result<Value, Error>),
}

pub(super) enum Work {
    Body {
        function: Rc<Function>,
        frame: Frame,
    },
}

#[derive(Clone, Copy)]
pub(super) enum Driver {
    Generator,
    Async(ObjectId),
    AsyncGenerator(ObjectId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GeneratorStatus {
    Start,
    Suspended,
    Running,
    /// An async generator waiting for a `return` value to settle.
    AwaitingReturn,
    Done,
}

pub(super) struct Task {
    coroutine: Option<Box<Coroutine>>,
    driver: Driver,
    realm: *mut Realm,
    host: *mut (dyn Host + 'static),
    steps: usize,
    base_calls: usize,
    base_nesting: usize,
    depth_calls: usize,
    depth_nesting: usize,
    inbox: Option<Resume>,
    outbox: Option<Suspend>,
    work: Option<Work>,
}

fn task_entry(task: *mut Task) {
    // SAFETY: the task is boxed in the realm's task table and is not freed while its
    // body runs; the realm and host pointers were stored by the resuming evaluator.
    let (realm, host, work, calls, nesting, steps, floor) = unsafe {
        let task = &mut *task;
        task.inbox.take();
        (
            &mut *task.realm,
            &mut *task.host,
            task.work.take().expect("task work"),
            task.base_calls,
            task.base_nesting,
            task.steps,
            task.coroutine
                .as_ref()
                .map_or(0, |coroutine| coroutine.stack_base()),
        )
    };
    let mut evaluator = Evaluator::new(realm, host);
    evaluator.steps = steps;
    evaluator.calls = calls;
    evaluator.nesting = nesting;
    evaluator.stack_floor = floor + COROUTINE_RESERVE;
    evaluator.task = Some(task);
    let result = evaluator.run_work(work);
    let steps = evaluator.steps;
    // SAFETY: as above.
    unsafe {
        let task = &mut *task;
        task.steps = steps;
        task.outbox = Some(Suspend::Done(result));
    }
}

impl Evaluator<'_> {
    fn run_work(&mut self, work: Work) -> Result<Value, Error> {
        let Work::Body { function, frame } = work;
        self.strict = function.strict;
        self.async_generator = function.asynchronous && function.generator;
        match self.statements(&function.body, &frame) {
            Ok(Completion::Return(value)) => Ok(value),
            Ok(_) => Ok(Value::Undefined),
            Err(Error {
                kind: Failure::Return(value),
                ..
            }) => Ok(value),
            Err(error) => Err(error),
        }
    }

    pub(super) fn create_task(&mut self, driver: Driver, work: Work) -> Result<TaskId, Error> {
        if self.realm.live_tasks >= MAX_LIVE_TASKS {
            return Err(Error::range("too many suspended functions"));
        }
        let mut task = Box::new(Task {
            coroutine: None,
            driver,
            realm: std::ptr::null_mut(),
            host: std::ptr::null_mut::<()>() as *mut dyn Host,
            steps: 0,
            base_calls: 0,
            base_nesting: 0,
            depth_calls: 0,
            depth_nesting: 0,
            inbox: None,
            outbox: None,
            work: Some(work),
        });
        let pointer: *mut Task = &mut *task;
        task.coroutine = Some(Coroutine::new(Box::new(move || task_entry(pointer))));
        self.realm.live_tasks += 1;
        Ok(match self.realm.free_tasks.pop() {
            Some(id) => {
                self.realm.tasks[id] = Some(task);
                id
            }
            None => {
                self.realm.tasks.push(Some(task));
                self.realm.tasks.len() - 1
            }
        })
    }

    pub(super) fn free_task(&mut self, id: TaskId) {
        if let Some(slot) = self.realm.tasks.get_mut(id) {
            if slot.take().is_some() {
                self.realm.free_tasks.push(id);
                self.realm.live_tasks -= 1;
            }
        }
    }

    pub(super) fn task_driver(&self, id: TaskId) -> Option<Driver> {
        self.realm
            .tasks
            .get(id)
            .and_then(|task| task.as_ref())
            .map(|task| task.driver)
    }

    /// Runs a task until it suspends or finishes.
    pub(super) fn resume_task(&mut self, id: TaskId, resume: Resume) -> Result<Suspend, Error> {
        let Some(Some(task)) = self.realm.tasks.get_mut(id) else {
            return Err(Error::type_error(
                "the suspended function is no longer running",
            ));
        };
        let task: *mut Task = &mut **task;
        let realm: *mut Realm = &mut *self.realm;
        let host = &mut *self.host as *mut (dyn Host + '_);
        // SAFETY: the host outlives the resume call; the body only uses the pointer while
        // this call is on the stack.
        let host =
            unsafe { std::mem::transmute::<*mut (dyn Host + '_), *mut (dyn Host + 'static)>(host) };
        let coroutine: *mut Coroutine;
        // SAFETY: `task` points into a live box owned by the realm's task table.
        unsafe {
            let task = &mut *task;
            task.inbox = Some(resume);
            task.realm = realm;
            task.host = host;
            task.steps = self.steps;
            task.base_calls = self.calls;
            task.base_nesting = self.nesting;
            coroutine = &mut **task.coroutine.as_mut().expect("task coroutine");
            if task
                .coroutine
                .as_ref()
                .is_some_and(|coroutine| coroutine.is_finished())
            {
                return Err(Error::type_error("the suspended function already finished"));
            }
        }
        // SAFETY: the coroutine belongs to the task above and is not running.
        unsafe { (*coroutine).resume() };
        // SAFETY: the task is still alive; only its resumer frees it.
        unsafe {
            let task = &mut *task;
            self.steps = task.steps;
            Ok(task.outbox.take().expect("task outbox"))
        }
    }

    /// Suspends the running task body, returning how it was resumed.
    pub(super) fn task_suspend(&mut self, out: Suspend) -> Result<Resume, Error> {
        let Some(task) = self.task else {
            return Err(Error::syntax_detail(
                "cannot suspend outside a suspendable function",
            ));
        };
        // Environments created by this body must outlive the call that resumed it.
        self.realm.capture_epoch += 1;
        // SAFETY: the task outlives its body; the realm and host pointers are replaced by
        // the resuming evaluator before the body continues.
        unsafe {
            let task_ref = &mut *task;
            task_ref.steps = self.steps;
            task_ref.depth_calls = self.calls - task_ref.base_calls;
            task_ref.depth_nesting = self.nesting - task_ref.base_nesting;
            task_ref.outbox = Some(out);
            let coroutine: *mut Coroutine = &mut **task_ref.coroutine.as_mut().expect("coroutine");
            (*coroutine).suspend();
            let task_ref = &mut *task;
            self.realm = &mut *task_ref.realm;
            self.host = &mut *task_ref.host;
            self.steps = task_ref.steps;
            self.calls = task_ref.base_calls + task_ref.depth_calls;
            self.nesting = task_ref.base_nesting + task_ref.depth_nesting;
            Ok(task_ref.inbox.take().expect("resume value"))
        }
    }

    pub(super) fn thrown_error(&mut self, value: Value) -> Result<Error, Error> {
        let message = if matches!(value, Value::Object(_)) {
            let name = self.get_property(&value, "name")?;
            let message = self.get_property(&value, "message")?;
            match (name, message) {
                (Value::String(name), Value::String(message)) => format!("{name}: {message}"),
                (_, Value::String(message)) => message,
                _ => value.to_js_string(),
            }
        } else {
            value.to_js_string()
        };
        Ok(Error::thrown(value, message))
    }

    fn resumed_value(&mut self, resume: Resume) -> Result<Value, Error> {
        match resume {
            Resume::Next(value) => Ok(value),
            Resume::Throw(value) => Err(self.thrown_error(value)?),
            Resume::Return(value) => Err(Error::returned(value)),
        }
    }

    /// `await value` inside an async body.
    pub(super) fn await_value(&mut self, value: Value) -> Result<Value, Error> {
        match self.task_suspend(Suspend::Await(value))? {
            Resume::Next(value) => Ok(value),
            Resume::Throw(value) => Err(self.thrown_error(value)?),
            Resume::Return(_) => Err(Error::type_error("await was resumed with a return")),
        }
    }

    pub(super) fn yield_value(&mut self, value: Value) -> Result<Value, Error> {
        if self.async_generator {
            let value = self.await_value(value)?;
            let resumed = self.async_generator_yield(value)?;
            return self.resumed_value(resumed);
        }
        let resumed = self.task_suspend(Suspend::Yield(value))?;
        self.resumed_value(resumed)
    }

    /// Yields from an async generator; a `return` resumption awaits its value first.
    fn async_generator_yield(&mut self, value: Value) -> Result<Resume, Error> {
        Ok(match self.task_suspend(Suspend::Yield(value))? {
            Resume::Return(value) => match self.await_value(value) {
                Ok(value) => Resume::Return(value),
                Err(error) if error.catchable() => Resume::Throw(self.exception_value(error)?),
                Err(error) => return Err(error),
            },
            other => other,
        })
    }

    fn get_method(&mut self, target: &Value, name: &str) -> Result<Option<Value>, Error> {
        let method = self.get_property(target, name)?;
        match method {
            Value::Undefined | Value::Null => Ok(None),
            method if self.is_callable(&method) => Ok(Some(method)),
            _ => Err(Error::type_error(format_args!("{name} is not a function"))),
        }
    }

    pub(super) fn yield_delegate(&mut self, iterable: Value) -> Result<Value, Error> {
        let asynchronous = self.async_generator;
        let record = if asynchronous {
            self.get_async_iterator(&iterable)?
        } else {
            self.get_iterator(&iterable)?
        };
        let iterator = record.iterator.clone();
        let mut received = Resume::Next(Value::Undefined);
        loop {
            let (result, returning) = match received {
                Resume::Next(value) => (
                    self.invoke(record.next.clone(), iterator.clone(), &[value])?,
                    false,
                ),
                Resume::Throw(value) => match self.get_method(&iterator, "throw")? {
                    Some(method) => (self.invoke(method, iterator.clone(), &[value])?, false),
                    None => {
                        let _ = self.iterator_close(&record);
                        return Err(Error::type_error(
                            "the iterator does not have a throw method",
                        ));
                    }
                },
                Resume::Return(value) => match self.get_method(&iterator, "return")? {
                    Some(method) => (self.invoke(method, iterator.clone(), &[value])?, true),
                    None => return Err(Error::returned(value)),
                },
            };
            let result = if asynchronous {
                self.await_value(result)?
            } else {
                result
            };
            if !matches!(result, Value::Object(_) | Value::HostObject(_)) {
                return Err(Error::type_error("iterator result is not an object"));
            }
            if self.get_property(&result, "done")?.is_truthy() {
                let value = self.get_property(&result, "value")?;
                return if returning {
                    Err(Error::returned(value))
                } else {
                    Ok(value)
                };
            }
            received = if asynchronous {
                let value = self.get_property(&result, "value")?;
                self.async_generator_yield(value)?
            } else {
                self.task_suspend(Suspend::YieldResult(result))?
            };
        }
    }

    // ---- generators ----

    pub(super) fn call_generator(
        &mut self,
        function: &Value,
        closure: Closure,
        receiver: Value,
        args: &[Value],
    ) -> Result<Value, Error> {
        let asynchronous = closure.function.asynchronous;
        let frame = self.function_frame(&closure, receiver, args)?;
        self.realm.capture(frame.env);
        let prototype = match self.get_property(function, "prototype")? {
            Value::Object(id) => id,
            _ => {
                self.realm.intrinsics[if asynchronous {
                    "%AsyncGeneratorPrototype%"
                } else {
                    "%GeneratorPrototype%"
                }]
            }
        };
        let kind = if asynchronous {
            ObjectKind::AsyncGenerator {
                task: None,
                status: GeneratorStatus::Start,
                queue: VecDeque::new(),
            }
        } else {
            ObjectKind::Generator {
                task: None,
                status: GeneratorStatus::Start,
            }
        };
        let generator = self.realm.new_object(kind)?;
        let Value::Object(id) = &generator else {
            unreachable!()
        };
        let id = *id;
        self.realm.objects[id.index].prototype = Some(prototype);
        let driver = if asynchronous {
            Driver::AsyncGenerator(id)
        } else {
            Driver::Generator
        };
        let task = self.create_task(
            driver,
            Work::Body {
                function: closure.function,
                frame,
            },
        )?;
        match &mut self.realm.objects[id.index].kind {
            ObjectKind::Generator { task: slot, .. }
            | ObjectKind::AsyncGenerator { task: slot, .. } => *slot = Some(task),
            _ => unreachable!(),
        }
        Ok(generator)
    }

    fn set_generator_state(&mut self, id: ObjectId, status: GeneratorStatus, release: bool) {
        let released = match &mut self.realm.objects[id.index].kind {
            ObjectKind::Generator { task, status: slot }
            | ObjectKind::AsyncGenerator {
                task, status: slot, ..
            } => {
                *slot = status;
                if release {
                    task.take()
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(task) = released {
            self.free_task(task);
        }
    }

    pub(super) fn generator_resume(
        &mut self,
        generator: &Value,
        resume: Resume,
    ) -> Result<Value, Error> {
        let Value::Object(id) = generator else {
            return Err(Error::type_error("not a generator object"));
        };
        let id = *id;
        let index = self.realm.check_object(id)?;
        let ObjectKind::Generator { task, status } = &self.realm.objects[index].kind else {
            return Err(Error::type_error("not a generator object"));
        };
        let (task, status) = (*task, *status);
        let finished = |this: &mut Self, resume: Resume| match resume {
            Resume::Next(_) => this.iter_result(Value::Undefined, true),
            Resume::Return(value) => this.iter_result(value, true),
            Resume::Throw(value) => Err(this.thrown_error(value)?),
        };
        match status {
            GeneratorStatus::Running | GeneratorStatus::AwaitingReturn => {
                Err(Error::type_error("generator is already running"))
            }
            GeneratorStatus::Done => finished(self, resume),
            GeneratorStatus::Start if !matches!(resume, Resume::Next(_)) => {
                self.set_generator_state(id, GeneratorStatus::Done, true);
                finished(self, resume)
            }
            _ => {
                let task = task.expect("generator task");
                self.set_generator_state(id, GeneratorStatus::Running, false);
                let outcome = self.resume_task(task, resume);
                match outcome {
                    Ok(Suspend::Yield(value)) => {
                        self.set_generator_state(id, GeneratorStatus::Suspended, false);
                        self.iter_result(value, false)
                    }
                    Ok(Suspend::YieldResult(result)) => {
                        self.set_generator_state(id, GeneratorStatus::Suspended, false);
                        Ok(result)
                    }
                    Ok(Suspend::Done(Ok(value))) => {
                        self.set_generator_state(id, GeneratorStatus::Done, true);
                        self.iter_result(value, true)
                    }
                    Ok(Suspend::Done(Err(error))) | Err(error) => {
                        self.set_generator_state(id, GeneratorStatus::Done, true);
                        Err(error)
                    }
                    Ok(Suspend::Await(_)) => {
                        self.set_generator_state(id, GeneratorStatus::Done, true);
                        Err(Error::type_error("await in a synchronous generator"))
                    }
                }
            }
        }
    }

    // ---- async functions ----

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
                self.realm.capture(frame.env);
                let task = self.create_task(
                    Driver::Async(promise),
                    Work::Body {
                        function: closure.function,
                        frame,
                    },
                )?;
                self.drive_async(task, promise, Resume::Next(Value::Undefined))
            });
        if let Err(error) = result {
            let reason = self.exception_value(error)?;
            self.settle_promise(promise, true, reason)?;
        }
        Ok(Value::Object(promise))
    }

    /// Runs an async function body until it awaits again or finishes.
    fn drive_async(
        &mut self,
        task: TaskId,
        promise: ObjectId,
        mut resume: Resume,
    ) -> Result<(), Error> {
        loop {
            match self.resume_task(task, resume) {
                Ok(Suspend::Await(value)) => {
                    match self.await_promise(value, Reaction::Task(task)) {
                        Ok(()) => return Ok(()),
                        Err(error) if error.catchable() => {
                            resume = Resume::Throw(self.exception_value(error)?);
                        }
                        Err(error) => {
                            self.free_task(task);
                            return Err(error);
                        }
                    }
                }
                Ok(Suspend::Done(Ok(value))) => {
                    self.free_task(task);
                    return self.resolve_promise(promise, value);
                }
                Ok(Suspend::Done(Err(error))) | Err(error) => {
                    self.free_task(task);
                    let reason = self.exception_value(error)?;
                    return self.settle_promise(promise, true, reason);
                }
                Ok(Suspend::Yield(_) | Suspend::YieldResult(_)) => {
                    self.free_task(task);
                    return Err(Error::type_error("yield in an async function"));
                }
            }
        }
    }

    /// A promise awaited by a task settled.
    pub(super) fn task_settled(
        &mut self,
        task: TaskId,
        rejected: bool,
        value: Value,
    ) -> Result<(), Error> {
        let resume = if rejected {
            Resume::Throw(value)
        } else {
            Resume::Next(value)
        };
        match self.task_driver(task) {
            Some(Driver::Async(promise)) => self.drive_async(task, promise, resume),
            Some(Driver::AsyncGenerator(generator)) => {
                self.async_generator_run(generator, task, resume)?;
                self.async_generator_drain(generator)
            }
            _ => Ok(()),
        }
    }

    // ---- async generators ----

    pub(super) fn async_generator_enqueue(
        &mut self,
        this: Value,
        resume: Resume,
    ) -> Result<Value, Error> {
        let promise = self.new_promise()?;
        let generator = match &this {
            Value::Object(id) => {
                let index = self.realm.check_object(*id)?;
                matches!(
                    self.realm.objects[index].kind,
                    ObjectKind::AsyncGenerator { .. }
                )
                .then_some(*id)
            }
            _ => None,
        };
        let Some(generator) = generator else {
            let error = Error::type_error("not an async generator object");
            let reason = self.exception_value(error)?;
            self.settle_promise(promise, true, reason)?;
            return Ok(Value::Object(promise));
        };
        if let ObjectKind::AsyncGenerator { queue, .. } =
            &mut self.realm.objects[generator.index].kind
        {
            queue.push_back((resume, promise));
        }
        self.async_generator_drain(generator)?;
        Ok(Value::Object(promise))
    }

    fn async_generator_parts(
        &self,
        generator: ObjectId,
    ) -> Option<(Option<TaskId>, GeneratorStatus)> {
        match &self.realm.objects[generator.index].kind {
            ObjectKind::AsyncGenerator { task, status, .. } => Some((*task, *status)),
            _ => None,
        }
    }

    fn async_generator_front(&self, generator: ObjectId) -> Option<(Resume, ObjectId)> {
        match &self.realm.objects[generator.index].kind {
            ObjectKind::AsyncGenerator { queue, .. } => queue.front().map(|(resume, promise)| {
                (
                    match resume {
                        Resume::Next(value) => Resume::Next(value.clone()),
                        Resume::Throw(value) => Resume::Throw(value.clone()),
                        Resume::Return(value) => Resume::Return(value.clone()),
                    },
                    *promise,
                )
            }),
            _ => None,
        }
    }

    fn async_generator_pop(&mut self, generator: ObjectId) {
        if let ObjectKind::AsyncGenerator { queue, .. } =
            &mut self.realm.objects[generator.index].kind
        {
            queue.pop_front();
        }
    }

    /// Serves queued requests until the generator is busy or the queue is empty.
    pub(super) fn async_generator_drain(&mut self, generator: ObjectId) -> Result<(), Error> {
        loop {
            let Some((task, status)) = self.async_generator_parts(generator) else {
                return Ok(());
            };
            let Some((resume, promise)) = self.async_generator_front(generator) else {
                return Ok(());
            };
            match status {
                GeneratorStatus::Running | GeneratorStatus::AwaitingReturn => return Ok(()),
                GeneratorStatus::Start if !matches!(resume, Resume::Next(_)) => {
                    self.set_generator_state(generator, GeneratorStatus::Done, true);
                }
                GeneratorStatus::Start | GeneratorStatus::Suspended => {
                    self.set_generator_state(generator, GeneratorStatus::Running, false);
                    self.async_generator_run(generator, task.expect("generator task"), resume)?;
                }
                GeneratorStatus::Done => match resume {
                    Resume::Next(_) => {
                        self.async_generator_pop(generator);
                        let result = self.iter_result(Value::Undefined, true)?;
                        self.resolve_promise(promise, result)?;
                    }
                    Resume::Throw(value) => {
                        self.async_generator_pop(generator);
                        self.settle_promise(promise, true, value)?;
                    }
                    Resume::Return(value) => {
                        self.set_generator_state(generator, GeneratorStatus::AwaitingReturn, false);
                        if let Err(error) =
                            self.await_promise(value, Reaction::AsyncGeneratorReturn(generator))
                        {
                            let reason = self.exception_value(error)?;
                            self.set_generator_state(generator, GeneratorStatus::Done, false);
                            self.async_generator_pop(generator);
                            self.settle_promise(promise, true, reason)?;
                        }
                    }
                },
            }
        }
    }

    /// The value returned to a finished async generator settled.
    pub(super) fn async_generator_return_settled(
        &mut self,
        generator: ObjectId,
        rejected: bool,
        value: Value,
    ) -> Result<(), Error> {
        self.set_generator_state(generator, GeneratorStatus::Done, false);
        if let Some((_, promise)) = self.async_generator_front(generator) {
            self.async_generator_pop(generator);
            if rejected {
                self.settle_promise(promise, true, value)?;
            } else {
                let result = self.iter_result(value, true)?;
                self.resolve_promise(promise, result)?;
            }
        }
        self.async_generator_drain(generator)
    }

    /// Runs the body until it awaits, yields or finishes, settling the front request.
    fn async_generator_run(
        &mut self,
        generator: ObjectId,
        task: TaskId,
        mut resume: Resume,
    ) -> Result<(), Error> {
        loop {
            let outcome = self.resume_task(task, resume);
            let (status, value, done, failed) = match outcome {
                Ok(Suspend::Await(value)) => {
                    match self.await_promise(value, Reaction::Task(task)) {
                        Ok(()) => return Ok(()),
                        Err(error) if error.catchable() => {
                            resume = Resume::Throw(self.exception_value(error)?);
                            continue;
                        }
                        Err(error) => return Err(error),
                    }
                }
                Ok(Suspend::Yield(value) | Suspend::YieldResult(value)) => {
                    (GeneratorStatus::Suspended, value, false, false)
                }
                Ok(Suspend::Done(Ok(value))) => (GeneratorStatus::Done, value, true, false),
                Ok(Suspend::Done(Err(error))) | Err(error) => {
                    let reason = self.exception_value(error)?;
                    (GeneratorStatus::Done, reason, true, true)
                }
            };
            self.set_generator_state(generator, status, status == GeneratorStatus::Done);
            if let Some((_, promise)) = self.async_generator_front(generator) {
                self.async_generator_pop(generator);
                if failed {
                    self.settle_promise(promise, true, value)?;
                } else {
                    let result = self.iter_result(value, done)?;
                    self.resolve_promise(promise, result)?;
                }
            }
            return Ok(());
        }
    }
}
