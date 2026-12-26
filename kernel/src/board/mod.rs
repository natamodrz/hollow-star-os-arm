//! Board selection bridge connecting `kernel/` to `hal-core` implementations.

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod pc;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub use pc::*;

#[cfg(target_arch = "aarch64")]
mod raspi;
#[cfg(target_arch = "aarch64")]
pub use raspi::*;
