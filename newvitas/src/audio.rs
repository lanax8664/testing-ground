//! Sound output: a thread of its own feeds the mixer's 48 kHz stereo to the Vita's main audio
//! port (`sceAudioOutOutput` blocks until the port takes the next buffer, so the thread paces
//! itself). Pinned to core 2 at a high priority so a busy worker does not starve it.

use crate::sys;
use std::sync::atomic::{AtomicU32, Ordering};

/// Mixing cost since the last report: buffers mixed, total and longest microseconds, and
/// buffers that took longer than they play (they would be heard as a gap).
static MIXED: AtomicU32 = AtomicU32::new(0);
static MIX_US: AtomicU32 = AtomicU32::new(0);
static MIX_MAX_US: AtomicU32 = AtomicU32::new(0);
static MIX_LATE: AtomicU32 = AtomicU32::new(0);
static SOUNDS: AtomicU32 = AtomicU32::new(0);

/// The mixing cost since the last call, for the log (`None` before the first buffer).
pub fn take_report() -> Option<String> {
    let n = MIXED.swap(0, Ordering::Relaxed);
    let sum = MIX_US.swap(0, Ordering::Relaxed);
    let max = MIX_MAX_US.swap(0, Ordering::Relaxed);
    let late = MIX_LATE.swap(0, Ordering::Relaxed);
    (n > 0).then(|| {
        format!(
            "audio mix avg {:.2} max {:.2} ms of {:.1} ms a buffer, {late} late, {} sounds",
            sum as f32 / n as f32 / 1000.0,
            max as f32 / 1000.0,
            GRAIN as f32 * 1000.0 / nvv_audio::RATE as f32,
            SOUNDS.load(Ordering::Relaxed)
        )
    })
}

/// Frames a buffer: 512 at 48 kHz is 10.7 ms [documented: VitaSDK, the port's length is a
/// multiple of 64].
const GRAIN: usize = 512;
/// Buffers mixed into in turn (one plays while the next is mixed).
const BUFFERS: usize = 3;
const PORT_TYPE_MAIN: i32 = 0;
const MODE_STEREO: i32 = 1;
/// Higher than the workers' default [documented: VitaSDK, user priorities 64 (high)..191].
const PRIORITY: i32 = 64;

pub fn start(mixer: nvv_audio::Shared) {
    let spawned = std::thread::Builder::new().name("nv_audio".into()).stack_size(256 * 1024).spawn(move || {
        crate::cpu::pin_current_thread(2);
        unsafe {
            sys::sceKernelChangeThreadPriority(0, PRIORITY);
        }
        let port = unsafe { sys::sceAudioOutOpenPort(PORT_TYPE_MAIN, GRAIN as i32, nvv_audio::RATE as i32, MODE_STEREO) };
        if port < 0 {
            crate::warn!("Audio: sceAudioOutOpenPort failed ({port:#x}); no sound");
            return;
        }
        crate::info!("Audio: port {port} open, {GRAIN} frames at {} Hz, {BUFFERS} buffers", nvv_audio::RATE);
        // The port reads a buffer while it plays, after the call that gave it has returned:
        // the next mix goes into another one (one buffer, mixed over while it played, was
        // heard as crackling in every sound, 2026-11-29) [as SDL's Vita driver: its mix
        // buffers taken in turn].
        let mut bufs = vec![vec![0i16; GRAIN * 2]; BUFFERS];
        let mut next = 0;
        let budget_us = (GRAIN as u64 * 1_000_000 / nvv_audio::RATE as u64) as u32;
        loop {
            let t = crate::now_us();
            let buf = &mut bufs[next];
            next = (next + 1) % BUFFERS;
            {
                let mut m = mixer.lock().unwrap_or_else(|p| p.into_inner());
                m.mix(buf);
                SOUNDS.store(m.count() as u32, Ordering::Relaxed);
            }
            let us = (crate::now_us() - t) as u32;
            MIXED.fetch_add(1, Ordering::Relaxed);
            MIX_US.fetch_add(us, Ordering::Relaxed);
            MIX_MAX_US.fetch_max(us, Ordering::Relaxed);
            if us > budget_us {
                MIX_LATE.fetch_add(1, Ordering::Relaxed);
            }
            unsafe {
                sys::sceAudioOutOutput(port, buf.as_ptr() as *const core::ffi::c_void);
            }
        }
    });
    if let Err(e) = spawned {
        crate::warn!("Audio: thread not started: {e}");
    }
}
