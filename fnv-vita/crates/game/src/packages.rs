//! PKG1: zero-copy NPC AI-package selection data shared by the PC baker and Vita.
//!
//! The baker serializes the original PACK / NPC_ records. This reader borrows
//! the file, does not allocate, and evaluates the NPC's ordered PKID list.
//!
//! PKG1 v1 (little-endian):
//! - 44-byte header: magic/version/header-size, counts, then offsets for the
//!   112-byte package table, 12-byte NPC table, u32 package-index list, 28-byte
//!   CTDA pool, and variable data pool.
//! - Each package row stores FormID, PKDT fields, PSDT fields, both PLDT/PLD2
//!   locations, both PTDT/PTD2 targets, CTDA span, and EDID/opaque-data spans.
//! - Each NPC row stores FormID and a span in the package-index list. Package
//!   indices preserve PKID priority order; package rows themselves are sorted
//!   by FormID for validation and compact lookup.
//! - The data pool contains package EDIDs and tagged opaque subrecords. Opaque
//!   data retains IDLF/IDLC/IDLT/IDLA, POBA/INAM/TNAM, package-specific data,
//!   and embedded scripts without asking the runtime to parse them yet.
//!
//! Selection is top-to-bottom: first schedule + CTDA match wins. `None` means
//! no package was eligible; the host should retain the engine's default AI.

use crate::conditions::{eval_conditions, EvalDiagnostics, World, CTDA_SIZE};

pub const PKG_MAGIC: &[u8; 4] = b"PKG1";
pub const PKG_VERSION: u16 = 1;
const HEADER_SIZE: usize = 44;
const PACKAGE_SIZE: usize = 112;
const NPC_SIZE: usize = 12;
const MAX_PACKAGES: usize = 65_536;
const MAX_NPCS: usize = 65_536;
const MAX_NPC_PACKAGE_REFS: usize = 262_144;
const MAX_CTDA_ROWS: usize = 262_144;
const IDM1_MAGIC: &[u8; 4] = b"IDM1";
const IDM1_HEADER_SIZE: usize = 12;
const IDM1_ROW_SIZE: usize = 24;
const MAX_IDLE_MARKERS: usize = 262_144;
const MAX_PACKAGE_CONDITIONS: usize = 64;
const PLAYER_REF_ID: u32 = 0x0000_0014;
/// FormID of the selected PACK record.
pub type PackageId = u32;

/// The NPC_ owns the ordered PKID list; CTDA runs on the placed actor ref.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageActor {
    pub base_form_id: u32,
    pub reference_form_id: u32,
}

/// Calendar values used by PACK.PSDT. `month` is the raw signed PSDT byte
/// (`-1` means any); its calendar mapping is caller-owned. `day_of_month` is
/// one-based (1..=31); day_of_week is 0=Sunday..6=Saturday. Missing filtered
/// calendar fields do not match.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GameTime {
    pub month: Option<i8>,
    pub day_of_month: Option<u8>,
    pub day_of_week: u8,
    pub hour: f32,
}

/// GECK-observed periodic package evaluation interval; see patch notes.
pub const PACKAGE_REEVALUATION_SECONDS: f32 = 10.0;

/// PKDT package type names from fopdoc's PACK enum.
pub const fn package_type_name(package_type: u8) -> &'static str {
    match package_type {
        0 => "Find", 1 => "Follow", 2 => "Escort", 3 => "Eat", 4 => "Sleep",
        5 => "Wander", 6 => "Travel", 7 => "Accompany", 8 => "Use Item At",
        9 => "Ambush", 10 => "Flee Not Combat", 11 => "Unknown", 12 => "Sandbox",
        13 => "Patrol", 14 => "Guard", 15 => "Dialogue", 16 => "Use Weapon",
        _ => "Unknown",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageRef {
    pub form_id: u32,
    pub package_type: u8,
    pub general_flags: u32,
    pub fallout_flags: u16,
    pub type_flags: u16,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageLocation {
    /// PLDT/PLD2 location selector (the original enum value).
    pub kind: u32,
    /// FormID or selector-specific value from the record.
    pub value: u32,
    /// Original radius field, in game units.
    pub radius: i32,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PackageTarget {
    /// PTDT/PTD2 target selector (the original enum value).
    pub kind: i32,
    /// FormID or selector-specific value from the record.
    pub value: u32,
    pub count_or_distance: i32,
    pub unknown: f32,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PackageDetails {
    pub form_id: u32,
    pub package_type: u8,
    pub general_flags: u32,
    pub fallout_flags: u16,
    pub type_flags: u16,
    pub location1: PackageLocation,
    pub location2: PackageLocation,
    pub target1: PackageTarget,
    pub target2: PackageTarget,
}
/// PKDD payload retained in the PKG1 opaque-subrecord pool.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DialoguePackageData {
    pub fov: f32,
    pub topic_form_id: u32,
    pub flags: u32,
    /// Raw PKDD Dialog Type enum value.
    pub dialog_type: u32,
}
/// Validated, borrowed PKG1 view. No table or per-frame heap allocation.
#[allow(dead_code)] // c-184: fields used by the runtime selection follow-up (52-A2)
pub struct PackageTable<'a> {
    bytes: &'a [u8],
    package_count: usize,
    npc_count: usize,
    npc_package_count: usize,
    ctda_count: usize,
    package_at: usize,
    npc_at: usize,
    npc_packages_at: usize,
    ctda_at: usize,
    data_at: usize,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}
fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}
fn i32_at(bytes: &[u8], at: usize) -> Option<i32> {
    u32_at(bytes, at).map(|v| v as i32)
}
fn f32_at(bytes: &[u8], at: usize) -> Option<f32> {
    u32_at(bytes, at).map(f32::from_bits)
}
fn range_at(bytes: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    bytes.get(at..at.checked_add(len)?)
}
fn checked_section(at: u32, count: usize, stride: usize) -> Option<usize> {
    (at as usize).checked_add(count.checked_mul(stride)?)
}

/// One placed IDLM reference. `yaw` is the REFR Z rotation in radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IdleMarker {
    pub reference_form_id: u32,
    pub base_form_id: u32,
    pub position: [f32; 3],
    pub yaw: f32,
}

/// Validated, borrowed IDM1 sidecar. It performs no heap allocation.
pub struct IdleMarkerTable<'a> {
    bytes: &'a [u8],
    count: usize,
}

impl<'a> IdleMarkerTable<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        if bytes.len() < IDM1_HEADER_SIZE { return Err("IDM1 header too short"); }
        if bytes.get(0..4) != Some(IDM1_MAGIC.as_slice()) { return Err("bad IDM1 magic"); }
        if u16_at(bytes, 4) != Some(1) { return Err("unsupported IDM1 version"); }
        if u16_at(bytes, 6).map(usize::from) != Some(IDM1_HEADER_SIZE) {
            return Err("bad IDM1 header size");
        }
        let count = u32_at(bytes, 8).ok_or("IDM1 missing marker count")? as usize;
        if count > MAX_IDLE_MARKERS { return Err("IDM1 marker count exceeds runtime capacity"); }
        let expected = IDM1_HEADER_SIZE
            .checked_add(count.checked_mul(IDM1_ROW_SIZE).ok_or("IDM1 row span overflow")?)
            .ok_or("IDM1 file size overflow")?;
        if expected != bytes.len() { return Err("IDM1 file length does not match marker count"); }
        let table = Self { bytes, count };
        let mut previous = 0u32;
        for index in 0..count {
            let marker = table.get(index).ok_or("IDM1 row is truncated")?;
            if marker.reference_form_id == 0 || marker.base_form_id == 0
                || marker.reference_form_id <= previous
            {
                return Err("IDM1 FormIDs are zero, duplicated, or not sorted");
            }
            if marker.position.iter().any(|v| !v.is_finite()) || !marker.yaw.is_finite() {
                return Err("IDM1 contains a non-finite transform");
            }
            previous = marker.reference_form_id;
        }
        Ok(table)
    }

    pub fn len(&self) -> usize { self.count }
    pub fn is_empty(&self) -> bool { self.count == 0 }

    pub fn get(&self, index: usize) -> Option<IdleMarker> {
        if index >= self.count { return None; }
        let at = IDM1_HEADER_SIZE + index * IDM1_ROW_SIZE;
        Some(IdleMarker {
            reference_form_id: u32_at(self.bytes, at)?,
            base_form_id: u32_at(self.bytes, at + 4)?,
            position: [
                f32_at(self.bytes, at + 8)?,
                f32_at(self.bytes, at + 12)?,
                f32_at(self.bytes, at + 16)?,
            ],
            yaw: f32_at(self.bytes, at + 20)?,
        })
    }
}

impl<'a> PackageTable<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        if bytes.len() < HEADER_SIZE {
            return Err("PKG1 header too short");
        }
        if bytes.get(0..4) != Some(PKG_MAGIC.as_slice()) {
            return Err("bad PKG1 magic");
        }
        if u16_at(bytes, 4) != Some(PKG_VERSION) {
            return Err("unsupported PKG1 version");
        }
        if u16_at(bytes, 6).map(usize::from) != Some(HEADER_SIZE) {
            return Err("bad PKG1 header size");
        }
        let package_count = u32_at(bytes, 8).ok_or("PKG1 missing package count")? as usize;
        let npc_count = u32_at(bytes, 12).ok_or("PKG1 missing NPC count")? as usize;
        let npc_package_count = u32_at(bytes, 16).ok_or("PKG1 missing NPC package count")? as usize;
        let ctda_count = u32_at(bytes, 20).ok_or("PKG1 missing CTDA count")? as usize;
        let package_at = u32_at(bytes, 24).ok_or("PKG1 missing package offset")? as usize;
        let npc_at = u32_at(bytes, 28).ok_or("PKG1 missing NPC offset")? as usize;
        let npc_packages_at = u32_at(bytes, 32).ok_or("PKG1 missing NPC package offset")? as usize;
        let ctda_at = u32_at(bytes, 36).ok_or("PKG1 missing CTDA offset")? as usize;
        let data_at = u32_at(bytes, 40).ok_or("PKG1 missing data offset")? as usize;

        if package_count > MAX_PACKAGES || npc_count > MAX_NPCS
            || npc_package_count > MAX_NPC_PACKAGE_REFS || ctda_count > MAX_CTDA_ROWS
        {
            return Err("PKG1 table count exceeds runtime capacity");
        }
        let expected_npc = checked_section(package_at as u32, package_count, PACKAGE_SIZE)
            .ok_or("PKG1 package table overflow")?;
        let expected_refs = expected_npc.checked_add(npc_count.checked_mul(NPC_SIZE).ok_or("PKG1 NPC table overflow")?)
            .ok_or("PKG1 NPC table overflow")?;
        let expected_ctda = expected_refs.checked_add(npc_package_count.checked_mul(4).ok_or("PKG1 NPC package list overflow")?)
            .ok_or("PKG1 NPC package list overflow")?;
        let expected_data = expected_ctda.checked_add(ctda_count.checked_mul(CTDA_SIZE).ok_or("PKG1 CTDA pool overflow")?)
            .ok_or("PKG1 CTDA pool overflow")?;
        if package_at != HEADER_SIZE || npc_at != expected_npc || npc_packages_at != expected_refs
            || ctda_at != expected_ctda || data_at != expected_data || data_at > bytes.len()
        {
            return Err("PKG1 section offsets are inconsistent");
        }

        let mut previous_id = 0u32;
        for index in 0..package_count {
            let at = package_at + index * PACKAGE_SIZE;
            let id = u32_at(bytes, at).ok_or("PKG1 truncated package row")?;
            if id == 0 || (index != 0 && id <= previous_id) {
                return Err("PKG1 package IDs are not strictly sorted");
            }
            previous_id = id;
            let ctda_start = u32_at(bytes, at + 16).ok_or("PKG1 truncated package CTDA span")? as usize;
            let ctda_len = u16_at(bytes, at + 14).ok_or("PKG1 truncated package CTDA count")? as usize;
            if ctda_len > MAX_PACKAGE_CONDITIONS
                || ctda_start.checked_add(ctda_len).filter(|end| *end <= ctda_count).is_none()
            {
                return Err("PKG1 package CTDA span is invalid");
            }
            for (off_at, len_at) in [(84usize, 88usize), (92, 96)] {
                let off = u32_at(bytes, at + off_at).ok_or("PKG1 truncated package data span")? as usize;
                let len = u32_at(bytes, at + len_at).ok_or("PKG1 truncated package data length")? as usize;
                if range_at(bytes, data_at.checked_add(off).ok_or("PKG1 data offset overflow")?, len).is_none() {
                    return Err("PKG1 package data span is out of bounds");
                }
            }
        }

        let mut previous_npc = 0u32;
        for index in 0..npc_count {
            let at = npc_at + index * NPC_SIZE;
            let id = u32_at(bytes, at).ok_or("PKG1 truncated NPC row")?;
            let start = u32_at(bytes, at + 4).ok_or("PKG1 truncated NPC package span")? as usize;
            let count = u16_at(bytes, at + 8).ok_or("PKG1 truncated NPC package count")? as usize;
            if id == 0 || (index != 0 && id <= previous_npc)
                || start.checked_add(count).filter(|end| *end <= npc_package_count).is_none()
            {
                return Err("PKG1 NPC rows or package spans are invalid");
            }
            previous_npc = id;
        }
        for index in 0..npc_package_count {
            let package_index = u32_at(bytes, npc_packages_at + index * 4)
                .ok_or("PKG1 truncated NPC package index")? as usize;
            if package_index >= package_count {
                return Err("PKG1 NPC references an unknown package index");
            }
        }
        Ok(Self {
            bytes,
            package_count,
            npc_count,
            npc_package_count,
            ctda_count,
            package_at,
            npc_at,
            npc_packages_at,
            ctda_at,
            data_at,
        })
    }

    pub fn package_count(&self) -> usize { self.package_count }
    pub fn npc_count(&self) -> usize { self.npc_count }

    fn package_ref(&self, index: usize) -> Option<PackageRef> {
        if index >= self.package_count { return None; }
        let at = self.package_at + index * PACKAGE_SIZE;
        Some(PackageRef {
            form_id: u32_at(self.bytes, at)?,
            package_type: *self.bytes.get(at + 4)?,
            fallout_flags: u16_at(self.bytes, at + 6)?,
            general_flags: u32_at(self.bytes, at + 8)?,
            type_flags: u16_at(self.bytes, at + 12)?,
        })
    }
    /// Find a package row by its FormID. Package rows are FormID-sorted in PKG1.
    pub fn package_by_id(&self, form_id: PackageId) -> Option<PackageRef> {
        let mut lo = 0usize;
        let mut hi = self.package_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let at = self.package_at + mid * PACKAGE_SIZE;
            let id = u32_at(self.bytes, at)?;
            match id.cmp(&form_id) {
                core::cmp::Ordering::Less => lo = mid + 1,
                core::cmp::Ordering::Greater => hi = mid,
                core::cmp::Ordering::Equal => return self.package_ref(mid),
            }
        }
        None
    }
    /// Return the four original PACK location/target structures for a FormID.
    /// PKG1 v1 has stored these fields since its first version; this is a
    /// zero-copy view and does not require changing the on-disk format.
    pub fn details(&self, package_form_id: u32) -> Option<PackageDetails> {
        let mut lo = 0usize;
        let mut hi = self.package_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let at = self.package_at + mid * PACKAGE_SIZE;
            let id = u32_at(self.bytes, at)?;
            match id.cmp(&package_form_id) {
                core::cmp::Ordering::Less => lo = mid + 1,
                core::cmp::Ordering::Greater => hi = mid,
                core::cmp::Ordering::Equal => {
                    return Some(PackageDetails {
                        form_id: id,
                        package_type: *self.bytes.get(at + 4)?,
                        general_flags: u32_at(self.bytes, at + 8)?,
                        fallout_flags: u16_at(self.bytes, at + 6)?,
                        type_flags: u16_at(self.bytes, at + 12)?,
                        location1: PackageLocation {
                            kind: u32_at(self.bytes, at + 28)?,
                            value: u32_at(self.bytes, at + 32)?,
                            radius: i32_at(self.bytes, at + 36)?,
                        },
                        location2: PackageLocation {
                            kind: u32_at(self.bytes, at + 40)?,
                            value: u32_at(self.bytes, at + 44)?,
                            radius: i32_at(self.bytes, at + 48)?,
                        },
                        target1: PackageTarget {
                            kind: i32_at(self.bytes, at + 52)?,
                            value: u32_at(self.bytes, at + 56)?,
                            count_or_distance: i32_at(self.bytes, at + 60)?,
                            unknown: f32_at(self.bytes, at + 64)?,
                        },
                        target2: PackageTarget {
                            kind: i32_at(self.bytes, at + 68)?,
                            value: u32_at(self.bytes, at + 72)?,
                            count_or_distance: i32_at(self.bytes, at + 76)?,
                            unknown: f32_at(self.bytes, at + 80)?,
                        },
                    });
                }
            }
        }
        None
    }
    /// Read PKDD from the package's opaque TLV span. PKG1 v1 already stores
    /// this subrecord, so this accessor does not change the file format.
    pub fn dialogue_details(&self, package_form_id: u32) -> Option<DialoguePackageData> {
        let mut lo = 0usize;
        let mut hi = self.package_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let row_at = self.package_at + mid * PACKAGE_SIZE;
            let id = u32_at(self.bytes, row_at)?;
            match id.cmp(&package_form_id) {
                core::cmp::Ordering::Less => lo = mid + 1,
                core::cmp::Ordering::Greater => hi = mid,
                core::cmp::Ordering::Equal => {
                    if *self.bytes.get(row_at + 4)? != 15 { return None; }
                    let offset = u32_at(self.bytes, row_at + 92)? as usize;
                    let length = u32_at(self.bytes, row_at + 96)? as usize;
                    let data_at = self.data_at.checked_add(offset)?;
                    let data = range_at(self.bytes, data_at, length)?;
                    let mut cursor = 0usize;
                    while cursor < data.len() {
                        let tag = data.get(cursor..cursor.checked_add(4)?)?;
                        let payload_len = u32_at(data, cursor.checked_add(4)?)? as usize;
                        let payload_at = cursor.checked_add(8)?;
                        let payload = range_at(data, payload_at, payload_len)?;
                        if tag == b"PKDD" {
                            if payload.len() < 20 { return None; }
                            return Some(DialoguePackageData {
                                fov: f32_at(payload, 0)?,
                                topic_form_id: u32_at(payload, 4)?,
                                flags: u32_at(payload, 8)?,
                                dialog_type: u32_at(payload, 16)?,
                            });
                        }
                        cursor = payload_at.checked_add(payload_len)?;
                    }
                    return None;
                }
            }
        }
        None
    }
    fn npc_row(&self, npc: u32) -> Option<(usize, usize)> {
        let mut lo = 0usize;
        let mut hi = self.npc_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let at = self.npc_at + mid * NPC_SIZE;
            let id = u32_at(self.bytes, at)?;
            match id.cmp(&npc) {
                core::cmp::Ordering::Less => lo = mid + 1,
                core::cmp::Ordering::Greater => hi = mid,
                core::cmp::Ordering::Equal => {
                    let start = u32_at(self.bytes, at + 4)? as usize;
                    let count = u16_at(self.bytes, at + 8)? as usize;
                    return Some((start, count));
                }
            }
        }
        None
    }

    fn schedule_matches(&self, package_at: usize, game_time: GameTime) -> bool {
        if !game_time.hour.is_finite() || !(0..=6).contains(&game_time.day_of_week) {
            return false;
        }
        if game_time.day_of_month.map_or(false, |date| !(1..=31).contains(&date)) { return false; }
        let month = *self.bytes.get(package_at + 20).unwrap_or(&0) as i8;
        let day = *self.bytes.get(package_at + 21).unwrap_or(&0) as i8;
        let date = *self.bytes.get(package_at + 22).unwrap_or(&0);
        let start_hour = *self.bytes.get(package_at + 23).unwrap_or(&0) as i8;
        let duration = match i32_at(self.bytes, package_at + 24) { Some(v) => v, None => return false };
        if month != -1 && game_time.month != Some(month) {
            return false;
        }
        if date != 0 && game_time.day_of_month != Some(date) { return false; }
        let day_matches = match day {
            -1 => true,
            0..=6 => day as u8 == game_time.day_of_week,
            7 => (1..=5).contains(&game_time.day_of_week),
            8 => game_time.day_of_week == 0 || game_time.day_of_week == 6,
            9 => game_time.day_of_week == 1 || game_time.day_of_week == 3 || game_time.day_of_week == 5,
            10 => game_time.day_of_week == 2 || game_time.day_of_week == 4,
            _ => false,
        };
        if !day_matches || duration < 0 { return false; }
        // c-359: PSDT hour -1 = any time (GECK "Any"); was rejected, so every any-time package (VCG01 Doc dialogue/travel) never ran.
        if start_hour == -1 { return true; }
        if !(0..=23).contains(&start_hour) { return false; }
        let elapsed = (game_time.hour.rem_euclid(24.0) - start_hour as f32).rem_euclid(24.0);
        duration == 0 || duration >= 24 || elapsed < duration as f32
    }

    /// First schedule-and-condition match in the actor's PKID order.
    /// `None` means no package was eligible, leaving default AI to the host.
    pub fn active_package(
        &self,
        npc: u32,
        game_hour: f32,
        day_of_week: u8,
        world: &dyn World,
    ) -> Option<PackageRef> {
        self.active_package_for_ref(npc, npc, game_hour, day_of_week, world)
    }
    /// As `active_package`, but separates the NPC base FormID used to look up
    /// its PKID list from the placed actor reference used as the CTDA subject.
    /// This matters for ACHR instances: package lists belong to NPC_, while
    /// actor conditions run on the placed reference.
    pub fn active_package_for_ref(
        &self,
        npc: u32,
        subject_ref: u32,
        game_hour: f32,
        day_of_week: u8,
        world: &dyn World,
    ) -> Option<PackageRef> {
        current_package_ref(
            PackageActor { base_form_id: npc, reference_form_id: subject_ref },
            self,
            GameTime { month: None, day_of_month: None, day_of_week, hour: game_hour },
            world,
        )
    }
}

/// Select the first eligible package in the actor's original PKID order.
/// `None` leaves the actor on the engine's default AI.
pub fn current_package(
    actor: PackageActor,
    packages: &PackageTable<'_>,
    game_time: GameTime,
    conditions: &dyn World,
) -> Option<PackageId> {
    current_package_ref(actor, packages, game_time, conditions).map(|package| package.form_id)
}

fn current_package_ref(
    actor: PackageActor,
    packages: &PackageTable<'_>,
    game_time: GameTime,
    conditions: &dyn World,
) -> Option<PackageRef> {
    let (start, count) = packages.npc_row(actor.base_form_id)?;
    for list_index in 0..count {
        let package_index = u32_at(
            packages.bytes,
            packages.npc_packages_at + (start + list_index) * 4,
        )? as usize;
        let package_at = packages.package_at + package_index * PACKAGE_SIZE;
        if !packages.schedule_matches(package_at, game_time) { continue; }
        let ctda_start = u32_at(packages.bytes, package_at + 16)? as usize;
        let ctda_count = u16_at(packages.bytes, package_at + 14)? as usize;
        let target1_type = i32_at(packages.bytes, package_at + 52)?;
        let target1 = u32_at(packages.bytes, package_at + 56)?;
        let target2_type = i32_at(packages.bytes, package_at + 68)?;
        let target2 = u32_at(packages.bytes, package_at + 72)?;
        let target_id = if target1_type == 0 && target1 != 0 { target1 }
            else if target2_type == 0 { target2 } else { 0 };
        let mut rows = [[0u8; CTDA_SIZE]; MAX_PACKAGE_CONDITIONS];
        for row_index in 0..ctda_count {
            let source_at = packages.ctda_at + (ctda_start + row_index) * CTDA_SIZE;
            let Some(source) = range_at(packages.bytes, source_at, CTDA_SIZE) else { return None };
            rows[row_index].copy_from_slice(source);
        }
        let mut diagnostics = EvalDiagnostics::default();
        if !eval_conditions(
            conditions,
            &rows[..ctda_count],
            actor.reference_form_id,
            PLAYER_REF_ID,
            target_id,
            &mut diagnostics,
        ) {
            continue;
        }
        return packages.package_ref(package_index);
    }
    None
}

const PACKAGE_TYPE_SANDBOX: u8 = 12;
const SANDBOX_NO_IDLE_MARKERS: u16 = 0x0008;

/// Select a marker candidate for one actor from the resolved sandbox area.
/// The caller supplies the center/radius selected from the package PLDT/PLD2
/// locations (the app currently prefers PLD2, then PLDT, for Sandbox).
///
/// GECK documents per-object scores and action-type probability weights, but
/// not their formula. This deterministic marker-only policy chooses the
/// nearest valid candidate; it is not claimed to reproduce the exe's exact
/// weighted choice. A marker chosen on the prior action is suppressed.
pub fn sandbox_idle_marker_target(
    details: PackageDetails,
    actor_position: [f32; 3],
    sandbox_center: [f32; 3],
    sandbox_radius: f32,
    markers: &IdleMarkerTable<'_>,
    previous_marker_ref: Option<u32>,
) -> Option<IdleMarker> {
    if details.package_type != PACKAGE_TYPE_SANDBOX
        || details.type_flags & SANDBOX_NO_IDLE_MARKERS != 0
        || !sandbox_radius.is_finite()
        || sandbox_radius <= 0.0
        || actor_position.iter().chain(sandbox_center.iter()).any(|v| !v.is_finite())
    {
        return None;
    }
    let radius_squared = sandbox_radius * sandbox_radius;
    if !radius_squared.is_finite() { return None; }
    let mut best: Option<(f32, IdleMarker)> = None;
    for index in 0..markers.len() {
        let marker = markers.get(index)?;
        if previous_marker_ref == Some(marker.reference_form_id) { continue; }
        let dx = marker.position[0] - sandbox_center[0];
        let dy = marker.position[1] - sandbox_center[1];
        let dz = marker.position[2] - sandbox_center[2];
        let area_distance_squared = dx * dx + dy * dy + dz * dz;
        if !area_distance_squared.is_finite() || area_distance_squared > radius_squared { continue; }
        let ax = marker.position[0] - actor_position[0];
        let ay = marker.position[1] - actor_position[1];
        let az = marker.position[2] - actor_position[2];
        let actor_distance_squared = ax * ax + ay * ay + az * az;
        if !actor_distance_squared.is_finite() { continue; }
        let replace = match best {
            None => true,
            Some((best_distance, best_marker)) => {
                actor_distance_squared < best_distance
                    || (actor_distance_squared == best_distance
                        && marker.reference_form_id < best_marker.reference_form_id)
            }
        };
        if replace { best = Some((actor_distance_squared, marker)); }
    }
    best.map(|(_, marker)| marker)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestWorld { actor_value: f32 }
    impl World for TestWorld {
        fn quest_stage(&self, _quest_id: u32) -> u8 { 0 }
        fn quest_var(&self, _quest_id: u32, _var_index: u32) -> f32 { 0.0 }
        fn actor_value(&self, _who: u32, _av_code: u32) -> f32 { self.actor_value }
        fn item_count(&self, _who: u32, _item_id: u32) -> i32 { 0 }
        fn is_sex(&self, _who: u32) -> u8 { 0 }
        fn in_cell(&self, _who: u32, _cell_id: u32) -> bool { false }
        fn is_dead(&self, _who: u32) -> bool { false }
        fn is_in_faction(&self, _who: u32, _faction_id: u32) -> bool { false }
        fn random_percent(&self) -> f32 { 0.0 }
    }

    fn put_u16(bytes: &mut [u8], at: usize, value: u16) {
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn put_i32(bytes: &mut [u8], at: usize, value: i32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    // Two package records in FormID order, but the NPC's list controls priority.
    fn test_pkg1(first_schedule: (i8, i8, u8, i8, i32), first_ctda: Option<[u8; 28]>) -> Vec<u8> {
        let package_count = 2usize;
        let npc_count = 1usize;
        let npc_pkg_count = 2usize;
        let ctda_count = usize::from(first_ctda.is_some());
        let package_at = HEADER_SIZE;
        let npc_at = package_at + package_count * PACKAGE_SIZE;
        let refs_at = npc_at + npc_count * NPC_SIZE;
        let ctda_at = refs_at + npc_pkg_count * 4;
        let data_at = ctda_at + ctda_count * CTDA_SIZE;
        let mut bytes = vec![0u8; data_at];
        bytes[0..4].copy_from_slice(b"PKG1");
        put_u16(&mut bytes, 4, 1);
        put_u16(&mut bytes, 6, HEADER_SIZE as u16);
        put_u32(&mut bytes, 8, package_count as u32);
        put_u32(&mut bytes, 12, npc_count as u32);
        put_u32(&mut bytes, 16, npc_pkg_count as u32);
        put_u32(&mut bytes, 20, ctda_count as u32);
        put_u32(&mut bytes, 24, package_at as u32);
        put_u32(&mut bytes, 28, npc_at as u32);
        put_u32(&mut bytes, 32, refs_at as u32);
        put_u32(&mut bytes, 36, ctda_at as u32);
        put_u32(&mut bytes, 40, data_at as u32);
        for (index, id) in [0x100u32, 0x200].into_iter().enumerate() {
            let at = package_at + index * PACKAGE_SIZE;
            put_u32(&mut bytes, at, id);
            bytes[at + 4] = if index == 0 { 12 } else { 5 };
            bytes[at + 20] = if index == 0 { first_schedule.0 as u8 } else { 0xff }; // no month filter
            bytes[at + 21] = if index == 0 { first_schedule.1 as u8 } else { 0xff };
            bytes[at + 22] = if index == 0 { first_schedule.2 } else { 0 };
            bytes[at + 23] = if index == 0 { first_schedule.3 as u8 } else { 0 };
            put_i32(&mut bytes, at + 24, if index == 0 { first_schedule.4 } else { 24 });
            if index == 0 {
                if first_ctda.is_some() {
                    put_u16(&mut bytes, at + 14, 1);
                    put_u32(&mut bytes, at + 16, 0);
                }
            }
        }
        // NPC FormID 0x300; first listed package has highest priority.
        put_u32(&mut bytes, npc_at, 0x300);
        put_u32(&mut bytes, npc_at + 4, 0);
        put_u16(&mut bytes, npc_at + 8, 2);
        put_u32(&mut bytes, refs_at, 0);
        put_u32(&mut bytes, refs_at + 4, 1);
        if let Some(row) = first_ctda {
            bytes[ctda_at..ctda_at + CTDA_SIZE].copy_from_slice(&row);
        }
        bytes
    }

    fn eq_actor_value(value: f32) -> [u8; 28] {
        let mut row = [0u8; 28];
        row[4..8].copy_from_slice(&value.to_le_bytes());
        row[8..10].copy_from_slice(&14u16.to_le_bytes()); // GetActorValue
        row[20..24].copy_from_slice(&0u32.to_le_bytes()); // run on subject
        row
    }

    #[test]
    fn schedule_miss_tries_next_package_in_pkid_order() {
        let bytes = test_pkg1((-1, 1, 0, 8, 2), None);
        let table = PackageTable::parse(&bytes).unwrap();
        let world = TestWorld { actor_value: 0.0 };
        let active = table.active_package(0x300, 10.0, 1, &world).unwrap();
        assert_eq!(active.form_id, 0x200);
        assert_eq!(active.package_type, 5);
    }

    #[test]
    fn condition_miss_tries_next_package_in_pkid_order() {
        let bytes = test_pkg1((-1, -1, 0, 0, 24), Some(eq_actor_value(1.0)));
        let table = PackageTable::parse(&bytes).unwrap();
        let world = TestWorld { actor_value: 0.0 };
        let active = table.active_package(0x300, 12.0, 1, &world).unwrap();
        assert_eq!(active.form_id, 0x200);
    }

    #[test]
    fn no_matching_npc_or_package_returns_default_none() {
        let bytes = test_pkg1((-1, -1, 0, 0, 24), None);
        let table = PackageTable::parse(&bytes).unwrap();
        let world = TestWorld { actor_value: 0.0 };
        assert!(table.active_package(0x999, 12.0, 1, &world).is_none());
    }
    fn test_actor() -> PackageActor {
        PackageActor { base_form_id: 0x300, reference_form_id: 0x400 }
    }
    fn test_time(month: Option<i8>, day_of_month: Option<u8>, hour: f32) -> GameTime {
        GameTime { month, day_of_month, day_of_week: 1, hour }
    }
    #[test]
    fn current_package_honours_month_date_and_hour_window() {
        let bytes = test_pkg1((0, 1, 1, 8, 2), None);
        let table = PackageTable::parse(&bytes).unwrap();
        let world = TestWorld { actor_value: 0.0 };
        assert_eq!(current_package(test_actor(), &table, test_time(Some(0), Some(1), 9.5), &world), Some(0x100));
        // Start is inclusive; the two-hour window ends exclusively at 10:00.
        assert_eq!(current_package(test_actor(), &table, test_time(Some(0), Some(1), 10.0), &world), Some(0x200));
        assert_eq!(current_package(test_actor(), &table, test_time(Some(1), Some(1), 9.5), &world), Some(0x200));
        assert_eq!(current_package(test_actor(), &table, test_time(Some(0), Some(2), 9.5), &world), Some(0x200));
    }
    #[test]
    fn current_package_condition_failure_tries_next_pkid() {
        let bytes = test_pkg1((-1, -1, 0, 0, 24), Some(eq_actor_value(1.0)));
        let table = PackageTable::parse(&bytes).unwrap();
        let world = TestWorld { actor_value: 0.0 };
        assert_eq!(current_package(test_actor(), &table, test_time(None, None, 12.0), &world), Some(0x200));
    }
    #[test]
    fn current_package_returns_none_when_no_schedule_matches() {
        let mut bytes = test_pkg1((-1, 1, 1, 8, 2), None);
        // The second package is Tuesday-only; test_time() supplies Monday.
        bytes[HEADER_SIZE + PACKAGE_SIZE + 21] = 2;
        let table = PackageTable::parse(&bytes).unwrap();
        let world = TestWorld { actor_value: 0.0 };
        assert_eq!(current_package(test_actor(), &table, test_time(None, Some(2), 12.0), &world), None);
    }
    #[test]
    fn calendar_filtered_package_needs_real_calendar_values() {
        let bytes = test_pkg1((0, 1, 1, 8, 2), None);
        let table = PackageTable::parse(&bytes).unwrap();
        let world = TestWorld { actor_value: 0.0 };
        assert_eq!(current_package(test_actor(), &table, test_time(None, None, 9.0), &world), Some(0x200));
    }
    #[test]
    fn zero_duration_schedule_is_all_day() {
        let bytes = test_pkg1((-1, -1, 0, 0, 0), None);
        let table = PackageTable::parse(&bytes).unwrap();
        let world = TestWorld { actor_value: 0.0 };
        assert_eq!(current_package(test_actor(), &table, test_time(None, None, 22.0), &world), Some(0x100));
    }
    #[test]
    fn package_type_names_cover_all_pkdt_values() {
        assert_eq!(package_type_name(3), "Eat");
        assert_eq!(package_type_name(4), "Sleep");
        assert_eq!(package_type_name(5), "Wander");
        assert_eq!(package_type_name(6), "Travel");
        assert_eq!(package_type_name(12), "Sandbox");
        assert_eq!(package_type_name(16), "Use Weapon");
        assert_eq!(package_type_name(255), "Unknown");
    }
    #[test]
    fn details_reads_both_locations_and_targets_from_pkg1_v1() {
        let mut bytes = test_pkg1((-1, -1, 0, 0, 24), None);
        let at = HEADER_SIZE;
        put_u32(&mut bytes, at + 8, 0x0100_0000);
        put_u16(&mut bytes, at + 6, 0x0042);
        put_u16(&mut bytes, at + 12, 0x0008);
        put_u32(&mut bytes, at + 28, 3);
        put_u32(&mut bytes, at + 32, 0x1234_5678);
        put_i32(&mut bytes, at + 36, 640);
        put_u32(&mut bytes, at + 40, 2);
        put_u32(&mut bytes, at + 44, 0x8765_4321);
        put_i32(&mut bytes, at + 48, 96);
        put_i32(&mut bytes, at + 52, 0);
        put_u32(&mut bytes, at + 56, 0x0102_0304);
        put_i32(&mut bytes, at + 60, 7);
        bytes[at + 64..at + 68].copy_from_slice(&2.5f32.to_le_bytes());
        put_i32(&mut bytes, at + 68, 3);
        put_u32(&mut bytes, at + 72, 0xAABB_CCDD);
        put_i32(&mut bytes, at + 76, 11);
        bytes[at + 80..at + 84].copy_from_slice(&4.25f32.to_le_bytes());

        let table = PackageTable::parse(&bytes).unwrap();
        let details = table.details(0x100).unwrap();
        assert_eq!(details.form_id, 0x100);
        assert_eq!(details.package_type, 12);
        assert_eq!(details.general_flags, 0x0100_0000);
        assert_eq!(details.fallout_flags, 0x0042);
        assert_eq!(details.type_flags, 0x0008);
        assert_eq!(details.location1, PackageLocation { kind: 3, value: 0x1234_5678, radius: 640 });
        assert_eq!(details.location2, PackageLocation { kind: 2, value: 0x8765_4321, radius: 96 });
        assert_eq!(details.target1.kind, 0);
        assert_eq!(details.target1.value, 0x0102_0304);
        assert_eq!(details.target1.count_or_distance, 7);
        assert_eq!(details.target1.unknown, 2.5);
        assert_eq!(details.target2.kind, 3);
        assert_eq!(details.target2.value, 0xAABB_CCDD);
        assert_eq!(details.target2.count_or_distance, 11);
        assert_eq!(details.target2.unknown, 4.25);
        assert!(table.details(0x999).is_none());
    }
    #[test]
    fn dialogue_details_reads_pkdd_after_an_unrelated_opaque_subrecord() {
        let package_at = HEADER_SIZE;
        let data_at = package_at + PACKAGE_SIZE;
        let mut bytes = vec![0u8; data_at + 40];
        bytes[0..4].copy_from_slice(b"PKG1");
        put_u16(&mut bytes, 4, PKG_VERSION);
        put_u16(&mut bytes, 6, HEADER_SIZE as u16);
        put_u32(&mut bytes, 8, 1);
        put_u32(&mut bytes, 24, package_at as u32);
        put_u32(&mut bytes, 28, data_at as u32);
        put_u32(&mut bytes, 32, data_at as u32);
        put_u32(&mut bytes, 36, data_at as u32);
        put_u32(&mut bytes, 40, data_at as u32);
        put_u32(&mut bytes, package_at, 0x0100_1234);
        bytes[package_at + 4] = 15;
        put_u32(&mut bytes, package_at + 92, 0);
        put_u32(&mut bytes, package_at + 96, 40);
        // Retain and skip an unrelated INAM TLV before PKDD.
        bytes[data_at..data_at + 4].copy_from_slice(b"INAM");
        put_u32(&mut bytes, data_at + 4, 4);
        put_u32(&mut bytes, data_at + 8, 0x0100_7777);
        let pkdd_at = data_at + 12;
        bytes[pkdd_at..pkdd_at + 4].copy_from_slice(b"PKDD");
        put_u32(&mut bytes, pkdd_at + 4, 20);
        bytes[pkdd_at + 8..pkdd_at + 12].copy_from_slice(&75.0f32.to_le_bytes());
        put_u32(&mut bytes, pkdd_at + 12, 0x0100_5678);
        put_u32(&mut bytes, pkdd_at + 16, 0x0000_0101);
        // PKDD bytes +12..+16 are the four-byte unused field.
        put_u32(&mut bytes, pkdd_at + 24, 1);

        let table = PackageTable::parse(&bytes).unwrap();
        assert_eq!(table.dialogue_details(0x0100_1234), Some(DialoguePackageData {
            fov: 75.0,
            topic_form_id: 0x0100_5678,
            flags: 0x0000_0101,
            dialog_type: 1, // c-204: the test writes 1 at PKDD+24 (was expecting 0)
        }));
        assert!(table.dialogue_details(0x0100_9999).is_none());
    }
    #[test]
    fn dialogue_details_rejects_a_truncated_pkdd_payload() {
        let package_at = HEADER_SIZE;
        let data_at = package_at + PACKAGE_SIZE;
        let mut bytes = vec![0u8; data_at + 27];
        bytes[0..4].copy_from_slice(b"PKG1");
        put_u16(&mut bytes, 4, PKG_VERSION);
        put_u16(&mut bytes, 6, HEADER_SIZE as u16);
        put_u32(&mut bytes, 8, 1);
        put_u32(&mut bytes, 24, package_at as u32);
        put_u32(&mut bytes, 28, data_at as u32);
        put_u32(&mut bytes, 32, data_at as u32);
        put_u32(&mut bytes, 36, data_at as u32);
        put_u32(&mut bytes, 40, data_at as u32);
        put_u32(&mut bytes, package_at, 0x0100_1234);
        bytes[package_at + 4] = 15;
        put_u32(&mut bytes, package_at + 92, 0);
        put_u32(&mut bytes, package_at + 96, 27);
        bytes[data_at..data_at + 4].copy_from_slice(b"PKDD");
        put_u32(&mut bytes, data_at + 4, 19);
        let table = PackageTable::parse(&bytes).unwrap();
        assert!(table.dialogue_details(0x0100_1234).is_none());
    }
}
