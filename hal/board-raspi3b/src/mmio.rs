//! Access to registers of devices.

use core::sync::atomic::{AtomicUsize, Ordering};

static WINDOW: AtomicUsize = AtomicUsize::new(0);

/// Tells where physical memory is mapped.
pub fn set_window(offset: usize) {
    WINDOW.store(offset, Ordering::Relaxed);
}

/// Where the kernel sees physical address `phys`.
pub fn address(phys: usize) -> usize {
    WINDOW.load(Ordering::Relaxed) + phys
}

/// Registers of 32 bits of one device.
#[derive(Clone, Copy)]
pub struct Registers(usize);

impl Registers {
    /// # Safety
    ///
    /// `phys` must be the start of the registers of a device, which are all that the offsets of
    /// [`Self::read`] and [`Self::write`] reach.
    pub const unsafe fn new(phys: usize) -> Self {
        Self(phys)
    }

    pub fn read(self, offset: usize) -> u32 {
        // SAFETY: `new` asks for a device, and all of them are mapped uncached in the window.
        unsafe { (address(self.0 + offset) as *const u32).read_volatile() }
    }

    pub fn write(self, offset: usize, value: u32) {
        // SAFETY: as in `read`.
        unsafe { (address(self.0 + offset) as *mut u32).write_volatile(value) }
    }
}
