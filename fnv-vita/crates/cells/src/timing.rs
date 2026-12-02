use std::time::{Duration, Instant};

/// Tiny stack-only timer. Creating/reading one does not allocate.
#[derive(Clone, Copy, Debug)]
pub struct StepTimer {
    started: Instant,
}

impl StepTimer {
    #[inline]
    pub fn start() -> Self {
        Self { started: Instant::now() }
    }

    #[inline]
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }
}

/// Fixed-size timings for one synchronous or streamed cell load.
/// Fields deliberately remain `Duration`s so accumulation does not allocate.
#[derive(Clone, Copy, Debug, Default)]
pub struct CellLoadTimings {
    pub file_read: Duration,
    pub parse: Duration,
    pub physics: Duration,
    pub actors: Duration,
    pub sidecars: Duration,
    pub gl_rgba: Duration,
    pub gl_dxt: Duration,
    pub gl_mesh: Duration,
    pub audio: Duration,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_timer_is_monotonic_and_cell_timings_start_zeroed() {
        let values = CellLoadTimings::default();
        assert_eq!(values.file_read, Duration::ZERO);
        assert_eq!(values.gl_mesh, Duration::ZERO);

        let timer = StepTimer::start();
        let first = timer.elapsed();
        let second = timer.elapsed();
        assert!(second >= first);
    }
}
