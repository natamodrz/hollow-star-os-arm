//! Signal handlers on ARM64: the kernel saves the registers of the program in a [`Frame`] on its
//! stack and starts the handler code with `x0` = signal and `x1` = frame. `SignalReturn` puts the
//! registers back.

use delta_abi::signal::{Frame, SEGV, SIGNALED};

use super::exceptions::TrapFrame;
use crate::arch::paging::USER_END;
use crate::proc::{self, user};

/// Flags a program may change: negative, zero, carry, overflow. With nothing else set, it runs in
/// EL0 with interrupts on.
const USER_FLAGS: u64 = 0xF000_0000;

/// Before going back to a program: runs what its signals ask for, and starts a handler.
pub fn deliver(frame: &mut TrapFrame) {
    if !frame.is_user() || !crate::signal::waiting() {
        return;
    }
    crate::arch::enable_irqs();
    let Some(handler) = crate::signal::next() else {
        return;
    };
    let mut registers = [0; 34];
    registers[..31].copy_from_slice(&frame.x);
    registers[31..].copy_from_slice(&[frame.sp, frame.pc, frame.state]);
    let saved = Frame {
        registers,
        mask: handler.mask,
        _pad: 0,
    };
    let at = frame.sp.wrapping_sub(size_of::<Frame>() as u64) & !15;
    let me = proc::current();
    if user::write_value(me.space, at as usize, &saved).is_err() {
        proc::exit(SIGNALED | SEGV as usize);
    }
    frame.pc = handler.entry as u64;
    frame.sp = at;
    frame.x[0] = u64::from(handler.number);
    frame.x[1] = at;
}

/// `SignalReturn`: the registers from the frame at `x0`, with the state of the kernel's choice.
pub fn restore(frame: &mut TrapFrame) {
    let me = proc::current();
    let Ok(saved) = user::read_value::<Frame>(me.space, frame.x[0] as usize) else {
        proc::exit(SIGNALED | SEGV as usize);
    };
    let [x @ .., sp, pc, state] = saved.registers;
    if pc >= USER_END as u64 || sp > USER_END as u64 {
        proc::exit(SIGNALED | SEGV as usize);
    }
    *frame = TrapFrame {
        x,
        sp,
        pc,
        state: state & USER_FLAGS,
    };
    crate::sched::signal::set_mask(saved.mask);
}
