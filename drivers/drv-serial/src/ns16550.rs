//! The 16550 of PCs, at I/O ports.

use core::arch::asm;

use libdelta::delta_abi::UartMmioInfo;

const DATA: u16 = 0;
const INTERRUPT_ENABLE: u16 = 1;
const LINE_STATUS: u16 = 5;

const INTERRUPT_ON_INPUT: u8 = 1 << 0;
const INPUT_READY: u8 = 1 << 0;
const OUTPUT_EMPTY: u8 = 1 << 5;
/// Reading a port without a device gives all ones.
const NO_DEVICE: u8 = 0xFF;

/// A byte takes 87 us at 115200 baud. Gives up on ports that never become ready.
const OUTPUT_SPINS: usize = 100_000;

pub struct Uart {
    base: u16,
}

impl Uart {
    pub fn new(info: &UartMmioInfo) -> Self {
        Self {
            base: info.virt_base as u16,
        }
    }

    pub fn interrupt_on_input(&self) {
        self.write(INTERRUPT_ENABLE, INTERRUPT_ON_INPUT);
    }

    fn read(&self, register: u16) -> u8 {
        let value;
        // SAFETY: the kernel granted these ports; reading them cannot affect memory.
        unsafe {
            asm!("in al, dx", in("dx") self.base + register, out("al") value, options(nostack))
        };
        value
    }

    fn write(&self, register: u16, value: u8) {
        // SAFETY: as in `read`.
        unsafe {
            asm!("out dx, al", in("dx") self.base + register, in("al") value, options(nostack))
        };
    }

    pub fn present(&self) -> bool {
        self.read(LINE_STATUS) != NO_DEVICE
    }

    pub fn input(&self) -> Option<u8> {
        let status = self.read(LINE_STATUS);
        (status != NO_DEVICE && status & INPUT_READY != 0).then(|| self.read(DATA))
    }

    pub fn output(&self, byte: u8) {
        if self.read(LINE_STATUS) == NO_DEVICE {
            return;
        }
        for _ in 0..OUTPUT_SPINS {
            let status = self.read(LINE_STATUS);
            if status == NO_DEVICE {
                return;
            }
            if status & OUTPUT_EMPTY != 0 {
                break;
            }
        }
        self.write(DATA, byte);
    }
}
