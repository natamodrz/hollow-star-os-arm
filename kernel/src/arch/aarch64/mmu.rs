//! ARM64 page tables of 4 levels: physical memory in the middle of the address space and the image
//! of the kernel in its last 2 GiB, both in `TTBR1`. `TTBR0` has the space of the running program.

use core::arch::asm;

use hal_core::{MemoryKind, MemoryRegion, PAGE_SIZE, PhysAddr};

use crate::arch::MmuConfig;
use crate::arch::paging::Space;
use crate::mem::{KernelLayout, phys_to_virt, pmm};

pub type Entry = u64;
pub const LEVELS: usize = 4;
pub const INDEX_BITS: usize = 9;
pub const ADDR_MASK: Entry = 0x0000_FFFF_FFFF_F000;

/// What the entries of programs consist of, see `arch::paging`.
pub mod entry {
    use super::Entry;
    use crate::arch::paging::Access;

    /// An entry that points to a page, or to a table of the next level.
    pub const PRESENT: Entry = 0b11;
    /// Points to a table.
    pub const LINK: Entry = PRESENT;
    /// For programs, only in this space (`nG`), and never executed by the kernel.
    pub const USER: Entry = 1 << 6 | 1 << 11 | KERNEL_NO_EXECUTE;
    /// Set in every new entry. The swap file takes it away to see whether the page is used: the
    /// next access is a fault, which sets it again.
    pub const ACCESSED: Entry = 1 << 10;
    pub const NEW: Entry = ACCESSED;
    /// Ignored by the CPU, which has a bit for the opposite.
    pub const WRITABLE: Entry = 1 << 55;
    /// Ignored by the CPU: the frame is shared, so it must outlive this address space.
    pub const SHARED: Entry = 1 << 56;
    /// Ignored by the CPU: a page of [`Access::Turning`]. In entries with `PRESENT` only.
    pub const TURNS: Entry = 1 << 57;
    /// Ignored by the CPU: the program may write to the page, but its frame can belong to other
    /// spaces as well since a `fork`, so `Space::make_writable` comes first. In entries with
    /// `PRESENT` only.
    pub const LATER: Entry = 1 << 58;

    /// Types of memory, see `MAIR` in `boot`.
    const DEVICE: Entry = 1 << 2;
    const NOT_CACHED: Entry = 2 << 2;
    const READ_ONLY: Entry = 1 << 7;
    /// All cores see the same.
    const COMMON: Entry = 3 << 8;
    const KERNEL_NO_EXECUTE: Entry = 1 << 53;
    const NO_EXECUTE: Entry = 1 << 54;

    /// Memory of the kernel, which programs do not see.
    pub const KERNEL_CODE: Entry = ACCESSED | COMMON | READ_ONLY | NO_EXECUTE;
    pub const KERNEL_CONSTANTS: Entry = KERNEL_CODE | KERNEL_NO_EXECUTE;
    pub const KERNEL_DATA: Entry = KERNEL_CONSTANTS & !READ_ONLY;
    pub const KERNEL_DEVICE: Entry = ACCESSED | DEVICE | NO_EXECUTE | KERNEL_NO_EXECUTE;

    /// Set in entries of pages without code.
    pub fn no_execute() -> Entry {
        NO_EXECUTE
    }

    pub fn of(access: Access) -> Entry {
        match access {
            Access::ReadOnly => COMMON | READ_ONLY | NO_EXECUTE,
            Access::ReadWrite => COMMON | WRITABLE | NO_EXECUTE,
            Access::Execute => COMMON | READ_ONLY,
            Access::Turning => COMMON | WRITABLE | TURNS | NO_EXECUTE,
            Access::Device => DEVICE | WRITABLE | NO_EXECUTE,
            Access::Screen => COMMON | NOT_CACHED | WRITABLE | NO_EXECUTE,
        }
    }

    /// Sets or clears hardware write permission in a present entry (`READ_ONLY` is inverted from
    /// [`WRITABLE`] on ARM64).
    pub fn set_writable(entry: Entry, writable: bool) -> Entry {
        if writable {
            (entry | WRITABLE) & !READ_ONLY
        } else {
            (entry & !WRITABLE) | READ_ONLY
        }
    }
}

const PAGE_2M: u64 = 2 * 1024 * 1024;
const PAGE_1G: u64 = 1024 * 1024 * 1024;
/// Bit that a block of 2 MiB does not have, unlike a page.
const NOT_A_BLOCK: Entry = 0b10;

unsafe extern "C" {
    /// Runs at its physical address, see `boot`.
    fn replace_kernel_tables(root: usize);
}

/// Kernel address of device registers at `phys`. The physmap covers at least the low 4 GiB and maps
/// everything without RAM as registers.
pub fn map_device_page(phys: u64) -> Option<usize> {
    (phys < crate::mem::direct_map_bytes()).then(|| phys_to_virt(phys as usize))
}

pub fn init(regions: &[MemoryRegion], layout: &KernelLayout) -> Option<MmuConfig> {
    use entry::{KERNEL_CODE, KERNEL_CONSTANTS, KERNEL_DATA, KERNEL_DEVICE, LINK, PRESENT};

    let new_table = || {
        let frame = pmm::alloc_zeroed_frame()?;
        // SAFETY: a fresh zeroed frame, mapped by the boot page tables.
        Some((frame, unsafe {
            &mut *(phys_to_virt(frame.as_usize()) as *mut [Entry; 512])
        }))
    };
    let link = |frame: PhysAddr| frame.as_u64() | LINK;
    let ram = || regions.iter().filter(|r| r.kind == MemoryKind::UsableRam);
    let top = ram().map(MemoryRegion::end).max().unwrap_or(0);
    let gigabytes = top
        .min(pmm::MAX_PHYS_BYTES)
        .max(crate::mem::direct_map_bytes())
        .div_ceil(PAGE_1G) as usize;

    let (root, level0) = new_table()?;
    let (memory_phys, memory) = new_table()?;
    level0[256] = link(memory_phys);
    for (gb, level1_entry) in memory.iter_mut().take(gigabytes).enumerate() {
        let (blocks_phys, blocks) = new_table()?;
        *level1_entry = link(blocks_phys);
        for (i, block) in blocks.iter_mut().enumerate() {
            let start = (gb * 512 + i) as u64 * PAGE_2M;
            let has_ram = ram().any(|r| r.base.as_u64() < start + PAGE_2M && r.end() > start);
            let kind = if has_ram { KERNEL_DATA } else { KERNEL_DEVICE };
            *block = start | kind | PRESENT & !NOT_A_BLOCK;
        }
    }

    let (image_phys, image) = new_table()?;
    let (tables_phys, tables) = new_table()?;
    level0[511] = link(image_phys);
    image[510] = link(tables_phys);
    let mut pages_mapped_4k = 0;
    for phys in (layout.kernel_start..layout.kernel_end).step_by(PAGE_SIZE) {
        let table = &mut tables[phys >> 21];
        if *table == 0 {
            *table = link(new_table()?.0);
        }
        let kind = if (layout.text_start..layout.text_end).contains(&phys) {
            KERNEL_CODE
        } else if (layout.rodata_start..layout.rodata_end).contains(&phys) {
            KERNEL_CONSTANTS
        } else {
            KERNEL_DATA
        };
        let pages = phys_to_virt((*table & ADDR_MASK) as usize) as *mut Entry;
        // SAFETY: `pages` was allocated above and the index is below 512.
        unsafe { *pages.add((phys >> 12) & 511) = phys as u64 | kind | PRESENT };
        pages_mapped_4k += 1;
    }

    // Kernel threads have no lower half.
    Space::set_kernel(new_table()?.0);
    // SAFETY: the new tables map the running code and stack where the boot tables did. The boot
    // tables still map the function where it lies. This is the only running CPU, without interrupts.
    unsafe {
        asm!("dsb sy", options(nostack, preserves_flags));
        replace_kernel_tables(root.as_usize());
        Space::kernel().activate();
    }
    crate::mem::set_direct_map_bytes(gigabytes as u64 * PAGE_1G);

    Some(MmuConfig {
        root_phys: root,
        pages_mapped_4k,
        blocks_mapped_2m: gigabytes * 512,
        nx_enabled: true,
    })
}

/// Programs on ARM64 ask the kernel for uptime (vDSO clock page is `x86_64`-only for now).
pub const CLOCK_ADDRESS: Option<usize> = None;

pub fn show_uptime(_ms: u64) {}

/// Lets the CPUs see entries that were just written where there was none.
pub fn entries_added() {
    // SAFETY: barriers.
    unsafe { asm!("dsb ishst", "isb", options(nostack, preserves_flags)) };
}

/// Forgets an old entry, on all CPUs.
pub fn flush_page(va: usize) {
    // SAFETY: dropping a TLB entry has no other effect.
    unsafe {
        asm!(
            "dsb ishst",
            "tlbi vaae1is, {}",
            "dsb ish",
            "isb",
            in(reg) va >> 12 & 0xFFF_FFFF_FFFF,
            options(nostack, preserves_flags)
        );
    }
}

/// # Safety
///
/// `root` must be a table of level 0 without anything of the kernel.
pub unsafe fn load_root(root: usize) {
    // All spaces have number 0, so the entries of the last one must go.
    // SAFETY: guaranteed by the caller. The kernel is in `TTBR1`.
    unsafe {
        asm!(
            "dsb ishst",
            "msr ttbr0_el1, {}",
            "isb",
            "tlbi aside1, xzr",
            "dsb nsh",
            "isb",
            in(reg) root,
            options(nostack, preserves_flags)
        );
    }
}

/// The space that this CPU uses.
pub fn active_space() -> Space {
    let root: u64;
    // SAFETY: reading the register has no effect.
    unsafe {
        asm!("mrs {}, ttbr0_el1", out(reg) root, options(nomem, nostack, preserves_flags));
    }
    Space::from_raw((root & ADDR_MASK) as usize)
}

/// Maps pixels for the panic handler. The physmap covers them already.
pub fn map_screen(phys: u64, bytes: usize, _slot: usize) -> Option<usize> {
    let end = phys.checked_add(bytes as u64)?;
    (end <= crate::mem::direct_map_bytes()).then(|| phys_to_virt(phys as usize))
}

/// `boot` did it.
pub fn init_memory_types() {}

/// End of the physical addresses that the processor and the page tables know.
pub fn physical_end() -> u64 {
    let features: u64;
    // SAFETY: reading the register has no effect.
    unsafe {
        asm!("mrs {}, id_aa64mmfr0_el1", out(reg) features,
             options(nomem, nostack, preserves_flags));
    }
    let bits = match features & 0xF {
        0 => 32,
        1 => 36,
        2 => 40,
        3 => 42,
        4 => 44,
        _ => 48,
    };
    1 << bits
}
