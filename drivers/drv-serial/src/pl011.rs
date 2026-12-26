//! The PL011 of ARM boards, whose registers the kernel maps. It has also set the speed.

use libdelta::delta_abi::UartMmioInfo;

const DATA: usize = 0x00;
const FLAGS: usize = 0x18;
const INTERRUPT_MASK: usize = 0x38;
const INTERRUPT_CLEAR: usize = 0x44;

const NOTHING_RECEIVED: u32 = 1 << 4;
const FULL: u32 = 1 << 5;

/// Characters have come, or a few and then no more for a moment.
const ON_INPUT: u32 = 1 << 4 | 1 << 6;

/// 16 characters take 1.4 ms at 115200 baud. Gives up if the port never becomes ready.
const OUTPUT_SPINS: usize = 1_000_000;

pub struct Uart {
    base: usize,
}

impl Uart {
    pub fn new(info: &UartMmioInfo) -> Self {
        Self {
            base: info.virt_base,
        }
    }

    fn read(&self, register: usize) -> u32 {
        // SAFETY: the kernel mapped a page of registers there, which this driver keeps.
        unsafe { ((self.base + register) as *const u32).read_volatile() }
    }

    fn write(&self, register: usize, value: u32) {
        // SAFETY: as in `read`.
        unsafe { ((self.base + register) as *mut u32).write_volatile(value) }
    }

    /// It is a part of the processor.
    pub fn present(&self) -> bool {
        true
    }

    pub fn interrupt_on_input(&self) {
        self.write(INTERRUPT_MASK, ON_INPUT);
    }

    pub fn input(&self) -> Option<u8> {
        if self.read(FLAGS) & NOTHING_RECEIVED != 0 {
            // For the moment without characters, which reading them does not end on all boards.
            self.write(INTERRUPT_CLEAR, ON_INPUT);
            return (self.read(FLAGS) & NOTHING_RECEIVED == 0).then(|| self.read(DATA) as u8);
        }
        Some(self.read(DATA) as u8)
    }

    pub fn output(&self, byte: u8) {
        for _ in 0..OUTPUT_SPINS {
            if self.read(FLAGS) & FULL == 0 {
                break;
            }
        }
        self.write(DATA, byte.into());
    }
}
