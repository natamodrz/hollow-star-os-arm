//! Entries of page tables on both kinds of PCs, and what else the processor says about memory.

use core::arch::asm;

use super::imp::mmu::Entry;
pub use super::imp::mmu::no_execute;
use super::paging::Access;

pub const PRESENT: Entry = 1 << 0;
pub const WRITABLE: Entry = 1 << 1;
pub const USER: Entry = 1 << 2;
/// Points to a table of the next level.
pub const LINK: Entry = PRESENT | WRITABLE | USER;
/// Normally write-through. [`init_memory_types`] turns it into write-combining.
const WRITE_COMBINING: Entry = 1 << 3;
/// Write-through and cache disable.
const UNCACHED: Entry = 1 << 3 | 1 << 4;
/// Ignored by the CPU: the frame is shared, so it must outlive this address space.
pub const SHARED: Entry = 1 << 9;
/// Ignored by the CPU: a page of [`Access::Turning`]. In entries with `PRESENT` only.
pub const TURNS: Entry = 1 << 10;
/// Ignored by the CPU: the program may write to the page, but its frame can belong to other spaces
/// as well since a `fork`, so `Space::make_writable` comes first. In entries with `PRESENT` only.
/// Frames of entries with [`WRITABLE`] belong to one space (or are [`SHARED`]).
pub const LATER: Entry = 1 << 11;

/// Set by the CPU when a page is used.
pub const ACCESSED: Entry = 1 << 5;
/// What every new entry has besides that.
pub const NEW: Entry = 0;

pub fn of(access: Access) -> Entry {
    match access {
        Access::ReadOnly => no_execute(),
        Access::ReadWrite => WRITABLE | no_execute(),
        Access::Execute => 0,
        Access::Turning => WRITABLE | TURNS | no_execute(),
        Access::Device => WRITABLE | UNCACHED | no_execute(),
        Access::Screen => WRITABLE | WRITE_COMBINING | no_execute(),
    }
}

/// Sets or clears hardware write permission in a present entry.
pub fn set_writable(entry: Entry, writable: bool) -> Entry {
    if writable {
        entry | WRITABLE
    } else {
        entry & !WRITABLE
    }
}

/// CPUs look at new entries by themselves.
pub fn entries_added() {}

/// Prepares the calling CPU for [`Access::Screen`]. CPUs without this feature only draw slower.
pub fn init_memory_types() {
    #[cfg(target_arch = "x86")]
    use core::arch::x86::__cpuid;
    #[cfg(target_arch = "x86_64")]
    use core::arch::x86_64::__cpuid;

    const HAS_PAT: u32 = 1 << 16;
    const PAT: u32 = 0x277;
    if __cpuid(1).edx & HAS_PAT != 0 {
        // SAFETY: the CPU has this register. Only the type of entry 1 changes, from write-through
        // to write-combining, and no page uses it yet.
        unsafe {
            asm!("wrmsr", in("ecx") PAT, in("eax") 0x0007_0106, in("edx") 0x0007_0406,
                 options(nostack, preserves_flags));
        }
    }
}

/// End of the physical addresses that the processor and the page tables know.
pub fn physical_end() -> u64 {
    #[cfg(target_arch = "x86")]
    {
        1 << 32
    }
    #[cfg(target_arch = "x86_64")]
    {
        use core::arch::x86_64::__cpuid;
        const SIZES: u32 = 0x8000_0008;
        let bits = match __cpuid(0x8000_0000).eax >= SIZES {
            true => __cpuid(SIZES).eax & 0xFF,
            false => 36,
        };
        1 << bits.clamp(32, 52)
    }
}
