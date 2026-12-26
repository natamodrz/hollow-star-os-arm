//! Questions to the firmware, which runs on the graphics processor.

use core::arch::asm;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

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

/// Whole lines of the cache of its own.
#[repr(C, align(64))]
struct Message(UnsafeCell<[u32; 16]>);

// SAFETY: `BUSY` lets only one caller use it at a time.
unsafe impl Sync for Message {}

static MESSAGE: Message = Message(UnsafeCell::new([0; 16]));
static BUSY: AtomicBool = AtomicBool::new(false);

/// Memory for the processor, below that of the graphics processor: start and size.
pub fn memory() -> Option<(u32, u32)> {
    ask(0x0001_0005, 0).map(|[start, size]| (start, size))
}

/// The number of the kind of board.
pub fn revision() -> Option<u32> {
    ask(0x0001_0002, 0).map(|[revision, _]| revision)
}

/// Frequency in Hz of the clock for the controller of the memory card.
pub fn card_clock() -> Option<u32> {
    const EMMC: u32 = 1;
    let [_, hz] = ask(0x0003_0002, EMMC)?;
    (hz > 0).then_some(hz)
}

/// Asks for property `tag`, whose answer has at most two numbers. Some need to know of `what`.
fn ask(tag: u32, what: u32) -> Option<[u32; 2]> {
    if BUSY.swap(true, Ordering::Acquire) {
        return None;
    }
    // Size, question, tag, room for its answer, bytes of the question, two numbers, end.
    let question = [8 * 4, 0, tag, 8, 4, what, 0, 0];
    let message = MESSAGE.0.get();
    // SAFETY: `BUSY` keeps others out, and the graphics processor has not got the message yet.
    unsafe { message.cast::<[u32; 8]>().write_volatile(question) };
    clean(message as usize);
    let answered = exchange(message as usize).is_some();
    // Reading ahead may have brought the old message back into the cache.
    clean(message as usize);
    // SAFETY: as above, and the graphics processor is done with it.
    let answer = unsafe { message.cast::<[u32; 8]>().read_volatile() };
    if answered {
        BUSY.store(false, Ordering::Release);
    }
    (answered && answer[1] == ANSWERED && answer[4] & ANSWERED != 0)
        .then_some([answer[5], answer[6]])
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

/// Writes the line of the cache at `address` to memory and forgets it.
fn clean(address: usize) {
    // SAFETY: changes nothing but where the value is.
    unsafe {
        asm!("dc civac, {}", "dsb sy", in(reg) address, options(nostack, preserves_flags));
    }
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
