//! The jack for headphones: two pins that are switched on and off very fast (PWM). The sound driver has
//! the registers for that. The pins and the clock are set here, because they are among others.

use crate::card::{FUNCTION_40_TO_49, set_pins};
use crate::mmio::Registers;
use crate::{CLOCKS, timer};

/// Of the source and of what the pins get.
const SOURCE_HZ: u32 = 500_000_000;
const DIVISOR: u32 = 2;
pub const CLOCK_HZ: u32 = SOURCE_HZ / DIVISOR;

/// Longest wait in microseconds.
const PATIENCE: u64 = 10_000;

/// Connects pins 40 (right) and 41 (left), and starts their clock.
pub fn start() {
    const CONTROL: usize = 0xA0;
    const DIVIDER: usize = 0xA4;
    /// The registers ignore writes without it.
    const PASSWORD: u32 = 0x5A << 24;
    const PLL_D: u32 = 6;
    const ENABLED: u32 = 1 << 4;
    const BUSY: u32 = 1 << 7;
    /// Alternate function 0 of both.
    const PWM: u32 = 0o44;

    set_pins(FUNCTION_40_TO_49, 0, 2, PWM);
    // SAFETY: the registers of the clocks. Only the kernel uses them.
    let clocks = unsafe { Registers::new(CLOCKS) };
    let wait_for = |busy: u32| {
        let start = timer::now();
        while clocks.read(CONTROL) & BUSY != busy && timer::now() - start < PATIENCE {
            core::hint::spin_loop();
        }
    };
    // It can only be changed while it stands.
    clocks.write(CONTROL, PASSWORD | PLL_D);
    wait_for(0);
    clocks.write(DIVIDER, PASSWORD | DIVISOR << 12);
    clocks.write(CONTROL, PASSWORD | PLL_D | ENABLED);
    wait_for(BUSY);
}
