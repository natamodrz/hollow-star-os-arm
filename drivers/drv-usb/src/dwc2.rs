//! The DWC2 of ARM boards (Synopsys DesignWare), which has one port and serves all speeds. It has no
//! lists of transfers in memory, but channels: registers for one transfer each. Only the channel that waits
//! for frames of a network adapter has interrupts.

use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};

use libdelta::delta_abi::{ControllerInfo, DmaPageInfo, USB_BOARD, errno};
use libdelta::{Result, dma_page, irq_ack, irq_bind, sleep, uptime_ms};

use crate::host::{
    ADDRESSES, DISK_MS, Endpoint, FRAME_ROOM, Host, MAX_PACKET, Place, Port, SLOTS, Speed, Token,
    wait,
};

pub const KIND: u32 = USB_BOARD;
pub const NAME: &str = "DWC2";
pub type Own = Dwc2;

// Registers of the whole controller.
const BUS: usize = 0x008;
const MODE: usize = 0x00C;
const RESET: usize = 0x010;
const STATUS: usize = 0x014;
const INTERRUPTS: usize = 0x018;
const CHANNEL_INTERRUPTS: usize = 0x418;
const RECEIVE_QUEUE: usize = 0x024;
const SEND_QUEUE: usize = 0x028;
const SEND_QUEUE_IN_TIME: usize = 0x100;

// Registers of a host.
const CLOCK: usize = 0x400;
const FRAME_LENGTH: usize = 0x404;
const FRAME: usize = 0x408;
const PORT: usize = 0x440;
const POWER: usize = 0xE00;

// Registers of a channel.
const CHANNELS: usize = 0x500;
const CHANNEL_BYTES: usize = 0x20;
const TARGET: usize = 0x00;
const SPLIT: usize = 0x04;
const EVENTS: usize = 0x08;
const EVENT_MASK: usize = 0x0C;
const SIZE: usize = 0x10;
const MEMORY: usize = 0x14;

const CORE_RESET: u32 = 1 << 0;
const IDLE: u32 = 1 << 31;
/// Empties the queues for receiving and for sending, of which it means all.
const EMPTY_QUEUES: u32 = 1 << 4 | 1 << 5 | 0x10 << 6;
const QUEUES_BUSY: u32 = 1 << 4 | 1 << 5;
const FORCE_HOST: u32 = 1 << 29;
const FORCE_DEVICE: u32 = 1 << 30;
/// The connection to the part with the cables is 16 bits wide, and has half the clock.
const WIDE: u32 = 1 << 3;

const CONNECTED: u32 = 1 << 0;
const CONNECTION_CHANGED: u32 = 1 << 1;
const ENABLED: u32 = 1 << 2;
const PORT_RESET: u32 = 1 << 8;
const PORT_POWER: u32 = 1 << 12;
/// Bits that are cleared when they are written back, which even turns the port off.
const PORT_CHANGES: u32 = CONNECTION_CHANGED | ENABLED | 1 << 3 | 1 << 5;

const STARTED: u32 = 1 << 31;
const STOP: u32 = 1 << 30;

// Events of a channel.
const COMPLETE: u32 = 1 << 0;
const HALTED: u32 = 1 << 1;
const REFUSED: u32 = 1 << 3;
const NOTHING_YET: u32 = 1 << 4;
const ACCEPTED: u32 = 1 << 5;
const TRANSLATOR_BUSY: u32 = 1 << 6;
const MISSED_FRAME: u32 = 1 << 9;
const WRONG_TOGGLE: u32 = 1 << 10;

const TRIES: u8 = 3;
const PAGE: usize = 4096;
/// The channel that waits for frames of a network adapter. Those before it are for commands and reports.
const NETWORK: usize = 7;
/// Questions at once for an adapter that has no frame, and the pause after them.
const PATIENCE: u32 = 50;
const PAUSE_MS: u64 = 2;
/// The boards have this many.
const CHANNEL_COUNT: usize = 8;
/// Reads of a register that take longer than two frames, for a controller that stands still.
const SPINS: usize = 100_000;

/// What a channel does.
#[derive(Clone, Copy)]
struct Job {
    to: Endpoint,
    token: Token,
    toggle: bool,
    bytes: usize,
    /// Physical address of the data.
    memory: usize,
    /// The translator has the question, and is asked for the answer.
    asks_for_answer: bool,
    errors: u8,
}

/// Each slot has a channel of its own.
pub struct Dwc2 {
    registers: usize,
    /// Where the controller sees memory.
    offset: u32,
    irq: u32,
    page: DmaPageInfo,
    /// For disks and frames that are sent.
    data: DmaPageInfo,
    /// For frames that arrive.
    frame: DmaPageInfo,
    /// Gets the interrupts, or 0.
    port: usize,
    /// How often the network adapter had nothing since the last frame, for controllers that ask it only
    /// once and then tell us. Others ask again by themselves.
    refusals: u32,
    /// When it is asked again after [`PATIENCE`].
    pause: Option<u64>,
    jobs: [Option<Job>; SLOTS],
    /// The device counts one report more than we do.
    lost_one: [bool; SLOTS],
    speeds: [Speed; ADDRESSES],
    /// Hub and port that translate for slower devices, or hub 0.
    translators: [Place; ADDRESSES],
}

impl Dwc2 {
    pub fn open(controller: &ControllerInfo) -> Result<Self> {
        /// The lowest bits of the number are the interrupt.
        const IRQ: u32 = 0xFF;
        let host = Self {
            registers: controller.virt_base,
            offset: controller.irq_num & !IRQ,
            irq: controller.irq_num & IRQ,
            page: dma_page()?,
            data: dma_page()?,
            frame: dma_page()?,
            port: 0,
            refusals: 0,
            pause: None,
            jobs: [None; SLOTS],
            lost_one: [false; SLOTS],
            speeds: [Speed::High; ADDRESSES],
            translators: [(0, 0); ADDRESSES],
        };
        host.write(POWER, 0);
        wait(50, || host.read(RESET) & IDLE != 0);
        host.write(RESET, CORE_RESET);
        if !wait(100, || host.read(RESET) & (CORE_RESET | IDLE) == IDLE) {
            return Err(errno::EIO);
        }
        host.write(MODE, host.read(MODE) & !FORCE_DEVICE | FORCE_HOST);
        // The change takes 25 ms.
        sleep(30);
        host.write(INTERRUPTS, 0);
        host.write(STATUS, u32::MAX);
        // The controller reads and writes memory itself, and waits until a write has arrived before
        // it says so.
        const USE_MEMORY: u32 = 1 << 5;
        const WAIT_FOR_WRITES: u32 = 1 << 4;
        const SEND_INTERRUPTS: u32 = 1 << 0;
        host.write(BUS, USE_MEMORY | WAIT_FOR_WRITES | SEND_INTERRUPTS);
        // Sizes and places of the queues, in numbers of 32 bits.
        const RECEIVE: u32 = 512;
        const SEND: u32 = 256;
        host.write(RECEIVE_QUEUE, RECEIVE);
        host.write(SEND_QUEUE, SEND << 16 | RECEIVE);
        host.write(SEND_QUEUE_IN_TIME, SEND << 16 | (RECEIVE + SEND));
        host.write(RESET, EMPTY_QUEUES);
        wait(50, || host.read(RESET) & QUEUES_BUSY == 0);
        for slot in 0..CHANNEL_COUNT {
            host.halt(slot);
        }
        // All speeds, with the clock that the cable gives.
        const CLOCK_AND_SPEED: u32 = 0b111;
        host.write(CLOCK, host.read(CLOCK) & !CLOCK_AND_SPEED);
        host.set_port(PORT_POWER, 0);
        Ok(host)
    }

    fn read(&self, offset: usize) -> u32 {
        // SAFETY: the kernel mapped all registers of the controller.
        unsafe { read_volatile((self.registers + offset) as *const u32) }
    }

    fn write(&self, offset: usize, value: u32) {
        // SAFETY: as above. The controller only gets addresses of its pages.
        unsafe { write_volatile((self.registers + offset) as *mut u32, value) };
    }

    fn set_port(&self, set: u32, clear: u32) {
        let keep = self.read(PORT) & !PORT_CHANGES & !clear;
        self.write(PORT, keep | set);
    }

    /// Stops a channel at once, whatever it does.
    fn halt(&self, slot: usize) {
        let target = channel(slot) + TARGET;
        if self.read(target) & STARTED != 0 {
            self.write(target, self.read(target) | STARTED | STOP);
            let _ = (0..SPINS).any(|_| self.read(target) & STARTED == 0);
        }
        self.write(channel(slot) + EVENTS, u32::MAX);
    }

    /// Hub and port that translate for a device, if one does.
    fn translator(&self, to: &Endpoint) -> Option<Place> {
        let place = self.translators[usize::from(to.address)];
        (to.speed != Speed::High && place.0 != 0).then_some(place)
    }

    /// Whether the endpoint has a fixed time in which it is asked.
    fn is_timed(slot: usize) -> bool {
        slot != 0 && slot != NETWORK
    }

    /// Gives the job of a slot to its channel.
    fn run(&self, slot: usize) {
        const FROM_DEVICE: u32 = 1 << 15;
        const LOW_SPEED: u32 = 1 << 17;
        const ONE_PER_FRAME: u32 = 1 << 20;
        const ODD_FRAME: u32 = 1 << 29;
        const ANSWER: u32 = 1 << 16;
        const WHOLE: u32 = 3 << 14;
        const TRANSLATE: u32 = 1 << 31;
        const COMMANDS: u32 = 0;
        const DISK: u32 = 2;
        const TIMED: u32 = 3;

        let Some(job) = &self.jobs[slot] else {
            return;
        };
        let to = &job.to;
        let packet = usize::from(to.packet).max(1);
        let packets = job.bytes.div_ceil(packet).max(1);
        // For what the device sends, there must be room for whole packets.
        let bytes = match job.token {
            Token::In if job.bytes > 0 => packets * packet,
            _ => job.bytes,
        };
        let toggle = match (job.token, job.toggle != self.lost_one[slot]) {
            (Token::Setup, _) => 3,
            (_, true) => 2,
            (_, false) => 0,
        };
        let kind = match to.number {
            _ if Self::is_timed(slot) => TIMED,
            0 => COMMANDS,
            _ => DISK,
        };
        let split = self.translator(to).map_or(0, |(hub, port)| {
            let answer = if job.asks_for_answer { ANSWER } else { 0 };
            TRANSLATE | WHOLE | answer | u32::from(hub) << 7 | u32::from(port)
        });
        let mut target = u32::from(to.packet) | u32::from(to.number) << 11 | kind << 18;
        target |= ONE_PER_FRAME | u32::from(to.address) << 22;
        if job.token == Token::In {
            target |= FROM_DEVICE;
        }
        if to.speed == Speed::Low {
            target |= LOW_SPEED;
        }
        // In the next frame.
        if Self::is_timed(slot) && self.read(FRAME) & 1 == 0 {
            target |= ODD_FRAME;
        }
        let channel = channel(slot);
        self.write(channel + EVENTS, u32::MAX);
        self.write(channel + EVENT_MASK, HALTED);
        self.write(channel + SPLIT, split);
        self.write(
            channel + SIZE,
            toggle << 29 | (packets as u32) << 19 | bytes as u32,
        );
        self.write(channel + MEMORY, job.memory as u32 | self.offset);
        barrier();
        self.write(channel + TARGET, target | STARTED);
    }

    /// Starts the job of a slot anew.
    fn again(&mut self, slot: usize, asks_for_answer: bool) {
        if let Some(job) = &mut self.jobs[slot] {
            job.asks_for_answer = asks_for_answer;
        }
        self.run(slot);
    }

    /// Looks at what a channel did, and starts the next part of its job. Returns the number of
    /// bytes once it has ended, or `None` in it if the device had nothing to say.
    fn step(&mut self, slot: usize) -> Option<Result<Option<usize>>> {
        let job = self.jobs[slot]?;
        let channel = channel(slot);
        let events = self.read(channel + EVENTS);
        if events & HALTED == 0 {
            if events & NOTHING_YET != 0 && Self::is_timed(slot) {
                // Some versions leave this to us.
                self.halt(slot);
                return Some(Ok(None));
            }
            return None;
        }
        // This also ends its interrupt.
        self.write(channel + EVENTS, u32::MAX);
        barrier();
        let translated = self.translator(&job.to).is_some();
        if events & COMPLETE != 0 {
            let left = (self.read(channel + SIZE) & 0x7_FFFF) as usize;
            let packet = usize::from(job.to.packet).max(1);
            let room = job.bytes.div_ceil(packet) * packet;
            return Some(Ok(Some(match job.token {
                Token::In => room.saturating_sub(left).min(job.bytes),
                _ => job.bytes,
            })));
        }
        if events & REFUSED != 0 {
            return Some(Err(errno::EIO));
        }
        if events & NOTHING_YET != 0 {
            if Self::is_timed(slot) {
                return Some(Ok(None));
            }
            if slot == NETWORK {
                self.refusals += 1;
                if self.refusals > PATIENCE {
                    self.pause = Some(uptime_ms() + PAUSE_MS);
                    return None;
                }
            }
            // The translator had no room, or the device needs time.
            self.again(slot, false);
            return None;
        }
        if translated && events & TRANSLATOR_BUSY != 0 {
            self.again(slot, true);
            return None;
        }
        if translated && !job.asks_for_answer && events & ACCEPTED != 0 {
            self.again(slot, true);
            return None;
        }
        if Self::is_timed(slot) && events & MISSED_FRAME != 0 {
            return Some(Ok(None));
        }
        if Self::is_timed(slot) && events & WRONG_TOGGLE != 0 {
            // A report got lost on its way. The next one fits again.
            self.lost_one[slot] = !self.lost_one[slot];
            return Some(Ok(None));
        }
        let job = self.jobs[slot].as_mut()?;
        job.errors += 1;
        if job.errors >= TRIES {
            return Some(Err(errno::EIO));
        }
        self.again(slot, false);
        None
    }

    /// Asks a device behind a translator for a report. Question and answer belong into the same
    /// frame, so this waits for both, which takes less than a millisecond.
    fn ask_translated(&mut self, slot: usize) -> Option<Result<Option<usize>>> {
        // An eighth of a millisecond each. The later ones leave no time for the answer.
        const LAST_START: u32 = 3;
        const PATIENCE: u32 = 12;
        let _ = (0..SPINS).any(|_| self.read(FRAME) & 7 <= LAST_START);
        let start = self.read(FRAME);
        self.again(slot, false);
        for _ in 0..SPINS {
            if let Some(result) = self.step(slot) {
                return Some(result);
            }
            if self.read(FRAME).wrapping_sub(start) & 0x3FFF > PATIENCE {
                break;
            }
        }
        self.halt(slot);
        Some(Ok(None))
    }

    fn set_job(&mut self, slot: usize, job: Job) {
        self.jobs[slot] = Some(job);
        // Reports of translated devices are asked for in `done`.
        if !(Self::is_timed(slot) && self.translator(&job.to).is_some()) {
            self.run(slot);
        }
    }
}

/// The controller sees what was written to memory before, and we see what it wrote.
fn barrier() {
    // SAFETY: only waits.
    unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
}

fn channel(slot: usize) -> usize {
    CHANNELS + slot * CHANNEL_BYTES
}

impl Host for Dwc2 {
    const REPORTS: usize = NETWORK - 1;
    const NETWORK: bool = true;

    fn ports(&self) -> u8 {
        1
    }

    fn port(&self, _port: u8) -> Port {
        let state = self.read(PORT);
        if state & CONNECTION_CHANGED != 0 {
            self.set_port(CONNECTION_CHANGED, 0);
        }
        Port {
            connected: state & CONNECTED != 0,
            changed: state & CONNECTION_CHANGED != 0,
            speed: match state >> 17 & 3 {
                0 => Speed::High,
                1 => Speed::Full,
                _ => Speed::Low,
            },
        }
    }

    fn reset(&self, _port: u8) {
        self.set_port(PORT_RESET, 0);
        sleep(60);
        self.set_port(0, PORT_RESET);
        wait(20, || self.read(PORT) & ENABLED != 0);
        // Length of a frame in clocks: a millisecond, or an eighth of it for fast devices.
        let megahertz = if self.read(MODE) & WIDE != 0 { 30 } else { 60 };
        let microseconds = match self.port(0).speed {
            Speed::High => 125,
            _ => 1000,
        };
        self.write(FRAME_LENGTH, megahertz * microseconds - 1);
        sleep(20);
    }

    fn prepare(&mut self, address: u8, (hub, port): Place, speed: Speed) -> Result<()> {
        let parent = usize::from(hub);
        let translator = match (speed, hub) {
            (Speed::High, _) | (_, 0) => (0, 0),
            _ if self.speeds[parent] == Speed::High => (hub, port),
            _ => self.translators[parent],
        };
        self.speeds[usize::from(address)] = speed;
        self.translators[usize::from(address)] = translator;
        // The device answers to address 0 first.
        self.translators[0] = translator;
        Ok(())
    }

    fn buffer(&self, slot: usize) -> *mut u8 {
        (self.page.user_va + slot * MAX_PACKET) as *mut u8
    }

    fn start(&mut self, slot: usize, to: &Endpoint, token: Token, toggle: bool, bytes: usize) {
        if slot >= CHANNEL_COUNT {
            return;
        }
        self.set_job(
            slot,
            Job {
                to: *to,
                token,
                toggle,
                bytes: bytes.min(MAX_PACKET),
                memory: self.page.phys_addr + slot * MAX_PACKET,
                asks_for_answer: false,
                errors: 0,
            },
        );
    }

    fn done(&mut self, slot: usize) -> Option<Result<usize>> {
        let job = self.jobs[slot]?;
        let result = if Self::is_timed(slot) && self.translator(&job.to).is_some() {
            self.ask_translated(slot)
        } else {
            self.step(slot)
        };
        match result? {
            Ok(Some(bytes)) => {
                self.jobs[slot] = None;
                Some(Ok(bytes))
            }
            Ok(None) => {
                // Asks again in the next frame.
                self.set_job(slot, job);
                None
            }
            Err(code) => {
                self.jobs[slot] = None;
                Some(Err(code))
            }
        }
    }

    fn stop(&mut self, slot: usize) {
        self.jobs[slot] = None;
        self.lost_one[slot] = false;
        if slot < CHANNEL_COUNT {
            self.halt(slot);
        }
    }

    fn transfer(
        &mut self,
        to: &Endpoint,
        token: Token,
        toggle: &mut bool,
        data: &mut [u8],
    ) -> Result<usize> {
        // Translators take one packet at a time.
        let packet = usize::from(to.packet).max(1);
        let most = match self.translator(to) {
            Some(_) => packet,
            None => PAGE / packet * packet,
        };
        let buffer = self.data.user_va as *mut u8;
        self.refusals = 0;
        let mut done = 0;
        for part in data.chunks_mut(most) {
            if token == Token::Out {
                // SAFETY: parts are not longer than the page, which the controller does not use now.
                unsafe { buffer.copy_from_nonoverlapping(part.as_ptr(), part.len()) };
            }
            self.set_job(
                0,
                Job {
                    to: *to,
                    token,
                    toggle: *toggle,
                    bytes: part.len(),
                    memory: self.data.phys_addr,
                    asks_for_answer: false,
                    errors: 0,
                },
            );
            let mut result = None;
            wait(DISK_MS, || {
                result = self.done(0);
                result.is_some()
            });
            let Some(result) = result else {
                self.stop(0);
                return Err(errno::EIO);
            };
            let bytes = result?.min(part.len());
            if token == Token::In {
                // SAFETY: as above.
                unsafe { buffer.copy_to_nonoverlapping(part.as_mut_ptr(), bytes) };
            }
            *toggle ^= bytes.div_ceil(packet).max(1) % 2 == 1;
            done += bytes;
            if bytes < part.len() {
                break;
            }
        }
        Ok(done)
    }

    fn listen(&mut self, from: &Endpoint, toggle: bool, port: usize) -> Result<()> {
        const OF_CHANNELS: u32 = 1 << 25;
        // Translators take one packet at a time, and would need us for each.
        if self.translator(from).is_some() {
            return Err(errno::ENODEV);
        }
        if self.port != port {
            irq_bind(port, self.irq)?;
            self.port = port;
            self.write(CHANNEL_INTERRUPTS, 1 << NETWORK);
            self.write(INTERRUPTS, OF_CHANNELS);
        }
        self.set_job(
            NETWORK,
            Job {
                to: *from,
                token: Token::In,
                toggle,
                bytes: FRAME_ROOM,
                memory: self.frame.phys_addr,
                asks_for_answer: false,
                errors: 0,
            },
        );
        Ok(())
    }

    fn heard(&mut self, frame: &mut [u8; FRAME_ROOM]) -> Option<Result<usize>> {
        // After a frame in any direction, the next one comes soon.
        if self
            .pause
            .is_some_and(|end| uptime_ms() >= end || self.refusals == 0)
        {
            self.pause = None;
            self.run(NETWORK);
        }
        let result = self.done(NETWORK)?.map(|bytes| bytes.min(FRAME_ROOM));
        self.refusals = 0;
        if let Ok(bytes) = result {
            let memory = self.frame.user_va as *const u8;
            // SAFETY: the page is larger, and the channel stands still.
            unsafe { memory.copy_to_nonoverlapping(frame.as_mut_ptr(), bytes) };
        }
        Some(result)
    }

    fn stop_listening(&mut self) {
        self.pause = None;
        self.stop(NETWORK);
    }

    fn interrupt_done(&mut self) {
        let _ = irq_ack(self.irq);
    }
}
