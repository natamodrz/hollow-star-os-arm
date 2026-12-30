//! Computers without a PS/2 controller, whose keyboards and mice all come from the USB driver.

use libtouch::Touchpad;

pub struct Controller;

/// What sends movements, with the size of its reports.
pub enum Device {
    Mouse(usize),
    #[expect(
        dead_code,
        reason = "matched by pointer.rs, never created without PS/2"
    )]
    Touchpad(Touchpad),
}

impl Controller {
    pub const EXISTS: bool = false;

    pub fn start(&mut self) -> Option<Device> {
        None
    }

    pub fn start_mouse(&mut self, _touchpad: bool) -> Device {
        Device::Mouse(3)
    }

    /// The next byte, and whether the pointer has sent it.
    pub fn input(&self) -> Option<(u8, bool)> {
        None
    }
}
