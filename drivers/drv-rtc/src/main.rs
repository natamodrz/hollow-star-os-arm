#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]

//! Date and time (`svc.clock`): from the clock of a PC with its battery, or counted on boards without
//! one. Runs in Ring 3.

use libdelta::delta_abi::{
    ClockPacket, IpcMessage, MSG_CLOCK_ACK, MSG_CLOCK_SET, MSG_CLOCK_SYNC_INFO, SVC_CLOCK,
    pack_msg, unpack_msg,
};
use libdelta::{
    Result, port_create, port_recv, port_reply, service_register, unix_time, uptime_ms,
};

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
    let mut seconds = Seconds::default();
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
                Some(time) => {
                    let mut reply = pack_msg(MSG_CLOCK_ACK, &time);
                    reply.flags = seconds.part(unix_time(&time) * 1000, uptime_ms() as i64);
                    reply
                }
                None => IpcMessage::new(MSG_CLOCK_ACK),
            },
        };
        let _ = port_reply(&msg, &reply);
    }
}

/// When the seconds of the clock begin. The chip does not say it, but every look at it gives two
/// limits for the difference between its time and the uptime, which come closer to each other.
#[derive(Default)]
struct Seconds {
    /// The time of day minus the uptime is at least this, and what programs get. It only grows, so
    /// that the time never goes back.
    least: i64,
    most: i64,
}

impl Seconds {
    /// The milliseconds since the second `chip` (in ms) began, at the uptime `up`.
    fn part(&mut self, chip: i64, up: i64) -> u32 {
        let (least, most) = (chip - up, chip + 999 - up);
        (self.least, self.most) = (self.least.max(least), self.most.min(most));
        if self.least > self.most {
            // The first look, a clock that was set, or one that goes slower than the uptime.
            let near = self.least - most < 500 && self.least >= most;
            (self.least, self.most) = if near { (most, most) } else { (least, most) };
        }
        (self.least - least).clamp(0, 999) as u32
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
