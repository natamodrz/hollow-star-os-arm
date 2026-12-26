//! Where the kernel's stack begins when a program goes on. The processor has nothing like the I/O
//! ports of PCs.

use core::sync::atomic::{AtomicUsize, Ordering};

use hal_core::{Device, DeviceList, MAX_CPUS, PortRange};

/// Port ranges of one process, all of them empty.
pub type OpenPorts = [PortRange; Device::PORTS * DeviceList::MAX];
pub const NO_PORTS: OpenPorts = [PortRange::NONE; Device::PORTS * DeviceList::MAX];

static STACK_TOPS: [AtomicUsize; MAX_CPUS] = [const { AtomicUsize::new(0) }; MAX_CPUS];

/// Prepares CPU `cpu` for running a thread with this kernel stack. Call on that CPU with interrupts
/// disabled.
pub fn set_thread(cpu: usize, stack_top: usize, _ports: &OpenPorts) {
    STACK_TOPS[cpu].store(stack_top, Ordering::Relaxed);
}

/// End of the stack of the calling thread. Interrupts must be disabled.
pub fn stack_top() -> usize {
    STACK_TOPS[super::cpu_index()].load(Ordering::Relaxed)
}
