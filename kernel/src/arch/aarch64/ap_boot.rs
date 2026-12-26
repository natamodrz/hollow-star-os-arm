//! Start of the other cores. The firmware lets them jump to an address, see [`super::boot`].

use core::arch::asm;
use core::sync::atomic::{AtomicUsize, Ordering};

use super::cache;
use crate::arch::paging::Space;

/// Page tables of the upper half. The core reads it before it uses its cache.
#[unsafe(no_mangle)]
static AP_KERNEL_ROOT: AtomicUsize = AtomicUsize::new(0);
/// Page tables of the lower half, once the core runs at kernel addresses.
#[unsafe(no_mangle)]
static AP_SPACE: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static AP_STACK: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static AP_CPU: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" {
    fn ap_entry();
}

/// Prepares the start and returns its physical address. Call once, before the first
/// [`set_target`].
pub fn prepare() -> u32 {
    let root: usize;
    // SAFETY: reading the register has no effect.
    unsafe {
        asm!("mrs {}, ttbr1_el1", out(reg) root, options(nomem, nostack, preserves_flags));
    }
    AP_KERNEL_ROOT.store(root, Ordering::Relaxed);
    cache::clean((&raw const AP_KERNEL_ROOT).addr(), size_of::<usize>());
    AP_SPACE.store(Space::kernel().as_raw(), Ordering::Relaxed);
    // Boot code runs at its physical address.
    ap_entry as *const () as usize as u32
}

/// Sets the CPU number and stack the next started core will use.
pub fn set_target(cpu: usize, stack_top: usize) {
    AP_CPU.store(cpu, Ordering::Relaxed);
    AP_STACK.store(stack_top, Ordering::Release);
}
