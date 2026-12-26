//! Caches. The cores keep those for data the same, but not the one for instructions, and devices
//! and cores without page tables read memory directly.

use core::arch::asm;

/// Size of the smallest line of the caches for data.
fn line() -> usize {
    let kinds: usize;
    // SAFETY: reading the register has no effect.
    unsafe {
        asm!("mrs {}, ctr_el0", out(reg) kinds, options(nomem, nostack, preserves_flags));
    }
    4 << (kinds >> 16 & 0xF)
}

fn lines(start: usize, len: usize) -> impl Iterator<Item = usize> {
    let line = line();
    (start & !(line - 1)..start + len).step_by(line)
}

/// Writes `len` bytes of the kernel's memory from `start` on back, for readers without caches.
pub fn clean(start: usize, len: usize) {
    for at in lines(start, len) {
        // SAFETY: changes nothing but where the values are.
        unsafe { asm!("dc cvac, {}", in(reg) at, options(nostack, preserves_flags)) };
    }
    // SAFETY: a barrier.
    unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
}

/// As [`clean`], and forgets the values, for memory that is used without caches from now on.
pub fn flush(start: usize, len: usize) {
    for at in lines(start, len) {
        // SAFETY: changes nothing but where the values are.
        unsafe { asm!("dc civac, {}", in(reg) at, options(nostack, preserves_flags)) };
    }
    // SAFETY: a barrier.
    unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
}

/// Lets all cores see code that was just written at the kernel addresses from `start` on, wherever
/// programs run it.
pub fn code_written(start: usize, len: usize) {
    for at in lines(start, len) {
        // SAFETY: changes nothing but where the values are.
        unsafe { asm!("dc cvau, {}", in(reg) at, options(nostack, preserves_flags)) };
    }
    // SAFETY: old instructions are only forgotten.
    unsafe {
        asm!(
            "dsb ish",
            "ic ialluis",
            "dsb ish",
            "isb",
            options(nostack, preserves_flags)
        );
    }
}
