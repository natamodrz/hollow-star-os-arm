//! ARM64 exceptions: system calls, interrupts and faults.

use core::arch::{asm, global_asm};

use hal_core::Interrupt;

use super::{mmu, signal};
use crate::arch::cpu_index;
use crate::arch::paging::SPACE_END;
use crate::fault::{self, Fault};
use crate::irq;

/// Registers of the interrupted code.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct TrapFrame {
    pub x: [u64; 31],
    pub sp: u64,
    pub pc: u64,
    /// Flags, exception level and masks of interrupts (`SPSR_EL1`).
    pub state: u64,
}

impl TrapFrame {
    pub fn is_user(&self) -> bool {
        const LEVEL: u64 = 0b1111;
        self.state & LEVEL == 0
    }
}

global_asm!(
    r#"
.macro VECTOR kind
    .balign 128
    sub     sp, sp, #272
    stp     x0, x1, [sp]
    mov     x1, #\kind
    b       trap_entry
.endm

.section .text
.balign 2048
.global trap_vectors
trap_vectors:
    /* From the kernel with the stack pointer of EL0, which it never uses. */
    VECTOR 0
    VECTOR 1
    VECTOR 2
    VECTOR 3
    /* From the kernel. */
    VECTOR 0
    VECTOR 1
    VECTOR 2
    VECTOR 3
    /* From programs. */
    VECTOR 0
    VECTOR 1
    VECTOR 2
    VECTOR 3
    /* From 32-bit programs, which do not exist. */
    VECTOR 3
    VECTOR 3
    VECTOR 3
    VECTOR 3

.balign 128
trap_entry:
    stp     x2, x3, [sp, #16]
    stp     x4, x5, [sp, #32]
    stp     x6, x7, [sp, #48]
    stp     x8, x9, [sp, #64]
    stp     x10, x11, [sp, #80]
    stp     x12, x13, [sp, #96]
    stp     x14, x15, [sp, #112]
    stp     x16, x17, [sp, #128]
    stp     x18, x19, [sp, #144]
    stp     x20, x21, [sp, #160]
    stp     x22, x23, [sp, #176]
    stp     x24, x25, [sp, #192]
    stp     x26, x27, [sp, #208]
    stp     x28, x29, [sp, #224]
    mrs     x2, sp_el0
    stp     x30, x2, [sp, #240]
    mrs     x2, elr_el1
    mrs     x3, spsr_el1
    stp     x2, x3, [sp, #256]
    mrs     x2, esr_el1
    mrs     x3, far_el1
    /* From now on errors may come, and the FIQ with which another core stops us. That one stays, so
       it would come again and again. */
    cmp     x1, #{fiq}
    b.eq    1f
    msr     daifclr, #5
1:
    mov     x0, sp
    mov     x29, xzr
    bl      {handler}
.global trap_return
trap_return:
    msr     daifset, #0xF
    ldp     x2, x3, [sp, #256]
    msr     elr_el1, x2
    msr     spsr_el1, x3
    ldp     x30, x2, [sp, #240]
    msr     sp_el0, x2
    ldp     x2, x3, [sp, #16]
    ldp     x4, x5, [sp, #32]
    ldp     x6, x7, [sp, #48]
    ldp     x8, x9, [sp, #64]
    ldp     x10, x11, [sp, #80]
    ldp     x12, x13, [sp, #96]
    ldp     x14, x15, [sp, #112]
    ldp     x16, x17, [sp, #128]
    ldp     x18, x19, [sp, #144]
    ldp     x20, x21, [sp, #160]
    ldp     x22, x23, [sp, #176]
    ldp     x24, x25, [sp, #192]
    ldp     x26, x27, [sp, #208]
    ldp     x28, x29, [sp, #224]
    ldp     x0, x1, [sp], #272
    eret
"#,
    handler = sym handle,
    fiq = const FIQ,
);

const SYNCHRONOUS: usize = 0;
const IRQ: usize = 1;
const FIQ: usize = 2;

extern "C" fn handle(frame: &mut TrapFrame, kind: usize, syndrome: usize, address: usize) {
    match kind {
        SYNCHRONOUS => synchronous(frame, syndrome, address),
        IRQ => interrupt(),
        // Another CPU stops this one.
        FIQ => fault::handle(Fault {
            vector: fault::NMI,
            error: 0,
            ip: frame.pc as usize,
            address: 0,
            user: frame.is_user(),
        }),
        _ => fault::handle(Fault {
            vector: fault::MACHINE_CHECK,
            error: syndrome,
            ip: frame.pc as usize,
            address,
            user: frame.is_user(),
        }),
    }
    signal::deliver(frame);
}

fn interrupt() {
    // Nothing is there if the reason went away meanwhile.
    let vector = match crate::board::take_interrupt() {
        // The first CPU also counts the time.
        Some(Interrupt::Timer) if cpu_index() == 0 => irq::FIRST_LINE,
        Some(Interrupt::Timer) => irq::VECTOR_LOCAL_TIMER,
        Some(Interrupt::Message) => irq::VECTOR_RESCHEDULE,
        Some(Interrupt::Line(line)) => irq::FIRST_LINE + line,
        None => return,
    };
    irq::handle_vector(vector);
}

fn synchronous(frame: &mut TrapFrame, syndrome: usize, address: usize) {
    const SYSTEM_CALL: usize = 0x15;
    let class = syndrome >> 26 & 0x3F;
    if class == SYSTEM_CALL && frame.is_user() {
        return system_call(frame);
    }
    if is_first_use(class, syndrome)
        && address < SPACE_END
        && mmu::active_space().mark_used(address)
    {
        return;
    }
    let (vector, error) = describe(class, syndrome);
    fault::handle(Fault {
        vector,
        error,
        ip: frame.pc as usize,
        address,
        user: frame.is_user(),
    });
}

// Classes of accesses to memory: for instructions and data, from programs and from the kernel.
const USER_CODE: usize = 0x20;
const KERNEL_CODE: usize = 0x21;
const USER_DATA: usize = 0x24;
const KERNEL_DATA: usize = 0x25;

/// Kind of failure in the syndrome of an access to memory, without the level of the table.
fn failure(syndrome: usize) -> usize {
    syndrome >> 2 & 0xF
}
const NOT_THERE: usize = 0b0001;
const NOT_MARKED_USED: usize = 0b0010;
const NOT_ALLOWED: usize = 0b0011;

/// The page is there, but the swap file took the mark away to see whether somebody uses it.
fn is_first_use(class: usize, syndrome: usize) -> bool {
    matches!(class, USER_CODE | KERNEL_CODE | USER_DATA | KERNEL_DATA)
        && failure(syndrome) == NOT_MARKED_USED
}

/// The number that PCs give an exception like this one, and its error code: programs and `init`
/// know those.
fn describe(class: usize, syndrome: usize) -> (usize, usize) {
    const BREAKPOINT: usize = 3;
    const INVALID_INSTRUCTION: usize = 6;
    const NO_FLOATING_POINT: usize = 7;
    const PROTECTION: usize = 13;
    const FLOATING_POINT: usize = 16;
    const ALIGNMENT: usize = 17;
    const WRITE: usize = 1 << 6;
    const CACHE: usize = 1 << 8;
    match class {
        USER_CODE | KERNEL_CODE | USER_DATA | KERNEL_DATA => {
            let data = matches!(class, USER_DATA | KERNEL_DATA);
            // Instructions for the cache count as writes, but only read.
            let write = data && syndrome & (WRITE | CACHE) == WRITE;
            let flags =
                (if write { fault::WRITE } else { 0 }) | (if !data { fault::FETCH } else { 0 });
            match failure(syndrome) {
                NOT_THERE => (fault::PAGE_FAULT, flags),
                NOT_ALLOWED | NOT_MARKED_USED => (fault::PAGE_FAULT, flags | fault::PRESENT),
                0b1000 => (ALIGNMENT, syndrome),
                _ => (fault::MACHINE_CHECK, syndrome),
            }
        }
        0x00 => (INVALID_INSTRUCTION, syndrome),
        0x07 => (NO_FLOATING_POINT, syndrome),
        // Access to a system register, and `wfi`.
        0x01 | 0x18 => (PROTECTION, syndrome),
        0x22 | 0x26 => (ALIGNMENT, syndrome),
        0x2C => (FLOATING_POINT, syndrome),
        0x3C => (BREAKPOINT, syndrome),
        _ => (PROTECTION, syndrome),
    }
}

/// `svc #0`: number in `x8`, arguments in `x0` to `x3`, result in `x0`.
fn system_call(frame: &mut TrapFrame) {
    crate::arch::enable_irqs();
    let id = frame.x[8] as usize;
    if id == delta_abi::SyscallId::Fork as usize {
        let mut copy = *frame;
        copy.x[0] = 0;
        frame.x[0] = crate::proc::fork(super::context::UserState(copy)) as u64;
    } else if id == delta_abi::SyscallId::SignalReturn as usize {
        signal::restore(frame);
    } else {
        let args = [0, 1, 2, 3].map(|n| frame.x[n] as usize);
        frame.x[0] = crate::syscall::dispatch(id, args) as u64;
    }
}

/// Lets the calling CPU use the vectors.
pub fn init() {
    unsafe extern "C" {
        static trap_vectors: u8;
    }
    // SAFETY: the table has the layout that the processor wants. From now on errors and FIQs may
    // come, for which it is ready.
    unsafe {
        asm!("msr vbar_el1, {}", "isb", "msr daifclr, #5", in(reg) &raw const trap_vectors,
             options(nostack, preserves_flags));
    }
}
