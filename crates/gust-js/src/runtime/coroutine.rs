//! Stackful coroutines used to suspend generator and async function bodies.
//!
//! A coroutine owns a separate native stack. `resume` switches onto that stack and runs
//! until the body calls `suspend` or finishes; both switches are plain register-saving
//! context switches, so no thread is involved and execution stays strictly sequential.

use std::any::Any;
use std::cell::RefCell;
use std::ffi::c_void;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};

#[cfg(target_arch = "aarch64")]
std::arch::global_asm!(
    ".text",
    ".p2align 2",
    ".globl _gust_coroutine_switch",
    "_gust_coroutine_switch:",
    "sub sp, sp, #176",
    "stp x19, x20, [sp, #0]",
    "stp x21, x22, [sp, #16]",
    "stp x23, x24, [sp, #32]",
    "stp x25, x26, [sp, #48]",
    "stp x27, x28, [sp, #64]",
    "stp x29, x30, [sp, #80]",
    "stp d8, d9, [sp, #96]",
    "stp d10, d11, [sp, #112]",
    "stp d12, d13, [sp, #128]",
    "stp d14, d15, [sp, #144]",
    "mov x9, sp",
    "str x9, [x0]",
    "mov sp, x1",
    "ldp x19, x20, [sp, #0]",
    "ldp x21, x22, [sp, #16]",
    "ldp x23, x24, [sp, #32]",
    "ldp x25, x26, [sp, #48]",
    "ldp x27, x28, [sp, #64]",
    "ldp x29, x30, [sp, #80]",
    "ldp d8, d9, [sp, #96]",
    "ldp d10, d11, [sp, #112]",
    "ldp d12, d13, [sp, #128]",
    "ldp d14, d15, [sp, #144]",
    "add sp, sp, #176",
    "ret",
    ".globl _gust_coroutine_trampoline",
    ".p2align 2",
    "_gust_coroutine_trampoline:",
    "mov x0, x19",
    "blr x20",
    "brk #1",
);

#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(
    ".text",
    ".globl _gust_coroutine_switch",
    "_gust_coroutine_switch:",
    "pushq %rbp",
    "pushq %rbx",
    "pushq %r12",
    "pushq %r13",
    "pushq %r14",
    "pushq %r15",
    "movq %rsp, (%rdi)",
    "movq %rsi, %rsp",
    "popq %r15",
    "popq %r14",
    "popq %r13",
    "popq %r12",
    "popq %rbx",
    "popq %rbp",
    "retq",
    ".globl _gust_coroutine_trampoline",
    "_gust_coroutine_trampoline:",
    "movq %r12, %rdi",
    "callq *%r13",
    "ud2",
    options(att_syntax)
);

unsafe extern "C" {
    fn gust_coroutine_switch(save: *mut *mut u8, next: *mut u8);
    fn gust_coroutine_trampoline();
}

/// Bytes of native stack given to each coroutine.
#[cfg(debug_assertions)]
pub(super) const STACK_SIZE: usize = 4 * 1024 * 1024;
#[cfg(not(debug_assertions))]
pub(super) const STACK_SIZE: usize = 1024 * 1024;

thread_local! {
    static STACK_POOL: RefCell<Vec<Box<[u8]>>> = const { RefCell::new(Vec::new()) };
}

const MAX_POOLED_STACKS: usize = 32;

/// Native stack kept free below a generator's coroutine stack for code that cannot check.
const GENERATOR_RESERVE: usize = 96 * 1024;

pub(crate) struct Coroutine {
    stack: Box<[u8]>,
    /// Bytes at the low end of the stack that recursion must not enter.
    reserve: usize,
    /// Saved stack pointer of the suspended side that is not currently running.
    coroutine_sp: *mut u8,
    caller_sp: *mut u8,
    entry: Option<Box<dyn FnOnce()>>,
    finished: bool,
    started: bool,
    panic: Option<Box<dyn Any + Send>>,
}

extern "C" fn coroutine_main(coroutine: *mut c_void) {
    // SAFETY: `coroutine` is the boxed `Coroutine` that resumed this stack and it
    // outlives the body because the owner never frees a coroutine that is running.
    let coroutine = unsafe { &mut *(coroutine as *mut Coroutine) };
    if let Some(entry) = coroutine.entry.take() {
        if let Err(payload) = catch_unwind(AssertUnwindSafe(entry)) {
            coroutine.panic = Some(payload);
        }
    }
    coroutine.finished = true;
    let mut dead: *mut u8 = std::ptr::null_mut();
    // SAFETY: switches back to the resumer for the last time; this stack is never entered again.
    unsafe { gust_coroutine_switch(&mut dead, coroutine.caller_sp) };
    unreachable!("a finished coroutine was resumed");
}

impl Drop for Coroutine {
    fn drop(&mut self) {
        let stack = std::mem::take(&mut self.stack);
        if stack.len() == STACK_SIZE {
            STACK_POOL.with(|pool| {
                let mut pool = pool.borrow_mut();
                if pool.len() < MAX_POOLED_STACKS {
                    pool.push(stack);
                }
            });
        }
    }
}

impl Coroutine {
    pub(super) fn new(entry: Box<dyn FnOnce()>) -> Box<Self> {
        Box::new(Self {
            stack: STACK_POOL
                .with(|pool| pool.borrow_mut().pop())
                .unwrap_or_else(|| vec![0u8; STACK_SIZE].into_boxed_slice()),
            reserve: GENERATOR_RESERVE,
            coroutine_sp: std::ptr::null_mut(),
            caller_sp: std::ptr::null_mut(),
            entry: Some(entry),
            finished: false,
            started: false,
            panic: None,
        })
    }

    /// A coroutine with its own stack of `size` bytes and no body yet; see [`Self::restart`].
    pub(crate) fn with_stack(size: usize, reserve: usize) -> Box<Self> {
        Box::new(Self {
            stack: vec![0u8; size].into_boxed_slice(),
            reserve,
            coroutine_sp: std::ptr::null_mut(),
            caller_sp: std::ptr::null_mut(),
            entry: None,
            finished: true,
            started: true,
            panic: None,
        })
    }

    /// Prepares a finished coroutine to run `entry` from the top of its stack again.
    pub(crate) fn restart(&mut self, entry: Box<dyn FnOnce()>) {
        self.entry = Some(entry);
        self.finished = false;
        self.started = false;
        self.panic = None;
    }

    /// Lowest address of the coroutine stack, for stack overflow checks.
    pub(crate) fn stack_base(&self) -> usize {
        self.stack.as_ptr() as usize
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished
    }

    fn prepare(&mut self) {
        let top = (self.stack.as_mut_ptr() as usize + self.stack.len()) & !15;
        let argument = self as *mut Self as usize;
        #[cfg(target_arch = "aarch64")]
        {
            let sp = top - 176;
            let frame = sp as *mut usize;
            // SAFETY: the frame lies inside the freshly allocated stack.
            unsafe {
                for slot in 0..22 {
                    frame.add(slot).write(0);
                }
                frame.add(0).write(argument); // x19
                frame.add(1).write(coroutine_main as usize); // x20
                frame.add(11).write(gust_coroutine_trampoline as usize); // x30
            }
            self.coroutine_sp = sp as *mut u8;
        }
        #[cfg(target_arch = "x86_64")]
        {
            let sp = top - 72;
            let frame = sp as *mut usize;
            // SAFETY: the frame lies inside the freshly allocated stack.
            unsafe {
                for slot in 0..9 {
                    frame.add(slot).write(0);
                }
                frame.add(2).write(coroutine_main as usize); // r13
                frame.add(3).write(argument); // r12
                frame.add(6).write(gust_coroutine_trampoline as usize); // return address
            }
            self.coroutine_sp = sp as *mut u8;
        }
        self.started = true;
    }

    /// Runs the coroutine until it suspends or finishes.
    pub(crate) fn resume(&mut self) {
        assert!(!self.finished, "resumed a finished coroutine");
        if !self.started {
            self.prepare();
        }
        let previous = crate::stack::set_floor(self.stack_base() + self.reserve);
        // SAFETY: `coroutine_sp` was produced by `prepare` or a previous `suspend`.
        unsafe { gust_coroutine_switch(&mut self.caller_sp, self.coroutine_sp) };
        crate::stack::set_floor(previous);
        if let Some(payload) = self.panic.take() {
            resume_unwind(payload);
        }
    }

    /// Returns control to the code that resumed this coroutine.
    pub(super) fn suspend(&mut self) {
        // SAFETY: only called from code running on this coroutine's stack.
        unsafe { gust_coroutine_switch(&mut self.coroutine_sp, self.caller_sp) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn coroutines_interleave_and_keep_their_locals() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let shared = Rc::clone(&log);
        let slot: Rc<RefCell<*mut Coroutine>> = Rc::new(RefCell::new(std::ptr::null_mut()));
        let inner_slot = Rc::clone(&slot);
        let mut coroutine = Coroutine::new(Box::new(move || {
            let local = String::from("kept");
            for step in 0..3 {
                shared.borrow_mut().push(format!("{local}{step}"));
                // SAFETY: the pointer is the boxed coroutine that is running this body.
                unsafe { (**inner_slot.borrow()).suspend() };
            }
        }));
        *slot.borrow_mut() = &mut *coroutine;
        let mut resumes = 0;
        while !coroutine.is_finished() {
            coroutine.resume();
            resumes += 1;
            log.borrow_mut().push(format!("r{resumes}"));
        }
        assert_eq!(log.borrow().join(","), "kept0,r1,kept1,r2,kept2,r3,r4");
    }

    #[test]
    fn panics_propagate_to_the_resumer() {
        let mut coroutine = Coroutine::new(Box::new(|| panic!("boom")));
        let result = catch_unwind(AssertUnwindSafe(|| coroutine.resume()));
        assert!(result.is_err());
        assert!(coroutine.is_finished());
    }
}
