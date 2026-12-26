//! The Raspberry Pi 3 and Zero 2 W.

use board_raspi3b::{Controller, Core, GenericTimer, Pl011, Raspi};
use hal_core::{
    BootInfo, FramebufferInfo, Interrupt, InterruptController, LocalIrq, MemoryKind, SerialConsole,
    Timer,
};

use crate::mem::HIGHER_HALF_OFFSET;
use crate::sync::IrqSpinLock;

pub const NAME: &str = Raspi::NAME;
/// What counts the time, for the start messages.
pub const TIMER: &str = "BCM2837 interrupts ready; generic";

/// How to turn off a computer that hangs, in Polish and English.
pub const SWITCH_OFF: [&str; 2] = ["odłącz zasilanie", "unplug the power"];

static MEMORY: IrqSpinLock<Option<BootInfo>> = IrqSpinLock::new(None);

/// What the firmware tells the kernel. It gives no magic number, and the device tree is not needed.
pub fn boot_info(_magic: usize, _device_tree: usize) -> BootInfo {
    // The boot page tables map physical memory already.
    Raspi::set_phys_window(HIGHER_HALF_OFFSET);
    Raspi::boot_info()
}

pub fn init(boot_info: BootInfo) -> Raspi {
    *MEMORY.lock() = Some(boot_info);
    Raspi::init(boot_info)
}

pub fn emergency_console() -> impl SerialConsole {
    Pl011::new()
}

pub fn log_console() -> impl SerialConsole {
    Pl011::new()
}

/// One write turns a line on or off, so CPUs do not disturb each other.
pub fn enable_irq(irq: u8) {
    irq_handle().enable_irq(irq);
}

pub fn disable_irq(irq: u8) {
    irq_handle().disable_irq(irq);
}

/// What interrupted the calling CPU.
pub fn take_interrupt() -> Option<Interrupt> {
    board_raspi3b::take_interrupt()
}

pub fn reboot() -> ! {
    Raspi::reboot();
    loop {
        crate::arch::wait_for_interrupt();
    }
}

pub fn can_power_off() -> bool {
    true
}

/// The board has no button.
pub fn take_power_button() {}

pub fn power_button() -> bool {
    false
}

pub fn power_off() {
    Raspi::power_off();
    loop {
        crate::arch::wait_for_interrupt();
    }
}

/// The screen keeps its size.
pub fn restore_screen(_screen: &FramebufferInfo) {}

/// About a microsecond.
pub fn pause() {
    board_raspi3b::delay(1);
}

/// Programs get nothing of the firmware.
pub fn is_firmware(_start: u64, _len: usize) -> bool {
    false
}

// The board has neither PCI nor I/O ports: reads find what they find on a PC where nothing is.

pub fn enable_pci(_address: u32) {}

pub fn read_pci(_place: u32) -> u32 {
    u32::MAX
}

pub fn write_pci(_place: u32, _value: u32) {}

pub fn read_port(_port: u16, _size: u32) -> u32 {
    u32::MAX
}

pub fn write_port(_port: u16, _size: u32, _value: u32) {}

/// Whether the page at `start` is ordinary memory and not registers of a device.
pub fn is_memory(start: u64) -> bool {
    let memory = MEMORY.lock();
    let mut regions = memory.iter().flat_map(BootInfo::regions);
    regions.any(|region| {
        region.kind == MemoryKind::UsableRam && (region.base.0..region.end()).contains(&start)
    })
}

pub fn irq_handle() -> impl InterruptController {
    Controller
}

pub fn timer_handle() -> impl Timer {
    GenericTimer
}

/// The registers of the calling core.
pub fn local_irq() -> Option<impl LocalIrq> {
    Some(Core)
}

/// They are in the window of [`set_phys_window`].
///
/// # Safety
///
/// None: it does nothing.
pub unsafe fn set_local_irq_base(_virt: usize) {}

pub fn set_phys_window(offset: usize) {
    Raspi::set_phys_window(offset);
}
