//! Boards without a battery: the time that was set (by NTP), and what has passed since.

use libdelta::delta_abi::ClockPacket;
use libdelta::uptime_ms;
use libdelta_ui::settings::{clock_to_unix, unix_to_clock};

pub struct Clock {
    /// Seconds since 1970 at the start of the computer.
    start: Option<i64>,
}

impl Clock {
    pub const fn new() -> Self {
        Self { start: None }
    }

    /// `None` until the time is set.
    pub fn time(&self) -> Option<ClockPacket> {
        Some(unix_to_clock(self.start? + seconds()))
    }

    pub fn set(&mut self, time: &ClockPacket) {
        self.start = Some(clock_to_unix(*time) - seconds());
    }
}

/// Since the start of the computer.
fn seconds() -> i64 {
    (uptime_ms() / 1000) as i64
}
