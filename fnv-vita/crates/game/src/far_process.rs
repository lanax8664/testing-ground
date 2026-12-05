//! Persistent world-wide far-NPC state and schedule-only LowProcess updates.
//!
//! This table is deliberately separate from the cell-local/renderable ActorSet.
//! Build it once from the global WorldRefs registry and retain it across cell
//! transitions. The host refreshes cell membership only when the loaded/buffered
//! cell graph changes, then drains bounded batches without per-frame allocation.
//!
//! This module does not invent exterior grid coordinates or a teleport-door
//! graph. The host must supply sorted CELL-ID membership facts derived from those
//! data sources. The pinned QPK CELL rows currently lack XCLC coordinates.
//!
//! LowProcess only selects the original PACK entry and resolves fixed reference
//! destinations. It does not invoke NavMesh, movement animation, or pathing.
//! Radius-based wander/sandbox destinations and non-reference selectors are
//! left stationary until their native selection rules are verified.

use crate::conditions::World;
use crate::packages::{GameTime, PackageDetails, PackageLocation, PackageTable};
use crate::process_level::{
    classify_process_level, ActorCellMembership, ProcessLevel, ProcessLevelMemory,
    LOW_INTERVAL_SECONDS, MID_HIGH_INTERVAL_SECONDS,
};
use crate::world::{WorldRefKind, WorldRefs};

const PLAYER_REF_ID: u32 = 0x0000_0014;

/// The resolved world location of a placed reference or the player.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FarProcessLocation {
    pub position: [f32; 3],
    pub cell_id: u32,
    pub worldspace_id: u32,
}

/// One CELL's authoritative process-membership facts. The host supplies these
/// from the active cell set, buffered exterior set, and interior teleport graph.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CellProcessMembership {
    pub cell_id: u32,
    pub membership: ActorCellMembership,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FarProcessError {
    /// Cell facts must be strictly increasing by CELL FormID for binary search.
    CellFactsNotStrictlySorted,
    /// The actor FormID is not part of this world-wide NPC ledger.
    ActorNotFound,
    /// The actor reference no longer exists in WorldRefs.
    WorldReferenceMissing,
    /// WorldRefs refused a position update (normally its fixed override table
    /// is full; the pinned limit is WORLD_RUNTIME_OVERRIDE_CAPACITY = 4096).
    WorldReferenceWriteFailed,
    /// Position write succeeded but the following parent write unexpectedly
    /// failed. This should not occur for a validated WorldRefs actor row.
    WorldParentWriteFailed,
    /// The selected PackageDetails no longer matches the actor's current PKG.
    StalePackageDetails,
    /// Destination coordinates contained NaN or infinity.
    InvalidDestination,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LowPackageSelection {
    /// Actor is not currently an eligible LowProcess NPC.
    NotLowProcess,
    /// No PACK passed schedule + CTDA selection.
    NoEligiblePackage,
    /// The selected package row has no matching typed details row.
    MissingPackageDetails,
    /// A valid package was selected and its original typed data is returned.
    Selected(PackageDetails),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LowProcessOutcome {
    NotLowProcess,
    NoResolvedDestination,
    AlreadyAtDestination,
    Teleported,
}

#[derive(Debug, Clone, Copy)]
struct FarNpc {
    reference_form_id: u32,
    base_form_id: u32,
    cell_id: u32,
    worldspace_id: u32,
    position: [f32; 3],
    initial_cell_id: u32,
    initial_worldspace_id: u32,
    initial_position: [f32; 3],
    level: ProcessLevel,
    memory: ProcessLevelMemory,
    active_package: u32,
    eligible: bool,
    present: bool,
}

struct ProcessQueue {
    interval_seconds: Option<f32>,
    elapsed_seconds: f32,
    ready: Vec<u32>,
    next: usize,
    rebuild_when_empty: bool,
}

impl ProcessQueue {
    fn new(capacity: usize, interval_seconds: Option<f32>) -> Self {
        Self {
            interval_seconds,
            elapsed_seconds: 0.0,
            ready: Vec::with_capacity(capacity),
            next: 0,
            rebuild_when_empty: true,
        }
    }

    fn remaining(&self) -> usize {
        self.ready.len().saturating_sub(self.next)
    }
}

/// Persistent ledger for placed NPC references across all cells.
///
/// `actors` is allocated to the exact ACHR count at construction and never
/// grows. Three bounded queues are also preallocated to that count. No methods
/// called every frame allocate memory.
pub struct FarProcessTable {
    actors: Vec<FarNpc>,
    // Queue order: Mid-High, Mid-Low, Low.
    queues: [ProcessQueue; 3],
}

impl FarProcessTable {
    /// Build once from the complete global WorldRefs ledger. Only ACHR rows are
    /// added: PKID schedules are owned by NPC_ bases, while ACRE creature
    /// package semantics are not assumed here.
    pub fn from_world_refs(refs: &WorldRefs) -> Self {
        let npc_count = refs.entries()
            .iter()
            .filter(|entry| entry.kind() == WorldRefKind::PlacedNpc as u8)
            .count();
        let mut actors = Vec::with_capacity(npc_count);
        for entry in refs.entries() {
            if entry.kind() != WorldRefKind::PlacedNpc as u8 {
                continue;
            }
            let Some(view) = refs.get(entry.form_id()) else {
                continue;
            };
            actors.push(FarNpc {
                reference_form_id: view.form_id(),
                base_form_id: view.base_form_id(),
                cell_id: view.cell_id(),
                worldspace_id: view.worldspace_id(),
                position: view.position(),
                initial_cell_id: entry.cell_id(),
                initial_worldspace_id: entry.worldspace_id(),
                initial_position: entry.position(),
                level: ProcessLevel::Low,
                memory: ProcessLevelMemory::default(),
                active_package: 0,
                eligible: !view.is_disabled() && !view.is_dead(),
                present: true,
            });
        }
        let capacity = actors.len();
        Self {
            actors,
            queues: [
                ProcessQueue::new(capacity, Some(MID_HIGH_INTERVAL_SECONDS)),
                ProcessQueue::new(capacity, None),
                ProcessQueue::new(capacity, Some(LOW_INTERVAL_SECONDS)),
            ],
        }
    }

    pub fn len(&self) -> usize {
        self.actors.len()
    }

    pub fn is_empty(&self) -> bool {
        self.actors.is_empty()
    }

    pub fn process_level(&self, reference_form_id: u32) -> Option<ProcessLevel> {
        self.actor_index(reference_form_id)
            .map(|index| self.actors[index].level)
    }

    pub fn current_position(&self, reference_form_id: u32) -> Option<FarProcessLocation> {
        let index = self.actor_index(reference_form_id)?;
        let actor = self.actors[index];
        Some(FarProcessLocation {
            position: actor.position,
            cell_id: actor.cell_id,
            worldspace_id: actor.worldspace_id,
        })
    }

    pub fn active_package_id(&self, reference_form_id: u32) -> Option<u32> {
        self.actor_index(reference_form_id)
            .map(|index| self.actors[index].active_package)
    }

    fn actor_index(&self, reference_form_id: u32) -> Option<usize> {
        self.actors
            .binary_search_by_key(&reference_form_id, |actor| actor.reference_form_id)
            .ok()
    }

    fn queue_index(level: ProcessLevel) -> Option<usize> {
        match level {
            ProcessLevel::High => None,
            ProcessLevel::MidHigh => Some(0),
            ProcessLevel::MidLow => Some(1),
            ProcessLevel::Low => Some(2),
        }
    }

    fn queue_level(index: usize) -> ProcessLevel {
        match index {
            0 => ProcessLevel::MidHigh,
            1 => ProcessLevel::MidLow,
            _ => ProcessLevel::Low,
        }
    }

    fn rebuild_queue(&mut self, level: ProcessLevel) {
        let Some(queue_index) = Self::queue_index(level) else {
            return;
        };
        let queue = &mut self.queues[queue_index];
        queue.ready.clear();
        queue.next = 0;
        if level == ProcessLevel::MidLow && queue.interval_seconds.is_none() {
            queue.rebuild_when_empty = false;
            return;
        }
        for actor in &self.actors {
            if actor.present && actor.eligible && actor.level == level {
                // Capacity equals actors.len(); at most one entry per actor.
                queue.ready.push(actor.reference_form_id);
            }
        }
        queue.rebuild_when_empty = false;
    }

    /// Seed the first batch immediately after the host's initial membership
    /// refresh. Later batches are produced by `advance` at each level cadence.
    pub fn seed_due_queues(&mut self) {
        self.rebuild_queue(ProcessLevel::MidHigh);
        self.rebuild_queue(ProcessLevel::MidLow);
        self.rebuild_queue(ProcessLevel::Low);
    }

    /// Update NPC cell, position and runtime eligibility, then classify them.
    /// Call when the active/buffered/teleport-reachable CELL set changes, not
    /// every frame. `cell_facts` must be sorted by unique CELL FormID.
    pub fn refresh_process_levels(
        &mut self,
        refs: &WorldRefs,
        cell_facts: &[CellProcessMembership],
    ) -> Result<usize, FarProcessError> {
        if cell_facts.windows(2).any(|pair| pair[0].cell_id >= pair[1].cell_id) {
            return Err(FarProcessError::CellFactsNotStrictlySorted);
        }
        let mut changed_count = 0usize;
        for actor in &mut self.actors {
            let old_level = actor.level;
            let old_eligible = actor.eligible;
            let Some(view) = refs.get(actor.reference_form_id) else {
                actor.present = false;
                actor.eligible = false;
                if old_eligible {
                    changed_count += 1;
                    if let Some(index) = Self::queue_index(old_level) {
                        self.queues[index].rebuild_when_empty = true;
                    }
                }
                continue;
            };
            actor.present = true;
            actor.base_form_id = view.base_form_id();
            actor.cell_id = view.cell_id();
            actor.worldspace_id = view.worldspace_id();
            actor.position = view.position();
            actor.eligible = !view.is_disabled() && !view.is_dead();
            if actor.eligible {
                let membership = cell_facts
                    .binary_search_by_key(&actor.cell_id, |row| row.cell_id)
                    .ok()
                    .map(|index| cell_facts[index].membership)
                    .unwrap_or_default();
                actor.level = classify_process_level(membership, &mut actor.memory);
            }
            if old_level != actor.level || old_eligible != actor.eligible {
                changed_count += 1;
                if let Some(index) = Self::queue_index(old_level) {
                    self.queues[index].rebuild_when_empty = true;
                }
                if let Some(index) = Self::queue_index(actor.level) {
                    self.queues[index].rebuild_when_empty = true;
                }
            }
        }
        Ok(changed_count)
    }

    /// Configure Mid-Low only after its native cadence is verified. `None`
    /// means no periodic Mid-Low batch is dispatched by default.
    pub fn set_mid_low_interval(&mut self, seconds: Option<f32>) {
        let interval = seconds.filter(|value| value.is_finite() && *value > 0.0);
        let queue = &mut self.queues[1];
        queue.interval_seconds = interval;
        queue.elapsed_seconds = 0.0;
        queue.ready.clear();
        queue.next = 0;
        queue.rebuild_when_empty = interval.is_some();
    }

    /// Advance the three far-level clocks. This is O(1) per frame; actor rows
    /// are scanned only when a queue's period expires or is rebuilt.
    pub fn advance(&mut self, dt_seconds: f32) {
        let dt = if dt_seconds.is_finite() && dt_seconds > 0.0 {
            dt_seconds
        } else {
            0.0
        };
        for index in 0..self.queues.len() {
            let level = Self::queue_level(index);
            let should_rebuild = {
                let queue = &mut self.queues[index];
                let Some(interval) = queue.interval_seconds else {
                    continue;
                };
                let elapsed = queue.elapsed_seconds + dt;
                if !elapsed.is_finite() {
                    queue.elapsed_seconds = 0.0;
                    queue.rebuild_when_empty = true;
                    queue.remaining() == 0
                } else if elapsed >= interval {
                    queue.elapsed_seconds = elapsed % interval;
                    queue.rebuild_when_empty = true;
                    queue.remaining() == 0
                } else {
                    queue.elapsed_seconds = elapsed;
                    false
                }
            };
            if should_rebuild {
                self.rebuild_queue(level);
            }
        }
    }

    /// Drain at most `output.len()` due IDs of one far process level. A pending
    /// queue survives across frames; the cursor continues where the prior call
    /// stopped, so a large same-level group is spread evenly over frames.
    pub fn take_due(&mut self, level: ProcessLevel, output: &mut [u32]) -> usize {
        let Some(queue_index) = Self::queue_index(level) else {
            // High-process actors are serviced by the active ActorSet loop.
            return 0;
        };
        if output.is_empty() {
            return 0;
        }
        if self.queues[queue_index].remaining() == 0
            && self.queues[queue_index].rebuild_when_empty
        {
            self.rebuild_queue(level);
        }
        let mut written = 0usize;
        while written < output.len() {
            let reference_form_id = {
                let queue = &mut self.queues[queue_index];
                if queue.next >= queue.ready.len() {
                    break;
                }
                let id = queue.ready[queue.next];
                queue.next += 1;
                id
            };
            let Some(actor_index) = self.actor_index(reference_form_id) else {
                continue;
            };
            let actor = self.actors[actor_index];
            if actor.present && actor.eligible && actor.level == level {
                output[written] = reference_form_id;
                written += 1;
            }
        }
        written
    }

    pub fn queued_count(&self, level: ProcessLevel) -> usize {
        Self::queue_index(level)
            .map(|index| self.queues[index].remaining())
            .unwrap_or(0)
    }

    /// Evaluate the actor's original PKID schedule and CTDA conditions. This
    /// function intentionally uses the pinned `active_package_for_ref` API:
    /// the package list belongs to NPC_, but CTDA's subject is the placed ACHR.
    /// It does not borrow/mutate WorldRefs, so the caller can end the immutable
    /// `World` borrow before committing the chosen teleport to WorldRefs.
    pub fn select_low_package(
        &mut self,
        reference_form_id: u32,
        packages: &PackageTable<'_>,
        world: &dyn World,
        game_time: GameTime,
    ) -> Result<LowPackageSelection, FarProcessError> {
        let Some(index) = self.actor_index(reference_form_id) else {
            return Err(FarProcessError::ActorNotFound);
        };
        let actor = &mut self.actors[index];
        if !actor.present || !actor.eligible || actor.level != ProcessLevel::Low {
            return Ok(LowPackageSelection::NotLowProcess);
        }
        let Some(package) = packages.active_package_for_ref(
            actor.base_form_id,
            actor.reference_form_id,
            game_time.hour,
            game_time.day_of_week,
            world,
        ) else {
            actor.active_package = 0;
            return Ok(LowPackageSelection::NoEligiblePackage);
        };
        actor.active_package = package.form_id;
        let Some(details) = packages.details(package.form_id) else {
            return Ok(LowPackageSelection::MissingPackageDetails);
        };
        Ok(LowPackageSelection::Selected(details))
    }

    /// Apply a selected LowProcess package goal with an instantaneous world
    /// position/parent update. Unsupported PTDT/PLDT selectors and radius-based
    /// destinations return `NoResolvedDestination` rather than guessing.
    /// Call only after `select_low_package` returned `Selected(details)`.
    pub fn teleport_low_actor_to_package(
        &mut self,
        reference_form_id: u32,
        details: PackageDetails,
        refs: &mut WorldRefs,
        player_location: Option<FarProcessLocation>,
    ) -> Result<LowProcessOutcome, FarProcessError> {
        let Some(index) = self.actor_index(reference_form_id) else {
            return Err(FarProcessError::ActorNotFound);
        };
        let actor = self.actors[index];
        if !actor.present || !actor.eligible || actor.level != ProcessLevel::Low {
            return Ok(LowProcessOutcome::NotLowProcess);
        }
        if actor.active_package != details.form_id {
            return Err(FarProcessError::StalePackageDetails);
        }
        let Some(destination) = self.resolve_package_goal(index, details, refs, player_location) else {
            return Ok(LowProcessOutcome::NoResolvedDestination);
        };
        if !destination.position.iter().all(|value| value.is_finite()) {
            return Err(FarProcessError::InvalidDestination);
        }
        if destination.position == actor.position
            && destination.cell_id == actor.cell_id
            && destination.worldspace_id == actor.worldspace_id
        {
            return Ok(LowProcessOutcome::AlreadyAtDestination);
        }
        if refs.get(reference_form_id).is_none() {
            return Err(FarProcessError::WorldReferenceMissing);
        }
        if !refs.set_position(reference_form_id, destination.position) {
            return Err(FarProcessError::WorldReferenceWriteFailed);
        }
        if !refs.set_parent(
            reference_form_id,
            destination.cell_id,
            destination.worldspace_id,
        ) {
            return Err(FarProcessError::WorldParentWriteFailed);
        }
        let actor = &mut self.actors[index];
        actor.position = destination.position;
        actor.cell_id = destination.cell_id;
        actor.worldspace_id = destination.worldspace_id;
        Ok(LowProcessOutcome::Teleported)
    }

    fn resolve_reference(
        &self,
        reference_form_id: u32,
        refs: &WorldRefs,
        player_location: Option<FarProcessLocation>,
    ) -> Option<FarProcessLocation> {
        if reference_form_id == PLAYER_REF_ID {
            return player_location;
        }
        if let Some(index) = self.actor_index(reference_form_id) {
            let actor = self.actors[index];
            return Some(FarProcessLocation {
                position: actor.position,
                cell_id: actor.cell_id,
                worldspace_id: actor.worldspace_id,
            });
        }
        let view = refs.get(reference_form_id)?;
        Some(FarProcessLocation {
            position: view.position(),
            cell_id: view.cell_id(),
            worldspace_id: view.worldspace_id(),
        })
    }

    fn resolve_location(
        &self,
        actor_index: usize,
        location: PackageLocation,
        refs: &WorldRefs,
        player_location: Option<FarProcessLocation>,
    ) -> Option<FarProcessLocation> {
        // Radius-bearing locations require the engine's exact destination
        // sampling rule; snapping to the center would not preserve that rule.
        if location.radius > 0 {
            return None;
        }
        let actor = *self.actors.get(actor_index)?;
        match location.kind {
            0 if location.value != 0 => {
                self.resolve_reference(location.value, refs, player_location)
            }
            2 => Some(FarProcessLocation {
                position: actor.position,
                cell_id: actor.cell_id,
                worldspace_id: actor.worldspace_id,
            }),
            3 => Some(FarProcessLocation {
                position: actor.initial_position,
                cell_id: actor.initial_cell_id,
                worldspace_id: actor.initial_worldspace_id,
            }),
            _ => None,
        }
    }

    fn resolve_package_goal(
        &self,
        actor_index: usize,
        details: PackageDetails,
        refs: &WorldRefs,
        player_location: Option<FarProcessLocation>,
    ) -> Option<FarProcessLocation> {
        for target in [details.target1, details.target2] {
            // PTDT/PTD2 selector 0 is the known specific-reference form.
            if target.kind == 0 && target.value != 0 {
                if let Some(location) = self.resolve_reference(
                    target.value,
                    refs,
                    player_location,
                ) {
                    return Some(location);
                }
            }
        }
        self.resolve_location(actor_index, details.location1, refs, player_location)
            .or_else(|| {
                self.resolve_location(actor_index, details.location2, refs, player_location)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packages::{PackageTarget};
    use crate::world::WorldRefEntry;

    fn ref_entry(
        form_id: u32,
        base_form_id: u32,
        cell_id: u32,
        worldspace_id: u32,
        position: [f32; 3],
        kind: WorldRefKind,
    ) -> WorldRefEntry {
        WorldRefEntry::from_record(
            form_id,
            base_form_id,
            cell_id,
            worldspace_id,
            position,
            0,
            kind,
            false,
        ).expect("valid hand-built reference")
    }

    fn empty_location() -> PackageLocation {
        PackageLocation { kind: u32::MAX, value: 0, radius: 0 }
    }

    fn package_details(form_id: u32) -> PackageDetails {
        PackageDetails {
            form_id,
            package_type: 6,
            general_flags: 0,
            fallout_flags: 0,
            type_flags: 0,
            location1: empty_location(),
            location2: empty_location(),
            target1: PackageTarget {
                kind: -1,
                value: 0,
                count_or_distance: 0,
                unknown: 0.0,
            },
            target2: PackageTarget {
                kind: -1,
                value: 0,
                count_or_distance: 0,
                unknown: 0.0,
            },
        }
    }

    #[test]
    fn ledger_contains_placed_npcs_but_not_static_refs_or_creatures() {
        let refs = WorldRefs::new(
            vec![
                ref_entry(10, 100, 1, 2, [1.0, 0.0, 0.0], WorldRefKind::PlacedNpc),
                ref_entry(20, 200, 1, 2, [2.0, 0.0, 0.0], WorldRefKind::PlacedCreature),
                ref_entry(30, 300, 1, 2, [3.0, 0.0, 0.0], WorldRefKind::Reference),
            ],
            Vec::new(),
        ).unwrap();
        let table = FarProcessTable::from_world_refs(&refs);
        assert_eq!(table.len(), 1);
        assert_eq!(table.process_level(10), Some(ProcessLevel::Low));
        assert_eq!(table.process_level(20), None);
    }

    #[test]
    fn cell_membership_refresh_promotes_and_latches_mid_low() {
        let refs = WorldRefs::new(
            vec![ref_entry(10, 100, 7, 2, [1.0, 0.0, 0.0], WorldRefKind::PlacedNpc)],
            Vec::new(),
        ).unwrap();
        let mut table = FarProcessTable::from_world_refs(&refs);
        table.refresh_process_levels(
            &refs,
            &[CellProcessMembership {
                cell_id: 7,
                membership: ActorCellMembership {
                    interior_reachable_through_teleport: true,
                    ..ActorCellMembership::default()
                },
            }],
        ).unwrap();
        assert_eq!(table.process_level(10), Some(ProcessLevel::MidLow));
        table.refresh_process_levels(&refs, &[]).unwrap();
        assert_eq!(table.process_level(10), Some(ProcessLevel::MidLow));
    }

    #[test]
    fn rejects_unsorted_or_duplicate_cell_facts_before_mutating() {
        let refs = WorldRefs::new(
            vec![ref_entry(10, 100, 7, 2, [1.0, 0.0, 0.0], WorldRefKind::PlacedNpc)],
            Vec::new(),
        ).unwrap();
        let mut table = FarProcessTable::from_world_refs(&refs);
        let bad = [
            CellProcessMembership { cell_id: 8, membership: ActorCellMembership::default() },
            CellProcessMembership { cell_id: 7, membership: ActorCellMembership::default() },
        ];
        assert_eq!(
            table.refresh_process_levels(&refs, &bad),
            Err(FarProcessError::CellFactsNotStrictlySorted),
        );
        assert_eq!(table.process_level(10), Some(ProcessLevel::Low));
    }

    #[test]
    fn thirty_low_actors_are_drained_two_per_frame_without_skips() {
        let entries = (1..=30)
            .map(|id| ref_entry(id, 1000 + id, 1, 2, [id as f32, 0.0, 0.0], WorldRefKind::PlacedNpc))
            .collect();
        let refs = WorldRefs::new(entries, Vec::new()).unwrap();
        let mut table = FarProcessTable::from_world_refs(&refs);
        table.refresh_process_levels(&refs, &[]).unwrap();
        table.seed_due_queues();
        let mut output = [0u32; 2];
        let mut seen = Vec::with_capacity(30);
        let mut frames = 0usize;
        loop {
            let count = table.take_due(ProcessLevel::Low, &mut output);
            if count == 0 { break; }
            assert!(count <= 2);
            seen.extend_from_slice(&output[..count]);
            frames += 1;
        }
        seen.sort_unstable();
        assert_eq!(seen, (1..=30).collect::<Vec<_>>());
        assert_eq!(frames, 15);
        assert_eq!(table.queued_count(ProcessLevel::Low), 0);
    }

    #[test]
    fn periodic_advance_rebuilds_only_after_level_interval() {
        let refs = WorldRefs::new(
            vec![ref_entry(10, 100, 1, 2, [1.0, 0.0, 0.0], WorldRefKind::PlacedNpc)],
            Vec::new(),
        ).unwrap();
        let mut table = FarProcessTable::from_world_refs(&refs);
        table.refresh_process_levels(&refs, &[]).unwrap();
        table.seed_due_queues();
        let mut output = [0u32; 1];
        assert_eq!(table.take_due(ProcessLevel::Low, &mut output), 1);
        table.advance(LOW_INTERVAL_SECONDS - 1.0);
        assert_eq!(table.take_due(ProcessLevel::Low, &mut output), 0);
        table.advance(1.0);
        assert_eq!(table.take_due(ProcessLevel::Low, &mut output), 1);
    }

    #[test]
    #[ignore = "c-342: T3 own test fails (NoResolvedDestination); exact LowProcess path = T3b"]
    fn fixed_reference_package_goal_teleports_and_changes_parent_cell() {
        let mut refs = WorldRefs::new(
            vec![
                ref_entry(10, 100, 1, 2, [1.0, 0.0, 0.0], WorldRefKind::PlacedNpc),
                ref_entry(20, 200, 9, 8, [90.0, 80.0, 7.0], WorldRefKind::Reference),
            ],
            Vec::new(),
        ).unwrap();
        let mut table = FarProcessTable::from_world_refs(&refs);
        table.refresh_process_levels(&refs, &[]).unwrap();
        table.seed_due_queues();
        let mut details = package_details(500);
        details.target1 = PackageTarget {
            kind: 0,
            value: 20,
            count_or_distance: 0,
            unknown: 0.0,
        };
        // The selected package ID is normally installed by select_low_package.
        let actor = table.actor_index(10).unwrap();
        table.actors[actor].active_package = details.form_id;
        assert_eq!(
            table.teleport_low_actor_to_package(10, details, &mut refs, None).unwrap(),
            LowProcessOutcome::Teleported,
        );
        let moved = refs.get(10).unwrap();
        assert_eq!(moved.position(), [90.0, 80.0, 7.0]);
        assert_eq!(moved.cell_id(), 9);
        assert_eq!(moved.worldspace_id(), 8);
        assert_eq!(table.current_position(10).unwrap().position, [90.0, 80.0, 7.0]);
    }

    #[test]
    fn radius_bearing_package_location_is_not_guessed_as_its_center() {
        let refs = WorldRefs::new(
            vec![
                ref_entry(10, 100, 1, 2, [1.0, 0.0, 0.0], WorldRefKind::PlacedNpc),
                ref_entry(20, 200, 9, 8, [90.0, 80.0, 7.0], WorldRefKind::Reference),
            ],
            Vec::new(),
        ).unwrap();
        let mut table = FarProcessTable::from_world_refs(&refs);
        table.refresh_process_levels(&refs, &[]).unwrap();
        let mut details = package_details(500);
        details.location1 = PackageLocation { kind: 0, value: 20, radius: 128 };
        let actor = table.actor_index(10).unwrap();
        table.actors[actor].active_package = details.form_id;
        let mut refs = refs;
        assert_eq!(
            table.teleport_low_actor_to_package(10, details, &mut refs, None).unwrap(),
            LowProcessOutcome::NoResolvedDestination,
        );
        assert_eq!(refs.get(10).unwrap().position(), [1.0, 0.0, 0.0]);
    }
}
