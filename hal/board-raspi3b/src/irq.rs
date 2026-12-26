//! Interrupts of the BCM2837: one controller for the devices, which interrupt core 0, and registers
//! beside the cores for their timers and for messages between them.
//!
//! Lines have the numbers of the first controller (1 to 63). Its line 0 is a timer of the graphics
//! processor, which the system never uses, so [`TIMER`] is the timer of core 0.

use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

use hal_core::{Interrupt, InterruptController, LocalIrq};

use crate::mmio::{self, Registers};
use crate::{CORES, DEVICE_IRQS, LOCAL, timer};

/// The line of the timer of core 0.
const TIMER: u8 = 0;

// Of the controller for devices. The second register of each pair has lines 32 to 63.
const PENDING: usize = 0x04;
const ENABLE: usize = 0x10;
const DISABLE: usize = 0x1C;
const DISABLE_BASIC: usize = 0x24;

// Beside the cores, one register for each.
const TIMER_CONTROL: usize = 0x40;
const MAILBOX_CONTROL: usize = 0x50;
const SOURCE: usize = 0x60;
/// Four mailboxes for each core.
const MAILBOX_SET: usize = 0x80;
const MAILBOX_CLEAR: usize = 0xC0;

/// The timer that the kernel uses, in `TIMER_CONTROL` and `SOURCE`.
const KERNEL_TIMER: u32 = 1 << 1;
const FROM_MAILBOX: u32 = 1 << 4;
const FROM_DEVICE: u32 = 1 << 8;

/// Mailbox 0 interrupts as usual, mailbox 3 with an FIQ, which the kernel never turns off.
const USUAL: usize = 0;
const ALWAYS: usize = 3;
const MAILBOX_INTERRUPTS: u32 = 1 << USUAL | 1 << (4 + ALWAYS);

/// The firmware lets the other cores wait until an address is in their place here.
const START_ADDRESSES: usize = 0xD8;

fn local() -> Registers {
    // SAFETY: the registers beside the cores.
    unsafe { Registers::new(LOCAL) }
}

fn devices() -> Registers {
    // SAFETY: the registers of the controller for devices.
    unsafe { Registers::new(DEVICE_IRQS) }
}

/// Number of the calling core.
pub fn core_number() -> usize {
    let id: usize;
    // SAFETY: reading it has no effect.
    unsafe {
        asm!("mrs {}, mpidr_el1", out(reg) id, options(nomem, nostack, preserves_flags));
    }
    id & 0xFF
}

/// What interrupted the calling core. Timers and messages are acknowledged; a device stays pending
/// until its line is disabled.
pub fn take() -> Option<Interrupt> {
    let core = core_number();
    let source = local().read(SOURCE + 4 * core);
    if source & KERNEL_TIMER != 0 {
        timer::acknowledge();
        return Some(Interrupt::Timer);
    }
    if source & FROM_MAILBOX != 0 {
        local().write(MAILBOX_CLEAR + 16 * core + 4 * USUAL, u32::MAX);
        return Some(Interrupt::Message);
    }
    if source & FROM_DEVICE != 0 {
        let first = |half: usize| {
            let pending = devices().read(PENDING + 4 * half);
            (pending != 0).then(|| (32 * half) as u8 + pending.trailing_zeros() as u8)
        };
        return first(0).or_else(|| first(1)).map(Interrupt::Line);
    }
    None
}

pub struct Controller;

impl Controller {
    fn switch(irq: u8, registers: usize) {
        if irq < 64 {
            devices().write(registers + usize::from(irq / 32) * 4, 1 << (irq % 32));
        }
    }
}

impl InterruptController for Controller {
    fn init(&mut self) {
        devices().write(DISABLE, u32::MAX);
        devices().write(DISABLE + 4, u32::MAX);
        devices().write(DISABLE_BASIC, u32::MAX);
        for core in 0..CORES {
            local().write(TIMER_CONTROL + 4 * core, 0);
            local().write(MAILBOX_CONTROL + 4 * core, 0);
        }
    }

    fn enable_irq(&mut self, irq: u8) {
        match irq {
            TIMER => local().write(TIMER_CONTROL, KERNEL_TIMER),
            _ => Self::switch(irq, ENABLE),
        }
    }

    fn disable_irq(&mut self, irq: u8) {
        match irq {
            TIMER => local().write(TIMER_CONTROL, 0),
            _ => Self::switch(irq, DISABLE),
        }
    }

    /// [`take`] did it.
    fn end_of_interrupt(&mut self, _irq: u8) {}
}

/// The registers of the calling core.
pub struct Core;

static CALIBRATION_START: AtomicU64 = AtomicU64::new(0);

impl Core {
    fn send(core: u32, mailbox: usize) {
        // What this core wrote before must be there when the other one looks.
        // SAFETY: a barrier.
        unsafe { asm!("dsb ishst", options(nostack, preserves_flags)) };
        local().write(MAILBOX_SET + 16 * core as usize + 4 * mailbox, 1);
    }
}

impl LocalIrq for Core {
    fn init_cpu(&self, _boot_cpu: bool) {
        local().write(MAILBOX_CONTROL + 4 * core_number(), MAILBOX_INTERRUPTS);
    }

    /// [`take`] did it.
    fn end_of_interrupt(&self) {}

    /// There is only one message, whatever `vector` says.
    fn send_ipi(&self, hw_id: u32, _vector: u8) {
        Self::send(hw_id, USUAL);
    }

    /// Takes an address back that the core has not seen yet.
    fn reset_cpu(&self, hw_id: u32) {
        write_start(hw_id, 0);
    }

    fn interrupt_always(&self, hw_id: u32) {
        Self::send(hw_id, ALWAYS);
    }

    fn start_cpu(&self, hw_id: u32, entry_phys: u32) {
        write_start(hw_id, entry_phys.into());
        // SAFETY: only wakes cores that wait.
        unsafe { asm!("sev", options(nostack, preserves_flags)) };
    }

    fn calibration_start(&self) {
        CALIBRATION_START.store(timer::now(), Ordering::Relaxed);
    }

    fn calibration_elapsed(&self) -> u32 {
        (timer::now() - CALIBRATION_START.load(Ordering::Relaxed)) as u32
    }

    /// All cores count alike, so the timer needs no measured period, and it has no vector.
    fn start_timer(&self, _vector: u8, _period: u32) {
        timer::start();
        local().write(TIMER_CONTROL + 4 * core_number(), KERNEL_TIMER);
    }
}

/// Writes where core `core` starts. It reads memory without caches while it waits.
fn write_start(core: u32, entry: u64) {
    let place = mmio::address(START_ADDRESSES + 8 * core as usize);
    // SAFETY: the firmware keeps this memory for that, and the kernel never gives it away. Cleaning
    // a line of the cache changes nothing but where the value is.
    unsafe {
        (place as *mut u64).write_volatile(entry);
        asm!("dc civac, {}", "dsb sy", in(reg) place, options(nostack, preserves_flags));
    }
}
