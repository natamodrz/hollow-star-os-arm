#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]

//! Serial port server (`svc.uart`) for the 16550 of PCs and the PL011 of ARM boards. Runs in Ring 3
//! and can reach only the registers of its own device.

use libdelta::delta_abi::{
    IPC_MAX_DATA, IpcMessage, MSG_IRQ_NOTIFY, MSG_UART_ACK, MSG_UART_LOG, MSG_UART_READ,
    MSG_UART_WRITE, SVC_UART, UART_READ_WAIT,
};
use libdelta::{
    irq_ack, irq_bind, port_create, port_recv, port_reply, service_register, uart_info, vm_allocate,
};

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod ns16550;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
use ns16550::Uart;

#[cfg(target_arch = "aarch64")]
mod pl011;
#[cfg(target_arch = "aarch64")]
use pl011::Uart;

/// Typed characters nobody has read yet. Drops new ones when full.
struct Input {
    bytes: [u8; 256],
    start: usize,
    len: usize,
}

impl Input {
    fn push(&mut self, byte: u8) {
        if self.len < self.bytes.len() {
            self.bytes[(self.start + self.len) % self.bytes.len()] = byte;
            self.len += 1;
        }
    }

    fn pop(&mut self) -> Option<u8> {
        let byte = self.bytes[self.start];
        self.len = self.len.checked_sub(1)?;
        self.start = (self.start + 1) % self.bytes.len();
        Some(byte)
    }
}

fn answer(request: &IpcMessage, input: Option<u8>) {
    let reply = IpcMessage::from_bytes(MSG_UART_ACK, input.as_slice());
    let _ = port_reply(request, &reply);
}

/// The last output, for the automatic tests on computers without a serial port.
const LOG: usize = 48 * 1024;

struct Log {
    bytes: [u8; LOG],
    /// All bytes ever written.
    written: usize,
}

impl Log {
    fn keep(&mut self, byte: u8) {
        self.bytes[self.written % LOG] = byte;
        self.written += 1;
    }

    /// Copies kept bytes from `offset` on, oldest first.
    fn read(&self, offset: usize, out: &mut [u8]) -> usize {
        let kept = self.written.min(LOG);
        let first = self.written - kept;
        let count = kept.saturating_sub(offset).min(out.len());
        for (i, byte) in out[..count].iter_mut().enumerate() {
            *byte = self.bytes[(first + offset + i) % LOG];
        }
        count
    }
}

#[unsafe(no_mangle)]
fn delta_main() -> usize {
    serve().map_or(1, |()| 0)
}

fn serve() -> libdelta::Result<()> {
    let info = uart_info()?;
    let uart = Uart::new(&info);
    let port = port_create(16)?;
    let has_uart = uart.present();
    if has_uart {
        irq_bind(port, info.irq_num)?;
        uart.interrupt_on_input();
    }
    service_register(SVC_UART, port)?;

    let mut input = Input {
        bytes: [0; 256],
        start: 0,
        len: 0,
    };
    let mut reader: Option<IpcMessage> = None;
    let memory = vm_allocate(size_of::<Log>().div_ceil(4096))?;
    // SAFETY: the new pages belong to nobody else, and an empty log is all zero.
    let log = unsafe { &mut *memory.cast::<Log>() };
    loop {
        let msg = port_recv(port)?;
        match msg.tag {
            MSG_IRQ_NOTIFY => {
                // Bound reads per IRQ (16550 FIFO is 16 bytes) so a floating or stuck UART line
                // can never spin 100% of a CPU core.
                for _ in 0..64 {
                    let Some(byte) = uart.input() else {
                        break;
                    };
                    input.push(byte);
                }
                irq_ack(info.irq_num)?;
                if input.len > 0
                    && let Some(reader) = reader.take()
                {
                    answer(&reader, input.pop());
                }
            }
            MSG_UART_WRITE => {
                for &byte in msg.payload() {
                    log.keep(byte);
                    if byte == b'\n' {
                        uart.output(b'\r');
                    }
                    uart.output(byte);
                }
                let mut reply = IpcMessage::new(MSG_UART_ACK);
                reply.len = msg.payload().len() as u32;
                let _ = port_reply(&msg, &reply);
            }
            MSG_UART_READ if msg.flags & UART_READ_WAIT != 0 && input.len == 0 => {
                // Only one reader can wait. The previous one gets an empty answer.
                if let Some(previous) = reader.replace(msg) {
                    answer(&previous, None);
                }
            }
            MSG_UART_READ => answer(&msg, input.pop()),
            MSG_UART_LOG => {
                let offset = msg.data[..8].try_into().map_or(0, u64::from_le_bytes) as usize;
                let mut part = [0; IPC_MAX_DATA];
                let count = log.read(offset, &mut part);
                let _ = port_reply(&msg, &IpcMessage::from_bytes(MSG_UART_ACK, &part[..count]));
            }
            _ => answer(&msg, None),
        }
    }
}
