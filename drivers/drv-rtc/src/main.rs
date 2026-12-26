#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]

//! Date and time (`svc.clock`): from the clock of a PC with its battery, or counted on boards without
//! one. Runs in Ring 3.

use libdelta::delta_abi::{
    ClockPacket, IpcMessage, MSG_CLOCK_ACK, MSG_CLOCK_SET, MSG_CLOCK_SYNC_INFO, SVC_CLOCK,
    pack_msg, unpack_msg,
};
use libdelta::{Result, port_create, port_recv, port_reply, service_register};

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod cmos;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
use cmos::Clock;

#[cfg(target_arch = "aarch64")]
mod counted;
#[cfg(target_arch = "aarch64")]
use counted::Clock;

#[unsafe(no_mangle)]
fn delta_main() -> usize {
    serve().map_or(1, |()| 0)
}

fn serve() -> Result<()> {
    let port = port_create(8)?;
    service_register(SVC_CLOCK, port)?;
    let mut clock = Clock::new();
    let mut last_ntp_sync: Option<ClockPacket> = None;
    loop {
        let msg = port_recv(port)?;
        let reply = match msg.tag {
            MSG_CLOCK_SET => match unpack_msg::<ClockPacket>(&msg).filter(valid_clock) {
                Some(new_time) => {
                    clock.set(&new_time);
                    if msg.flags & 1 != 0 {
                        last_ntp_sync = Some(new_time);
                    }
                    let current = clock.time().unwrap_or(new_time);
                    pack_msg(MSG_CLOCK_ACK, &current)
                }
                None => IpcMessage::new(MSG_CLOCK_ACK),
            },
            MSG_CLOCK_SYNC_INFO => match last_ntp_sync {
                Some(synced) => pack_msg(MSG_CLOCK_ACK, &synced),
                None => IpcMessage::new(MSG_CLOCK_ACK),
            },
            _ => match clock.time() {
                Some(time) => pack_msg(MSG_CLOCK_ACK, &time),
                None => IpcMessage::new(MSG_CLOCK_ACK),
            },
        };
        let _ = port_reply(&msg, &reply);
    }
}

fn valid_clock(time: &ClockPacket) -> bool {
    let days = match time.month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let y = time.year;
            if y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400)) {
                29
            } else {
                28
            }
        }
        _ => return false,
    };
    (2000..=2099).contains(&time.year)
        && (1..=days).contains(&time.day)
        && time.hour < 24
        && time.minute < 60
        && time.second < 60
}
