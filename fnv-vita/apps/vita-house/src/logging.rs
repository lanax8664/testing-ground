//! c-267: moved from main.rs in the cleanup pass (no behaviour change).
#![allow(unused_imports)]
use super::*;

// ---------------------------------------------------------------------------
// Logging
// ---------------------------------------------------------------------------
/// c-305: the log is written by a background thread (the game only queues the line). Per-line
/// flushes into an ever-growing log.txt cost 100-300 ms on the card every 60 frames (the owner's
/// "drops to 13 fps every 2 s") and seconds at start-up. Fresh log.txt per run (old one kept as
/// log_prev.txt), every line time-stamped (seconds since start).
pub(crate) static LOG: Mutex<Option<std::sync::mpsc::Sender<LogMsg>>> = Mutex::new(None);
pub(crate) static LOG_START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
pub(crate) enum LogMsg { Line(String), Flush(std::sync::mpsc::Sender<()>) }

pub(crate) fn log_init() {
    let _ = LOG_START.set(Instant::now());
    let dir = Path::new("ux0:data/fnvhouse");
    let _ = fs::create_dir_all(dir);
    let path = dir.join("log.txt");
    let previous = dir.join("log_prev.txt");
    let _ = fs::remove_file(&previous);
    if fs::rename(&path, &previous).is_err() { let _ = fs::remove_file(&path); }
    let Ok(file) = OpenOptions::new().create(true).append(true).open(&path) else { return };
    let (sender, receiver) = std::sync::mpsc::channel::<LogMsg>();
    let spawned = std::thread::Builder::new().name("log".into()).stack_size(256 * 1024).spawn(move || {
        let mut out = std::io::BufWriter::with_capacity(64 * 1024, file);
        let mut last = Instant::now();
        loop {
            match receiver.recv_timeout(Duration::from_secs(2)) {
                Ok(LogMsg::Line(line)) => { let _ = out.write_all(line.as_bytes()); }
                Ok(LogMsg::Flush(done)) => { let _ = out.flush(); last = Instant::now(); let _ = done.send(()); }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => { let _ = out.flush(); return; }
            }
            if last.elapsed() >= Duration::from_secs(2) { let _ = out.flush(); last = Instant::now(); }
        }
    });
    if spawned.is_ok() {
        *LOG.lock().unwrap() = Some(sender);
        log_line("=== vita-house start (v128: furniture (X sits/lies at the model markers, stick gets up; NPC travel to a chair uses it), message boxes with buttons (MessageMenu, button conditions), tag-skill sheet (CharGenMenu), dialogue follow-ups + quest-ordered greetings, script Activate; v126: audio_gaps counter in the prof line (music stream starved = audible gap); v124: HUD/menu fonts and pictures drawn with bilinear filtering (text no longer chewed up when shrunk to 960x544); v123: O1 computers/barter rows, O2 loads cells ahead in the walking direction, Ogg voice decoder built in, terminals targetable in all interiors (pick-rebake), SLOW FRAME/SLOW PHYSICS log lines for the freeze hunt; v122: menus worker on cores 1-2 (v121 halved start-up), terminals/barter/hacking/lockpick/sleep/message logic compiled in; v121: menu worker stack 8 MiB (v120 crashed before the main menu), NPC talk targets in any worldspace + dialogue found inside archives, at most 8 archive files open (Vita ran out of file handles → no outdoor targets), one unreadable pick file no longer drops all targets, outdoor doors from the 3x3 ring; v120: inventory/container/dialog menus built on a worker thread during the main menu (was ~30 s after New Game); v119: outdoor collision against the neighbour cells too (wrecks), doors of streamed cells targetable (house prompts); v118: log written by a background thread (no more card writes on the game thread: the 2-second fps drops), time-stamped, fresh log.txt per run; v116: interiors + dialogue from cells.<part>.vca, faster LZ4 decode; v115: split world archives, voice.vca; v114: start-up data check) ===");
    }
}

/// Wait until everything queued is on the card (panic, quit).
pub(crate) fn log_flush() {
    let sender = LOG.lock().ok().and_then(|guard| guard.clone());
    if let Some(sender) = sender {
        let (done, wait) = std::sync::mpsc::channel();
        if sender.send(LogMsg::Flush(done)).is_ok() { let _ = wait.recv_timeout(Duration::from_secs(2)); }
    }
}

pub(crate) fn log_line(msg: &str) {
    let t = LOG_START.get().map_or(0.0, |start| start.elapsed().as_secs_f64());
    if let Ok(guard) = LOG.lock() {
        if let Some(sender) = guard.as_ref() { let _ = sender.send(LogMsg::Line(format!("[{t:8.3}] {msg}\n"))); }
    }
    if msg.starts_with("PANIC") || msg.contains("quit") { log_flush(); }
}
pub(crate) const PIPBOY_OPEN_STAGES: [&str; 8] = [
    "press", "sound", "inventory", "header", "assets", "first-draw", "flush", "present",
];
pub(crate) fn record_pipboy_stage(
    started: Option<Instant>,
    stages: &mut [Option<u128>; 8],
    index: usize,
) {
    if let Some(started) = started {
        stages[index] = Some(started.elapsed().as_micros());
    }
}
pub(crate) fn log_pipboy_stages(stages: &[Option<u128>; 8]) {
    for (name, elapsed) in PIPBOY_OPEN_STAGES.iter().zip(stages.iter()) {
        if let Some(us) = elapsed {
            log_line(&format!("pipboy-open stage={name} us={us}"));
        }
    }
}
pub(crate) fn play_ui_sfx(audio: &audio::Audio, path: Option<String>) -> Option<usize> {
    let path = path?;
    audio.play_sfx(&path, None, 0.0, 0.0, u8::MAX)
}
pub(crate) fn open_pipboy_audio(
    audio: &audio::Audio,
    sounds: Option<&ui_sounds::UiSounds>,
    hum_slot: &mut Option<usize>,
) {
    if let Some(sounds) = sounds {
        let _ = play_ui_sfx(audio, sounds.pip_boy_access_up());
        if hum_slot.is_none() {
            *hum_slot = sounds.pip_boy_hum().and_then(|path| {
                audio.play_sfx_looping(&path, None, 0.0, 0.0, u8::MAX)
            });
        }
    }
}
pub(crate) fn close_pipboy_audio(
    audio: &audio::Audio,
    sounds: Option<&ui_sounds::UiSounds>,
    hum_slot: &mut Option<usize>,
) {
    if let Some(sounds) = sounds {
        let _ = play_ui_sfx(audio, sounds.pip_boy_access_down());
    }
    if let Some(slot) = hum_slot.take() {
        audio.stop_sfx(slot);
    }
}
pub(crate) fn log_free_mem(tag: &str) {
    let mut info = SceKernelFreeMemorySizeInfo { size: std::mem::size_of::<SceKernelFreeMemorySizeInfo>() as c_int, size_user: 0, size_cdram: 0, size_phycont: 0 };
    let rc = unsafe { sceKernelGetFreeMemorySize(&mut info) };
    // v11: vitaGL takes all CDRAM at init, so the kernel numbers stay flat; vglMemFree shows its own pools (0 VRAM, 1 RAM)
    let (vram, ram) = unsafe { (vglMemFree(0), vglMemFree(1)) };
    log_line(&format!("{tag}: free_mem rc={rc:#x} user={} KiB cdram={} KiB phycont={} KiB | vgl vram={} KiB ram={} KiB", info.size_user / 1024, info.size_cdram / 1024, info.size_phycont / 1024, vram / 1024, ram / 1024));
}

// c-216 probe: newlib heap (96 MiB) usage + per-section frame timing
#[repr(C)]
pub(crate) struct Mallinfo { pub(crate) arena: c_int, pub(crate) ordblks: c_int, pub(crate) smblks: c_int, pub(crate) hblks: c_int, pub(crate) hblkhd: c_int, pub(crate) usmblks: c_int, pub(crate) fsmblks: c_int, pub(crate) uordblks: c_int, pub(crate) fordblks: c_int, pub(crate) keepcost: c_int }
pub(crate) fn log_heap(tag: &str) {
    let m = unsafe { mallinfo() };
    log_line(&format!("{tag}: heap arena={} KiB in_use={} KiB free_in_arena={} KiB (limit 163840 KiB)", m.arena / 1024, m.uordblks / 1024, m.fordblks / 1024));
}
pub(crate) struct Prof { pub(crate) last: Instant, pub(crate) acc: [u64; 9], pub(crate) frames: u32, pub(crate) cur: [u64; 9] }
impl Prof {
    pub(crate) fn new() -> Self { Self { last: Instant::now(), acc: [0; 9], frames: 0, cur: [0; 9] } }
    pub(crate) fn start(&mut self) {
        // c-339: one frame over 500 ms -> log where that single frame went (device freeze hunt)
        let total: u64 = self.cur.iter().sum();
        if total > 500_000 {
            const NAMES: [&str; 9] = ["input+stream", "physics", "quests", "npcs", "dialogue+misc", "sfx", "world_draw", "hud+ui", "swap"];
            let mut s = format!("SLOW FRAME {:.0} ms:", total as f64 / 1000.0);
            for (i, name) in NAMES.iter().enumerate() { if self.cur[i] >= 1000 { s.push_str(&format!(" {name}={:.0}", self.cur[i] as f64 / 1000.0)); } }
            log_line(&s);
        }
        self.cur = [0; 9];
        self.last = Instant::now(); self.frames += 1;
    }
    pub(crate) fn mark(&mut self, k: usize) { let now = Instant::now(); let us = (now - self.last).as_micros() as u64; self.acc[k] += us; self.cur[k] += us; self.last = now; }
    pub(crate) fn report(&mut self) -> String {
        const NAMES: [&str; 9] = ["input+stream", "physics", "quests", "npcs", "dialogue+misc", "sfx", "world_draw", "hud+ui", "swap"];
        let n = self.frames.max(1) as u64;
        let mut s = String::from("prof ms/frame:");
        for (i, name) in NAMES.iter().enumerate() { s.push_str(&format!(" {name}={:.1}", self.acc[i] as f64 / n as f64 / 1000.0)); }
        s.push_str(&format!(" audio_gaps={}", crate::audio::AUDIO_STARVED_GRAINS.swap(0, std::sync::atomic::Ordering::Relaxed))); // c-347
        self.acc = [0; 9]; self.frames = 0;
        s
    }
}

