//! What every network card offers.

/// Largest Ethernet frame without its checksum, rounded up.
pub const FRAME: usize = 1536;

pub trait Card {
    /// Its address. Zero while there is no adapter, for those that can be plugged in.
    fn mac(&mut self) -> [u8; 6];
    /// Whether a cable connects the card to something.
    fn link(&mut self) -> bool;
    /// Whether it can take a frame now, for those that say so.
    fn has_room(&mut self) -> bool {
        true
    }
    /// Sends a frame of at most [`FRAME`] bytes, without its checksum.
    fn send(&mut self, frame: &[u8]);
    /// Copies the next received frame into `out` and returns its length.
    fn receive(&mut self, out: &mut [u8; FRAME]) -> Option<usize>;
}
