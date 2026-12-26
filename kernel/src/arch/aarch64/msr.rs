//! The registers that the kernel console can change on PCs do not exist here.

pub fn read(_number: u32) -> Option<u64> {
    None
}

/// # Safety
///
/// None: it does nothing.
pub unsafe fn write(_number: u32, _value: u64) -> Option<()> {
    None
}

pub fn control(_number: u64) -> Option<usize> {
    None
}
