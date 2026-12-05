//! Fallout: New Vegas player fame/infamy state, keyed by REPU FormID.
//!
//! QPK v4 supplies one REPU row per reputation. Its DATA value is the
//! reputation's scale; GMS1 supplies the five AddReputation bump amounts and
//! the three reputation threshold ratios. The runtime store is fixed-capacity
//! and does not allocate while commands execute.
//!
//! Command contracts:
//! * AddReputation: flag 0 adds infamy, flag 1 adds fame; signed selector
//!   +/-1..5 selects the corresponding fReputationBump* GMST.
//! * RemoveReputation: flag 0 removes infamy, flag 1 removes fame; selector
//!   1..5 selects the corresponding fReputationBump* GMST.
//! * SetReputation: flag 0 sets infamy, flag 1 sets fame.
//! * GetReputationPct: returns the selected lane divided by REPU DATA, clamped
//!   to the documented 0..1 range.
//! * GetReputationThreshold: axis 0=mixed, 1=good, 2=bad.
//!
//! The mixed-axis 4x4 table is taken from the published FNV reputation matrix.
//! The engine's exact good/bad threshold formula has not been recovered from
//! nv-rs or an authoritative decompilation. The good/bad result below is a
//! provisional threshold-ratio implementation using the documented GMSTs;
//! retain this note until compared with the executable on boundary values.
use crate::qpack::Qpack;

pub const MAX_REPUTATIONS: usize = 32;

const DEFAULT_BUMPS: [f32; 5] = [1.0, 2.0, 4.0, 7.0, 12.0];
const DEFAULT_THRESHOLDS: [f32; 3] = [0.15, 0.50, 1.0];

#[derive(Debug, Clone, Copy, PartialEq)]
struct ReputationEntry {
    form_id: u32,
    scale: f32,
    fame: f32,
    infamy: f32,
}

impl ReputationEntry {
    const EMPTY: Self = Self {
        form_id: 0,
        scale: 0.0,
        fame: 0.0,
        infamy: 0.0,
    };
}

/// Fixed-capacity runtime fame and infamy table.
#[derive(Debug, Clone)]
pub struct ReputationTable {
    entries: [ReputationEntry; MAX_REPUTATIONS],
    count: usize,
    bumps: [f32; 5],
    thresholds: [f32; 3],
}

impl Default for ReputationTable {
    fn default() -> Self {
        Self::new()
    }
}

impl ReputationTable {
    pub fn new() -> Self {
        Self {
            entries: [ReputationEntry::EMPTY; MAX_REPUTATIONS],
            count: 0,
            bumps: DEFAULT_BUMPS,
            thresholds: DEFAULT_THRESHOLDS,
        }
    }

    /// Seed all REPU rows and the known reputation GMSTs from QPK v4.
    /// Older packs with no REPU/GMS1 data produce an empty table with vanilla
    /// defaults. `None` indicates malformed values or table-capacity overflow.
    pub fn from_qpack(pack: &Qpack<'_>) -> Option<Self> {
        if pack.reputation_count() > MAX_REPUTATIONS {
            return None;
        }
        let mut table = Self::new();
        for index in 0..pack.reputation_count() {
            let row = pack.reputation_at(index)?;
            if !table.add_record(row.form_id, row.data) {
                return None;
            }
        }
        for name in [
            "fReputationBumpVeryMinor",
            "fReputationBumpMinor",
            "fReputationBumpAverage",
            "fReputationBumpMajor",
            "fReputationBumpVeryMajor",
            "fReputationThresholdOne",
            "fReputationThresholdTwo",
            "fReputationThresholdThree",
        ] {
            if let Some(authored) = pack.gmst_f32(name) {
                if !table.set_game_setting(name, authored) {
                    return None;
                }
            }
        }
        Some(table)
    }

    pub const fn count(&self) -> usize {
        self.count
    }

    /// Insert or replace the REPU DATA value. Duplicate FormIDs replace the
    /// scale but preserve already accumulated fame/infamy.
    pub fn add_record(&mut self, form_id: u32, scale: f32) -> bool {
        if form_id == 0 || !scale.is_finite() || scale < 0.0 {
            return false;
        }
        let index = match self.entries[..self.count]
            .binary_search_by_key(&form_id, |entry| entry.form_id)
        {
            Ok(index) => {
                self.entries[index].scale = scale;
                return true;
            }
            Err(index) => index,
        };
        if self.count >= self.entries.len() {
            return false;
        }
        self.entries[index..=self.count].rotate_right(1);
        self.entries[index] = ReputationEntry {
            form_id,
            scale,
            fame: 0.0,
            infamy: 0.0,
        };
        self.count += 1;
        true
    }

    /// Override one of the source GameSettings values. Names are case-
    /// insensitive, matching the QPK GMST reader.
    pub fn set_game_setting(&mut self, name: &str, value: f32) -> bool {
        if !value.is_finite() || value < 0.0 {
            return false;
        }
        if name.eq_ignore_ascii_case("fReputationBumpVeryMinor") {
            self.bumps[0] = value;
        } else if name.eq_ignore_ascii_case("fReputationBumpMinor") {
            self.bumps[1] = value;
        } else if name.eq_ignore_ascii_case("fReputationBumpAverage") {
            self.bumps[2] = value;
        } else if name.eq_ignore_ascii_case("fReputationBumpMajor") {
            self.bumps[3] = value;
        } else if name.eq_ignore_ascii_case("fReputationBumpVeryMajor") {
            self.bumps[4] = value;
        } else if name.eq_ignore_ascii_case("fReputationThresholdOne") {
            self.thresholds[0] = value;
        } else if name.eq_ignore_ascii_case("fReputationThresholdTwo") {
            self.thresholds[1] = value;
        } else if name.eq_ignore_ascii_case("fReputationThresholdThree") {
            self.thresholds[2] = value;
        } else {
            return false;
        }
        true
    }

    fn entry_index(&self, form_id: u32) -> Option<usize> {
        self.entries[..self.count]
            .binary_search_by_key(&form_id, |entry| entry.form_id)
            .ok()
    }

    pub fn fame(&self, form_id: u32) -> Option<f32> {
        self.entry_index(form_id).map(|index| self.entries[index].fame)
    }

    pub fn infamy(&self, form_id: u32) -> Option<f32> {
        self.entry_index(form_id).map(|index| self.entries[index].infamy)
    }

    /// Add a vanilla 1..5 reputation bump. Negative selectors subtract the
    /// same GMST amount; zero is invalid. `fame_infamy` is 0=infamy,
    /// 1=fame, as in the GECK command contract.
    pub fn add_reputation(&mut self, form_id: u32, fame_infamy: i32, selector: i32) -> bool {
        let Some(index) = self.entry_index(form_id) else {
            return false;
        };
        let lane = match fame_infamy {
            0 => 1,
            1 => 0,
            _ => return false,
        };
        if selector == 0 {
            return false;
        }
        let Some(magnitude) = selector.checked_abs() else {
            return false;
        };
        if !(1..=5).contains(&magnitude) {
            return false;
        }
        let delta = self.bumps[(magnitude - 1) as usize]
            * if selector < 0 { -1.0 } else { 1.0 };
        if !delta.is_finite() {
            return false;
        }
        let current = if lane == 0 {
            self.entries[index].fame
        } else {
            self.entries[index].infamy
        };
        let updated = current + delta;
        if !updated.is_finite() {
            return false;
        }
        let updated = updated.max(0.0);
        if lane == 0 {
            self.entries[index].fame = updated;
        } else {
            self.entries[index].infamy = updated;
        }
        true
    }

    /// Remove a vanilla 1..5 reputation bump. The amount selector is positive;
    /// the chosen fame/infamy lane is clamped at zero after subtraction.
    pub fn remove_reputation(&mut self, form_id: u32, fame_infamy: i32, selector: i32) -> bool {
        if !(1..=5).contains(&selector) {
            return false;
        }
        self.add_reputation(form_id, fame_infamy, -selector)
    }

    /// Set fame or infamy to an exact float amount. Vanilla reputation points
    /// are stored as exact finite floats; REPU DATA is the faction's scale,
    /// not a clamp on the stored value.
    pub fn set_reputation(&mut self, form_id: u32, fame_infamy: i32, amount: f32) -> bool {
        if !amount.is_finite() {
            return false;
        }
        let Some(index) = self.entry_index(form_id) else {
            return false;
        };
        match fame_infamy {
            0 => self.entries[index].infamy = amount,
            1 => self.entries[index].fame = amount,
            _ => return false,
        }
        true
    }

    /// Apply an exact signed delta to one lane. The stored lane cannot fall
    /// below zero, matching the existing host implementation of AddReputationExact.
    pub fn add_reputation_exact(
        &mut self,
        form_id: u32,
        fame_infamy: i32,
        amount: f32,
    ) -> bool {
        if !amount.is_finite() {
            return false;
        }
        let current = match fame_infamy {
            0 => self.infamy(form_id),
            1 => self.fame(form_id),
            _ => return false,
        };
        let Some(current) = current else {
            return false;
        };
        let updated = (current + amount).max(0.0);
        self.set_reputation(form_id, fame_infamy, updated)
    }

    /// Remove an exact non-negative amount from one lane, clamping at zero.
    pub fn remove_reputation_exact(
        &mut self,
        form_id: u32,
        fame_infamy: i32,
        amount: f32,
    ) -> bool {
        if !amount.is_finite() || amount < 0.0 {
            return false;
        }
        let current = match fame_infamy {
            0 => self.infamy(form_id),
            1 => self.fame(form_id),
            _ => return false,
        };
        let Some(current) = current else {
            return false;
        };
        let updated = (current - amount).max(0.0);
        self.set_reputation(form_id, fame_infamy, updated)
    }

    /// Return the selected lane as a fraction of REPU DATA, constrained to
    /// GetReputationPct's documented 0..1 range.
    pub fn get_reputation_pct(&self, form_id: u32, fame_infamy: i32) -> Option<f32> {
        let index = self.entry_index(form_id)?;
        let entry = self.entries[index];
        let value = match fame_infamy {
            0 => entry.infamy,
            1 => entry.fame,
            _ => return None,
        };
        Some(self.ratio(value, entry.scale).clamp(0.0, 1.0))
    }

    /// Snapshot runtime lanes for save-time persistence. Rows are naturally
    /// sorted by FormID because the backing table is kept sorted. This allocates
    /// only when saving, never while a script command executes.
    pub fn save_rows(&self) -> Vec<(u32, f32, f32)> {
        self.entries[..self.count]
            .iter()
            .map(|entry| (entry.form_id, entry.fame, entry.infamy))
            .collect()
    }

    /// Restore saved runtime lanes. Validation is completed before mutation;
    /// duplicate/unknown FormIDs and non-finite values reject the whole snapshot.
    /// Entries not present in the snapshot are reset to neutral.
    pub fn restore_rows(&mut self, rows: &[(u32, f32, f32)]) -> bool {
        for (index, (form_id, fame, infamy)) in rows.iter().copied().enumerate() {
            if !fame.is_finite() || !infamy.is_finite() || self.entry_index(form_id).is_none() {
                return false;
            }
            if rows[..index].iter().any(|previous| previous.0 == form_id) {
                return false;
            }
        }
        for entry in &mut self.entries[..self.count] {
            entry.fame = 0.0;
            entry.infamy = 0.0;
        }
        for (form_id, fame, infamy) in rows.iter().copied() {
            let Some(index) = self.entry_index(form_id) else {
                return false;
            };
            self.entries[index].fame = fame;
            self.entries[index].infamy = infamy;
        }
        true
    }

    /// Return the reputation classification for one of the three axes:
    /// 0=mixed, 1=good/fame, 2=bad/infamy.
    ///
    /// The published 4x4 matrix classifies the combined fame/infamy bands.
    /// Its cell value is returned only on the cell's active axis. The neutral
    /// cell is 1 on all three axes. The two high mixed cells (the symmetric
    /// range-3/range-4 pair) return 2 on the mixed axis; they represent Dark
    /// Hero and Soft-Hearted Devil, which the script function cannot tell apart.
    pub fn get_reputation_threshold(&self, form_id: u32, axis: i32) -> Option<i32> {
        if !(0..=2).contains(&axis) {
            return None;
        }
        let Some(index) = self.entry_index(form_id) else {
            return Some(0);
        };
        let entry = self.entries[index];

        // Rows are Infamy ranges; columns are Fame ranges. These are the
        // published four-by-four reputation classifications.
        const MATRIX: [[i32; 4]; 4] = [
            [1, 4, 5, 6],
            [4, 3, 2, 3],
            [5, 2, 4, 2],
            [6, 3, 2, 5],
        ];

        let fame_range = self.range(entry.fame, entry.scale);
        let infamy_range = self.range(entry.infamy, entry.scale);
        let cell = MATRIX[infamy_range][fame_range];

        // The lowest/lowest cell is neutral. GECK specifies 1 on all axes.
        if cell == 1 {
            return Some(1);
        }

        // The diagonal reputation cells (Mixed, Unpredictable, Wild Child)
        // and the symmetric high mixed pair (Dark Hero / Soft-Hearted Devil)
        // belong to axis 0. In particular, axis 0 must never return 6.
        let mixed = fame_range == infamy_range
            || (fame_range == 2 && infamy_range == 3)
            || (fame_range == 3 && infamy_range == 2);

        let result = if mixed {
            if axis == 0 { cell } else { 0 }
        } else if fame_range > infamy_range {
            if axis == 1 { cell } else { 0 }
        } else if infamy_range > fame_range {
            if axis == 2 { cell } else { 0 }
        } else {
            0
        };

        Some(result)
    }

    fn ratio(&self, value: f32, scale: f32) -> f32 {
        if scale > 0.0 {
            value.max(0.0) / scale
        } else if value > 0.0 {
            f32::INFINITY
        } else {
            0.0
        }
    }

    fn range(&self, value: f32, scale: f32) -> usize {
        let ratio = self.ratio(value, scale);
        if ratio < self.thresholds[0] {
            0
        } else if ratio < self.thresholds[1] {
            1
        } else if ratio < self.thresholds[2] {
            2
        } else {
            3
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_reputation_uses_bump_gmsts_and_signed_selector() {
        let mut table = ReputationTable::new();
        assert!(table.add_record(0x0100_1000, 15.0));
        assert!(table.set_game_setting("fReputationBumpVeryMajor", 12.0));
        assert!(table.add_reputation(0x0100_1000, 1, 5));
        assert_eq!(table.fame(0x0100_1000), Some(12.0));
        assert!(!table.add_reputation(0x0100_1000, 1, 0));
        assert!(table.add_reputation(0x0100_1000, 1, -2));
        assert_eq!(table.fame(0x0100_1000), Some(10.0));
        assert!(table.add_reputation(0x0100_1000, 0, 3));
        assert_eq!(table.infamy(0x0100_1000), Some(4.0));
        assert!(!table.add_reputation(0x0100_1000, 2, 1));
        assert!(!table.add_reputation(0x0100_1000, 1, 6));
    }

    #[test]
    fn remove_reputation_uses_bump_gmsts_and_clamps_at_zero() {
        let mut table = ReputationTable::new();
        assert!(table.add_record(0x0100_1000, 100.0));
        assert!(table.set_game_setting("fReputationBumpMajor", 7.0));
        assert!(table.set_reputation(0x0100_1000, 1, 5.0));
        assert!(table.remove_reputation(0x0100_1000, 1, 4));
        assert_eq!(table.fame(0x0100_1000), Some(0.0));
        assert!(!table.remove_reputation(0x0100_1000, 1, 0));
        assert!(!table.remove_reputation(0x0100_1000, 1, 6));
    }

    #[test]
    fn set_reputation_overwrites_each_axis_with_exact_values() {
        let mut table = ReputationTable::new();
        assert!(table.add_record(0x0100_1000, 15.0));
        assert!(table.set_reputation(0x0100_1000, 1, 123.5));
        assert_eq!(table.fame(0x0100_1000), Some(123.5));
        assert!(table.set_reputation(0x0100_1000, 0, 8.25));
        assert_eq!(table.infamy(0x0100_1000), Some(8.25));
        assert!(table.set_reputation(0x0100_1000, 1, 99.0));
        assert_eq!(table.fame(0x0100_1000), Some(99.0));
        assert!(!table.set_reputation(0x0100_1000, 2, 1.0));
    }

    #[test]
    fn exact_add_and_remove_are_finite_and_clamped() {
        let mut table = ReputationTable::new();
        assert!(table.add_record(0x0100_1000, 100.0));
        assert!(table.set_reputation(0x0100_1000, 1, 20.0));
        assert!(table.add_reputation_exact(0x0100_1000, 1, 3.25));
        assert_eq!(table.fame(0x0100_1000), Some(23.25));
        assert!(table.add_reputation_exact(0x0100_1000, 1, -1.0));
        assert_eq!(table.fame(0x0100_1000), Some(22.25));
        assert!(table.remove_reputation_exact(0x0100_1000, 1, 30.0));
        assert_eq!(table.fame(0x0100_1000), Some(0.0));
        assert!(!table.remove_reputation_exact(0x0100_1000, 1, -1.0));
        assert!(!table.add_reputation_exact(0x0100_1000, 1, f32::NAN));
    }

    #[test]
    fn reputation_pct_uses_repu_scale_and_clamps_to_zero_one() {
        let mut table = ReputationTable::new();
        assert!(table.add_record(0x0100_1000, 200.0));
        assert!(table.set_reputation(0x0100_1000, 1, 50.0));
        assert!(table.set_reputation(0x0100_1000, 0, 300.0));
        assert_eq!(table.get_reputation_pct(0x0100_1000, 1), Some(0.25));
        assert_eq!(table.get_reputation_pct(0x0100_1000, 0), Some(1.0));
        assert!(table.set_reputation(0x0100_1000, 1, -2.0));
        assert_eq!(table.get_reputation_pct(0x0100_1000, 1), Some(0.0));
        assert_eq!(table.get_reputation_pct(0x0100_1000, 2), None);
        assert_eq!(table.get_reputation_pct(0x0100_9999, 1), None);
    }

    #[test]
    fn save_rows_round_trip_and_reject_invalid_snapshots_atomically() {
        let mut source = ReputationTable::new();
        assert!(source.add_record(0x0100_1000, 100.0));
        assert!(source.add_record(0x0100_2000, 50.0));
        assert!(source.set_reputation(0x0100_1000, 1, 22.5));
        assert!(source.set_reputation(0x0100_2000, 0, -3.0));
        let rows = source.save_rows();

        let mut restored = ReputationTable::new();
        assert!(restored.add_record(0x0100_1000, 100.0));
        assert!(restored.add_record(0x0100_2000, 50.0));
        assert!(restored.restore_rows(&rows));
        assert_eq!(restored.fame(0x0100_1000), Some(22.5));
        assert_eq!(restored.infamy(0x0100_2000), Some(-3.0));

        let before = restored.save_rows();
        assert!(!restored.restore_rows(&[(0x0100_1000, 1.0, 2.0), (0x0100_1000, 3.0, 4.0)]));
        assert!(!restored.restore_rows(&[(0x0100_9999, 1.0, 2.0)]));
        assert!(!restored.restore_rows(&[(0x0100_1000, f32::NAN, 2.0)]));
        assert_eq!(restored.save_rows(), before);
    }

    fn set_reputation_ranges(
        table: &mut ReputationTable,
        form_id: u32,
        fame_range: usize,
        infamy_range: usize,
    ) {
        // Synthetic representatives for GMST ratios [0.15, 0.50, 1.00]
        // with REPU scale 100.0. The value 1.0 is inside range zero.
        const REPRESENTATIVE: [f32; 4] = [1.0, 15.0, 50.0, 100.0];
        assert!(table.set_reputation(form_id, 1, REPRESENTATIVE[fame_range]));
        assert!(table.set_reputation(form_id, 0, REPRESENTATIVE[infamy_range]));
    }

    #[test]
    fn threshold_matrix_routes_each_cell_to_its_documented_axis() {
        let form_id = 0x0100_1000;
        let mut table = ReputationTable::new();
        assert!(table.add_record(form_id, 100.0));

        // Expected tuple order is [mixed, good, bad]. Rows are Infamy ranges;
        // columns are Fame ranges. This includes the two mixed value-2 cells.
        const EXPECTED: [[[i32; 3]; 4]; 4] = [
            [[1, 1, 1], [0, 4, 0], [0, 5, 0], [0, 6, 0]],
            [[0, 0, 4], [3, 0, 0], [0, 2, 0], [0, 3, 0]],
            [[0, 0, 5], [0, 0, 2], [4, 0, 0], [2, 0, 0]],
            [[0, 0, 6], [0, 0, 3], [2, 0, 0], [5, 0, 0]],
        ];

        for infamy_range in 0..4 {
            for fame_range in 0..4 {
                set_reputation_ranges(&mut table, form_id, fame_range, infamy_range);
                for axis in 0..3 {
                    assert_eq!(
                        table.get_reputation_threshold(form_id, axis as i32),
                        Some(EXPECTED[infamy_range][fame_range][axis]),
                        "fame range {fame_range}, infamy range {infamy_range}, axis {axis}"
                    );
                }
            }
        }
    }

    #[test]
    fn threshold_exact_gmst_boundaries_advance_the_matrix_band() {
        let form_id = 0x0100_1000;
        let mut table = ReputationTable::new();
        assert!(table.add_record(form_id, 100.0));

        // Fame-only: 15%, 50%, and 100% advance to the next published band.
        for (fame, expected) in [(14.99, 1), (15.0, 4), (50.0, 5), (100.0, 6)] {
            assert!(table.set_reputation(form_id, 1, fame));
            assert!(table.set_reputation(form_id, 0, 0.0));
            assert_eq!(table.get_reputation_threshold(form_id, 1), Some(expected));
        }

        // Infamy-only is symmetric on the bad axis.
        for (infamy, expected) in [(14.99, 1), (15.0, 4), (50.0, 5), (100.0, 6)] {
            assert!(table.set_reputation(form_id, 1, 0.0));
            assert!(table.set_reputation(form_id, 0, infamy));
            assert_eq!(table.get_reputation_threshold(form_id, 2), Some(expected));
        }
    }

    #[test]
    fn mixed_axis_never_returns_six_and_inactive_axes_return_zero() {
        let form_id = 0x0100_1000;
        let mut table = ReputationTable::new();
        assert!(table.add_record(form_id, 100.0));

        // The matrix's range-4 good/bad cells are 6, but only on their own axis.
        assert!(table.set_reputation(form_id, 1, 100.0));
        assert!(table.set_reputation(form_id, 0, 1.0));
        assert_eq!(table.get_reputation_threshold(form_id, 0), Some(0));
        assert_eq!(table.get_reputation_threshold(form_id, 1), Some(6));
        assert_eq!(table.get_reputation_threshold(form_id, 2), Some(0));

        assert!(table.set_reputation(form_id, 1, 1.0));
        assert!(table.set_reputation(form_id, 0, 100.0));
        assert_eq!(table.get_reputation_threshold(form_id, 0), Some(0));
        assert_eq!(table.get_reputation_threshold(form_id, 1), Some(0));
        assert_eq!(table.get_reputation_threshold(form_id, 2), Some(6));

        // The symmetric upper mixed cells are value 2, never value 6.
        assert!(table.set_reputation(form_id, 1, 100.0));
        assert!(table.set_reputation(form_id, 0, 50.0));
        assert_eq!(table.get_reputation_threshold(form_id, 0), Some(2));
        assert_eq!(table.get_reputation_threshold(form_id, 1), Some(0));
        assert_eq!(table.get_reputation_threshold(form_id, 2), Some(0));

        assert!(table.set_reputation(form_id, 1, 50.0));
        assert!(table.set_reputation(form_id, 0, 100.0));
        assert_eq!(table.get_reputation_threshold(form_id, 0), Some(2));
        assert_eq!(table.get_reputation_threshold(form_id, 1), Some(0));
        assert_eq!(table.get_reputation_threshold(form_id, 2), Some(0));
    }

    #[test]
    fn qpk_repu_rows_seed_the_runtime_table() {
        let mut writer = crate::qpack::QpackWriter::new();
        writer.add_reputation(0x0100_1000, "RepGoodsprings", 15.0).unwrap();
        let bytes = writer.finish().unwrap();
        let pack = Qpack::parse(&bytes).unwrap();
        let table = ReputationTable::from_qpack(&pack).unwrap();
        assert_eq!(table.count(), 1);
        assert_eq!(table.fame(0x0100_1000), Some(0.0));
        assert_eq!(table.infamy(0x0100_1000), Some(0.0));
    }
}
