//! Memory with which the network server and the USB driver give each other Ethernet frames. They use it
//! at the same time: in each queue, one of them only writes and the other one only takes.

use core::cell::UnsafeCell;
use core::ops::Deref;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};

use libdelta::delta_abi::errno;
use libdelta::{Result, Shm};

/// Largest Ethernet frame without its checksum, rounded up.
pub const FRAME: usize = 1536;
const PLACES: usize = 32;

/// Above the address of the adapter in [`Frames::state`].
const CONNECTED: u64 = 1 << 48;

#[repr(C)]
pub struct Queue {
    /// Frames since the start.
    written: AtomicU32,
    taken: AtomicU32,
    lengths: [AtomicU32; PLACES],
    frames: [UnsafeCell<[u8; FRAME]>; PLACES],
}

impl Queue {
    fn waiting(&self) -> usize {
        let written = self.written.load(Ordering::Acquire);
        written.wrapping_sub(self.taken.load(Ordering::Acquire)) as usize
    }

    pub fn is_full(&self) -> bool {
        self.waiting() >= PLACES
    }

    /// Adds a frame, if there is room. Returns whether the other side has taken all the others, so
    /// that it may be waiting.
    pub fn put(&self, frame: &[u8]) -> bool {
        if self.is_full() || frame.len() > FRAME {
            return false;
        }
        let number = self.written.load(Ordering::Relaxed);
        let place = number as usize % PLACES;
        // SAFETY: the other side only looks at places before `written`, and has taken what was here.
        unsafe { (&mut *self.frames[place].get())[..frame.len()].copy_from_slice(frame) };
        self.lengths[place].store(frame.len() as u32, Ordering::Relaxed);
        self.written
            .store(number.wrapping_add(1), Ordering::Release);
        // Either we see that the other side has taken everything, or it sees the new frame.
        fence(Ordering::SeqCst);
        self.taken.load(Ordering::Relaxed) == number
    }

    /// Copies the next frame, if there is one, and returns its length.
    pub fn take(&self, out: &mut [u8; FRAME]) -> Option<usize> {
        fence(Ordering::SeqCst);
        if self.waiting() == 0 {
            return None;
        }
        let number = self.taken.load(Ordering::Relaxed);
        let place = number as usize % PLACES;
        let length = self.lengths[place].load(Ordering::Relaxed);
        let length = (length as usize).min(FRAME);
        // SAFETY: the other side does not write here before `taken` says that we are done.
        let frame = unsafe { &*self.frames[place].get() };
        out[..length].copy_from_slice(&frame[..length]);
        self.taken.store(number.wrapping_add(1), Ordering::Release);
        Some(length)
    }
}

#[repr(C)]
pub struct Frames {
    state: AtomicU64,
    pub received: Queue,
    pub to_send: Queue,
}

impl Frames {
    /// The address of the adapter, and whether a cable is connected.
    pub fn adapter(&self) -> Option<([u8; 6], bool)> {
        let state = self.state.load(Ordering::Relaxed);
        let [a, b, c, d, e, f, _, _] = state.to_le_bytes();
        (state != 0).then_some(([a, b, c, d, e, f], state & CONNECTED != 0))
    }

    /// Tells what [`Self::adapter`] says.
    pub fn set_adapter(&self, adapter: Option<([u8; 6], bool)>) {
        let state = adapter.map_or(0, |([a, b, c, d, e, f], connected)| {
            let flag = if connected { CONNECTED } else { 0 };
            u64::from_le_bytes([a, b, c, d, e, f, 0, 0]) | flag
        });
        self.state.store(state, Ordering::Relaxed);
    }
}

/// [`Frames`] in shared memory.
pub struct Shared(Shm);

impl Shared {
    /// Bytes of the memory, which must be zero at first.
    pub const BYTES: usize = size_of::<Frames>();

    pub fn new(memory: Shm) -> Result<Self> {
        match memory.len() >= Self::BYTES {
            true => Ok(Self(memory)),
            false => Err(errno::EINVAL),
        }
    }
}

impl Deref for Shared {
    type Target = Frames;

    fn deref(&self) -> &Frames {
        // SAFETY: the memory starts with a page and is large enough. All numbers are valid, and the
        // queues say who may use what.
        unsafe { &*self.0.as_ptr().cast::<Frames>() }
    }
}
