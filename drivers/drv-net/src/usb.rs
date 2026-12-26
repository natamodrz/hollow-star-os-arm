//! The network adapter of a board without a card of its own. The USB driver knows the device, and gives
//! and takes frames.

use libdelta::delta_abi::{
    ControllerInfo, IpcMessage, MSG_USB_FRAMES, MSG_USB_WAKE, SVC_USB, errno,
};
use libdelta::{Result, Shm, port_call, port_try_send, service_lookup, sleep, uptime_ms};

use crate::card::{Card, FRAME};
use crate::frames::Shared;

/// The USB driver starts at the same time.
const PATIENCE_MS: u64 = 10_000;

/// Offers the network of the adapter. Only returns if that fails.
pub fn serve(info: &ControllerInfo) -> Result<()> {
    crate::run(Usb::open(info.virt_base)?, info.kind)
}

struct Usb {
    frames: Shared,
    driver: usize,
    mac: [u8; 6],
}

impl Usb {
    /// `address` is for adapters that do not know their own.
    fn open(address: usize) -> Result<Self> {
        // Before anything that takes time, because `init` compares free memory.
        let memory = Shm::new(Shared::BYTES)?;
        let start = uptime_ms();
        let driver = loop {
            match service_lookup(SVC_USB) {
                Ok(port) => break port,
                Err(code) if uptime_ms() - start > PATIENCE_MS => return Err(code),
                Err(_) => sleep(10),
            }
        };
        memory.allow(driver)?;
        let mut data = [0; 14];
        data[..8].copy_from_slice(&(memory.id() as u64).to_le_bytes());
        data[8..].copy_from_slice(&(address as u64).to_le_bytes()[..6]);
        let reply = port_call(driver, &IpcMessage::from_bytes(MSG_USB_FRAMES, &data))?;
        if reply.tag != MSG_USB_FRAMES || reply.flags != 0 {
            return Err(errno::ENODEV);
        }
        Ok(Self {
            frames: Shared::new(memory)?,
            driver,
            mac: [0; 6],
        })
    }

    fn wake(&self) {
        let _ = port_try_send(self.driver, &IpcMessage::new(MSG_USB_WAKE));
    }
}

impl Card for Usb {
    fn mac(&mut self) -> [u8; 6] {
        if let Some((mac, _)) = self.frames.adapter() {
            self.mac = mac;
        }
        self.mac
    }

    fn link(&mut self) -> bool {
        self.frames.adapter().is_some_and(|(_, link)| link)
    }

    fn has_room(&mut self) -> bool {
        // Without an adapter, frames are lost as without a cable.
        !self.link() || !self.frames.to_send.is_full()
    }

    fn send(&mut self, frame: &[u8]) {
        if self.link() && self.frames.to_send.put(frame) {
            self.wake();
        }
    }

    fn receive(&mut self, out: &mut [u8; FRAME]) -> Option<usize> {
        let was_full = self.frames.received.is_full();
        let length = self.frames.received.take(out)?;
        if was_full {
            self.wake();
        }
        Some(length)
    }
}
