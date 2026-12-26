//! Computers without a PS/2 controller, whose keyboards and mice all come from the USB driver.

pub struct Controller;

/// What sends movements, with the size of its reports.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Device {
    Mouse(usize),
    Touchpad,
}

impl Controller {
    pub const EXISTS: bool = false;

    pub fn start(&self) -> Option<Device> {
        None
    }

    pub fn start_mouse(&self) -> Device {
        Device::Mouse(3)
    }

    /// The next byte, and whether the pointer has sent it.
    pub fn input(&self) -> Option<(u8, bool)> {
        None
    }
}
