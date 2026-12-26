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
    /// Alternate function 3 of six pins, three bits for each. `0` is input.
    const CONTROLLER: u32 = 0o777_777;

    set_pins(FUNCTION_30_TO_39, 4, 6, 0);
    set_pins(FUNCTION_40_TO_49, 8, 2, CONTROLLER);
    set_pins(FUNCTION_50_TO_59, 0, 4, CONTROLLER);
}

/// Registers with the functions of ten pins each.
pub const FUNCTION_30_TO_39: usize = 0x0C;
pub const FUNCTION_40_TO_49: usize = 0x10;
const FUNCTION_50_TO_59: usize = 0x14;

/// Changes the functions of `pins` pins in `register`, from number `first` on.
pub fn set_pins(register: usize, first: u32, pins: u32, functions: u32) {
    // SAFETY: the registers of the pins.
    let gpio = unsafe { Registers::new(GPIO) };
    let mask = ((1 << (pins * 3)) - 1) << (first * 3);
    let others = gpio.read(register) & !mask;
    gpio.write(register, others | functions << (first * 3) & mask);
}

/// The clock of the controller in kHz.
pub fn clock_khz() -> u32 {
    mailbox::card_clock().unwrap_or(HIGHEST_HZ).div_ceil(1000)
}
