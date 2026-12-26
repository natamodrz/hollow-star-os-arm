//! The picture, which the graphics processor scales to the connected screen.

use hal_core::FramebufferInfo;

use crate::mailbox;

/// Without a screen that says its size, or with a very small one.
const USUAL: [u32; 2] = [1280, 720];
const SMALLEST: [u32; 2] = [1024, 600];
/// More pixels take the processor too long.
const LARGEST: [u32; 2] = [1920, 1200];

pub fn open() -> Option<FramebufferInfo> {
    let is_good = |size: &[u32; 2]| {
        let sides = size.iter().zip(SMALLEST).zip(LARGEST);
        sides
            .into_iter()
            .all(|((side, smallest), largest)| (smallest..=largest).contains(side))
    };
    let [width, height] = mailbox::screen_size().filter(is_good).unwrap_or(USUAL);
    mailbox::screen(width, height)
}
