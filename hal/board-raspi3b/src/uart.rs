//! The PL011 serial port on pins 14 and 15 of the header (UART0).

use hal_core::SerialConsole;

use crate::card::{FUNCTION_30_TO_39, set_pins};
use crate::mmio::Registers;
use crate::{GPIO, UART0, timer};

const DATA: usize = 0x00;
const FLAGS: usize = 0x18;
const RATE: usize = 0x24;
const RATE_FRACTION: usize = 0x28;
const LINE: usize = 0x2C;
const CONTROL: usize = 0x30;
const INTERRUPT_MASK: usize = 0x38;
const INTERRUPT_CLEAR: usize = 0x44;

const BUSY: u32 = 1 << 3;
const NOTHING_RECEIVED: u32 = 1 << 4;
const FULL: u32 = 1 << 5;

const FIFO: u32 = 1 << 4;
const EIGHT_BITS: u32 = 3 << 5;
/// The port itself, sending and receiving.
const ON: u32 = 1 | 1 << 8 | 1 << 9;

pub struct Pl011(Registers);

impl Pl011 {
    pub const fn new() -> Self {
        // SAFETY: the registers of UART0.
        Self(unsafe { Registers::new(UART0) })
    }

    /// 115200 baud, 8 bits, no parity. The firmware gives the port a clock of 48 MHz.
    pub fn init(&mut self) {
        while self.0.read(CONTROL) & 1 != 0 && self.0.read(FLAGS) & BUSY != 0 {
            core::hint::spin_loop();
        }
        self.0.write(CONTROL, 0);
        use_pins();
        self.0.write(INTERRUPT_MASK, 0);
        self.0.write(INTERRUPT_CLEAR, 0x7FF);
        // 48 MHz / (16 * 115200) = 26 + 3/64.
        self.0.write(RATE, 26);
        self.0.write(RATE_FRACTION, 3);
        self.0.write(LINE, FIFO | EIGHT_BITS);
        self.0.write(CONTROL, ON);
    }
}

impl Default for Pl011 {
    fn default() -> Self {
        Self::new()
    }
}

impl SerialConsole for Pl011 {
    fn write_byte(&mut self, byte: u8) {
        while self.0.read(FLAGS) & FULL != 0 {
            core::hint::spin_loop();
        }
        self.0.write(DATA, byte.into());
    }

    fn read_byte(&mut self) -> Option<u8> {
        (self.0.read(FLAGS) & NOTHING_RECEIVED == 0).then(|| self.0.read(DATA) as u8)
    }
}

/// Connects pins 14 and 15 to the port, without pull resistors, and the chip for Bluetooth (32 and 33),
/// which usually has it, to nothing.
fn use_pins() {
    const FUNCTION_10_TO_19: usize = 0x04;
    const PULL: usize = 0x94;
    const PULL_CLOCK: usize = 0x98;
    /// Alternate function 0.
    const UART: u32 = 0b100;
    const PINS: u32 = 1 << 14 | 1 << 15;

    set_pins(FUNCTION_30_TO_39, 2, 2, 0);
    // SAFETY: the registers of the pins.
    let gpio = unsafe { Registers::new(GPIO) };
    let others = gpio.read(FUNCTION_10_TO_19) & !(0b111 << 12 | 0b111 << 15);
    gpio.write(FUNCTION_10_TO_19, others | UART << 12 | UART << 15);
    // The pins take the setting while their clock is on; both need 150 cycles.
    gpio.write(PULL, 0);
    timer::delay(2);
    gpio.write(PULL_CLOCK, PINS);
    timer::delay(2);
    gpio.write(PULL_CLOCK, 0);
}
