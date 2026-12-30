//! Architecture-specific dispatch: `x86` (32-bit IA-32), `x86_64` (64-bit AMD64) and `aarch64`
//! (64-bit ARM).

use hal_core::{MemoryRegion, PhysAddr};

use crate::mem::KernelLayout;

pub mod paging;

// Shared by both kinds of PCs.
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub mod ap_boot;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub mod entry;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub mod fpu;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub mod msr;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub mod tss;

#[cfg(target_arch = "aarch64")]
pub mod aarch64;
#[cfg(target_arch = "x86")]
pub mod x86;
#[cfg(target_arch = "x86_64")]
pub mod x86_64;

#[cfg(target_arch = "aarch64")]
use aarch64 as imp;
#[cfg(target_arch = "x86")]
use x86 as imp;
#[cfg(target_arch = "x86_64")]
use x86_64 as imp;

#[cfg(target_arch = "aarch64")]
pub use aarch64::cache::code_written;
#[cfg(target_arch = "aarch64")]
pub use aarch64::{
    ap_boot, cpu_index, cycles, enable_irqs, flush_tlb, fpu, irqs_were_on, msr,
    set_thread_pointers, tss, wait_for_interrupt,
};
pub use imp::context::{
    UserState, enter_user, enter_user_arg, enter_user32, prepare_stack, resume_user, switch_context,
};
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub use imp::gdt::cpu_index;
pub use imp::mmu::{CLOCK_ADDRESS, map_device_page, map_screen, show_uptime};
pub use imp::{init_secondary_tables, init_tables, restore_flags, save_flags_disable_irqs};

/// Whether [`fpu::FpuState`] also has what [`set_thread_pointers`] sets.
pub const STATE_HAS_THREAD_POINTER: bool = cfg!(target_arch = "aarch64");

#[derive(Debug, Clone, Copy)]
pub struct MmuConfig {
    pub root_phys: PhysAddr,
    pub pages_mapped_4k: usize,
    pub blocks_mapped_2m: usize,
    pub nx_enabled: bool,
}

pub fn init_mmu(regions: &[MemoryRegion], layout: &KernelLayout) -> Option<MmuConfig> {
    imp::mmu::init(regions, layout)
}

/// Sets the bases of `fs` and `gs` on the calling CPU, which programs for Linux use on `x86_64`. The
/// values are user addresses.
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub fn set_thread_pointers(bases: [usize; 2]) {
    #[cfg(target_arch = "x86_64")]
    {
        const FS_AND_GS_BASE: [u32; 2] = [0xC000_0100, 0xC000_0101];
        for (register, base) in FS_AND_GS_BASE.into_iter().zip(bases) {
            // SAFETY: the kernel uses neither, and the program can only reach its own memory.
            let _ = unsafe { msr::write(register, base as u64) };
        }
    }
    #[cfg(target_arch = "x86")]
    let _ = bases;
}

/// Makes the calling CPU forget what it knows of the page tables of programs.
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub fn flush_tlb() {
    // SAFETY: the same tables are loaded again.
    unsafe {
        core::arch::asm!("mov {root}, cr3", "mov cr3, {root}", root = out(reg) _,
            options(nostack, preserves_flags));
    }
}

/// Whether interrupts were on when [`save_flags_disable_irqs`] returned `saved`.
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub fn irqs_were_on(saved: usize) -> bool {
    const INTERRUPTS: usize = 1 << 9;
    saved & INTERRUPTS != 0
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[inline]
pub fn enable_irqs() {
    // SAFETY: Caller enables maskable hardware interrupts after IDT & PIC setup.
    unsafe {
        core::arch::asm!("sti", options(nostack));
    }
}

/// Lets all CPUs see code that was just written at the kernel addresses from `start` on. PCs do it
/// themselves.
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub fn code_written(_start: usize, _len: usize) {}

/// Lets devices that do not ask the caches see the page at kernel address `page`, and forgets it
/// there. On PCs, all pages.
pub fn flush_page_to_memory(page: usize) {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        let _ = page;
        // SAFETY: the contents of memory stay the same.
        unsafe { core::arch::asm!("wbinvd", options(nostack, preserves_flags)) };
    }
    #[cfg(target_arch = "aarch64")]
    aarch64::cache::flush(page, hal_core::PAGE_SIZE);
}

/// The time stamp counter, for short waits. Every supported processor has it.
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[inline]
pub fn cycles() -> u64 {
    #[cfg(target_arch = "x86")]
    use core::arch::x86::_rdtsc;
    #[cfg(target_arch = "x86_64")]
    use core::arch::x86_64::_rdtsc;
    // SAFETY: reading the counter has no effect on memory, and the kernel never forbids it.
    unsafe { _rdtsc() }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[inline]
pub fn wait_for_interrupt() {
    // SAFETY: Halts CPU until next interrupt arrives.
    unsafe {
        core::arch::asm!("hlt", options(nostack));
    }
}
