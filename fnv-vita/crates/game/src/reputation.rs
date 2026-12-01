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
//! * SetReputation: flag 0 sets infamy, flag 1 sets fame.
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
    fn default() -> Self { Self::new() }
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
        if pack.reputation_count() > MAX_REPUTATIONS { return None; }
        let mut table = Self::new();
        for index in 0..pack.reputation_count() {
            let row = pack.reputation_at(index)?;
            if !table.add_record(row.form_id, row.data) { return None; }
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
                if !table.set_game_setting(name, authored) { return None; }
            }
        }
        Some(table)
    }

    pub const fn count(&self) -> usize { self.count }

    /// Insert or replace the REPU DATA value. Duplicate FormIDs replace the
    /// scale but preserve already accumulated fame/infamy.
    pub fn add_record(&mut self, form_id: u32, scale: f32) -> bool {
        if form_id == 0 || !scale.is_finite() || scale < 0.0 { return false; }
        let index = match self.entries[..self.count]
            .binary_search_by_key(&form_id, |entry| entry.form_id)
        {
            Ok(index) => {
                self.entries[index].scale = scale;
                return true;
            }
            Err(index) => index,
        };
        if self.count >= self.entries.len() { return false; }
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
        if !value.is_finite() || value < 0.0 { return false; }
        if name.eq_ignore_ascii_case("fReputationBumpVeryMinor") { self.bumps[0] = value; }
        else if name.eq_ignore_ascii_case("fReputationBumpMinor") { self.bumps[1] = value; }
        else if name.eq_ignore_ascii_case("fReputationBumpAverage") { self.bumps[2] = value; }
        else if name.eq_ignore_ascii_case("fReputationBumpMajor") { self.bumps[3] = value; }
        else if name.eq_ignore_ascii_case("fReputationBumpVeryMajor") { self.bumps[4] = value; }
        else if name.eq_ignore_ascii_case("fReputationThresholdOne") { self.thresholds[0] = value; }
        else if name.eq_ignore_ascii_case("fReputationThresholdTwo") { self.thresholds[1] = value; }
        else if name.eq_ignore_ascii_case("fReputationThresholdThree") { self.thresholds[2] = value; }
        else { return false; }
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
        let Some(index) = self.entry_index(form_id) else { return false; };
        let lane = match fame_infamy { 0 => 1, 1 => 0, _ => return false };
        if selector == 0 { return false; }
        let Some(magnitude) = selector.checked_abs() else { return false; };
        if !(1..=5).contains(&magnitude) { return false; }
        let delta = self.bumps[(magnitude - 1) as usize] * if selector < 0 { -1.0 } else { 1.0 };
        if !delta.is_finite() { return false; }
        let current = if lane == 0 { self.entries[index].fame } else { self.entries[index].infamy };
        let updated = current + delta;
        if !updated.is_finite() { return false; }
        let updated = updated.max(0.0);
        if lane == 0 { self.entries[index].fame = updated; }
        else { self.entries[index].infamy = updated; }
        true
    }

    /// Set fame or infamy to an exact float amount. Vanilla reputation points
    /// are stored as exact finite floats; the REPU DATA value is the faction's
    /// threshold scale, not a clamp on the stored value.
    pub fn set_reputation(&mut self, form_id: u32, fame_infamy: i32, amount: f32) -> bool {
        if !amount.is_finite() { return false; }
        let Some(index) = self.entry_index(form_id) else { return false; };
        let value = amount;
        match fame_infamy {
            0 => self.entries[index].infamy = value,
            1 => self.entries[index].fame = value,
            _ => return false,
        }
        true
    }

    /// Return the GECK threshold value for axis 0 (mixed), 1 (good), or 2
    /// (bad). Unknown REPU FormIDs return zero; invalid axes return `None`.
    pub fn get_reputation_threshold(&self, form_id: u32, axis: i32) -> Option<i32> {
        if !(0..=2).contains(&axis) { return None; }
        let Some(index) = self.entry_index(form_id) else { return Some(0); };
        let entry = self.entries[index];
        if entry.fame == 0.0 && entry.infamy == 0.0 { return Some(1); }
        match axis {
            0 => {
                // Empirical published matrix: rows are Infamy ranges, columns
                // are Fame ranges. Range thresholds use REPU DATA * GMST ratio.
                const MIXED: [[i32; 4]; 4] = [
                    [1, 4, 5, 6],
                    [4, 3, 2, 3],
                    [5, 2, 4, 2],
                    [6, 3, 2, 5],
                ];
                let fame_range = self.range(entry.fame, entry.scale);
                let infamy_range = self.range(entry.infamy, entry.scale);
                Some(MIXED[infamy_range][fame_range])
            }
            1 if entry.fame > entry.infamy => Some(self.good_bad_level(entry.fame, entry.scale)),
            2 if entry.infamy > entry.fame => Some(self.good_bad_level(entry.infamy, entry.scale)),
            _ => Some(0),
        }
    }

    fn ratio(&self, value: f32, scale: f32) -> f32 {
        if scale > 0.0 { value.max(0.0) / scale }
        else if value > 0.0 { f32::INFINITY }
        else { 0.0 }
    }

    fn range(&self, value: f32, scale: f32) -> usize {
        let ratio = self.ratio(value, scale);
        if ratio < self.thresholds[0] { 0 }
        else if ratio < self.thresholds[1] { 1 }
        else if ratio < self.thresholds[2] { 2 }
        else { 3 }
    }

    fn good_bad_level(&self, value: f32, scale: f32) -> i32 {
        let ratio = self.ratio(value, scale);
        let mut result = 2;
        if ratio >= self.thresholds[0] { result = 3; }
        if ratio >= self.thresholds[1] { result = 4; }
        if ratio >= self.thresholds[2] { result = 5; }
        if ratio >= 1.0 { result = 6; }
        result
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
    fn get_reputation_threshold_handles_neutral_mixed_and_good_bad_axes() {
        let mut table = ReputationTable::new();
        assert!(table.add_record(0x0100_1000, 100.0));
        assert_eq!(table.get_reputation_threshold(0x0100_1000, 0), Some(1));
        assert_eq!(table.get_reputation_threshold(0x0100_1000, 1), Some(1));
        assert_eq!(table.get_reputation_threshold(0x0100_1000, 2), Some(1));
        assert!(table.set_reputation(0x0100_1000, 1, 20.0));
        assert!(table.set_reputation(0x0100_1000, 0, 10.0));
        assert_eq!(table.get_reputation_threshold(0x0100_1000, 0), Some(4));
        assert_eq!(table.get_reputation_threshold(0x0100_1000, 1), Some(3));
        assert_eq!(table.get_reputation_threshold(0x0100_1000, 2), Some(0));
        assert_eq!(table.get_reputation_threshold(0x0100_1000, 3), None);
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
