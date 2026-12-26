//! On boards, the picture keeps the size with which the computer started.

use libdelta::Result;
use libdelta::delta_abi::{ScreenInfo, errno};

pub fn set(_info: &mut ScreenInfo, _width: u32, _height: u32) -> Result<()> {
    Err(errno::ENODEV)
}
