//! Thread-safe log: sceClibPrintf (for vita-agent-use / catlog) and ux0:data/newvitas/log.txt.
//! Performance and error lines carry a bottleneck tag.
//!
//! File writes go through a writer thread while the game runs: a memory-card write from the
//! main thread showed as one 43–56 ms frame in every 2 s stats window on the user's Vita.
//! While booting they are written at once by the thread that logs (a boot that hung lost
//! its last lines queued for the writer, 2026-11-28), and a watch thread writes, every 2 s,
//! the boot stage under way and the heap ([`stage`]).
use std::sync::atomic::{AtomicBool, Ordering};

use std::ffi::CString;
use std::fs::File;
use std::io::Write;
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::thread::JoinHandle;

#[derive(Clone, Copy)]
pub enum Tag {
    Info,
    Warn,
    Error,
    CpuBound,
    GpuBound,
    VmemBound,
    RamBound,
    BandwidthBound,
}

impl Tag {
    fn text(self) -> &'static str {
        match self {
            Tag::Info => "[info]",
            Tag::Warn => "[warn]",
            Tag::Error => "[error]",
            Tag::CpuBound => "[CPU-bound]",
            Tag::GpuBound => "[GPU-bound]",
            Tag::VmemBound => "[VMEM-bound]",
            Tag::RamBound => "[RAM-bound]",
            Tag::BandwidthBound => "[bandwidth-bound]",
        }
    }
}

static TX: Mutex<Option<Sender<String>>> = Mutex::new(None);
static WRITER: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
static FILE: Mutex<Option<File>> = Mutex::new(None);
/// Lines written at once (booting) rather than queued.
static SYNC: AtomicBool = AtomicBool::new(true);
static STAGE: Mutex<(&'static str, u64)> = Mutex::new(("start", 0));

pub fn init(dir: &str, path: &str) {
    let _ = std::fs::create_dir_all(dir);
    // The last run's log is kept beside (a quick second start replaced a whole session's
    // log, 2026-11-28).
    let prev = format!("{}_prev.txt", path.trim_end_matches(".txt"));
    let _ = std::fs::remove_file(&prev);
    let _ = std::fs::rename(path, &prev);
    let Ok(file) = File::create(path) else { return };
    *FILE.lock().unwrap() = Some(file);
    let (tx, rx) = channel::<String>();
    let handle = std::thread::Builder::new().name("nv_log".into()).stack_size(64 * 1024).spawn(move || {
        // Ends when every sender is dropped (shutdown), after writing what is queued.
        for line in rx {
            if let Some(f) = FILE.lock().unwrap().as_mut() {
                let _ = f.write_all(line.as_bytes());
            }
        }
        if let Some(f) = FILE.lock().unwrap().as_mut() {
            let _ = f.flush();
        }
    });
    if let Ok(h) = handle {
        *TX.lock().unwrap() = Some(tx);
        *WRITER.lock().unwrap() = Some(h);
    }
    // The boot watch: the stage under way every 2 s while booting.
    let _ = std::thread::Builder::new().name("nv_watch".into()).stack_size(32 * 1024).spawn(|| {
        while SYNC.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_secs(2));
            if !SYNC.load(Ordering::Relaxed) {
                break;
            }
            let (name, since) = *STAGE.lock().unwrap();
            let heap = heap_mib();
            write(Tag::Info, format_args!("boot watch: in \"{name}\" for {:.1} s, heap {heap:.1} MiB", (crate::now_us().saturating_sub(since)) as f64 / 1e6));
        }
    });
}

/// Names the boot stage now under way (the watch thread reports it).
pub fn stage(name: &'static str) {
    *STAGE.lock().unwrap() = (name, crate::now_us());
}

/// Booting is over: lines go to the writer thread, the watch stops.
pub fn booted() {
    SYNC.store(false, Ordering::Relaxed);
}

#[cfg(target_os = "vita")]
fn heap_mib() -> f32 {
    unsafe { crate::sys::mallinfo() }.uordblks as f32 / 1048576.0
}

#[cfg(not(target_os = "vita"))]
fn heap_mib() -> f32 {
    0.0
}

pub fn write(tag: Tag, msg: std::fmt::Arguments<'_>) {
    let seconds = crate::now_us() as f64 / 1e6;
    let line = format!("{seconds:9.3} {} {msg}\n", tag.text());
    platform_print(&line);
    if SYNC.load(Ordering::Relaxed) {
        if let Some(f) = FILE.lock().unwrap().as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
        return;
    }
    if let Some(tx) = TX.lock().unwrap().as_ref() {
        let _ = tx.send(line);
    }
}

/// An allocation the heap could not give (the run is about to abort: Rust's allocation
/// failure ends the process without a panic, and the queued lines with it): one line
/// written straight into the log file without allocating, the heap's use with it. Only the
/// first few are written.
pub fn out_of_memory(bytes: usize) {
    static TOLD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if TOLD.fetch_add(1, Ordering::Relaxed) >= 4 {
        return;
    }
    struct Buf {
        b: [u8; 200],
        n: usize,
    }
    impl std::fmt::Write for Buf {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            let k = s.len().min(self.b.len() - self.n);
            self.b[self.n..self.n + k].copy_from_slice(&s.as_bytes()[..k]);
            self.n += k;
            Ok(())
        }
    }
    let mut buf = Buf { b: [0; 200], n: 0 };
    let _ = std::fmt::Write::write_fmt(
        &mut buf,
        format_args!("{:9.3} [error] OUT OF MEMORY: {bytes} bytes not given (heap {:.1} MiB in use of {} MiB); the run ends\n", crate::now_us() as f64 / 1e6, heap_mib(), crate::config::NEWLIB_HEAP / crate::config::MIB),
    );
    if let Ok(mut g) = FILE.try_lock() {
        if let Some(f) = g.as_mut() {
            let _ = f.write_all(&buf.b[..buf.n]);
            let _ = f.flush();
        }
    }
}

/// A panic (the run is about to end): its line written straight into the log file, the
/// queued lines first, so the reason is kept (a worker's panic left nothing in the log,
/// crash dump 2026-11-29 19:08).
pub fn panicked(text: &str) {
    let line = format!("{:9.3} [error] PANIC: {text}\n", crate::now_us() as f64 / 1e6);
    if let Ok(mut g) = FILE.try_lock() {
        if let Some(f) = g.as_mut() {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
    }
}

/// A line written straight into the log file after `shutdown` (the writer is gone): what
/// happened to a restart that came back.
#[cfg_attr(not(target_os = "vita"), allow(dead_code))]
pub fn after_shutdown(text: &str) {
    let line = format!("{:9.3} [error] {text}
", crate::now_us() as f64 / 1e6);
    if let Ok(mut g) = FILE.try_lock() {
        if let Some(f) = g.as_mut() {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
    }
}

/// Writes out everything queued and stops the writer. Call before exiting the process.
pub fn shutdown() {
    drop(TX.lock().unwrap().take());
    if let Some(h) = WRITER.lock().unwrap().take() {
        let _ = h.join();
    }
}

#[cfg(target_os = "vita")]
fn platform_print(line: &str) {
    if let Ok(c) = CString::new(line) {
        unsafe { crate::sys::sceClibPrintf(c"%s".as_ptr(), c.as_ptr()) };
    }
}

#[cfg(not(target_os = "vita"))]
fn platform_print(line: &str) {
    let _ = CString::new(line); // keeps the import used on the host
    eprint!("{line}");
}

#[macro_export]
macro_rules! info { ($($a:tt)*) => { $crate::log::write($crate::log::Tag::Info, format_args!($($a)*)) } }
#[macro_export]
macro_rules! warn { ($($a:tt)*) => { $crate::log::write($crate::log::Tag::Warn, format_args!($($a)*)) } }
#[macro_export]
macro_rules! error { ($($a:tt)*) => { $crate::log::write($crate::log::Tag::Error, format_args!($($a)*)) } }
#[macro_export]
macro_rules! perf { ($tag:ident, $($a:tt)*) => { $crate::log::write($crate::log::Tag::$tag, format_args!($($a)*)) } }
