//! The intro film before a new game: the original plays `Video\FNVIntro.bik` when New Game
//! is chosen (NVForever engine/nvf-play/src/intro.rs). The player's own file is converted on
//! the PC (ffmpeg, personal use, never distributed: `tools/make_intro_mjpeg.py`) into
//! `cooked/video/intro.nvj`, its pictures as JPEGs (480 x 272, 24 a second), and
//! `cooked/video/intro.ogg`, its sound.
//!
//! The system's AvPlayer never showed a picture on the Vita (2026-11-29), so the film is
//! decoded by New Vitas itself (`nvv_game::jpeg`), by two threads that run ahead of the clock:
//! each decodes the next picture that is due, the main thread shows the newest picture whose
//! time has come, never early, so the pictures come at even intervals. A device that cannot
//! decode 24 pictures a second is measured in the first moments and given an easier mode
//! (pictures at half size, or every second or third picture); a film that keeps falling behind
//! goes down a mode. The sound (the mixer's) keeps the time. Any button skips it.

use nvv_game::jpeg::{Film, Image};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A film that shows no picture within this many seconds is given up.
const GIVE_UP: f32 = 12.0;

/// The ways to play it, from the best: whether the pictures are decoded at half size, and every
/// how-manieth picture is shown (1: all 24 a second).
const MODES: [(bool, usize); 4] = [(false, 1), (true, 1), (true, 2), (true, 3)];

/// Threads that decode.
const WORKERS: usize = 2;

/// How many pictures (in strides) the threads may run ahead of the clock.
const AHEAD: usize = 3;

/// A picture decoded: its place in the film, and the milliseconds it took.
struct Done {
    idx: usize,
    img: Image,
    ms: f32,
}

/// What the main thread and the decoders share.
struct Shared {
    stop: AtomicBool,
    /// The next picture to hand out, the picture the clock is at, and the mode.
    next: AtomicUsize,
    due: AtomicUsize,
    mode: AtomicUsize,
}

/// The film under way.
pub struct Intro {
    /// The renderer's texture the pictures are put in, its size, and the part of it the last
    /// picture covers.
    tex: usize,
    size: (usize, usize),
    uv: [f32; 4],
    fps: f32,
    frames: usize,
    started: Instant,
    /// When the first picture showed (the sound starts with it).
    shown_at: Option<Instant>,
    /// The picture now on show.
    shown: Option<usize>,
    pictures: u32,
    /// The sound's id in the mixer, and the sound itself until the first picture shows.
    pub sound: Option<u32>,
    pub audio: Option<Vec<u8>>,
    shared: Arc<Shared>,
    rx: Receiver<Done>,
    threads: Vec<std::thread::JoinHandle<()>>,
    /// Pictures decoded and not yet due.
    ready: Vec<Done>,
    /// The first pictures' decode times, to choose the mode with.
    calibration: Vec<f32>,
    calibrated: bool,
    /// A second's account: frames drawn, those a picture was late for, decode times, upload times.
    window: (u32, u32, f32, u32, f32),
    window_at: Instant,
    mode_at: Instant,
    slowest_upload: f32,
    mode_changes: u32,
}

impl Intro {
    /// Whether the cooked film is there.
    pub fn available(cooked: &Path) -> bool {
        cooked.join("video").join("intro.nvj").exists()
    }

    /// Starts the film (None when it cannot: logged).
    pub fn start(r: &mut nvv_render::Renderer, cooked: &Path) -> Option<Intro> {
        let path = cooked.join("video").join("intro.nvj");
        let film = match Film::open(&path) {
            Ok(f) => f,
            Err(e) => {
                crate::warn!("Intro: {e}");
                return None;
            }
        };
        let (w, h, fps, frames) = (film.w, film.h, film.fps, film.frames());
        let tex = {
            let gl = &r.gl;
            r.textures.load_rgba(gl, "intro_frame", w as u32, h as u32, &vec![0u8; w * h * 4])?
        };
        let shared = Arc::new(Shared { stop: AtomicBool::new(false), next: AtomicUsize::new(0), due: AtomicUsize::new(0), mode: AtomicUsize::new(0) });
        let (tx, rx) = sync_channel::<Done>(6);
        let mut threads = Vec::new();
        for k in 0..WORKERS {
            // Each thread reads the file on its own.
            let mut film = Film::open(&path).ok()?;
            let (sh, tx) = (shared.clone(), tx.clone());
            let t = std::thread::Builder::new()
                .name(format!("nv_film{k}"))
                .stack_size(512 * 1024)
                .spawn(move || {
                    // Off the main thread's core (a thread left alone shares core 0 with it).
                    if !crate::cpu::pin_current_thread(if k == 0 { 1 } else { 3 }) {
                        crate::cpu::pin_current_thread(1 + k % 2);
                    }
                    while !sh.stop.load(Ordering::Relaxed) {
                        let (half, stride) = MODES[sh.mode.load(Ordering::Relaxed).min(MODES.len() - 1)];
                        let (n, due) = (sh.next.load(Ordering::Relaxed), sh.due.load(Ordering::Relaxed));
                        if n > due + AHEAD * stride {
                            std::thread::sleep(Duration::from_millis(2));
                            continue;
                        }
                        // Never a picture whose time has gone.
                        let idx = n.max(due);
                        if idx >= film.frames() {
                            std::thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                        if sh.next.compare_exchange(n, idx + stride, Ordering::Relaxed, Ordering::Relaxed).is_err() {
                            continue;
                        }
                        let t = Instant::now();
                        match film.frame(idx, half) {
                            Ok(img) => {
                                if tx.send(Done { idx, img, ms: t.elapsed().as_secs_f32() * 1000.0 }).is_err() {
                                    break;
                                }
                            }
                            Err(e) => crate::warn!("Intro: picture {idx}: {e}"),
                        }
                    }
                })
                .ok()?;
            threads.push(t);
        }
        drop(film);
        crate::info!("Intro: playing {} ({w}x{h}, {frames} pictures at {fps:.0} a second, {:.0} s), {WORKERS} decoding threads", path.display(), frames as f32 / fps);
        let now = Instant::now();
        Some(Intro {
            tex,
            size: (w, h),
            uv: [0.0, 0.0, 1.0, 1.0],
            fps,
            frames,
            started: now,
            shown_at: None,
            shown: None,
            pictures: 0,
            sound: None,
            audio: None,
            shared,
            rx,
            threads,
            ready: Vec::new(),
            calibration: Vec::new(),
            calibrated: false,
            window: (0, 0, 0.0, 0, 0.0),
            window_at: now,
            mode_at: now,
            slowest_upload: 0.0,
            mode_changes: 0,
        })
    }

    fn mode(&self) -> usize {
        self.shared.mode.load(Ordering::Relaxed)
    }

    /// Plays in mode `m` from now on (the threads take it from their next picture).
    fn set_mode(&mut self, m: usize, why: &str) {
        let m = m.min(MODES.len() - 1);
        if m == self.mode() {
            return;
        }
        crate::info!("Intro: mode {} -> {m} ({} size, every {} picture of 24): {why}", self.mode(), if MODES[m].0 { "half" } else { "full" }, MODES[m].1);
        self.shared.mode.store(m, Ordering::Relaxed);
        self.mode_at = Instant::now();
        self.mode_changes += 1;
    }

    /// One frame: the picture the clock calls for over the whole screen. False once the film has
    /// ended (or never showed a picture).
    pub fn frame(&mut self, r: &mut nvv_render::Renderer, ui: &mut nvv_render::ui::Ui) -> bool {
        use glow::HasContext;
        let elapsed = self.shown_at.map_or(0.0, |t| t.elapsed().as_secs_f32());
        if self.shown_at.is_some() && elapsed >= self.frames as f32 / self.fps {
            return false;
        }
        let due = (elapsed * self.fps) as usize;
        self.shared.due.store(due, Ordering::Relaxed);
        // What the threads finished.
        while let Ok(d) = self.rx.try_recv() {
            self.window.2 += d.ms;
            self.window.3 += 1;
            if self.calibration.len() < 8 && d.img.w == self.size.0 {
                self.calibration.push(d.ms);
            }
            self.ready.push(d);
        }
        // The mode: measured on the first pictures (full size, every picture), by how long one takes
        // for two threads to keep 24 a second (about 40 ms of work each).
        if !self.calibrated && self.calibration.len() >= 8 {
            self.calibrated = true;
            let avg = self.calibration.iter().sum::<f32>() / self.calibration.len() as f32;
            crate::info!("Intro: a full-size picture takes {avg:.0} ms to decode");
            // Two threads on their own cores keep 24 a second up to about 80 ms a picture; the
            // film goes down a mode by itself if it then falls behind.
            let m = if avg <= 70.0 {
                0
            } else if avg <= 140.0 {
                1
            } else {
                2
            };
            self.set_mode(m, &format!("measured {avg:.0} ms a picture"));
        }
        // The picture to show: the first one at the start; then the newest whose time has come.
        let pick = if self.shown_at.is_none() { self.ready.iter().enumerate().min_by_key(|(_, d)| d.idx).map(|(i, _)| i) } else { self.ready.iter().enumerate().filter(|(_, d)| d.idx <= due).max_by_key(|(_, d)| d.idx).map(|(i, _)| i) };
        if let Some(i) = pick.filter(|&i| self.shown.is_none_or(|s| self.ready[i].idx > s)) {
            let d = self.ready.swap_remove(i);
            let t = Instant::now();
            let (w, h) = (d.img.w, d.img.h);
            unsafe {
                r.gl.bind_texture(glow::TEXTURE_2D, Some(r.textures.get(self.tex)));
                r.gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&d.img.rgba)));
            }
            let up = t.elapsed().as_secs_f32() * 1000.0;
            self.slowest_upload = self.slowest_upload.max(up);
            self.window.4 = self.window.4.max(up);
            self.uv = [0.0, 0.0, w as f32 / self.size.0 as f32, h as f32 / self.size.1 as f32];
            if self.shown_at.is_none() {
                self.shown_at = Some(Instant::now());
                self.shared.due.store(0, Ordering::Relaxed);
                crate::info!("Intro: first picture after {:.0} ms", self.started.elapsed().as_secs_f32() * 1000.0);
            }
            self.shown = Some(d.idx);
            self.pictures += 1;
        }
        // Pictures that are past are let go.
        if let Some(s) = self.shown {
            self.ready.retain(|d| d.idx > s);
        }
        // A second's account; a film that keeps falling behind goes down a mode.
        if self.shown_at.is_some() {
            self.window.0 += 1;
            let (stride, shown) = (MODES[self.mode()].1, self.shown.unwrap_or(0));
            if shown + 2 * stride < due {
                self.window.1 += 1;
            }
            if self.window_at.elapsed().as_secs_f32() >= 1.0 {
                let (frames, late, ms, n, up) = self.window;
                crate::info!("Intro: {:.0} s: {frames} frames, {late} with the picture late; {n} pictures decoded at {:.0} ms; slowest upload {up:.1} ms; mode {}", elapsed, if n > 0 { ms / n as f32 } else { 0.0 }, self.mode());
                if frames > 10 && late * 10 >= frames * 4 && self.mode_at.elapsed().as_secs_f32() > 2.5 {
                    self.set_mode(self.mode() + 1, &format!("{late} of {frames} frames had the picture late"));
                }
                self.window = (0, 0, 0.0, 0, 0.0);
                self.window_at = Instant::now();
            }
        }
        if self.shown_at.is_none() && self.started.elapsed().as_secs_f32() > GIVE_UP {
            crate::warn!("Intro: no picture in {GIVE_UP:.0} s; skipped");
            return false;
        }
        ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 1.0]);
        if self.shown_at.is_some() {
            ui.image(self.tex, 0.0, 0.0, 960.0, 544.0, self.uv, [1.0, 1.0, 1.0, 1.0]);
        }
        true
    }

    /// Whether its first picture has shown (its sound starts with it).
    pub fn showing(&self) -> bool {
        self.shown_at.is_some()
    }

    /// Ends the film and lets its threads and GPU texture go.
    pub fn stop(mut self, r: &mut nvv_render::Renderer) {
        self.shared.stop.store(true, Ordering::Relaxed);
        // A thread may wait to hand over a picture: take them so it can end.
        while self.rx.try_recv().is_ok() {}
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        r.textures.free(&r.gl, self.tex);
        let shown = self.shown_at.map_or(0.0, |t| t.elapsed().as_secs_f32());
        crate::info!(
            "Intro: ended after {:.1} s of {:.1}, {} pictures shown ({:.1} a second), mode {} after {} changes, the slowest upload {:.1} ms",
            shown,
            self.frames as f32 / self.fps,
            self.pictures,
            if shown > 0.0 { self.pictures as f32 / shown } else { 0.0 },
            self.mode(),
            self.mode_changes,
            self.slowest_upload
        );
    }
}
