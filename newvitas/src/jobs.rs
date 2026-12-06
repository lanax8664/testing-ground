//! Worker pool: rayon's global pool, one thread pinned per core 1..3 (core 3 only with
//! CapUnlocker). NVForever's crates use rayon too, so their parallel work lands on the same
//! pinned threads. Core 0 stays with the main thread (simulation + render submission).

use crate::cpu;
use std::sync::atomic::{AtomicU64, Ordering};

static BUSY_US: [AtomicU64; 4] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
static LAST_SAMPLE: AtomicU64 = AtomicU64::new(0);
static WORKER_CORES: AtomicU64 = AtomicU64::new(0); // bit per core with a worker

pub fn init(use_core3: bool) -> usize {
    let workers = if use_core3 { 3 } else { 2 };
    let built = rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .stack_size(1024 * 1024)
        .thread_name(|i| format!("nv_worker{}", i + 1))
        .start_handler(|i| {
            let core = i + 1;
            if cpu::pin_current_thread(core) {
                WORKER_CORES.fetch_or(1 << core, Ordering::Relaxed);
            } else {
                crate::warn!("Jobs: worker {i} could not be pinned to core {core}");
            }
        })
        .build_global();
    if let Err(e) = built {
        crate::error!("Jobs: rayon pool not built: {e}");
        return 0;
    }
    LAST_SAMPLE.store(crate::now_us(), Ordering::Relaxed);
    crate::info!("Jobs: {workers} rayon workers on cores 1..{workers}, main thread on core 0");
    workers
}

/// Runs `f` on a worker and counts its time towards that worker's core.
pub fn spawn<F: FnOnce() + Send + 'static>(f: F) {
    rayon::spawn(move || {
        let t0 = crate::now_us();
        f();
        BUSY_US[cpu::current_core()].fetch_add(crate::now_us() - t0, Ordering::Relaxed);
    });
}

pub fn add_main_busy(us: u64) {
    BUSY_US[0].fetch_add(us, Ordering::Relaxed);
}

/// Per-core busy percentage since the previous call; None for a core with no thread of ours.
/// Work NVForever's crates hand to rayon directly (par_iter) is not counted yet.
pub fn sample_load() -> [Option<f32>; 4] {
    let now = crate::now_us();
    let window = now.saturating_sub(LAST_SAMPLE.swap(now, Ordering::Relaxed)) as f32;
    let used = WORKER_CORES.load(Ordering::Relaxed) | 1;
    let mut out = [None; 4];
    for (core, slot) in out.iter_mut().enumerate() {
        let busy = BUSY_US[core].swap(0, Ordering::Relaxed) as f32;
        if used & (1 << core) != 0 && window > 0.0 {
            *slot = Some(100.0 * busy / window);
        }
    }
    out
}

/// Start-up check that work really spreads over the worker cores.
pub fn check_spread() {
    use std::sync::atomic::AtomicU32;
    use std::sync::Arc;
    let hits: Arc<[AtomicU32; 4]> = Arc::new(Default::default());
    let (tx, rx) = std::sync::mpsc::channel();
    for _ in 0..24 {
        let hits = hits.clone();
        let tx = tx.clone();
        spawn(move || {
            let t0 = crate::now_us();
            while crate::now_us() - t0 < 2000 {}
            hits[cpu::current_core()].fetch_add(1, Ordering::Relaxed);
            let _ = tx.send(());
        });
    }
    for _ in 0..24 {
        let _ = rx.recv();
    }
    let h: Vec<u32> = hits.iter().map(|a| a.load(Ordering::Relaxed)).collect();
    crate::info!("Jobs check: 24 jobs ran on core0={} core1={} core2={} core3={}", h[0], h[1], h[2], h[3]);
}
