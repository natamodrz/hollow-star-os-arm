//! 64-bit ARM (`aarch64`): boot, exceptions, and page tables of 4 levels.

pub mod ap_boot;
pub mod boot;
pub mod cache;
pub mod context;
pub mod exceptions;
pub mod fpu;
pub mod mmu;
pub mod msr;
pub mod signal;
pub mod tss;

use core::arch::asm;

/// Interrupts are off if this bit of `DAIF` is set.
const IRQS_OFF: usize = 1 << 7;

/// Lets programs read the time, and nothing else of timers and counters.
fn protect_counters() {
    const VIRTUAL_COUNTER: u64 = 1 << 1;
    // SAFETY: these registers only say what programs may do, and turn debugging off.
    unsafe {
        asm!("msr cntkctl_el1, {}", "msr pmuserenr_el0, xzr", "msr mdscr_el1, xzr", "isb",
             in(reg) VIRTUAL_COUNTER, options(nomem, nostack, preserves_flags));
    }
}

/// Exception vectors of the first CPU. Returns what it uses, for the start messages.
pub fn init_tables() -> &'static str {
    exceptions::init();
    protect_counters();
    "64-bit EL1 (16 exception vectors, TTBR0/TTBR1)"
}

/// Exception vectors of secondary CPU `_cpu`, whose number `boot` has set.
pub fn init_secondary_tables(_cpu: usize) {
    exceptions::init();
    protect_counters();
}

/// Number of the calling CPU.
pub fn cpu_index() -> usize {
    let index: usize;
    // Not `nomem`: a thread may go on on another CPU.
    // SAFETY: `boot` writes the number there, and nothing else uses the register.
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) index, options(nostack, preserves_flags)) };
    index
}

#[inline]
pub fn save_flags_disable_irqs() -> usize {
    let flags;
    // Not `nomem`: accesses guarded by a lock must not move across it.
    // SAFETY: only interrupts are turned off.
    unsafe {
        asm!("mrs {}, daif", "msr daifset, #2", out(reg) flags, options(nostack, preserves_flags));
    }
    flags
}

/// Whether interrupts were on when [`save_flags_disable_irqs`] returned `saved`.
pub fn irqs_were_on(saved: usize) -> bool {
    saved & IRQS_OFF == 0
}

#[inline]
pub fn restore_flags(saved: usize) {
    if irqs_were_on(saved) {
        enable_irqs();
    }
}

#[inline]
pub fn enable_irqs() {
    // SAFETY: the callers have set up the exception vectors and the interrupt controller.
    unsafe { asm!("msr daifclr, #2", options(nostack, preserves_flags)) };
}

#[inline]
pub fn wait_for_interrupt() {
    // SAFETY: the core sleeps until an interrupt is pending, also if interrupts are off.
    unsafe { asm!("dsb sy", "wfi", options(nostack, preserves_flags)) };
}

/// Sets the pointer to the variables of the calling thread, a user address.
pub fn set_thread_pointers(bases: [usize; 2]) {
    // SAFETY: the kernel does not use the register, and the program can only reach its own memory.
    unsafe { asm!("msr tpidr_el0, {}", in(reg) bases[0], options(nostack, preserves_flags)) };
}

/// Makes the calling CPU forget what it knows of the page tables of programs.
pub fn flush_tlb() {
    // SAFETY: dropping TLB entries for ASID 0 has no other effect.
    unsafe {
        asm!(
            "dsb ishst",
            "tlbi aside1, xzr",
            "dsb nsh",
            "isb",
            options(nostack, preserves_flags)
        );
    }
}

/// Virtual counter ticks, for short waits.
#[inline]
pub fn cycles() -> u64 {
    let count: u64;
    // SAFETY: reading the virtual counter has no effect on memory.
    unsafe { asm!("mrs {}, cntvct_el0", out(reg) count, options(nomem, nostack, preserves_flags)) };
    count
}
