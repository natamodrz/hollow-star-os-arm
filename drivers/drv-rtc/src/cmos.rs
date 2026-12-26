//! The clock of PCs, which a battery keeps going.

use core::arch::asm;

use libdelta::delta_abi::ClockPacket;

const INDEX: u16 = 0x70;
const DATA: u16 = 0x71;

const STATUS_A: u8 = 0x0A;
const UPDATING: u8 = 1 << 7;
const STATUS_B: u8 = 0x0B;
const HOURS_24: u8 = 1 << 1;
const BINARY: u8 = 1 << 2;
const SET_CLOCK: u8 = 1 << 7;
const AFTERNOON: u8 = 1 << 7;

/// Second, minute, hour, day, month and year.
const REGISTERS: [u8; 6] = [0x00, 0x02, 0x04, 0x07, 0x08, 0x09];

pub struct Clock;

impl Clock {
    pub const fn new() -> Self {
        Self
    }

    /// `None` without a working clock.
    pub fn time(&self) -> Option<ClockPacket> {
        // Two equal results cannot come from the middle of an update.
        let mut last = registers();
        for _ in 0..10 {
            let now = registers();
            if now == last {
                return decode(now, read(STATUS_B));
            }
            last = now;
        }
        None
    }

    pub fn set(&mut self, time: &ClockPacket) {
        for _ in 0..10_000 {
            if read(STATUS_A) & UPDATING == 0 {
                break;
            }
        }
        let format = read(STATUS_B);
        write(STATUS_B, format | SET_CLOCK);
        let encode = |value: u8| {
            if format & BINARY != 0 {
                value
            } else {
                ((value / 10) << 4) | (value % 10)
            }
        };
        let hour = if format & HOURS_24 != 0 {
            encode(time.hour)
        } else {
            let h12 = match time.hour % 12 {
                0 => 12,
                h => h,
            };
            encode(h12) | if time.hour >= 12 { AFTERNOON } else { 0 }
        };
        let values = [
            encode(time.second),
            encode(time.minute),
            hour,
            encode(time.day),
            encode(time.month),
            encode((time.year - 2000) as u8),
        ];
        for (register, value) in REGISTERS.into_iter().zip(values) {
            write(register, value);
        }
        write(STATUS_B, format & !SET_CLOCK);
    }
}

fn registers() -> [u8; 6] {
    for _ in 0..10_000 {
        if read(STATUS_A) & UPDATING == 0 {
            break;
        }
    }
    REGISTERS.map(read)
}

fn decode(values: [u8; 6], format: u8) -> Option<ClockPacket> {
    let number = |value: u8| {
        if format & BINARY != 0 {
            value
        } else {
            (value >> 4) * 10 + (value & 0xF)
        }
    };
    let [second, minute, hour, day, month, year] = values;
    let mut hour_24 = number(hour & !AFTERNOON);
    if format & HOURS_24 == 0 {
        hour_24 = hour_24 % 12 + if hour & AFTERNOON != 0 { 12 } else { 0 };
    }
    let time = ClockPacket {
        year: 2000 + u16::from(number(year)),
        month: number(month),
        day: number(day),
        hour: hour_24,
        minute: number(minute),
        second: number(second),
        _pad: 0,
    };
    let valid = (1..=12).contains(&time.month)
        && (1..=31).contains(&time.day)
        && time.hour < 24
        && time.minute < 60
        && time.second < 60;
    valid.then_some(time)
}

fn read(register: u8) -> u8 {
    let value;
    // SAFETY: the kernel granted these ports, and no other program uses them. They cannot affect
    // memory.
    unsafe {
        asm!("out dx, al", in("dx") INDEX, in("al") register, options(nostack));
        asm!("in al, dx", in("dx") DATA, out("al") value, options(nostack));
    }
    value
}

fn write(register: u8, value: u8) {
    // SAFETY: the kernel granted these ports, and no other program uses them. They cannot affect
    // memory.
    unsafe {
        asm!("out dx, al", in("dx") INDEX, in("al") register, options(nostack));
        asm!("out dx, al", in("dx") DATA, in("al") value, options(nostack));
    }
}
