//! Actor process levels and bounded, allocation-free update scheduling.
//!
//! Process levels are based on cell residency, not on three guessed radial
//! distance thresholds. The host supplies membership in the active cell set,
//! the buffered exterior-cell set, and the interiors reachable through loaded
//! teleport doors. Exterior grid membership can be derived from uGridsToLoad.
//!
//! Cadences documented by the JIP NVSE GetActorProcessingLevel page are
//! observations: High is every frame, Mid-High is approximately 18 seconds,
//! Low is approximately 120 seconds, and Mid-Low is explicitly unknown.
//! Mid-Low therefore has no default periodic cadence; the host may configure
//! it after the native ProcessLists path has been verified.

pub const EXTERIOR_CELL_UNITS: f32 = 4096.0;
pub const DEFAULT_U_GRIDS_TO_LOAD: u16 = 5;
pub const MID_HIGH_INTERVAL_SECONDS: f32 = 18.0;
pub const LOW_INTERVAL_SECONDS: f32 = 120.0;

/// The four actor processing levels exposed by JIP NVSE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ProcessLevel {
    High = 0,
    MidHigh = 1,
    MidLow = 2,
    Low = 3,
}

impl ProcessLevel {
    const fn index(self) -> usize {
        self as usize
    }
}

/// Cell facts for one actor at the time process levels are refreshed.
///
/// `in_active_cell_set` includes the currently loaded interior cell(s), or an
/// exterior cell in the player's currently loaded uGridsToLoad square.
/// `in_buffered_exterior_set` means an exterior cell remains buffered but is
/// no longer in the active set. `interior_reachable_through_teleport` means
/// the actor's interior cell is reachable through a teleport door connected
/// to the active loaded-cell grid.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ActorCellMembership {
    pub in_active_cell_set: bool,
    pub in_buffered_exterior_set: bool,
    pub interior_reachable_through_teleport: bool,
}

/// Per-actor state needed for the observed Mid-Low promotion latch.
///
/// JIP's documentation says an actor promoted to Mid-Low appears not to return
/// to Low for the rest of the session. This records that behaviour without
/// pretending it has been confirmed in the native function body.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcessLevelMemory {
    reached_mid_low: bool,
}

impl ProcessLevelMemory {
    pub const fn reached_mid_low(self) -> bool {
        self.reached_mid_low
    }
}

/// Classify an actor using the same cell categories exposed by the process-
/// level query. The ordering makes the current active/buffered membership
/// authoritative, while preserving the observed Mid-Low latch over Low.
pub fn classify_process_level(
    membership: ActorCellMembership,
    memory: &mut ProcessLevelMemory,
) -> ProcessLevel {
    if membership.in_active_cell_set {
        return ProcessLevel::High;
    }
    if membership.in_buffered_exterior_set {
        return ProcessLevel::MidHigh;
    }
    if membership.interior_reachable_through_teleport {
        memory.reached_mid_low = true;
        return ProcessLevel::MidLow;
    }
    if memory.reached_mid_low {
        ProcessLevel::MidLow
    } else {
        ProcessLevel::Low
    }
}

/// True when an exterior cell is inside the square active grid around the
/// player's cell. For the default value 5 this is the 5x5 set whose grid
/// offsets are -2..=2 on both axes. It is intentionally a square-cell test,
/// not a circular world-distance test.
///
/// Even or zero uGridsToLoad values are rejected: the documented/default
/// configuration uses an odd grid width, and silently rounding an even value
/// would fabricate a different loaded-cell set.
pub fn exterior_cell_is_in_loaded_grid(
    player_grid: [i32; 2],
    actor_grid: [i32; 2],
    u_grids_to_load: u16,
) -> bool {
    if u_grids_to_load == 0 || u_grids_to_load % 2 == 0 {
        return false;
    }
    let radius = ((u_grids_to_load - 1) / 2) as i64;
    let dx = (actor_grid[0] as i64 - player_grid[0] as i64).abs();
    let dy = (actor_grid[1] as i64 - player_grid[1] as i64).abs();
    dx <= radius && dy <= radius
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessScheduleError {
    InvalidReferenceId,
    Full,
    NotFound,
}

#[derive(Debug, Clone, Copy)]
struct Slot {
    reference_form_id: u32,
    level: ProcessLevel,
    elapsed_seconds: f32,
    due: bool,
    active: bool,
}

impl Slot {
    const EMPTY: Self = Self {
        reference_form_id: 0,
        level: ProcessLevel::Low,
        elapsed_seconds: 0.0,
        due: false,
        active: false,
    };
}

/// Fixed-capacity actor update scheduler. It owns no heap memory and performs
/// no allocation in `advance` or `take_due`.
///
/// `middle_low_interval_seconds` is intentionally optional because the
/// published process-level command documentation does not give a Mid-Low
/// interval. Pass `None` until the native ProcessLists implementation confirms
/// it. Periods coalesce while an actor waits in a per-level round-robin queue:
/// the scheduler never runs a burst of missed updates to catch up.
pub struct ProcessScheduler<const MAX_ACTORS: usize> {
    slots: [Slot; MAX_ACTORS],
    cursors: [usize; 4],
    middle_low_interval_seconds: Option<f32>,
}

impl<const MAX_ACTORS: usize> ProcessScheduler<MAX_ACTORS> {
    pub fn new(middle_low_interval_seconds: Option<f32>) -> Self {
        let middle_low_interval_seconds = middle_low_interval_seconds
            .filter(|seconds| seconds.is_finite() && *seconds > 0.0);
        Self {
            slots: [Slot::EMPTY; MAX_ACTORS],
            cursors: [0; 4],
            middle_low_interval_seconds,
        }
    }

    pub const fn capacity(&self) -> usize {
        MAX_ACTORS
    }

    pub fn len(&self) -> usize {
        self.slots.iter().filter(|slot| slot.active).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn initial_due(&self, level: ProcessLevel) -> bool {
        match level {
            ProcessLevel::High | ProcessLevel::MidHigh | ProcessLevel::Low => true,
            ProcessLevel::MidLow => self.middle_low_interval_seconds.is_some(),
        }
    }

    /// Add an actor or update its level. A level transition resets its period
    /// and queues one initial update, except for unconfigured Mid-Low actors.
    pub fn register(
        &mut self,
        reference_form_id: u32,
        level: ProcessLevel,
    ) -> Result<(), ProcessScheduleError> {
        if reference_form_id == 0 {
            return Err(ProcessScheduleError::InvalidReferenceId);
        }
        let initial_due = self.initial_due(level);
        let middle_low_configured = self.middle_low_interval_seconds.is_some();
        for slot in &mut self.slots {
            if slot.active && slot.reference_form_id == reference_form_id {
                if slot.level != level {
                    slot.level = level;
                    slot.elapsed_seconds = 0.0;
                    slot.due = match level {
                        ProcessLevel::High | ProcessLevel::MidHigh | ProcessLevel::Low => true,
                        ProcessLevel::MidLow => middle_low_configured,
                    };
                }
                return Ok(());
            }
        }
        for slot in &mut self.slots {
            if !slot.active {
                *slot = Slot {
                    reference_form_id,
                    level,
                    elapsed_seconds: 0.0,
                    due: initial_due,
                    active: true,
                };
                return Ok(());
            }
        }
        Err(ProcessScheduleError::Full)
    }

    pub fn set_level(
        &mut self,
        reference_form_id: u32,
        level: ProcessLevel,
    ) -> Result<(), ProcessScheduleError> {
        let middle_low_configured = self.middle_low_interval_seconds.is_some();
        let Some(slot) = self.slots.iter_mut().find(|slot| {
            slot.active && slot.reference_form_id == reference_form_id
        }) else {
            return Err(ProcessScheduleError::NotFound);
        };
        if slot.level != level {
            slot.level = level;
            slot.elapsed_seconds = 0.0;
            slot.due = match level {
                ProcessLevel::High | ProcessLevel::MidHigh | ProcessLevel::Low => true,
                ProcessLevel::MidLow => middle_low_configured,
            };
        }
        Ok(())
    }

    pub fn unregister(&mut self, reference_form_id: u32) -> bool {
        let Some(slot) = self.slots.iter_mut().find(|slot| {
            slot.active && slot.reference_form_id == reference_form_id
        }) else {
            return false;
        };
        *slot = Slot::EMPTY;
        true
    }

    fn advance_period(slot: &mut Slot, interval_seconds: f32, dt: f32) {
        if !interval_seconds.is_finite() || interval_seconds <= 0.0 || dt <= 0.0 {
            return;
        }
        let elapsed = slot.elapsed_seconds + dt;
        if !elapsed.is_finite() {
            slot.elapsed_seconds = 0.0;
            slot.due = true;
        } else if elapsed >= interval_seconds {
            slot.elapsed_seconds = elapsed % interval_seconds;
            slot.due = true;
        } else {
            slot.elapsed_seconds = elapsed;
        }
    }

    /// Advance all actor clocks. High actors become due every call; periodic
    /// levels retain a single pending bit so a slow frame cannot cause a burst.
    pub fn advance(&mut self, dt_seconds: f32) {
        let dt = if dt_seconds.is_finite() && dt_seconds > 0.0 {
            dt_seconds
        } else {
            0.0
        };
        for slot in &mut self.slots {
            if !slot.active {
                continue;
            }
            match slot.level {
                ProcessLevel::High => slot.due = true,
                ProcessLevel::MidHigh => {
                    Self::advance_period(slot, MID_HIGH_INTERVAL_SECONDS, dt);
                }
                ProcessLevel::MidLow => {
                    if let Some(interval) = self.middle_low_interval_seconds {
                        Self::advance_period(slot, interval, dt);
                    }
                }
                ProcessLevel::Low => {
                    Self::advance_period(slot, LOW_INTERVAL_SECONDS, dt);
                }
            }
        }
    }

    /// Drain up to `max_updates` due actors of one level into caller-owned
    /// storage. The cursor advances after every emitted actor, so a backlog is
    /// consumed evenly across frames rather than always favouring low indices.
    /// The caller passes a sufficiently large budget for High if all High
    /// actors must be processed during the same frame.
    pub fn take_due(
        &mut self,
        level: ProcessLevel,
        max_updates: usize,
        output: &mut [u32],
    ) -> usize {
        if MAX_ACTORS == 0 {
            return 0;
        }
        let limit = max_updates.min(output.len()).min(MAX_ACTORS);
        if limit == 0 {
            return 0;
        }
        let level_index = level.index();
        let mut cursor = self.cursors[level_index] % MAX_ACTORS;
        let mut scanned = 0usize;
        let mut written = 0usize;
        while scanned < MAX_ACTORS && written < limit {
            let index = cursor;
            cursor += 1;
            if cursor == MAX_ACTORS {
                cursor = 0;
            }
            scanned += 1;
            let slot = &mut self.slots[index];
            if slot.active && slot.level == level && slot.due {
                output[written] = slot.reference_form_id;
                slot.due = false;
                written += 1;
                self.cursors[level_index] = cursor;
            }
        }
        written
    }
}

impl<const MAX_ACTORS: usize> Default for ProcessScheduler<MAX_ACTORS> {
    fn default() -> Self {
        Self::new(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_five_grid_is_a_square_cell_boundary() {
        assert!(exterior_cell_is_in_loaded_grid([0, 0], [2, 2], DEFAULT_U_GRIDS_TO_LOAD));
        assert!(exterior_cell_is_in_loaded_grid([0, 0], [-2, 1], DEFAULT_U_GRIDS_TO_LOAD));
        assert!(!exterior_cell_is_in_loaded_grid([0, 0], [3, 0], DEFAULT_U_GRIDS_TO_LOAD));
        assert!(!exterior_cell_is_in_loaded_grid([0, 0], [0, -3], DEFAULT_U_GRIDS_TO_LOAD));
        assert!(!exterior_cell_is_in_loaded_grid([0, 0], [1, 1], 4));
    }

    #[test]
    fn classification_uses_cell_membership_priority_and_mid_low_latch() {
        let mut memory = ProcessLevelMemory::default();
        assert_eq!(
            classify_process_level(ActorCellMembership::default(), &mut memory),
            ProcessLevel::Low,
        );
        assert_eq!(
            classify_process_level(
                ActorCellMembership { in_buffered_exterior_set: true, ..ActorCellMembership::default() },
                &mut memory,
            ),
            ProcessLevel::MidHigh,
        );
        assert_eq!(
            classify_process_level(
                ActorCellMembership { interior_reachable_through_teleport: true, ..ActorCellMembership::default() },
                &mut memory,
            ),
            ProcessLevel::MidLow,
        );
        assert!(memory.reached_mid_low());
        assert_eq!(
            classify_process_level(ActorCellMembership::default(), &mut memory),
            ProcessLevel::MidLow,
        );
        assert_eq!(
            classify_process_level(
                ActorCellMembership { in_active_cell_set: true, ..ActorCellMembership::default() },
                &mut memory,
            ),
            ProcessLevel::High,
        );
    }

    #[test]
    fn process_cadences_are_separate_and_mid_low_is_not_guessed() {
        let mut scheduler = ProcessScheduler::<3>::default();
        scheduler.register(1, ProcessLevel::MidHigh).unwrap();
        scheduler.register(2, ProcessLevel::MidLow).unwrap();
        scheduler.register(3, ProcessLevel::Low).unwrap();
        let mut out = [0u32; 3];
        assert_eq!(scheduler.take_due(ProcessLevel::MidHigh, 3, &mut out), 1);
        assert_eq!(scheduler.take_due(ProcessLevel::MidLow, 3, &mut out), 0);
        assert_eq!(scheduler.take_due(ProcessLevel::Low, 3, &mut out), 1);
        scheduler.advance(17.0);
        assert_eq!(scheduler.take_due(ProcessLevel::MidHigh, 3, &mut out), 0);
        scheduler.advance(1.0);
        assert_eq!(scheduler.take_due(ProcessLevel::MidHigh, 3, &mut out), 1);
        scheduler.advance(LOW_INTERVAL_SECONDS);
        assert_eq!(scheduler.take_due(ProcessLevel::Low, 3, &mut out), 1);
    }

    #[test]
    fn configured_mid_low_interval_is_supported_without_a_default_guess() {
        let mut scheduler = ProcessScheduler::<1>::new(Some(45.0));
        scheduler.register(7, ProcessLevel::MidLow).unwrap();
        let mut out = [0u32; 1];
        assert_eq!(scheduler.take_due(ProcessLevel::MidLow, 1, &mut out), 1);
        scheduler.advance(44.0);
        assert_eq!(scheduler.take_due(ProcessLevel::MidLow, 1, &mut out), 0);
        scheduler.advance(1.0);
        assert_eq!(scheduler.take_due(ProcessLevel::MidLow, 1, &mut out), 1);
    }

    #[test]
    fn thirty_low_actors_are_dispatched_two_per_frame_round_robin() {
        let mut scheduler = ProcessScheduler::<30>::default();
        for reference_form_id in 1..=30 {
            scheduler.register(reference_form_id, ProcessLevel::Low).unwrap();
        }
        let mut batch = [0u32; 2];
        let mut seen = [false; 30];
        for _frame in 0..15 {
            let count = scheduler.take_due(ProcessLevel::Low, 2, &mut batch);
            assert_eq!(count, 2);
            for reference_form_id in &batch[..count] {
                let index = (*reference_form_id - 1) as usize;
                assert!(!seen[index]);
                seen[index] = true;
            }
        }
        assert!(seen.iter().all(|value| *value));
        assert_eq!(scheduler.take_due(ProcessLevel::Low, 2, &mut batch), 0);
    }

    #[test]
    fn level_transition_rearms_and_unregistration_reuses_capacity() {
        let mut scheduler = ProcessScheduler::<1>::default();
        scheduler.register(10, ProcessLevel::Low).unwrap();
        let mut out = [0u32; 1];
        assert_eq!(scheduler.take_due(ProcessLevel::Low, 1, &mut out), 1);
        scheduler.set_level(10, ProcessLevel::High).unwrap();
        assert_eq!(scheduler.take_due(ProcessLevel::High, 1, &mut out), 1);
        scheduler.advance(1.0 / 60.0);
        assert_eq!(scheduler.take_due(ProcessLevel::High, 1, &mut out), 1);
        assert!(scheduler.unregister(10));
        scheduler.register(11, ProcessLevel::Low).unwrap();
        assert_eq!(scheduler.len(), 1);
    }
}
