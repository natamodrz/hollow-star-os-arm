#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]

//! USB keyboards, mice, disks, network adapters and hubs. Sends input to `svc.kbd`. The file server asks
//! for disks. The network server shares memory for frames, on boards where it needs an adapter.

mod bus;
mod ehci;
mod host;
mod i2c_hid;
mod input;
mod network;
mod ohci;
mod storage;
mod xhci;

#[path = "../../drv-net/src/frames.rs"]
mod frames;

/// The controller that only PCs have.
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[path = "uhci.rs"]
mod own;
/// The controller that only ARM boards have.
#[cfg(target_arch = "aarch64")]
#[path = "dwc2.rs"]
mod own;

use bus::Bus;
use core::fmt::{self, Write};

use ehci::Ehci;
use libdelta::delta_abi::{
    ControllerInfo, I2C_DW, IpcMessage, KbdDiagPacket, MSG_IRQ_NOTIFY, MSG_KBD_ACK, MSG_SD_ACK,
    MSG_SD_FLUSH, MSG_SD_INFO, MSG_SD_READ, MSG_SD_WRITE, MSG_USB_FRAMES, MSG_USB_WAKE, SVC_USB,
    SdIoPacket, USB_EHCI, USB_OHCI, USB_XHCI, errno, pack_msg, unpack_msg,
};
use libdelta::{
    Result, Shm, may_use_sectors, port_create, port_recv_timeout, port_reply, println,
    process_user, service_register, sleep, uptime_ms, usb_controller,
};
use libdelta_ui::Text;
use network::Link;
use ohci::Ohci;
use own::Own;
use xhci::Xhci;

const MAX_BUSES: usize = 8;
const TICK_MS: usize = 10;

#[expect(
    clippy::large_enum_variant,
    reason = "there are only a few and no heap"
)]
enum AnyBus {
    Own(Bus<Own>),
    Ohci(Bus<Ohci>),
    Ehci(Bus<Ehci>),
    Xhci(Bus<Xhci>),
}

/// Does the same with a bus of any kind.
macro_rules! with {
    ($bus:expr, $name:ident => $action:expr) => {
        match $bus {
            AnyBus::Own($name) => $action,
            AnyBus::Ohci($name) => $action,
            AnyBus::Ehci($name) => $action,
            AnyBus::Xhci($name) => $action,
        }
    };
}

#[unsafe(no_mangle)]
fn delta_main() -> usize {
    let mut buses = [const { None }; MAX_BUSES];
    let mut i2c_buses = [const { None }; MAX_BUSES];
    // Programs can ask here what is connected.
    let port = port_create(8).and_then(|port| service_register(SVC_USB, port).map(|()| port));
    let controllers = || (0..).map_while(|index| usb_controller(index).ok());
    // All memory is allocated first, because `init` compares free memory.
    let mut free = buses.iter_mut();
    let mut free_i2c = i2c_buses.iter_mut();
    for controller in controllers() {
        if controller.kind == I2C_DW {
            if let Ok(Some(dev)) = i2c_hid::Bus::open(controller.virt_base)
                && let Some(slot) = free_i2c.next()
            {
                *slot = Some(dev);
            }
            continue;
        }
        match open(&controller) {
            Ok(None) => {}
            Ok(opened) => {
                if let Some(bus) = free.next() {
                    *bus = opened;
                }
            }
            Err(code) => println!("[usb]    Controller failed: error {code}"),
        }
    }
    println!("[usb]    {} controllers", buses.iter().flatten().count());
    // Devices need time after they got power.
    sleep(100);
    let mut link = None;
    let mut next_tick = 0;
    loop {
        // Frames may come much more often than anything else.
        if link.is_none() || uptime_ms() >= next_tick {
            for bus in buses.iter_mut().flatten() {
                with!(bus, bus => bus.tick());
            }
            next_tick = uptime_ms() + TICK_MS as u64;
        }
        if let Some(link) = &mut link {
            for bus in buses.iter_mut().flatten() {
                with!(bus, bus => bus.exchange(link));
            }
        }
        for i2c in i2c_buses.iter_mut().flatten() {
            i2c.tick();
        }
        match port {
            Ok(port) => {
                if let Ok(msg) = port_recv_timeout(port, TICK_MS) {
                    match msg.tag {
                        MSG_USB_WAKE => {}
                        MSG_IRQ_NOTIFY => {
                            for bus in buses.iter_mut().flatten() {
                                if let Some(link) = &mut link {
                                    with!(bus, bus => bus.exchange(link));
                                }
                                with!(bus, bus => bus.interrupt_done());
                            }
                        }
                        MSG_USB_FRAMES => {
                            let opened = open_link(&msg, port);
                            let mut reply = IpcMessage::new(MSG_USB_FRAMES);
                            reply.flags = opened.as_ref().err().map_or(0, |code| *code as u32);
                            link = opened.ok().or(link);
                            let _ = port_reply(&msg, &reply);
                        }
                        MSG_SD_INFO | MSG_SD_READ | MSG_SD_WRITE | MSG_SD_FLUSH => {
                            use_disk(&msg, &mut buses);
                        }
                        _ => answer(&msg, &buses),
                    }
                }
            }
            Err(_) => sleep(TICK_MS),
        }
    }
}

/// Uses the memory of the network server.
fn open_link(msg: &IpcMessage, port: usize) -> Result<Link> {
    if process_user(msg.sender_pid as usize)? != 0 {
        return Err(errno::EPERM);
    }
    let [a, b, c, d, e, f, g, h, address @ ..] =
        *msg.payload().first_chunk::<14>().ok_or(errno::EINVAL)?;
    let id = u64::from_le_bytes([a, b, c, d, e, f, g, h]);
    let frames = frames::Shared::new(Shm::open(id as usize)?)?;
    Ok(Link::new(frames, address, port))
}

fn use_disk(msg: &IpcMessage, buses: &mut [Option<AnyBus>]) {
    let mut reply = IpcMessage::new(MSG_SD_ACK);
    if let Some(mut request) = unpack_msg::<SdIoPacket>(msg) {
        let mut buses = buses.iter_mut().flatten();
        let allowed = msg.tag == MSG_SD_INFO || may_use_sectors(msg.sender_pid);
        let result = if !allowed {
            Err(errno::EPERM)
        } else if request.status < 0 {
            // The number of a disk in the list of all disks.
            let mut left = -1 - request.status;
            let mut found = Err(errno::ENODEV);
            for bus in buses {
                with!(bus, bus => for number in bus.disks() {
                    if left == 0 {
                        request.count = number;
                        found = Ok(());
                    }
                    left -= 1;
                });
            }
            found
        } else {
            let answer = |bus: &mut AnyBus| with!(bus, bus => bus.use_disk(msg.tag, &mut request));
            buses.find_map(answer).unwrap_or(Err(errno::ENODEV))
        };
        request.status = result.err().unwrap_or(0) as i32;
        reply = pack_msg(MSG_SD_ACK, &request);
    }
    let _ = port_reply(msg, &reply);
}

/// Sends one line about the controllers and their devices.
fn answer(msg: &IpcMessage, buses: &[Option<AnyBus>]) {
    let mut reply = KbdDiagPacket::empty();
    if let Some(request) = unpack_msg::<KbdDiagPacket>(msg) {
        let mut text = Text::<80>::default();
        let mut line = |args: fmt::Arguments| {
            if reply.count == request.line {
                let _ = text.write_fmt(args);
            }
            reply.count = reply.count.saturating_add(1);
        };
        for bus in buses.iter().flatten() {
            match bus {
                AnyBus::Own(bus) => bus.describe(own::NAME, &mut line),
                AnyBus::Ohci(bus) => bus.describe("OHCI", &mut line),
                AnyBus::Ehci(bus) => bus.describe("EHCI", &mut line),
                AnyBus::Xhci(bus) => bus.describe("xHCI", &mut line),
            }
        }
        reply.line = request.line;
        reply.len = text.len() as u8;
        reply.text[..text.len()].copy_from_slice(text.as_bytes());
    }
    let _ = port_reply(msg, &pack_msg(MSG_KBD_ACK, &reply));
}

fn open(controller: &ControllerInfo) -> Result<Option<AnyBus>> {
    let registers = controller.virt_base;
    Ok(Some(match controller.kind {
        own::KIND => AnyBus::Own(Bus::new(Own::open(controller)?)),
        USB_OHCI => AnyBus::Ohci(Bus::new(Ohci::open(registers)?)),
        USB_EHCI => AnyBus::Ehci(Bus::new(Ehci::open(registers)?)),
        USB_XHCI => AnyBus::Xhci(Bus::new(Xhci::open(registers)?)),
        _ => return Ok(None),
    }))
}
