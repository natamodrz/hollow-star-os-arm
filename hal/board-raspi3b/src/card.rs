//! The slot for the memory card.
//!
//! The chip has two controllers for cards. The one that follows the standard (EMMC) also reaches the
//! chip for Wi-Fi, and the firmware gives the slot to the other one. This takes the first one.

use crate::mmio::Registers;
use crate::{GPIO, mailbox};

/// The clock that is divided for the card, if the firmware does not say it. It is not higher, so the
/// card never gets a clock that is too fast.
const HIGHEST_HZ: u32 = 250_000_000;

/// Connects the slot (pins 48 to 53) to the controller, and the chip for Wi-Fi (34 to 39) to nothing.
/// The firmware has read the system from the card, so the pull resistors are right already.
pub fn use_pins() {
    const FUNCTION_30_TO_39: usize = 0x0C;
    const FUNCTION_40_TO_49: usize = 0x10;
    const FUNCTION_50_TO_59: usize = 0x14;
    /// Alternate function 3 of six pins, three bits for each. `0` is input.
    const CONTROLLER: u32 = 0o777_777;

    // SAFETY: the registers of the pins.
    let gpio = unsafe { Registers::new(GPIO) };
    let set = |register, first: u32, pins: u32, function: u32| {
        let mask = ((1 << (pins * 3)) - 1) << (first * 3);
        let others = gpio.read(register) & !mask;
        gpio.write(register, others | function << (first * 3) & mask);
    };
    set(FUNCTION_30_TO_39, 4, 6, 0);
    set(FUNCTION_40_TO_49, 8, 2, CONTROLLER);
    set(FUNCTION_50_TO_59, 0, 4, CONTROLLER);
}

/// The clock of the controller in kHz.
pub fn clock_khz() -> u32 {
    mailbox::card_clock().unwrap_or(HIGHEST_HZ).div_ceil(1000)
}
