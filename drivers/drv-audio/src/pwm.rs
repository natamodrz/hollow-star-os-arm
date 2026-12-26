//! The headphone jack of ARM boards with a BCM2837. It has no sound chip: two pins are switched on and off
//! very fast (PWM), and how long they are on in each period is the sample. A DMA channel copies the
//! numbers from memory, whenever the pins need new ones.

use core::ptr::{read_volatile, write_volatile};

use libdelta::delta_abi::{AUDIO_DMA, AUDIO_PWM, DmaPageInfo, errno};
use libdelta::{Result, println, sleep, sound_controller};

use crate::{AHEAD, FRAME, PAGE, Pages, RATE, RING, wait};

pub const PAGES: usize = 16;
/// Numbers for one moment: one for each side.
pub const WORDS: usize = 2;

// Registers of the pins.
const CONTROL: usize = 0x00;
const STATE: usize = 0x04;
const REQUESTS: usize = 0x08;
const PERIOD_RIGHT: usize = 0x10;
const PERIOD_LEFT: usize = 0x20;
/// Numbers for both pins in turn. The DMA channel sees it at an address of its own.
const QUEUE: usize = 0x18;
const QUEUE_FOR_DMA: u32 = 0x7E20_C018;

// Registers of the DMA channel, which has a part of a page that all channels share.
const CHANNEL: usize = 5;
const CHANNEL_BYTES: usize = 0x100;
const STATUS: usize = 0x00;
const LIST: usize = 0x04;
const LEFT: usize = 0x14;
const ENABLED_CHANNELS: usize = 0xFF0;
/// Numbers in an entry of its list.
const ENTRY: usize = 8;

#[derive(Clone, Copy)]
struct Registers(usize);

impl Registers {
    fn read(self, offset: usize) -> u32 {
        // SAFETY: the kernel mapped the page of the device, and all offsets are inside.
        unsafe { read_volatile((self.0 + offset) as *const u32) }
    }

    fn write(self, offset: usize, value: u32) {
        // SAFETY: as above. The device only gets addresses of its pages.
        unsafe { write_volatile((self.0 + offset) as *mut u32, value) };
    }
}

pub struct Output {
    channel: Registers,
    /// Where the channel sees its list.
    list: u32,
    /// Steps of the clock in a period.
    period: u32,
    /// What was lost because steps are whole, for both sides. It is added to the next sample, so that
    /// it can only be heard as a very quiet and high noise.
    rest: [u32; WORDS],
}

/// How long a pin is on for `sample`.
fn steps(sample: i16, period: u32, rest: &mut u32) -> u32 {
    let above_zero = (i32::from(sample) + 0x8000) as u32;
    let exact = above_zero * period + *rest;
    *rest = exact & 0xFFFF;
    exact >> 16
}

impl Output {
    pub fn position(&mut self) -> usize {
        // The entry may change between reading both registers.
        let mut entry = self.channel.read(LIST);
        let mut left = self.channel.read(LEFT);
        for _ in 0..16 {
            if entry == self.channel.read(LIST) {
                break;
            }
            entry = self.channel.read(LIST);
            left = self.channel.read(LEFT);
        }
        let entry = entry.wrapping_sub(self.list) as usize / (ENTRY * 4) % PAGES;
        (entry * PAGE + PAGE - (left as usize).min(PAGE)) % RING
    }

    pub fn frame(&mut self, left: i16, right: i16) -> [u32; WORDS] {
        let [rest_right, rest_left] = &mut self.rest;
        [
            steps(right, self.period, rest_right),
            steps(left, self.period, rest_left),
        ]
    }

    pub fn description(&self) -> (u32, u16) {
        (0, 1)
    }

    pub fn ask(&mut self, _command: u32) -> Result<u32> {
        Err(errno::ENODEV)
    }

    /// The board cannot tell.
    pub fn check_jack(&mut self) -> bool {
        false
    }
}

pub fn open(pages: &Pages, control: DmaPageInfo) -> Result<Output> {
    let (pins, dma) = (sound_controller(0)?, sound_controller(1)?);
    if (pins.kind, dma.kind) != (AUDIO_PWM, AUDIO_DMA) {
        return Err(errno::ENODEV);
    }
    let period = pins.irq_num / RATE;
    // Where the channel sees memory.
    let offset = dma.irq_num;
    let pins = Registers(pins.virt_base);
    let channel = Registers(dma.virt_base + CHANNEL * CHANNEL_BYTES);
    let dma = Registers(dma.virt_base);

    const EMPTY_QUEUE: u32 = 1 << 6;
    const IS_EMPTY: u32 = 1 << 1;
    let empty = || {
        pins.write(CONTROL, EMPTY_QUEUE);
        sleep(1);
        pins.read(STATE) & IS_EMPTY != 0
    };
    let was_empty = empty();
    pins.write(QUEUE, period / 2);
    sleep(1);
    // Emulators have no such queue, and would copy the ring again and again without a break.
    if !was_empty || pins.read(STATE) & IS_EMPTY != 0 || !empty() {
        return Err(errno::ENODEV);
    }
    pins.write(PERIOD_RIGHT, period);
    pins.write(PERIOD_LEFT, period);

    // The pins rise slowly to the middle, because a step could be heard.
    for frame in 0..RING / FRAME {
        const RISE: usize = AHEAD / FRAME;
        let level = period as usize / 2 * frame.min(RISE) / RISE;
        let place = pages[frame * FRAME / PAGE].user_va + frame * FRAME % PAGE;
        for word in 0..WORDS {
            // SAFETY: inside the page, which nobody else uses yet.
            unsafe { write_volatile((place as *mut u32).add(word), level as u32) };
        }
    }
    let list = control.phys_addr as u32 | offset;
    for (index, page) in pages.iter().enumerate() {
        const WAIT_FOR_ANSWER: u32 = 1 << 3;
        const WHEN_ASKED: u32 = 1 << 6;
        const NEXT_ADDRESS: u32 = 1 << 8;
        const BY_PINS: u32 = 5 << 16;
        let next = (index + 1) % PAGES * ENTRY * 4;
        let entry = [
            WAIT_FOR_ANSWER | WHEN_ASKED | NEXT_ADDRESS | BY_PINS,
            page.phys_addr as u32 | offset,
            QUEUE_FOR_DMA,
            PAGE as u32,
            0,
            list + next as u32,
            0,
            0,
        ];
        let place = (control.user_va + index * ENTRY * 4) as *mut [u32; ENTRY];
        // SAFETY: inside the control page.
        unsafe { write_volatile(place, entry) };
    }

    /// Both pins, from the queue.
    const RUN: u32 = 1 << 0 | 1 << 5 | 1 << 8 | 1 << 13;
    /// Bits that are cleared when they are written.
    const ERRORS: u32 = 0x1FC;
    /// Asks the channel when there are fewer than 7 numbers in the queue.
    const ASK: u32 = 1 << 31 | 7 << 8 | 7;
    pins.write(STATE, ERRORS);
    pins.write(CONTROL, RUN);
    pins.write(REQUESTS, ASK);

    const ACTIVE: u32 = 1 << 0;
    const FIRST: u32 = 8 << 16 | 15 << 20;
    const WAIT_FOR_WRITES: u32 = 1 << 28;
    const RESET: u32 = 1 << 31;
    dma.write(ENABLED_CHANNELS, dma.read(ENABLED_CHANNELS) | 1 << CHANNEL);
    sleep(1);
    channel.write(STATUS, RESET);
    wait(100, || channel.read(STATUS) & RESET == 0)?;
    channel.write(LIST, list);
    channel.write(STATUS, ACTIVE | FIRST | WAIT_FOR_WRITES);
    println!("[sound]  Headphone jack is ready");
    Ok(Output {
        channel,
        list,
        period,
        rest: [0; WORDS],
    })
}
