//! Hardware-agnostic interrupt controller trait (PIC 8259 / IOAPIC / LAPIC).

pub trait InterruptController {
    fn init(&mut self);
    fn enable_irq(&mut self, irq: u8);
    fn disable_irq(&mut self, irq: u8);
    fn end_of_interrupt(&mut self, irq: u8);
}

/// Why a CPU was interrupted, on boards whose interrupts have no vector (ARM).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interrupt {
    /// The timer of this CPU.
    Timer,
    /// Another CPU made a thread ready.
    Message,
    /// A device.
    Line(u8),
}
