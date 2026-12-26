#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]

//! The BCM2837 of the Raspberry Pi 3, and its smaller sister in the Zero 2 W. Only for ARM64: the
//! workspace leaves this crate out for other processors.
//!
//! All addresses of its devices are here, so that `kernel/` works on other boards too.

mod card;
mod irq;
mod mailbox;
mod mmio;
mod screen;
mod sound;
mod timer;
mod uart;

use core::arch::asm;
use core::fmt;

use hal_core::{
    ArchKind, Board, BoardInfo, BootInfo, BootProtocol, CpuTopology, Device, DeviceKind,
    DeviceList, MemoryKind, MemoryRegion, PAGE_SIZE, PhysAddr, PortRange,
};

pub use irq::{Controller, Core, take as take_interrupt};
pub use timer::{GenericTimer, delay};
pub use uart::Pl011;

use mmio::Registers;

/// Registers of the devices.
const DEVICES: usize = 0x3F00_0000;
const DEVICES_SIZE: u64 = 0x0100_0000;
/// Registers beside the cores.
const LOCAL: usize = 0x4000_0000;
const LOCAL_SIZE: u64 = 0x0004_0000;

const DEVICE_IRQS: usize = DEVICES + 0xB200;
const MAILBOX: usize = DEVICES + 0xB880;
const POWER: usize = DEVICES + 0x10_0000;
const GPIO: usize = DEVICES + 0x20_0000;
const UART0: usize = DEVICES + 0x20_1000;
const UART0_IRQ: u8 = 57;
const CARD: usize = DEVICES + 0x30_0000;
const CARD_IRQ: u8 = 62;
const USB: usize = DEVICES + 0x98_0000;
const USB_IRQ: u8 = 9;
/// Where devices that use memory themselves see it, without the cache of the graphics processor.
const MEMORY_FOR_DEVICES: u32 = 0xC000_0000;

const DMA: usize = DEVICES + 0x7000;
const CLOCKS: usize = DEVICES + 0x10_1000;
const PWM: usize = DEVICES + 0x20_C000;

const CORES: usize = 4;

/// Memory for the processor if the firmware does not answer: that of the smallest board (512 MiB)
/// with the usual part for the graphics processor.
const LEAST_MEMORY: u64 = 448 * 1024 * 1024;
/// The firmware's own code, and the places where the other cores wait.
const FIRMWARE_END: u64 = 0x1000;

pub struct Raspi {
    console: Pl011,
    irq: Controller,
    timer: GenericTimer,
    boot_info: BootInfo,
    info: BoardInfo,
}

impl Raspi {
    pub const NAME: &str = "Raspberry Pi 3 (BCM2837)";

    /// Tells where the kernel sees physical memory. Everything else needs this first.
    pub fn set_phys_window(offset: usize) {
        mmio::set_window(offset);
    }

    /// What the firmware knows about the memory.
    pub fn boot_info() -> BootInfo {
        let mut info = BootInfo::empty(BootProtocol::RaspberryPi);
        let (start, size) = mailbox::memory().map_or((0, LEAST_MEMORY), |(start, size)| {
            (u64::from(start), u64::from(size))
        });
        let mut add = |base, size, kind| {
            info.add_region(MemoryRegion {
                base: PhysAddr(base),
                size,
                kind,
            });
        };
        let end = start + size;
        add(0, FIRMWARE_END, MemoryKind::Reserved);
        add(
            start.max(FIRMWARE_END),
            end - start.max(FIRMWARE_END),
            MemoryKind::UsableRam,
        );
        // The graphics processor has the rest.
        add(end, DEVICES as u64 - end, MemoryKind::Reserved);
        add(DEVICES as u64, DEVICES_SIZE, MemoryKind::DeviceMmio);
        add(LOCAL as u64, LOCAL_SIZE, MemoryKind::DeviceMmio);
        info.framebuffer = screen::open();
        info
    }

    pub fn init(boot_info: BootInfo) -> Self {
        let mut console = Pl011::new();
        console.init();
        card::use_pins();
        mailbox::power_usb();
        let kind = kind(mailbox::revision());
        if has_jack(kind) {
            sound::start();
        }
        let (cpu_brand, cpu_brand_len) = processor();
        Self {
            console,
            irq: Controller,
            timer: GenericTimer,
            boot_info,
            info: BoardInfo {
                name: board_name(kind),
                arch: ArchKind::Aarch64,
                cpu_vendor: *b"ARM Limited ",
                cpu_brand,
                cpu_brand_len,
                console_mode: "PL011 (UART0, 115200 8N1)",
                has_acpi: false,
                rsdp_phys: None,
                has_wifi: false,
                has_bluetooth: false,
            },
        }
    }

    /// Restarts the board with its watchdog.
    pub fn reboot() {
        reset(0);
    }

    /// As [`Self::reboot`], but the firmware stops when it finds this number.
    pub fn power_off() {
        const HALT: u32 = 0x555;
        reset(HALT);
    }
}

fn reset(partition: u32) {
    const CONTROL: usize = 0x1C;
    const STATUS: usize = 0x20;
    const WATCHDOG: usize = 0x24;
    const PASSWORD: u32 = 0x5A00_0000;
    const PARTITION: u32 = 0x555;
    const FULL_RESET: u32 = 0x20;
    const RESET_BITS: u32 = 0x30;
    // SAFETY: the registers for power and the watchdog.
    let power = unsafe { Registers::new(POWER) };
    let status = power.read(STATUS) & 0x00FF_FFFF & !PARTITION;
    power.write(STATUS, PASSWORD | status | partition);
    power.write(WATCHDOG, PASSWORD | 10);
    let control = power.read(CONTROL) & 0x00FF_FFFF & !RESET_BITS;
    power.write(CONTROL, PASSWORD | control | FULL_RESET);
}

// Kinds of boards.
const MODEL_3B: u32 = 0x08;
const MODEL_3B_PLUS: u32 = 0x0D;
const MODEL_3A_PLUS: u32 = 0x0E;
const ZERO_2W: u32 = 0x12;

/// The kind of board is in bits 4 to 11 of its number.
fn kind(revision: Option<u32>) -> Option<u32> {
    const NEW_NUMBERS: u32 = 1 << 23;
    let revision = revision.filter(|number| number & NEW_NUMBERS != 0);
    revision.map(|number| number >> 4 & 0xFF)
}

/// Whether it has the jack for headphones.
fn has_jack(kind: Option<u32>) -> bool {
    matches!(kind, Some(MODEL_3B | MODEL_3B_PLUS | MODEL_3A_PLUS))
}

fn board_name(kind: Option<u32>) -> &'static str {
    match kind {
        Some(MODEL_3B) => "Raspberry Pi 3 Model B (BCM2837)",
        Some(MODEL_3B_PLUS) => "Raspberry Pi 3 Model B+ (BCM2837)",
        Some(MODEL_3A_PLUS) => "Raspberry Pi 3 Model A+ (BCM2837)",
        Some(ZERO_2W) => "Raspberry Pi Zero 2 W (BCM2710A1)",
        _ => Raspi::NAME,
    }
}

/// Name of the processor and its length.
fn processor() -> ([u8; 48], u8) {
    const CORTEX_A53: u64 = 0xD03;
    let id: u64;
    // SAFETY: reading it has no effect.
    unsafe {
        asm!("mrs {}, midr_el1", out(reg) id, options(nomem, nostack, preserves_flags));
    }
    let name = match id >> 4 & 0xFFF {
        CORTEX_A53 => "Cortex-A53",
        _ => "ARMv8-A",
    };
    let mut brand = [0; 48];
    brand[..name.len()].copy_from_slice(name.as_bytes());
    (brand, name.len() as u8)
}

impl Board for Raspi {
    type Console = Pl011;
    type Irq = Controller;
    type Tim = GenericTimer;

    fn info(&self) -> BoardInfo {
        self.info
    }

    fn console(&mut self) -> &mut Self::Console {
        &mut self.console
    }

    fn irq_controller(&mut self) -> &mut Self::Irq {
        &mut self.irq
    }

    fn timer(&mut self) -> &mut Self::Tim {
        &mut self.timer
    }

    fn cpus(&self) -> CpuTopology {
        let mut cpus = CpuTopology::single(0);
        for core in 1..CORES {
            cpus.add(core as u32);
        }
        cpus.local_irq_phys = Some(LOCAL as u64);
        cpus
    }

    fn memory_regions(&self) -> &[MemoryRegion] {
        self.boot_info.regions()
    }

    fn serial_device(&self) -> Device {
        Device {
            kind: DeviceKind::Serial,
            ports: [PortRange::NONE; Device::PORTS],
            memory: Some((UART0 as u64, PAGE_SIZE)),
            irq: UART0_IRQ,
        }
    }

    fn disk_controllers(&self) -> DeviceList {
        DeviceList::NONE
    }

    fn sound_controllers(&self) -> DeviceList {
        let mut controllers = DeviceList::NONE;
        if has_jack(kind(mailbox::revision())) {
            let device = |kind, registers: usize| Device {
                kind,
                ports: [PortRange::NONE; Device::PORTS],
                memory: Some((registers as u64, PAGE_SIZE)),
                irq: 0,
            };
            controllers.add(device(DeviceKind::Pwm(sound::CLOCK_HZ), PWM));
            controllers.add(device(DeviceKind::PwmMemory(MEMORY_FOR_DEVICES), DMA));
        }
        controllers
    }

    fn usb_controllers(&self) -> DeviceList {
        let mut controllers = DeviceList::NONE;
        controllers.add(Device {
            kind: DeviceKind::BoardUsb(MEMORY_FOR_DEVICES),
            ports: [PortRange::NONE; Device::PORTS],
            memory: Some((USB as u64, PAGE_SIZE)),
            irq: USB_IRQ,
        });
        controllers
    }

    /// The network chip of the board is a USB device, as all other adapters are.
    fn network_controllers(&self) -> DeviceList {
        let mut controllers = DeviceList::NONE;
        controllers.add(Device {
            kind: DeviceKind::UsbNetwork(mailbox::network_address()),
            ports: [PortRange::NONE; Device::PORTS],
            memory: None,
            irq: 0,
        });
        controllers
    }

    fn card_readers(&self) -> DeviceList {
        let mut readers = DeviceList::NONE;
        readers.add(Device {
            kind: DeviceKind::BoardCard(card::clock_khz()),
            ports: [PortRange::NONE; Device::PORTS],
            memory: Some((CARD as u64, PAGE_SIZE)),
            irq: CARD_IRQ,
        });
        readers
    }

    fn screen(&self) -> Option<Device> {
        let screen = self.boot_info.framebuffer?;
        Some(Device {
            kind: DeviceKind::Screen(screen),
            ports: [PortRange::NONE; Device::PORTS],
            memory: Some((screen.addr, screen.bytes())),
            irq: 0,
        })
    }

    fn blitter(&self) -> Option<Device> {
        None
    }

    /// Keyboards and mice are all connected with USB.
    fn input_devices(&self) -> DeviceList {
        DeviceList::NONE
    }

    /// The board has no clock that runs without power: the time comes from the network.
    fn clock(&self) -> Device {
        Device {
            kind: DeviceKind::Clock,
            ports: [PortRange::NONE; Device::PORTS],
            memory: None,
            irq: 0,
        }
    }

    fn firmware(&self) -> DeviceList {
        DeviceList::NONE
    }

    fn describe(&self, out: &mut dyn fmt::Write) -> fmt::Result {
        writeln!(out, "board {}", self.info.name)
    }

    fn halt_forever(&self) -> ! {
        loop {
            // SAFETY: the core sleeps until something happens.
            unsafe { asm!("wfe", options(nomem, nostack, preserves_flags)) };
        }
    }
}
