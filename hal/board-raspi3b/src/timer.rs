//! The generic timer of ARM processors. Every core has its own, and all count the same time.

use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

use hal_core::Timer;

/// Counts between two interrupts, on every core.
static PERIOD: AtomicU64 = AtomicU64::new(0);
/// More interrupts than this are not made up for after a long pause.
const MOST_LATE: u64 = 100;

/// Counts in a second.
fn frequency() -> u64 {
    let value: u64;
    // SAFETY: reading it has no effect.
    unsafe {
        asm!("mrs {}, cntfrq_el0", out(reg) value, options(nomem, nostack, preserves_flags));
    }
    value
}

/// Time since the start in counts.
pub fn now() -> u64 {
    let value: u64;
    // SAFETY: reading it has no effect. Without the barrier it could be read too early.
    unsafe {
        asm!("isb", "mrs {}, cntpct_el0", out(reg) value, options(nomem, nostack, preserves_flags));
    }
    value
}

/// Counts in `micros` microseconds.
pub fn counts(micros: u64) -> u64 {
    (micros * frequency()).div_ceil(1_000_000)
}

/// Waits for `micros` microseconds.
pub fn delay(micros: u64) {
    let start = now();
    while now() - start < counts(micros) {
        core::hint::spin_loop();
    }
}

fn set_next(at: u64) {
    // SAFETY: only this core's own timer changes. The kernel is ready for its interrupt.
    unsafe {
        asm!("msr cntp_cval_el0, {}", "isb", in(reg) at, options(nomem, nostack, preserves_flags));
    }
}

/// Lets the timer of the calling core interrupt it every [`PERIOD`] counts.
pub fn start() {
    set_next(now() + PERIOD.load(Ordering::Relaxed));
    // SAFETY: as in `set_next`. Bit 0 turns the timer on, and bit 1 would hide its interrupt.
    unsafe {
        asm!("msr cntp_ctl_el0, {:x}", "isb", in(reg) 1, options(nomem, nostack, preserves_flags));
    }
}

/// Ends the current interrupt of the calling core's timer and asks for the next one.
pub fn acknowledge() {
    let last: u64;
    // SAFETY: reading it has no effect.
    unsafe {
        asm!("mrs {}, cntp_cval_el0", out(reg) last, options(nomem, nostack, preserves_flags));
    }
    let period = PERIOD.load(Ordering::Relaxed);
    // From the time of this one and not from now, so that the clock does not run slow.
    let next = last + period;
    let late = now().saturating_sub(next) > MOST_LATE * period;
    set_next(if late { now() + period } else { next });
}

pub struct GenericTimer;

impl Timer for GenericTimer {
    fn frequency_hz(&self) -> u64 {
        frequency() / PERIOD.load(Ordering::Relaxed).max(1)
    }

    fn ticks(&self) -> u64 {
        now()
    }

    fn arm_periodic_hz(&mut self, hz: u32) {
        PERIOD.store(frequency() / u64::from(hz), Ordering::Relaxed);
        start();
    }

    fn udelay(&self, micros: u64) {
        delay(micros);
    }
}
