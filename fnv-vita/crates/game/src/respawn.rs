//! Cell expiry and the persisted-state consequences of a cell reset.
//!
//! This module decides whether a detached cell has expired. It does not load
//! or attach the cell; the caller performs the reset when the player next
//! enters it and applies the returned effects to world references.

use crate::containers::{ContainerRollState, ContainerTable, ContainerTakeState};

/// ECZN DATA flag: cells in this encounter zone never reset.
pub const ENCOUNTER_ZONE_NEVER_RESETS: u8 = 0x01;
/// ECZN DATA flag: below the zone's minimum, use the PC's level.
pub const ENCOUNTER_ZONE_MATCH_PC_BELOW_MINIMUM: u8 = 0x02;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EncounterZoneInfo {
    /// ECZN DATA minimum level (signed byte).
    pub minimum_level: i8,
    /// ECZN DATA flags byte.
    pub flags: u8,
}

impl EncounterZoneInfo {
    pub const fn never_resets(self) -> bool {
        self.flags & ENCOUNTER_ZONE_NEVER_RESETS != 0
    }

    pub const fn match_pc_below_minimum(self) -> bool {
        self.flags & ENCOUNTER_ZONE_MATCH_PC_BELOW_MINIMUM != 0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellRespawnFlags {
    /// An already-decoded cell-level veto supplied by the caller.
    ///
    /// The documented FNV CELL DATA flag byte has no named No Reset bit; do
    /// not decode this from an invented bit mask. ECZN Never Resets is handled
    /// separately through `encounter_zone`.
    pub no_reset: bool,
    /// Effective encounter-zone data for this cell, including save/runtime
    /// changes to its flags when available. `None` means no assigned ECZN.
    pub encounter_zone: Option<EncounterZoneInfo>,
}

impl CellRespawnFlags {
    pub const fn never_resets(self) -> bool {
        if self.no_reset {
            return true;
        }
        match self.encounter_zone {
            Some(zone) => zone.never_resets(),
            None => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellRespawnSettings {
    /// FNV GMST `iHoursToRespawnCell`.
    pub hours_to_respawn_cell: i32,
    /// Optional title/build-specific cleared-cell interval.
    ///
    /// FNV's documented settings list exposes `iHoursToRespawnCell` (default
    /// 72) but does not document `iHoursToRespawnCellCleared`. `None` therefore
    /// uses the ordinary FNV interval for cleared and uncleared cells. Set
    /// `Some` only when the target executable/settings table confirms it.
    pub hours_to_respawn_cell_cleared: Option<i32>,
}

/// Return whether a detached cell's reset interval has elapsed.
///
/// `last_visit_days` is the cell's detach timestamp expressed as game days;
/// `now_days` is the current `GameDaysPassed` value. The engine compares whole
/// game hours: `floor(now_days * 24) - floor(last_visit_days * 24)`. Zero (or
/// an invalid timestamp) means no usable detach time. The original expiry
/// helper also treats the reset sentinel timestamps -1 and -2 as expired.
///
/// Expiry is only a decision: the cell is actually reset by the caller when
/// it is next entered. `cleared` selects the optional interval only when a
/// target-specific cleared setting has been verified.
pub fn cell_needs_reset(
    last_visit_days: f64,
    now_days: f64,
    cleared: bool,
    flags: CellRespawnFlags,
    settings: CellRespawnSettings,
) -> bool {
    if flags.never_resets() {
        return false;
    }

    // Detach-time sentinel values used by the original expiry path.
    if last_visit_days == -1.0 || last_visit_days == -2.0 {
        return true;
    }

    // A zero detach time means no usable timestamp; it is not an expired cell.
    if !last_visit_days.is_finite() || last_visit_days <= 0.0 || !now_days.is_finite() {
        return false;
    }

    let last_hours = (last_visit_days * 24.0).floor();
    let now_hours = (now_days * 24.0).floor();
    if !last_hours.is_finite() || !now_hours.is_finite() {
        return false;
    }

    let interval = if cleared {
        settings
            .hours_to_respawn_cell_cleared
            .unwrap_or(settings.hours_to_respawn_cell)
    } else {
        settings.hours_to_respawn_cell
    };

    now_hours - last_hours >= f64::from(interval)
}

/// Work the cell/world layer must perform after `cell_needs_reset` returns
/// true. These are instructions, not a claim that every reference respawns:
/// the caller still filters placed references and actors by their own native
/// respawn flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellResetEffects {
    pub reset_cell: bool,
    pub restore_respawning_placed_items: bool,
    pub restore_dead_respawning_actors: bool,
    pub reroll_respawning_containers: bool,
    /// Carried through for leveled-list evaluation; it does not affect the
    /// reset timer. Zero has the GECK's auto-level meaning.
    pub encounter_zone_minimum_level: Option<i8>,
    pub encounter_zone_match_pc_below_minimum: bool,
}

pub fn cell_reset_effects(
    needs_reset: bool,
    flags: CellRespawnFlags,
) -> CellResetEffects {
    let reset = needs_reset && !flags.never_resets();
    let zone = flags.encounter_zone;
    CellResetEffects {
        reset_cell: reset,
        restore_respawning_placed_items: reset,
        restore_dead_respawning_actors: reset,
        reroll_respawning_containers: reset,
        encounter_zone_minimum_level: zone.map(|value| value.minimum_level),
        encounter_zone_match_pc_below_minimum: zone
            .map_or(false, EncounterZoneInfo::match_pc_below_minimum),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContainerResetSummary {
    /// Number of saved LVLI roll records removed.
    pub removed_roll_records: usize,
    /// Number of rolled item rows belonging to those records.
    pub removed_roll_items: usize,
    /// Number of saved per-item take rows removed.
    pub removed_take_entries: usize,
}

/// Discard saved state for respawning containers in one cell's container
/// table. Pass the table for the cell being reset (not a world-wide aggregate:
/// `ContainerRecord` has no cell identifier).
///
/// A roll record is removed even when its rolled result was empty. Every take
/// entry for the same respawning container is also removed, because its item
/// indices/counts describe the pre-reset contents. Non-respawning containers
/// and ledger entries whose reference is absent from this table are retained.
///
/// After this call, reload/restore the cell's baked container templates before
/// rolling again. Then call `roll_container_with_globals`, followed by
/// `apply_saved_rolls`/`apply_saved_takes` for the surviving non-respawn rows.
pub fn drop_respawning_container_state(
    reset_cell: bool,
    cell_containers: &ContainerTable,
    rolls: &mut ContainerRollState,
    takes: &mut ContainerTakeState,
) -> ContainerResetSummary {
    if !reset_cell {
        return ContainerResetSummary::default();
    }

    let (removed_roll_records, removed_roll_items) =
        rolls.retain_containers(|ref_id| {
            !cell_containers
                .containers
                .iter()
                .any(|container| container.ref_form_id == ref_id && container.respawns)
        });
    let removed_take_entries = takes.retain_containers(|ref_id| {
        !cell_containers
            .containers
            .iter()
            .any(|container| container.ref_form_id == ref_id && container.respawns)
    });

    ContainerResetSummary {
        removed_roll_records,
        removed_roll_items,
        removed_take_entries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::containers::{
        ContainerRecord, ContainerRollState, ContainerTable, ContainerTakeState,
    };

    fn settings() -> CellRespawnSettings {
        CellRespawnSettings {
            hours_to_respawn_cell: 72,
            hours_to_respawn_cell_cleared: None,
        }
    }

    fn zone(flags: u8, minimum_level: i8) -> CellRespawnFlags {
        CellRespawnFlags {
            no_reset: false,
            encounter_zone: Some(EncounterZoneInfo {
                minimum_level,
                flags,
            }),
        }
    }

    fn container(ref_form_id: u32, respawns: bool) -> ContainerRecord {
        ContainerRecord {
            ref_form_id,
            base_form_id: 0x9000,
            pos: [0.0, 0.0, 0.0],
            lock_level: 0,
            respawns,
            name: "Fixture".to_owned(),
            items: Vec::new(),
            disabled: false,
        }
    }

    #[test]
    fn expiry_uses_elapsed_whole_game_hours_and_inclusive_boundary() {
        let flags = CellRespawnFlags::default();
        // 10.0 -> 12.999 days is 71 whole hours after flooring both stamps.
        assert!(!cell_needs_reset(10.0, 12.999, false, flags, settings()));
        // 10.0 -> 13.0 days is exactly 72 whole hours.
        assert!(cell_needs_reset(10.0, 13.0, false, flags, settings()));
    }

    #[test]
    fn cleared_interval_is_optional_and_falls_back_to_the_fnv_interval() {
        let flags = CellRespawnFlags::default();
        let with_cleared = CellRespawnSettings {
            hours_to_respawn_cell: 72,
            hours_to_respawn_cell_cleared: Some(144),
        };
        assert!(cell_needs_reset(10.0, 13.0, false, flags, with_cleared));
        assert!(!cell_needs_reset(10.0, 13.0, true, flags, with_cleared));
        assert!(cell_needs_reset(10.0, 16.0, true, flags, with_cleared));
        assert!(cell_needs_reset(10.0, 13.0, true, flags, settings()));
    }

    #[test]
    fn cell_and_encounter_zone_never_reset_veto_expiry_and_sentinels() {
        let cell_veto = CellRespawnFlags {
            no_reset: true,
            encounter_zone: None,
        };
        assert!(!cell_needs_reset(-1.0, 100.0, false, cell_veto, settings()));
        assert!(!cell_needs_reset(1.0, 100.0, false, zone(ENCOUNTER_ZONE_NEVER_RESETS, 0), settings()));
        assert!(cell_needs_reset(-1.0, 100.0, false, CellRespawnFlags::default(), settings()));
        assert!(cell_needs_reset(-2.0, 100.0, false, CellRespawnFlags::default(), settings()));
    }

    #[test]
    fn zero_or_invalid_detach_time_is_not_treated_as_expired() {
        let flags = CellRespawnFlags::default();
        assert!(!cell_needs_reset(0.0, 100.0, false, flags, settings()));
        assert!(!cell_needs_reset(f64::NAN, 100.0, false, flags, settings()));
        assert!(!cell_needs_reset(1.0, f64::INFINITY, false, flags, settings()));
    }

    #[test]
    fn reset_effects_keep_zone_level_flags_as_plain_data() {
        let flags = zone(ENCOUNTER_ZONE_MATCH_PC_BELOW_MINIMUM, 12);
        let effects = cell_reset_effects(true, flags);
        assert!(effects.reset_cell);
        assert!(effects.restore_respawning_placed_items);
        assert!(effects.restore_dead_respawning_actors);
        assert!(effects.reroll_respawning_containers);
        assert_eq!(effects.encounter_zone_minimum_level, Some(12));
        assert!(effects.encounter_zone_match_pc_below_minimum);

        let blocked = cell_reset_effects(true, zone(ENCOUNTER_ZONE_NEVER_RESETS, 5));
        assert!(!blocked.reset_cell);
        assert!(!blocked.reroll_respawning_containers);
    }

    #[test]
    fn reset_drops_only_respawning_container_rolls_and_takes() {
        let table = ContainerTable {
            containers: vec![
                container(0x1001, true),
                container(0x1002, true),
                container(0x2001, false),
            ],
            leveled_lists: Vec::new(),
        };
        let mut rolls = ContainerRollState::new();
        assert!(rolls.set_roll(0x1001, &[(0x3001, 2), (0x3002, 1)]));
        // An empty result is still a saved roll and must be discarded too.
        assert!(rolls.set_roll(0x1002, &[]));
        assert!(rolls.set_roll(0x2001, &[(0x4001, 5)]));
        // An ID not present in this cell table is retained defensively.
        assert!(rolls.set_roll(0x3001, &[(0x5001, 1)]));

        let mut takes = ContainerTakeState::new();
        assert!(takes.set_remaining_count(0x1001, 0, 0));
        assert!(takes.set_remaining_count(0x1002, 1, 0));
        assert!(takes.set_remaining_count(0x2001, 0, 3));
        assert!(takes.set_remaining_count(0x3001, 0, 1));

        let summary = drop_respawning_container_state(true, &table, &mut rolls, &mut takes);
        assert_eq!(summary.removed_roll_records, 2);
        assert_eq!(summary.removed_roll_items, 2);
        assert_eq!(summary.removed_take_entries, 2);
        assert_eq!(rolls.items_for(0x1001), None);
        assert_eq!(rolls.items_for(0x1002), None);
        assert_eq!(rolls.items_for(0x2001).unwrap()[0].item_id, 0x4001);
        assert_eq!(rolls.items_for(0x3001).unwrap()[0].item_id, 0x5001);
        assert_eq!(takes.entries().len(), 2);
        assert_eq!(takes.remaining_count(0x2001, 0, 5), 3);
        assert_eq!(takes.remaining_count(0x3001, 0, 5), 1);
    }

    #[test]
    fn non_reset_keeps_all_container_ledgers_unchanged() {
        let table = ContainerTable {
            containers: vec![container(0x1001, true)],
            leveled_lists: Vec::new(),
        };
        let mut rolls = ContainerRollState::new();
        assert!(rolls.set_roll(0x1001, &[(0x3001, 2)]));
        let mut takes = ContainerTakeState::new();
        assert!(takes.set_remaining_count(0x1001, 0, 1));

        let summary = drop_respawning_container_state(false, &table, &mut rolls, &mut takes);
        assert_eq!(summary, ContainerResetSummary::default());
        assert!(rolls.items_for(0x1001).is_some());
        assert_eq!(takes.entries().len(), 1);
    }
}
