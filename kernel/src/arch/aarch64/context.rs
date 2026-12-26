//! ARM64 kernel thread context switch, and the ways into a program. The state of a thread that does
//! not run lives on its own stack.

use core::arch::global_asm;

use super::exceptions::TrapFrame;
use super::tss;

unsafe extern "C" {
    /// Saves the callee-saved registers and stack pointer into `*save`, then resumes the thread
    /// whose stack pointer is `load`.
    ///
    /// # Safety
    ///
    /// Interrupts must be disabled, and `load` must come from [`prepare_stack`] or an earlier
    /// `switch_context` of a thread that is not running on any CPU.
    pub fn switch_context(save: *mut usize, load: usize);
    fn thread_start();
    /// Continues in EL0 with `x0 = arg` and all other registers cleared. The kernel's stack is
    /// empty afterwards.
    fn start_user(entry: usize, stack_top: usize, arg: usize, kernel_stack: usize) -> !;
    /// Continues in EL0 with the registers in `*frame`, which moves to the end of the kernel's stack.
    fn continue_user(frame: *const TrapFrame, kernel_stack: usize) -> !;
}

/// Continues in EL0 with empty registers.
///
/// # Safety
///
/// The current thread must own the active address space.
pub unsafe fn enter_user(entry: usize, stack_top: usize) -> ! {
    // SAFETY: guaranteed by the caller.
    unsafe { enter_user_arg(entry, stack_top, 0) }
}

/// Continues in EL0 with `x0 = arg` and all other registers cleared.
///
/// # Safety
///
/// The current thread must own the active address space, and `stack_top` must point to a valid user
/// stack.
pub unsafe fn enter_user_arg(entry: usize, stack_top: usize, arg: usize) -> ! {
    // Another CPU would have another stack.
    let _ = crate::arch::save_flags_disable_irqs();
    // SAFETY: guaranteed by the caller; nothing on the kernel's stack is needed any more.
    unsafe { start_user(entry, stack_top, arg, tss::stack_top()) }
}

/// There are no 32-bit programs, so nothing calls this.
///
/// # Safety
///
/// As [`enter_user_arg`].
pub unsafe fn enter_user32(entry: usize, stack_top: usize, arg: usize) -> ! {
    // SAFETY: guaranteed by the caller.
    unsafe { enter_user_arg(entry, stack_top, arg) }
}

/// Registers of a program at a system call, with which a copy of it continues (`fork`).
#[derive(Clone, Copy)]
#[repr(C)]
pub struct UserState(pub TrapFrame);

/// Continues in EL0 with the registers in `*state`.
///
/// # Safety
///
/// The current thread must own the active address space, and `state` must lie on its stack and come
/// from a system call of a program.
pub unsafe fn resume_user(state: *const UserState) -> ! {
    let _ = crate::arch::save_flags_disable_irqs();
    // SAFETY: guaranteed by the caller. `UserState` is only a frame.
    unsafe { continue_user(state.cast(), tss::stack_top()) }
}

global_asm!(
    r#"
.section .text
.global switch_context
switch_context:
    sub     sp, sp, #96
    stp     x19, x20, [sp]
    stp     x21, x22, [sp, #16]
    stp     x23, x24, [sp, #32]
    stp     x25, x26, [sp, #48]
    stp     x27, x28, [sp, #64]
    stp     x29, x30, [sp, #80]
    mov     x2, sp
    str     x2, [x0]
    mov     sp, x1
    ldp     x19, x20, [sp]
    ldp     x21, x22, [sp, #16]
    ldp     x23, x24, [sp, #32]
    ldp     x25, x26, [sp, #48]
    ldp     x27, x28, [sp, #64]
    ldp     x29, x30, [sp, #80]
    add     sp, sp, #96
    ret

.global thread_start
thread_start:
    mov     x0, x19
    mov     x1, x20
    mov     x30, xzr
    b       {main}

.global start_user
start_user:
    msr     daifset, #0xF
    mov     sp, x3
    msr     elr_el1, x0
    msr     sp_el0, x1
    msr     spsr_el1, xzr               /* EL0, interrupts on */
    mov     x0, x2
    .irp    n, 1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30
    mov     x\n, xzr
    .endr
    eret

.global continue_user
continue_user:
    msr     daifset, #0xF
    mov     x2, #{size}                 /* from the end: the places may overlap */
1:  sub     x2, x2, #16
    ldr     x3, [x0, x2]
    add     x5, x0, x2
    ldr     x4, [x5, #8]
    sub     x5, x1, #{size}
    add     x5, x5, x2
    stp     x3, x4, [x5]
    cbnz    x2, 1b
    sub     x1, x1, #{size}
    mov     sp, x1
    b       trap_return
"#,
    main = sym crate::sched::thread_main,
    size = const size_of::<TrapFrame>(),
);

/// Builds the first frame of a new thread and returns its stack pointer.
///
/// # Safety
///
/// `stack_top` must be the 16-byte aligned end of an unused, mapped stack.
pub unsafe fn prepare_stack(stack_top: usize, entry: fn(usize), arg: usize) -> usize {
    // Loaded by `switch_context`: x19 to x30.
    let mut frame = [0; 12];
    frame[0] = entry as usize;
    frame[1] = arg;
    frame[11] = thread_start as *const () as usize;
    let sp = stack_top - size_of_val(&frame);
    // SAFETY: the frame lies inside the stack provided by the caller.
    unsafe { core::ptr::write(sp as *mut [usize; 12], frame) };
    sp
}
