//! Questions to the firmware, which runs on the graphics processor.

use core::arch::asm;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

use hal_core::FramebufferInfo;

use crate::mmio::Registers;
use crate::{MAILBOX, timer};

const READ: usize = 0x00;
const STATUS: usize = 0x18;
const WRITE: usize = 0x20;
const EMPTY: u32 = 1 << 30;
const FULL: u32 = 1 << 31;
/// Channel for questions about properties.
const PROPERTIES: u32 = 8;
const ANSWERED: u32 = 1 << 31;
/// The graphics processor sees memory here without its cache.
const UNCACHED: u32 = 0xC000_0000;
/// Longest wait in microseconds.
const PATIENCE: u64 = 100_000;

/// Numbers in the longest message.
const LONGEST: usize = 48;

/// Whole lines of the cache of its own.
#[repr(C, align(64))]
struct Message(UnsafeCell<[u32; LONGEST]>);

// SAFETY: `BUSY` lets only one caller use it at a time.
unsafe impl Sync for Message {}

static MESSAGE: Message = Message(UnsafeCell::new([0; LONGEST]));
static BUSY: AtomicBool = AtomicBool::new(false);

/// Memory for the processor, below that of the graphics processor: start and size.
pub fn memory() -> Option<(u32, u32)> {
    ask(0x0001_0005, [0; 2]).map(|[start, size]| (start, size))
}

/// The number of the kind of board.
pub fn revision() -> Option<u32> {
    ask(0x0001_0002, [0; 2]).map(|[revision, _]| revision)
}

/// The network address that belongs to the board.
pub fn network_address() -> [u8; 6] {
    let [first, last] = ask(0x0001_0003, [0; 2]).unwrap_or_default();
    let ([a, b, c, d], [e, f, ..]) = (first.to_le_bytes(), last.to_le_bytes());
    [a, b, c, d, e, f]
}

/// Frequency in Hz of the clock for the controller of the memory card.
pub fn card_clock() -> Option<u32> {
    const EMMC: u32 = 1;
    let [_, hz] = ask(0x0003_0002, [EMMC, 0])?;
    (hz > 0).then_some(hz)
}

/// Gives the USB controller power, and waits for it.
pub fn power_usb() {
    const USB: u32 = 3;
    const ON_AND_WAIT: u32 = 0b11;
    let _ = ask(0x0002_8001, [USB, ON_AND_WAIT]);
}

/// Width and height of the connected screen, or of the last picture.
pub fn screen_size() -> Option<[u32; 2]> {
    ask(0x0004_0003, [0; 2])
}

/// Asks for memory that the screen shows, with 32 bits for each pixel (`0x00RRGGBB`).
pub fn screen(width: u32, height: u32) -> Option<FramebufferInfo> {
    const BITS: u32 = 32;
    const BLUE_FIRST: u32 = 0;
    const ALIGNMENT: u32 = 4096;
    // Each part: tag, room for its answer in bytes, state, then question and answer. The firmware
    // wants all of them in the same message.
    let mut parts = [
        // Size on the screen and in memory, and the part that is shown.
        0x0004_8003,
        8,
        0,
        width,
        height,
        0x0004_8004,
        8,
        0,
        width,
        height,
        0x0004_8009,
        8,
        0,
        0,
        0,
        0x0004_8005,
        4,
        0,
        BITS,
        0x0004_8006,
        4,
        0,
        BLUE_FIRST,
        // Address and size of the memory, then bytes of a row.
        0x0004_0001,
        8,
        0,
        ALIGNMENT,
        0,
        0x0004_0008,
        4,
        0,
        0,
    ];
    send(&mut parts)?;
    let [width, height, bits] = [3, 4, 18].map(|place| parts[place]);
    let [address, bytes, pitch] = [26, 27, 31].map(|place| parts[place]);
    let screen = FramebufferInfo {
        // As the graphics processor sees it, with the use of its cache in the upper bits.
        addr: u64::from(address & !UNCACHED),
        pitch,
        width,
        height,
        bpp: bits as u8,
        colors: [(16, 8), (8, 8), (0, 8)],
    };
    let fits = bits == BITS && pitch >= width * 4 && screen.bytes() <= bytes as usize;
    (fits && screen.addr != 0 && screen.bytes() > 0).then_some(screen)
}

/// Asks for property `tag`, whose question and answer have at most two numbers.
fn ask(tag: u32, [first, second]: [u32; 2]) -> Option<[u32; 2]> {
    let mut parts = [tag, 8, 0, first, second];
    send(&mut parts)?;
    let [_, _, state, first, second] = parts;
    (state & ANSWERED != 0).then_some([first, second])
}

/// Sends questions about properties, and puts the answers in their place.
fn send(parts: &mut [u32]) -> Option<()> {
    // The size, whether it is a question, and the end.
    let words = parts.len() + 3;
    if words > LONGEST || BUSY.swap(true, Ordering::Acquire) {
        return None;
    }
    let bytes = words * size_of::<u32>();
    let message = MESSAGE.0.get().cast::<u32>();
    let numbers = [bytes as u32, 0].into_iter();
    for (i, number) in numbers.chain(parts.iter().copied()).chain([0]).enumerate() {
        // SAFETY: `BUSY` keeps others out, and the graphics processor has not got the message yet.
        // There are `words` numbers, which fit.
        unsafe { message.add(i).write_volatile(number) };
    }
    clean(message as usize, bytes);
    let answered = exchange(message as usize).is_some();
    // Reading ahead may have brought the old message back into the cache.
    clean(message as usize, bytes);
    // SAFETY: as above, and the graphics processor is done with it.
    let read = |i| unsafe { message.add(i).read_volatile() };
    let state = read(1);
    for (i, part) in parts.iter_mut().enumerate() {
        *part = read(i + 2);
    }
    if answered {
        BUSY.store(false, Ordering::Release);
    }
    (answered && state == ANSWERED).then_some(())
}

/// Sends the message at `address` and waits until it comes back.
fn exchange(address: usize) -> Option<()> {
    // SAFETY: the registers of the mailbox.
    let mailbox = unsafe { Registers::new(MAILBOX) };
    let letter = physical(address)? | UNCACHED | PROPERTIES;
    let start = timer::now();
    let patience = || {
        core::hint::spin_loop();
        timer::now() - start < timer::counts(PATIENCE)
    };
    while mailbox.read(STATUS) & FULL != 0 {
        patience().then_some(())?;
    }
    mailbox.write(WRITE, letter);
    loop {
        while mailbox.read(STATUS) & EMPTY != 0 {
            patience().then_some(())?;
        }
        if mailbox.read(READ) == letter {
            return Some(());
        }
    }
}

/// Writes the lines of the cache from `address` on to memory and forgets them.
fn clean(address: usize, bytes: usize) {
    /// No processor of these boards has shorter ones.
    const LINE: usize = 64;
    for line in (address..address + bytes).step_by(LINE) {
        // SAFETY: changes nothing but where the values are.
        unsafe { asm!("dc civac, {}", in(reg) line, options(nostack, preserves_flags)) };
    }
    // SAFETY: a barrier.
    unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
}

/// Physical address of kernel memory, from the page tables.
fn physical(address: usize) -> Option<u32> {
    let found: u64;
    // SAFETY: only looks an address up, as a read by the kernel would.
    unsafe {
        asm!("at s1e1r, {}", "isb", "mrs {}, par_el1", in(reg) address, out(reg) found,
             options(nostack, preserves_flags));
    }
    let page = u32::try_from(found & 0x0000_FFFF_FFFF_F000).ok()?;
    (found & 1 == 0).then_some(page | (address & 0xFFF) as u32)
}
