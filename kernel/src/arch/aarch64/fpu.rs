//! Registers of programs that the kernel itself never touches: floating point and vectors, and the
//! pointer to the variables of a thread. They are saved and restored on thread switches in
//! [`crate::sched`].

use core::arch::global_asm;

/// Registers `q0` to `q31`, `fpcr`, `fpsr` and `tpidr_el0`.
#[derive(Clone, Copy)]
#[repr(C, align(16))]
pub struct FpuState([u64; 68]);

impl FpuState {
    /// Clean state for a new user thread or `exec` image: rounding to the nearest number, no
    /// exceptions.
    pub const fn new() -> Self {
        Self([0; 68])
    }
}

unsafe extern "C" {
    fn fpu_save(to: *mut FpuState);
    fn fpu_restore(from: *const FpuState);
}

global_asm!(
    r#"
.arch_extension fp
.arch_extension simd
.section .text
.global fpu_save
fpu_save:
    stp     q0, q1, [x0]
    stp     q2, q3, [x0, #32]
    stp     q4, q5, [x0, #64]
    stp     q6, q7, [x0, #96]
    stp     q8, q9, [x0, #128]
    stp     q10, q11, [x0, #160]
    stp     q12, q13, [x0, #192]
    stp     q14, q15, [x0, #224]
    stp     q16, q17, [x0, #256]
    stp     q18, q19, [x0, #288]
    stp     q20, q21, [x0, #320]
    stp     q22, q23, [x0, #352]
    stp     q24, q25, [x0, #384]
    stp     q26, q27, [x0, #416]
    stp     q28, q29, [x0, #448]
    stp     q30, q31, [x0, #480]
    mrs     x1, fpcr
    str     x1, [x0, #512]
    mrs     x1, fpsr
    str     x1, [x0, #520]
    mrs     x1, tpidr_el0
    str     x1, [x0, #528]
    ret

.global fpu_restore
fpu_restore:
    ldp     q0, q1, [x0]
    ldp     q2, q3, [x0, #32]
    ldp     q4, q5, [x0, #64]
    ldp     q6, q7, [x0, #96]
    ldp     q8, q9, [x0, #128]
    ldp     q10, q11, [x0, #160]
    ldp     q12, q13, [x0, #192]
    ldp     q14, q15, [x0, #224]
    ldp     q16, q17, [x0, #256]
    ldp     q18, q19, [x0, #288]
    ldp     q20, q21, [x0, #320]
    ldp     q22, q23, [x0, #352]
    ldp     q24, q25, [x0, #384]
    ldp     q26, q27, [x0, #416]
    ldp     q28, q29, [x0, #448]
    ldp     q30, q31, [x0, #480]
    ldr     x1, [x0, #512]
    msr     fpcr, x1
    ldr     x1, [x0, #520]
    msr     fpsr, x1
    ldr     x1, [x0, #528]
    msr     tpidr_el0, x1
    ret
.arch_extension nosimd
.arch_extension nofp
"#
);

/// Every ARM64 processor of the system has them, and `boot` lets programs use them. Returns their
/// name for the start messages.
pub fn init_bsp() -> &'static str {
    init_cpu();
    "FP+Advanced SIMD"
}

pub fn init_cpu() {
    reset_current();
}

/// Saves the calling CPU's live registers into `dst`.
///
/// # Safety
///
/// `dst` must point to a writable [`FpuState`] not accessed concurrently.
pub unsafe fn save(dst: *mut FpuState) {
    // SAFETY: guaranteed by the caller.
    unsafe { fpu_save(dst) };
}

/// Restores the registers on the calling CPU from `src`.
///
/// # Safety
///
/// `src` must point to a valid [`FpuState`].
pub unsafe fn restore(src: *const FpuState) {
    // SAFETY: guaranteed by the caller.
    unsafe { fpu_restore(src) };
}

/// Captures the current thread's live registers (used by `fork`).
pub fn capture_current() -> FpuState {
    let mut state = FpuState::new();
    // SAFETY: `state` is ours. If another thread runs meanwhile, it gives the registers back.
    unsafe { save(&mut state) };
    state
}

/// Restores captured registers onto the current CPU (used by `fork` child entry).
pub fn load_current(state: &FpuState) {
    // SAFETY: a reference is valid; as in `capture_current`.
    unsafe { restore(state) };
}

/// Resets the registers of the current thread to a clean initial state (used by `exec`).
pub fn reset_current() {
    load_current(&FpuState::new());
}
