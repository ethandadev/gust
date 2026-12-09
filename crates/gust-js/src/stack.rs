//! Native stack accounting and the engine's large stack.
//!
//! Every recursive part of the engine (the parser, the evaluator, JSON, ...) checks
//! [`remaining`] before it recurses, so hostile input fails with a clean error instead of
//! overflowing the native stack. The floor those checks compare against belongs to whichever
//! stack is running: the thread's own stack, a generator's coroutine stack, or the large
//! stack that public entry points switch to ([`with_large_stack`]).
//!
//! Running the whole engine on one large lazily committed stack makes the depth limits
//! independent of how big a stack the embedder's thread happens to have: macOS gives
//! secondary threads 512 KiB, which is far too little for a 1.9 MB minified bundle's
//! parse tree.

use std::cell::Cell;

use super::runtime::coroutine::Coroutine;

/// Native stack kept free below the floor of the thread's own stack.
const THREAD_RESERVE: usize = 256 * 1024;
/// Native stack kept free below the floor of the large stack, for the code that cannot check
/// (regular expression matching, sorting, host callbacks, dropping deep trees).
const LARGE_RESERVE: usize = 2 * 1024 * 1024;
/// Size of the large stack. It is allocated zeroed, so the pages are only committed when used.
pub(crate) const LARGE_STACK_BYTES: usize = 512 * 1024 * 1024;

thread_local! {
    static FLOOR: Cell<usize> = const { Cell::new(0) };
    static ON_LARGE_STACK: Cell<bool> = const { Cell::new(false) };
    static SPARE: Cell<Option<Box<Coroutine>>> = const { Cell::new(None) };
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn pthread_self() -> usize;
    fn pthread_get_stackaddr_np(thread: usize) -> usize;
    fn pthread_get_stacksize_np(thread: usize) -> usize;
}

/// Address below which the current thread's own stack is considered exhausted.
fn thread_floor() -> usize {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: these queries only read the calling thread's own stack bounds.
        let (top, size) = unsafe {
            let thread = pthread_self();
            (
                pthread_get_stackaddr_np(thread),
                pthread_get_stacksize_np(thread),
            )
        };
        if top != 0 && size != 0 {
            let reserve = THREAD_RESERVE.min(size / 4);
            return top.saturating_sub(size).saturating_add(reserve);
        }
    }
    let marker = 0u8;
    (&marker as *const u8 as usize).saturating_sub(512 * 1024)
}

/// Lowest address the running code may use before it must stop recursing.
pub(crate) fn floor() -> usize {
    FLOOR.with(|floor| {
        if floor.get() == 0 {
            floor.set(thread_floor());
        }
        floor.get()
    })
}

/// Installs the floor of the stack about to run and returns the previous floor.
pub(crate) fn set_floor(value: usize) -> usize {
    FLOOR.with(|floor| {
        let previous = floor.get();
        floor.set(value);
        previous
    })
}

/// Whether the running code still has room to recurse.
#[inline]
pub(crate) fn remaining() -> bool {
    let marker = 0u8;
    (&marker as *const u8 as usize) >= floor()
}

/// Runs `body` on the large engine stack, unless this thread is already on it.
///
/// The body runs synchronously on the calling thread (a context switch, not a thread), so
/// thread-local host state, `Rc` and borrowed references behave exactly as they would
/// without the switch. Panics propagate to the caller.
pub(crate) fn with_large_stack<R>(body: impl FnOnce() -> R) -> R {
    if ON_LARGE_STACK.with(Cell::get) {
        return body();
    }
    let mut slot: Option<R> = None;
    let slot_pointer = &mut slot as *mut Option<R> as usize;
    let mut coroutine = SPARE
        .with(Cell::take)
        .unwrap_or_else(|| Coroutine::with_stack(LARGE_STACK_BYTES, LARGE_RESERVE));
    let entry: Box<dyn FnOnce() + '_> = Box::new(move || {
        let outcome = body();
        // SAFETY: `slot` outlives this call: `resume` below does not return before the entry
        // finishes, and nothing else touches the slot.
        unsafe { *(slot_pointer as *mut Option<R>) = Some(outcome) };
    });
    // SAFETY: the entry only borrows data that lives until `resume` returns, and the coroutine
    // never runs it afterwards.
    let entry: Box<dyn FnOnce()> = unsafe { std::mem::transmute(entry) };
    coroutine.restart(entry);
    ON_LARGE_STACK.with(|flag| flag.set(true));
    let resumed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| coroutine.resume()));
    ON_LARGE_STACK.with(|flag| flag.set(false));
    SPARE.with(|spare| spare.set(Some(coroutine)));
    if let Err(payload) = resumed {
        std::panic::resume_unwind(payload);
    }
    slot.expect("the large-stack body finished")
}
