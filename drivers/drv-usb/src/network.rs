//! Network adapters: those that follow the standard (CDC-ECM), and LAN95xx, which is also the network
//! chip of the Raspberry Pi 3B. The network server (`svc.net`) uses their frames.
//!
//! What the registers of LAN95xx mean comes from the `smsc` driver of FreeBSD (BSD-2-Clause, Copyright
//! 2012 Ben Gray). The code is our own.

use libdelta::delta_abi::{IpcMessage, MSG_USB_WAKE, SVC_NET, errno};
use libdelta::{Result, port_try_send, println, service_lookup, sleep, uptime_ms};

use crate::frames::{FRAME, Shared};
use crate::host::{DISK_MS, Endpoint, FRAME_ROOM, Host, Token};

const TO_DEVICE: u8 = 0x40;
const FROM_DEVICE: u8 = 0xC0;
const TO_ENDPOINT: u8 = 2;
const CLASS_TO_INTERFACE: u8 = 0x21;
const CLEAR_FEATURE: u8 = 1;
const GET_DESCRIPTOR: u8 = 6;
const SET_INTERFACE: u8 = 11;
const STRING: u8 = 3;

/// How often the cable is looked at.
const LINK_MS: u64 = 500;
/// Frames at once, so that a busy network does not stop the mouse.
const AT_ONCE: usize = 32;
const MAX_ERRORS: u8 = 20;
/// Largest number of bytes that adapters want before a frame.
const HEADER: usize = 8;

/// The network server, which gave us the memory.
pub struct Link {
    frames: Shared,
    /// Address for adapters without one.
    address: [u8; 6],
    /// Our port, for interrupts.
    port: usize,
    server: Option<usize>,
}

impl Link {
    pub fn new(frames: Shared, address: [u8; 6], port: usize) -> Self {
        Self {
            frames,
            address,
            port,
            server: None,
        }
    }

    fn wake(&mut self) {
        if self.server.is_none() {
            self.server = service_lookup(SVC_NET).ok();
        }
        if let Some(server) = self.server {
            let _ = port_try_send(server, &IpcMessage::new(MSG_USB_WAKE));
        }
    }

    /// Tells the server which adapter there is, and whether it has a cable.
    pub fn set_adapter(&mut self, adapter: Option<([u8; 6], bool)>) {
        if self.frames.adapter() != adapter {
            self.frames.set_adapter(adapter);
            self.wake();
        }
    }
}

enum Kind {
    Standard {
        /// Number of the text with its address.
        address: u8,
        control: u8,
        data: u8,
        /// The variant of the interface for data that has endpoints.
        variant: u8,
    },
    Lan95 {
        connected: bool,
        next_look: u64,
    },
}

pub struct Adapter {
    kind: Kind,
    commands: Endpoint,
    from: Endpoint,
    to: Endpoint,
    from_toggle: bool,
    to_toggle: bool,
    listening: bool,
    errors: u8,
    /// Once it has been started.
    address: Option<[u8; 6]>,
}

/// Whether the configuration has a standard network adapter.
pub fn is_standard(configuration: &[u8]) -> bool {
    parts(configuration).any(|part| matches!(part, [_, 4, _, _, _, 2, 6, ..]))
}

/// The descriptors after the first one.
fn parts(mut rest: &[u8]) -> impl Iterator<Item = &[u8]> {
    core::iter::from_fn(move || {
        let size = usize::from(*rest.first()?);
        let (part, next) = rest.split_at_checked(size).filter(|_| size >= 2)?;
        rest = next;
        Some(part)
    })
}

impl Adapter {
    /// Looks for an adapter in the configuration of a device.
    pub fn find(
        (vendor, product): (u16, u16),
        configuration: &[u8],
        commands: Endpoint,
    ) -> Option<Self> {
        const SMSC: u16 = 0x0424;
        const LAN95: [u16; 12] = [
            0x9500, 0x9505, 0x9530, 0x9730, 0x9900, 0x9901, 0x9902, 0x9903, 0x9904, 0x9E00, 0x9E01,
            0xEC00,
        ];
        let standard = is_standard(configuration);
        if !standard && !(vendor == SMSC && LAN95.contains(&product)) {
            return None;
        }
        let (mut address, mut control, mut interface, mut variant) = (0, 0, 0, 0);
        let (mut from, mut to) = (None, None);
        for part in parts(configuration) {
            match *part {
                [_, 4, number, other, _, class, subclass, ..] => {
                    if (class, subclass) == (2, 6) {
                        control = number;
                    }
                    (interface, variant) = (number, other);
                }
                // What the adapter says about its network.
                [_, 0x24, 0x0F, text, ..] => address = text,
                [_, 5, number, 2, low, high, ..] => {
                    let endpoint = Endpoint {
                        number: number & 0xF,
                        packet: (u16::from_le_bytes([low, high]) & 0x7FF).clamp(8, 512),
                        ..commands
                    };
                    let place = if number & 0x80 != 0 {
                        &mut from
                    } else {
                        &mut to
                    };
                    place.get_or_insert(endpoint);
                    if from.is_some() && to.is_some() {
                        break;
                    }
                }
                _ => {}
            }
        }
        let kind = match standard {
            true => Kind::Standard {
                address,
                control,
                data: interface,
                variant,
            },
            false => Kind::Lan95 {
                connected: false,
                next_look: 0,
            },
        };
        Some(Self {
            kind,
            commands,
            from: from?,
            to: to?,
            from_toggle: false,
            to_toggle: false,
            listening: false,
            errors: 0,
            address: None,
        })
    }

    pub fn device(&self) -> u8 {
        self.commands.address
    }

    /// Gives and takes all frames that there are. Called often.
    pub fn exchange(&mut self, host: &mut impl Host, link: &mut Link) {
        if self.errors > MAX_ERRORS {
            return;
        }
        let address = match self.address {
            Some(address) => address,
            None => match self.start(host, link.address) {
                Ok(address) => {
                    self.address = Some(address);
                    println!("[usb]    Network adapter");
                    address
                }
                Err(_) => {
                    // Not again and again.
                    self.errors += MAX_ERRORS / 3;
                    return;
                }
            },
        };
        let connected = self.is_connected(host);
        link.set_adapter(Some((address, connected)));
        // The answers come soon after.
        self.send(host, link);
        self.receive(host, link);
    }

    fn receive(&mut self, host: &mut impl Host, link: &mut Link) {
        let mut data = [0; FRAME_ROOM];
        let mut wake = false;
        for _ in 0..AT_ONCE {
            if !self.listening {
                // The server tells us when there is room again.
                if link.frames.received.is_full() {
                    break;
                }
                if host
                    .listen(&self.from, self.from_toggle, link.port)
                    .is_err()
                {
                    self.errors = MAX_ERRORS + 1;
                    link.set_adapter(None);
                    break;
                }
                self.listening = true;
            }
            let Some(result) = host.heard(&mut data) else {
                break;
            };
            self.listening = false;
            let Ok(bytes) = result else {
                self.errors += 1;
                self.from_toggle = false;
                self.reset(host, self.from.number | 0x80);
                break;
            };
            self.errors = 0;
            // A shorter packet or an empty one is the last one.
            let packets = bytes / usize::from(self.from.packet) + usize::from(bytes < FRAME_ROOM);
            self.from_toggle ^= packets % 2 == 1;
            match self.kind {
                Kind::Standard { .. } => {
                    wake |= bytes > 0 && link.frames.received.put(&data[..bytes]);
                }
                Kind::Lan95 { .. } => {
                    lan95_frames(&data[..bytes], |frame| {
                        wake |= link.frames.received.put(frame);
                    });
                }
            }
        }
        if wake {
            link.wake();
        }
    }

    fn send(&mut self, host: &mut impl Host, link: &Link) {
        let mut data = [0; HEADER + FRAME];
        for _ in 0..AT_ONCE {
            let (header, frame) = data.split_first_chunk_mut::<HEADER>().expect("constant");
            let frame = frame.first_chunk_mut::<FRAME>().expect("constant");
            let Some(length) = link.frames.to_send.take(frame) else {
                break;
            };
            let data = match self.kind {
                Kind::Standard { .. } => &mut data[HEADER..HEADER + length],
                Kind::Lan95 { .. } => {
                    const WHOLE_FRAME: u32 = 1 << 13 | 1 << 12;
                    let length = length as u32;
                    let words = u64::from(length) << 32 | u64::from(length | WHOLE_FRAME);
                    *header = words.to_le_bytes();
                    &mut data[..HEADER + length as usize]
                }
            };
            if self.send_one(host, data).is_err() {
                self.errors += 1;
                self.to_toggle = false;
                self.reset(host, self.to.number);
                break;
            }
        }
    }

    fn send_one(&mut self, host: &mut impl Host, data: &mut [u8]) -> Result<()> {
        host.transfer(&self.to, Token::Out, &mut self.to_toggle, data)?;
        // The device sees the end of a frame by a packet that is not full.
        if data.len().is_multiple_of(self.to.packet.into()) {
            host.packet(&self.to, Token::Out, self.to_toggle, 0, DISK_MS)?;
            self.to_toggle = !self.to_toggle;
        }
        Ok(())
    }

    /// After an error, the endpoint starts anew.
    fn reset(&self, host: &mut impl Host, endpoint: u8) {
        let request = [TO_ENDPOINT, CLEAR_FEATURE, 0, 0, endpoint, 0, 0, 0];
        let _ = host.request(&self.commands, request, &mut []);
    }

    /// Prepares the adapter and returns its address.
    fn start(&mut self, host: &mut impl Host, other: [u8; 6]) -> Result<[u8; 6]> {
        match self.kind {
            Kind::Standard {
                address,
                control,
                data,
                variant,
            } => {
                const SET_FILTER: u8 = 0x43;
                /// Frames for this computer, for all, and for groups.
                const FILTER: u8 = 1 << 1 | 1 << 2 | 1 << 3;
                let request = [1, SET_INTERFACE, variant, 0, data, 0, 0, 0];
                host.request(&self.commands, request, &mut [])?;
                // Not all of them know this.
                let request = [CLASS_TO_INTERFACE, SET_FILTER, FILTER, 0, control, 0, 0, 0];
                let _ = host.request(&self.commands, request, &mut []);
                Ok(self.read_address(host, address).unwrap_or(other))
            }
            Kind::Lan95 { .. } => self.start_lan95(host, other),
        }
    }

    /// Reads the address of a standard adapter: a text of 12 hexadecimal digits.
    fn read_address(&self, host: &mut impl Host, text: u8) -> Option<[u8; 6]> {
        const ENGLISH: [u8; 2] = 0x0409u16.to_le_bytes();
        const BYTES: usize = 2 + 12 * 2;
        if text == 0 {
            return None;
        }
        let mut data = [0; BYTES];
        let [low, high] = ENGLISH;
        let request = [
            0x80,
            GET_DESCRIPTOR,
            text,
            STRING,
            low,
            high,
            BYTES as u8,
            0,
        ];
        host.request(&self.commands, request, &mut data).ok()?;
        let mut address = [0; 6];
        for (byte, digits) in address.iter_mut().zip(data[2..].as_chunks::<4>().0) {
            let digit = |letter: u8| char::from(letter).to_digit(16).map(|digit| digit as u8);
            *byte = digit(digits[0])? << 4 | digit(digits[2])?;
        }
        is_address(address).then_some(address)
    }

    fn is_connected(&mut self, host: &mut impl Host) -> bool {
        match self.kind {
            Kind::Standard { .. } => true,
            Kind::Lan95 {
                connected,
                next_look,
            } => {
                let now = uptime_ms();
                if now < next_look {
                    return connected;
                }
                let connected = self.check_cable(host, connected).unwrap_or(connected);
                self.kind = Kind::Lan95 {
                    connected,
                    next_look: uptime_ms() + LINK_MS,
                };
                connected
            }
        }
    }
}

/// Whether it can be the address of one computer.
fn is_address(address: [u8; 6]) -> bool {
    address != [0; 6] && address[0] & 1 == 0
}

// Registers of LAN95xx.
const EVENTS: u8 = 0x08;
const SENDER: u8 = 0x10;
const SETTINGS: u8 = 0x14;
const POWER: u8 = 0x20;
const LIGHTS: u8 = 0x24;
const PAUSES: u8 = 0x2C;
const BURST: u8 = 0x38;
const DELAY: u8 = 0x6C;
const NETWORK: u16 = 0x100;
const ADDRESS_HIGH: u16 = 0x104;
const ADDRESS_LOW: u16 = 0x108;
const CABLE: u16 = 0x114;
const CABLE_DATA: u16 = 0x118;
const FLOW: u16 = 0x11C;

const RECEIVE: u32 = 1 << 2;
const SEND: u32 = 1 << 3;
/// Both sides send at the same time, so its own frames do not come back.
const BOTH_WAYS: u32 = 1 << 20;
const HEARS_ITSELF: u32 = 1 << 23;

// Registers of the part with the cable, which are the same in all network chips.
const CONTROL: u32 = 0;
const STATE: u32 = 1;
const OFFER: u32 = 4;
const PARTNER: u32 = 5;

/// Finds the frames in what a LAN95xx sent.
fn lan95_frames(mut data: &[u8], mut found: impl FnMut(&[u8])) {
    const CHECKSUM: usize = 4;
    const BROKEN: u32 = 1 << 15;
    while let Some((state, rest)) = data.split_first_chunk() {
        let state = u32::from_le_bytes(*state);
        let length = (state >> 16 & 0x3FFF) as usize;
        let Some(frame) = rest.get(..length) else {
            return;
        };
        if state & BROKEN == 0 && (CHECKSUM + 1..=FRAME).contains(&length) {
            found(&frame[..length - CHECKSUM]);
        }
        // Another one would start with a multiple of four bytes.
        data = rest.get(length.next_multiple_of(4)..).unwrap_or_default();
    }
}

impl Adapter {
    fn read(&self, host: &mut impl Host, register: impl Into<u16>) -> Result<u32> {
        const READ: u8 = 0xA1;
        let [low, high] = register.into().to_le_bytes();
        let mut data = [0; 4];
        let request = [FROM_DEVICE, READ, 0, 0, low, high, 4, 0];
        host.request(&self.commands, request, &mut data)?;
        Ok(u32::from_le_bytes(data))
    }

    fn write(&self, host: &mut impl Host, register: impl Into<u16>, value: u32) -> Result<()> {
        const WRITE: u8 = 0xA0;
        let [low, high] = register.into().to_le_bytes();
        let request = [TO_DEVICE, WRITE, 0, 0, low, high, 4, 0];
        host.request(&self.commands, request, &mut value.to_le_bytes())
    }

    /// Waits until the bits are 0.
    fn wait_for(&self, host: &mut impl Host, register: impl Into<u16>, bits: u32) -> Result<()> {
        const TRIES: usize = 100;
        let register = register.into();
        for _ in 0..TRIES {
            if self.read(host, register)? & bits == 0 {
                return Ok(());
            }
            sleep(1);
        }
        Err(errno::EIO)
    }

    /// Reads or writes a register of the part with the cable.
    fn cable(&self, host: &mut impl Host, register: u32, value: Option<u32>) -> Result<u32> {
        const BUSY: u32 = 1 << 0;
        const WRITE: u32 = 1 << 1;
        /// Number of the part that is in the chip.
        const INSIDE: u32 = 1 << 11;
        self.wait_for(host, CABLE, BUSY)?;
        if let Some(value) = value {
            self.write(host, CABLE_DATA, value)?;
        }
        let way = if value.is_some() { WRITE } else { 0 };
        self.write(host, CABLE, INSIDE | register << 6 | way | BUSY)?;
        self.wait_for(host, CABLE, BUSY)?;
        Ok(self.read(host, CABLE_DATA)? & 0xFFFF)
    }

    fn start_lan95(&mut self, host: &mut impl Host, other: [u8; 6]) -> Result<[u8; 6]> {
        const RESET: u32 = 1 << 3;
        const RESET_CABLE: u32 = 1 << 4;
        /// Has no answer while there is no frame, instead of an empty one.
        const WAIT: u32 = 1 << 12;
        /// Several frames at once, and room before each.
        const TOGETHER: u32 = 1 << 5 | 1 << 1 | 3 << 9;
        const ALL_LIGHTS: u32 = 1 << 24 | 1 << 20 | 1 << 16;
        const USUAL_PAUSES: u32 = 0x00F8_30A1;
        const USUAL_DELAY: u32 = 0x2000;
        const SENDER_ON: u32 = 1 << 2;
        const RESTART: u32 = 1 << 15;
        /// 10 and 100 Mbit/s, one way at a time or both.
        const ALL_SPEEDS: u32 = 0xF << 5 | 1;
        const ASK_PARTNER: u32 = 1 << 12 | 1 << 9;

        self.write(host, SETTINGS, RESET)?;
        self.wait_for(host, SETTINGS, RESET)?;
        self.write(host, POWER, RESET_CABLE)?;
        self.wait_for(host, POWER, RESET_CABLE)?;

        // Some have a memory with their address, which they read after the reset.
        let low = self.read(host, ADDRESS_LOW)?.to_le_bytes();
        let high = self.read(host, ADDRESS_HIGH)?.to_le_bytes();
        let own = [low[0], low[1], low[2], low[3], high[0], high[1]];
        let address = if is_address(own) { own } else { other };
        let [a, b, c, d, e, f] = address;
        self.write(host, ADDRESS_LOW, u32::from_le_bytes([a, b, c, d]))?;
        self.write(host, ADDRESS_HIGH, u32::from_le_bytes([e, f, 0, 0]))?;

        let settings = self.read(host, SETTINGS)?;
        self.write(host, SETTINGS, settings & !TOGETHER | WAIT)?;
        self.write(host, BURST, 0)?;
        self.write(host, DELAY, USUAL_DELAY)?;
        self.write(host, EVENTS, u32::MAX)?;
        self.write(host, LIGHTS, ALL_LIGHTS)?;
        self.write(host, FLOW, 0)?;
        self.write(host, PAUSES, USUAL_PAUSES)?;

        self.cable(host, CONTROL, Some(RESTART))?;
        for _ in 0..100 {
            if self.cable(host, CONTROL, None)? & RESTART == 0 {
                break;
            }
            sleep(1);
        }
        self.cable(host, OFFER, Some(ALL_SPEEDS))?;
        self.cable(host, CONTROL, Some(ASK_PARTNER))?;

        self.write(host, NETWORK, HEARS_ITSELF | SEND | RECEIVE)?;
        self.write(host, SENDER, SENDER_ON)?;
        Ok(address)
    }

    /// Whether there is a cable. When one was plugged in, uses what both sides can do.
    fn check_cable(&self, host: &mut impl Host, was_connected: bool) -> Result<bool> {
        const CONNECTED: u32 = 1 << 2;
        const BOTH_WAYS_100: u32 = 1 << 8;
        const ONE_WAY_100: u32 = 1 << 7;
        const BOTH_WAYS_10: u32 = 1 << 6;
        // The first answer may be about a moment before.
        self.cable(host, STATE, None)?;
        let connected = self.cable(host, STATE, None)? & CONNECTED != 0;
        if connected && !was_connected {
            let common = self.cable(host, OFFER, None)? & self.cable(host, PARTNER, None)?;
            // The best that both know.
            let both_ways = common & BOTH_WAYS_100 != 0
                || common & (ONE_WAY_100 | BOTH_WAYS_10) == BOTH_WAYS_10;
            let others = self.read(host, NETWORK)? & !(BOTH_WAYS | HEARS_ITSELF);
            let way = if both_ways { BOTH_WAYS } else { HEARS_ITSELF };
            self.write(host, NETWORK, others | way)?;
        }
        Ok(connected)
    }
}
