#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]

//! Sound server (`svc.audio`) for AC'97 and HD Audio, and the headphone jack of ARM boards. Mixes the
//! sounds of all programs.

mod mixer;

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod ac97;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod hda;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[path = "cards.rs"]
mod output;
#[cfg(target_arch = "aarch64")]
#[path = "pwm.rs"]
mod output;

use libdelta::delta_abi::{
    AudioPacket, DmaPageInfo, IpcMessage, MSG_AUDIO_ACK, MSG_AUDIO_CODEC, MSG_AUDIO_PLAY_PCM_SHM,
    MSG_AUDIO_PLAY_TONE, MSG_AUDIO_SET_VOL, MSG_AUDIO_STATUS, MSG_AUDIO_STOP, SVC_AUDIO, errno,
    pack_msg, unpack_msg,
};
use libdelta::{
    Result, dma_page, port_create, port_recv_timeout, port_reply, println, service_register, sleep,
    uptime_ms,
};
use mixer::Mixer;
use output::{PAGES, WORDS};

/// Stereo samples of 16 bits per second.
const RATE: u32 = 48_000;
const FRAME: usize = WORDS * size_of::<u32>();
const PAGE: usize = 4096;
/// The device plays this memory again and again.
const RING: usize = PAGES * PAGE;
/// How much is prepared, which is 64 ms.
const AHEAD: usize = RING / 8 * 3;
const TICK_MS: usize = 10;
/// How often the headphone jack is checked.
const JACK_MS: u64 = 500;

type Pages = [DmaPageInfo; PAGES];

#[unsafe(no_mangle)]
fn delta_main() -> usize {
    serve().map_or(1, |()| 0)
}

fn serve() -> Result<()> {
    // Before anything that takes time, because `init` compares free memory.
    let mut pages = [DmaPageInfo {
        phys_addr: 0,
        user_va: 0,
    }; PAGES];
    for page in &mut pages {
        *page = dma_page()?;
    }
    let control = dma_page()?;
    let mut output =
        output::open(&pages, control).inspect_err(|_| println!("[sound]  No sound output"))?;

    let port = port_create(16)?;
    service_register(SVC_AUDIO, port)?;
    let mut mixer = Mixer::default();
    let mut headphones = false;
    // Byte of the ring that is written next.
    let mut next = AHEAD;
    let (mut last_fill, mut last_check) = (0, 0);
    loop {
        if let Ok(msg) = port_recv_timeout(port, TICK_MS) {
            // Asking for the status needs no data.
            let reply = match unpack_msg::<AudioPacket>(&msg).or(Some(AudioPacket::EMPTY)) {
                Some(mut packet) => {
                    let result = handle(&mut mixer, &msg, &packet);
                    packet.status = result.err().unwrap_or(0) as i32;
                    packet.playing = mixer.playing().into();
                    packet.volume = mixer.volume;
                    packet.frames_mixed = mixer.frames;
                    packet.jack_plugged = headphones.into();
                    packet.rt_priority = 110;
                    if msg.tag == MSG_AUDIO_STATUS {
                        (packet.sample_count, packet.duration_ms) = output.description();
                    }
                    if msg.tag == MSG_AUDIO_CODEC {
                        let answer = output.ask(packet.shm_id as u32);
                        packet.status = answer.err().unwrap_or(0) as i32;
                        packet.frames_mixed = answer.unwrap_or(0).into();
                        packet.sample_count = output.position() as u32;
                    }
                    pack_msg(MSG_AUDIO_ACK, &packet)
                }
                None => IpcMessage::new(MSG_AUDIO_ACK),
            };
            let _ = port_reply(&msg, &reply);
        }
        let now = uptime_ms();
        if now - last_fill < TICK_MS as u64 {
            continue;
        }
        last_fill = now;
        if now - last_check >= JACK_MS {
            last_check = now;
            headphones = output.check_jack();
        }
        let position = output.position() / FRAME * FRAME;
        let mut ready = (next + RING - position) % RING;
        if ready > AHEAD + RING / 8 {
            // We were too late, so the device has overtaken us.
            next = position;
            ready = 0;
        }
        while ready < AHEAD {
            let (left, right) = mixer.frame();
            let place = pages[next / PAGE].user_va + next % PAGE;
            let value = output.frame(left, right);
            // SAFETY: inside the page, which only the device reads.
            unsafe { (place as *mut [u32; WORDS]).write_volatile(value) };
            next = (next + FRAME) % RING;
            ready += FRAME;
        }
    }
}

fn handle(mixer: &mut Mixer, msg: &IpcMessage, request: &AudioPacket) -> Result<()> {
    match msg.tag {
        MSG_AUDIO_PLAY_TONE => mixer.play_tone(msg.sender_pid, request),
        MSG_AUDIO_PLAY_PCM_SHM => mixer.play(msg.sender_pid, msg.flags, request),
        MSG_AUDIO_SET_VOL => {
            mixer.volume = request.volume.min(100);
            Ok(())
        }
        MSG_AUDIO_STOP => {
            mixer.stop(msg.sender_pid);
            Ok(())
        }
        MSG_AUDIO_STATUS | MSG_AUDIO_CODEC => Ok(()),
        _ => Err(errno::ENOSYS),
    }
}

/// Waits without using the CPU until `check` succeeds.
fn wait(limit_ms: u64, mut check: impl FnMut() -> bool) -> Result<()> {
    let start = uptime_ms();
    loop {
        if check() {
            return Ok(());
        }
        if uptime_ms() - start > limit_ms {
            return Err(errno::EIO);
        }
        sleep(1);
    }
}
