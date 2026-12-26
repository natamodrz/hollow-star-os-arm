//! The sound controllers of PCs.

use libdelta::delta_abi::{AUDIO_HDA, DmaPageInfo, errno};
use libdelta::{Result, println, sound_controller};

use crate::{Pages, ac97, hda};

pub const PAGES: usize = 8;
/// Numbers for one moment: both samples share one.
pub const WORDS: usize = 1;

pub enum Output {
    Ac97(ac97::Device),
    Hda(hda::Device),
}

impl Output {
    /// Byte of the ring that is played now.
    pub fn position(&mut self) -> usize {
        match self {
            Self::Ac97(device) => device.position(),
            Self::Hda(device) => device.position(),
        }
    }

    /// What the device plays for two samples.
    pub fn frame(&mut self, left: i16, right: i16) -> [u32; WORDS] {
        [u32::from(left as u16) | u32::from(right as u16) << 16]
    }

    /// Codec (0 for AC'97) and number of outputs.
    pub fn description(&self) -> (u32, u16) {
        match self {
            Self::Ac97(_) => (0, 1),
            Self::Hda(device) => (device.codec, device.outputs() as u16),
        }
    }

    /// Sends a command of a test program to the codec.
    pub fn ask(&mut self, command: u32) -> Result<u32> {
        match self {
            Self::Ac97(_) => Err(errno::ENODEV),
            Self::Hda(device) => device.ask(command),
        }
    }

    /// Returns whether headphones are plugged in, and silences the speakers if so.
    pub fn check_jack(&mut self) -> bool {
        match self {
            Self::Ac97(_) => false,
            Self::Hda(device) => device.check_jack(),
        }
    }
}

pub fn open(pages: &Pages, control: DmaPageInfo) -> Result<Output> {
    let mut index = 0;
    while let Ok(controller) = sound_controller(index) {
        index += 1;
        let opened = if controller.kind == AUDIO_HDA {
            hda::Device::open(controller.virt_base, pages, control).map(Output::Hda)
        } else {
            ac97::Device::open(controller.virt_base, pages, control).map(Output::Ac97)
        };
        match opened {
            Ok(output) => {
                let name = match output {
                    Output::Ac97(_) => "AC'97",
                    Output::Hda(_) => "HD Audio",
                };
                let (codec, outputs) = output.description();
                println!("[sound]  {name} is ready (codec {codec:08x}, {outputs} outputs)");
                return Ok(output);
            }
            Err(code) => println!("[sound]  Controller failed: error {code}"),
        }
    }
    Err(errno::ENODEV)
}
