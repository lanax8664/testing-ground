//! Compact game-wide reference and quest registries for Fallout 3 / New Vegas.
//!
//! The reference table is a load-time heap allocation, sorted by FormID.  Its
//! on-memory entry is exactly 32 bytes; lookups and state writes use binary
//! search and never allocate.  Cell names are kept separately because the
//! vanilla GetInCell condition is a cell-EditorID prefix test, not merely a
//! parent-FormID equality test.
//!
//! Record-format sources:
//! - TES5Edit/fopdoc, FalloutNV Groups: CELL child groups (types 6, 8, 9),
//!   WRLD child groups (type 1), and the persistent/temporary split.
//! - TES5Edit/fopdoc, FalloutNV CELL / REFR / ACHR / ACRE: XCLC, DATA, NAME,
//!   and the REFR header flags (0x400 persistent, 0x800 initially disabled).
//! - GECK Wiki: `GetInCell` (https://geckwiki.com/index.php/GetInCell),
//!   `GetInWorldspace` (https://geckwiki.com/index.php/GetInWorldspace),
//!   `GetQuestRunning`, `GetQuestCompleted`, `GetObjectiveDisplayed`, and
//!   `GetObjectiveCompleted`; the first is an interior CELL EditorID prefix
//!   test, and the second is false while the actor is in an interior CELL.
//! - nv-rs: `crates/engine-fallout-script/src/units/fallout_shared/` and its
//!   Fallout shared implementations for GetDead (0x102E), GetDisabled
//!   (0x1023), GetInCell (0x1043), GetInWorldspace (0x1136), GetStage
//!   (0x103A), GetStageDone (0x103B), GetQuestRunning (0x1038),
//!   GetQuestCompleted (0x1222), GetObjectiveDisplayed (0x11A5), and
//!   GetObjectiveCompleted (0x11A4). The nv-rs file/symbol addresses were not
//!   available from the excerpts used for this implementation, so no EXE
//!   addresses are guessed or attributed to these functions.
//!
//! Runtime state starts from the authored REFR flags and is then mutated by
//! Enable/Disable/Kill/Resurrect-style host commands. This ledger is keyed by
//! FormID, so it remains queryable when the corresponding cell is unloaded.

use core::fmt;
use std::sync::Arc;

pub const WORLD_REF_ENTRY_BYTES: usize = 32;
/// Maximum distinct placed references whose runtime state may be overridden
/// by one quest execution. Storage is reserved at load/clone time so writes do
/// not allocate during script execution.
pub const WORLD_RUNTIME_OVERRIDE_CAPACITY: usize = 4096;

/// Semantic flags stored in the 16-bit `WorldRefEntry::flags` field.
pub mod ref_flags {
    pub const PERSISTENT: u16 = 1 << 0;
    pub const INITIALLY_DISABLED: u16 = 1 << 1;
    pub const ACTOR: u16 = 1 << 2;
    pub const INITIALLY_DEAD: u16 = 1 << 3;
}

/// Mutable runtime bits stored independently of the authored record flags.
pub mod runtime_flags {
    pub const DISABLED: u8 = 1 << 0;
    pub const DEAD: u8 = 1 << 1;
}

/// CELL metadata flags.
pub mod cell_flags {
    pub const INTERIOR: u8 = 1 << 0;
    pub const BEHAVES_LIKE_EXTERIOR: u8 = 1 << 1;
}

/// REFR / ACHR / ACRE record class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum WorldRefKind {
    Reference = 0,
    PlacedNpc = 1,
    PlacedCreature = 2,
}

impl WorldRefKind {
    pub fn from_fourcc(kind: [u8; 4]) -> Option<Self> {
        match &kind {
            b"REFR" => Some(Self::Reference),
            b"ACHR" => Some(Self::PlacedNpc),
            b"ACRE" => Some(Self::PlacedCreature),
            _ => None,
        }
    }

    pub const fn is_actor(self) -> bool {
        !matches!(self, Self::Reference)
    }
}

/// One placed reference. `#[repr(C)]` plus the chosen field widths makes the
/// memory/pack footprint exactly 32 bytes on supported Rust targets.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct WorldRefEntry {
    form_id: u32,
    base_form_id: u32,
    cell_id: u32,
    worldspace_id: u32,
    position: [f32; 3],
    flags: u16,
    kind: u8,
    runtime: u8,
}

impl WorldRefEntry {
    /// Build an entry from the REFR-family record header and parent-group data.
    /// `record_flags` is the record-header flag word; `persistent_group` is
    /// true for GRUP type 8 (Cell Persistent Children).
    pub fn from_record(
        form_id: u32,
        base_form_id: u32,
        cell_id: u32,
        worldspace_id: u32,
        position: [f32; 3],
        record_flags: u32,
        kind: WorldRefKind,
        persistent_group: bool,
    ) -> Option<Self> {
        // Deleted records are tombstones, not references present in the world.
        if form_id == 0 || (record_flags & 0x0000_0020) != 0 {
            return None;
        }
        let mut flags = 0u16;
        if persistent_group || (record_flags & 0x0000_0400) != 0 {
            flags |= ref_flags::PERSISTENT;
        }
        if (record_flags & 0x0000_0800) != 0 {
            flags |= ref_flags::INITIALLY_DISABLED;
        }
        if kind.is_actor() {
            flags |= ref_flags::ACTOR;
        }
        // fopdoc's FalloutNV record-header flag table labels 0x0008_0000
        // as Dead. It is copied into mutable runtime state at load.
        if kind.is_actor() && (record_flags & 0x0008_0000) != 0 {
            flags |= ref_flags::INITIALLY_DEAD;
        }
        let mut runtime = 0u8;
        if (flags & ref_flags::INITIALLY_DISABLED) != 0 {
            runtime |= runtime_flags::DISABLED;
        }
        if (flags & ref_flags::INITIALLY_DEAD) != 0 {
            runtime |= runtime_flags::DEAD;
        }
        Some(Self {
            form_id,
            base_form_id: if base_form_id == 0 { form_id } else { base_form_id },
            cell_id,
            worldspace_id,
            position,
            flags,
            kind: kind as u8,
            runtime,
        })
    }

    pub const fn form_id(&self) -> u32 { self.form_id }
    pub const fn base_form_id(&self) -> u32 { self.base_form_id }
    pub const fn cell_id(&self) -> u32 { self.cell_id }
    pub const fn worldspace_id(&self) -> u32 { self.worldspace_id }
    pub const fn position(&self) -> [f32; 3] { self.position }
    pub const fn flags(&self) -> u16 { self.flags }
    pub const fn kind(&self) -> u8 { self.kind }
    pub const fn runtime_flags(&self) -> u8 { self.runtime }

    /// Canonical QPK2 little-endian representation (exactly 32 bytes).
    pub fn to_pack_bytes(&self) -> [u8; WORLD_REF_ENTRY_BYTES] {
        let mut out = [0u8; WORLD_REF_ENTRY_BYTES];
        out[0..4].copy_from_slice(&self.form_id.to_le_bytes());
        out[4..8].copy_from_slice(&self.base_form_id.to_le_bytes());
        out[8..12].copy_from_slice(&self.cell_id.to_le_bytes());
        out[12..16].copy_from_slice(&self.worldspace_id.to_le_bytes());
        for (index, value) in self.position.iter().enumerate() {
            let at = 16 + index * 4;
            out[at..at + 4].copy_from_slice(&value.to_bits().to_le_bytes());
        }
        out[28..30].copy_from_slice(&self.flags.to_le_bytes());
        out[30] = self.kind;
        out[31] = self.runtime;
        out
    }

    /// Decode a previously validated 32-byte QPK2 reference entry.
    pub fn from_pack_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != WORLD_REF_ENTRY_BYTES { return None; }
        let read_u32 = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        let read_u16 = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
        let form_id = read_u32(0)?;
        let base_form_id = read_u32(4)?;
        let cell_id = read_u32(8)?;
        let worldspace_id = read_u32(12)?;
        let position = [
            f32::from_bits(read_u32(16)?),
            f32::from_bits(read_u32(20)?),
            f32::from_bits(read_u32(24)?),
        ];
        let flags = read_u16(28)?;
        let kind = *bytes.get(30)?;
        let runtime = *bytes.get(31)?;
        if form_id == 0 || flags & !0x000f != 0 || kind > WorldRefKind::PlacedCreature as u8
            || runtime & !(runtime_flags::DISABLED | runtime_flags::DEAD) != 0
        { return None; }
        Some(Self { form_id, base_form_id, cell_id, worldspace_id, position, flags, kind, runtime })
    }

    pub const fn is_actor(&self) -> bool { (self.flags & ref_flags::ACTOR) != 0 }
    pub const fn is_persistent(&self) -> bool { (self.flags & ref_flags::PERSISTENT) != 0 }
    pub const fn initially_disabled(&self) -> bool {
        (self.flags & ref_flags::INITIALLY_DISABLED) != 0
    }
    pub const fn initially_dead(&self) -> bool {
        (self.flags & ref_flags::INITIALLY_DEAD) != 0
    }
    pub const fn is_disabled(&self) -> bool { (self.runtime & runtime_flags::DISABLED) != 0 }
    pub const fn is_dead(&self) -> bool { (self.runtime & runtime_flags::DEAD) != 0 }

    pub fn set_disabled(&mut self, disabled: bool) {
        set_bit_u8(&mut self.runtime, runtime_flags::DISABLED, disabled);
    }

    pub fn set_dead(&mut self, dead: bool) {
        set_bit_u8(&mut self.runtime, runtime_flags::DEAD, dead);
    }

    pub fn set_position(&mut self, position: [f32; 3]) {
        self.position = position;
    }

    pub fn set_parent(&mut self, cell_id: u32, worldspace_id: u32) {
        self.cell_id = cell_id;
        self.worldspace_id = worldspace_id;
    }
}

fn set_bit_u8(value: &mut u8, mask: u8, enabled: bool) {
    if enabled { *value |= mask; } else { *value &= !mask; }
}

/// One CELL record. EditorID is retained for the vanilla GetInCell prefix
/// comparison; it is not duplicated into each 32-byte reference row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldCellEntry {
    form_id: u32,
    worldspace_id: u32,
    flags: u8,
    editor_id: String,
}

impl WorldCellEntry {
    pub fn new(
        form_id: u32,
        worldspace_id: u32,
        interior: bool,
        behaves_like_exterior: bool,
        editor_id: impl Into<String>,
    ) -> Option<Self> {
        if form_id == 0 { return None; }
        let mut flags = 0;
        if interior { flags |= cell_flags::INTERIOR; }
        if behaves_like_exterior { flags |= cell_flags::BEHAVES_LIKE_EXTERIOR; }
        Some(Self { form_id, worldspace_id, flags, editor_id: editor_id.into() })
    }

    pub const fn form_id(&self) -> u32 { self.form_id }
    pub const fn worldspace_id(&self) -> u32 { self.worldspace_id }
    pub const fn flags(&self) -> u8 { self.flags }
    pub const fn is_interior(&self) -> bool { (self.flags & cell_flags::INTERIOR) != 0 }
    pub const fn behaves_like_exterior(&self) -> bool {
        (self.flags & cell_flags::BEHAVES_LIKE_EXTERIOR) != 0
    }
    pub fn editor_id(&self) -> &str { &self.editor_id }
}

/// A query view resolves immutable authored data and the small mutable overlay.
#[derive(Debug, Clone, Copy)]
pub struct WorldRefView<'a> {
    entry: &'a WorldRefEntry,
    cell_id: u32,
    worldspace_id: u32,
    position: [f32; 3],
    runtime: u8,
}

impl WorldRefView<'_> {
    pub const fn form_id(&self) -> u32 { self.entry.form_id() }
    pub const fn base_form_id(&self) -> u32 { self.entry.base_form_id() }
    pub const fn cell_id(&self) -> u32 { self.cell_id }
    pub const fn worldspace_id(&self) -> u32 { self.worldspace_id }
    pub const fn position(&self) -> [f32; 3] { self.position }
    pub const fn flags(&self) -> u16 { self.entry.flags() }
    pub const fn kind(&self) -> u8 { self.entry.kind() }
    pub const fn is_actor(&self) -> bool { self.entry.is_actor() }
    pub const fn is_persistent(&self) -> bool { self.entry.is_persistent() }
    pub const fn initially_disabled(&self) -> bool { self.entry.initially_disabled() }
    pub const fn initially_dead(&self) -> bool { self.entry.initially_dead() }
    pub const fn is_disabled(&self) -> bool { (self.runtime & runtime_flags::DISABLED) != 0 }
    pub const fn is_dead(&self) -> bool { (self.runtime & runtime_flags::DEAD) != 0 }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct WorldRefOverride {
    form_id: u32,
    cell_id: u32,
    worldspace_id: u32,
    position: [f32; 3],
    runtime: u8,
}

/// Load-time, sorted FormID registry for every REFR / ACHR / ACRE in the ESM.
/// The 32-byte authored rows and CELL rows are shared through `Arc` between
/// sequential per-quest GameStates. Each GameState gets its own pre-reserved
/// mutable overlay, so the 200k-row base table is not recopied for every quest.
#[derive(Debug, PartialEq)]
pub struct WorldRefs {
    entries: Arc<[WorldRefEntry]>,
    cells: Arc<[WorldCellEntry]>,
    overrides: Vec<WorldRefOverride>,
}

impl Default for WorldRefs {
    fn default() -> Self {
        Self {
            entries: Arc::from(Vec::<WorldRefEntry>::new()),
            cells: Arc::from(Vec::<WorldCellEntry>::new()),
            overrides: Vec::new(),
        }
    }
}

impl Clone for WorldRefs {
    fn clone(&self) -> Self {
        Self {
            entries: Arc::clone(&self.entries),
            cells: Arc::clone(&self.cells),
            overrides: self.overrides.clone(),
        }
    }
}

impl WorldRefs {
    pub fn new(
        mut entries: Vec<WorldRefEntry>,
        mut cells: Vec<WorldCellEntry>,
    ) -> Result<Self, WorldError> {
        entries.sort_unstable_by_key(WorldRefEntry::form_id);
        cells.sort_unstable_by_key(WorldCellEntry::form_id);
        if entries.windows(2).any(|w| w[0].form_id == w[1].form_id) {
            return Err(WorldError::DuplicateReference);
        }
        if cells.windows(2).any(|w| w[0].form_id == w[1].form_id) {
            return Err(WorldError::DuplicateCell);
        }
        Ok(Self {
            entries: Arc::from(entries.into_boxed_slice()),
            cells: Arc::from(cells.into_boxed_slice()),
            overrides: Vec::with_capacity(WORLD_RUNTIME_OVERRIDE_CAPACITY),
        })
    }

    pub fn empty() -> Self { Self::default() }
    pub fn len(&self) -> usize { self.entries.len() }
    pub fn is_empty(&self) -> bool { self.entries.is_empty() }
    pub fn cell_count(&self) -> usize { self.cells.len() }
    pub fn entries(&self) -> &[WorldRefEntry] { &self.entries }
    pub fn cells(&self) -> &[WorldCellEntry] { &self.cells }

    /// Clone the immutable ESM data but reset all runtime mutations to the
    /// authored initial flags. The overlay is pre-reserved for every row, so
    /// no reference-state write allocates during script execution.
    pub fn fresh_clone(&self) -> Self {
        Self {
            entries: Arc::clone(&self.entries),
            cells: Arc::clone(&self.cells),
            overrides: Vec::with_capacity(WORLD_RUNTIME_OVERRIDE_CAPACITY),
        }
    }

    fn entry_index(&self, form_id: u32) -> Option<usize> {
        self.entries.binary_search_by_key(&form_id, WorldRefEntry::form_id).ok()
    }

    fn override_index(&self, form_id: u32) -> Result<usize, usize> {
        self.overrides.binary_search_by_key(&form_id, |row| row.form_id)
    }

    pub fn get(&self, form_id: u32) -> Option<WorldRefView<'_>> {
        let index = self.entry_index(form_id)?;
        let entry = &self.entries[index];
        let (cell_id, worldspace_id, position, runtime) = match self.override_index(form_id) {
            Ok(override_index) => {
                let state = self.overrides[override_index];
                (state.cell_id, state.worldspace_id, state.position, state.runtime)
            }
            Err(_) => (entry.cell_id(), entry.worldspace_id(), entry.position(), entry.runtime_flags()),
        };
        Some(WorldRefView { entry, cell_id, worldspace_id, position, runtime })
    }

    /// Borrow the authored row without applying its mutable runtime overlay.
    pub fn authored_entry(&self, form_id: u32) -> Option<&WorldRefEntry> {
        self.entry_index(form_id).and_then(|index| self.entries.get(index))
    }

    pub fn cell(&self, form_id: u32) -> Option<&WorldCellEntry> {
        let index = self.cells.binary_search_by_key(&form_id, WorldCellEntry::form_id).ok()?;
        self.cells.get(index)
    }

    fn update(&mut self, form_id: u32, update: impl FnOnce(&mut WorldRefOverride)) -> bool {
        let Some(index) = self.entry_index(form_id) else { return false; };
        let override_index = match self.override_index(form_id) {
            Ok(existing) => existing,
            Err(insert_at) => {
                if self.overrides.len() >= WORLD_RUNTIME_OVERRIDE_CAPACITY {
                    return false;
                }
                let entry = self.entries[index];
                let state = WorldRefOverride {
                    form_id,
                    cell_id: entry.cell_id(),
                    worldspace_id: entry.worldspace_id(),
                    position: entry.position(),
                    runtime: entry.runtime_flags(),
                };
                // Fixed capacity is reserved in `new` and `fresh_clone`; a
                // full ledger fails closed instead of allocating mid-execution.
                self.overrides.insert(insert_at, state);
                insert_at
            }
        };
        update(&mut self.overrides[override_index]);
        true
    }

    pub fn is_disabled(&self, form_id: u32) -> Option<bool> {
        self.get(form_id).map(|reference| reference.is_disabled())
    }

    pub fn is_dead(&self, form_id: u32) -> Option<bool> {
        self.get(form_id).map(|reference| reference.is_actor() && reference.is_dead())
    }

    pub fn set_disabled(&mut self, form_id: u32, disabled: bool) -> bool {
        self.update(form_id, |state| set_bit_u8(&mut state.runtime, runtime_flags::DISABLED, disabled))
    }

    pub fn set_dead(&mut self, form_id: u32, dead: bool) -> bool {
        let Some(reference) = self.get(form_id) else { return false; };
        if !reference.is_actor() { return false; }
        self.update(form_id, |state| set_bit_u8(&mut state.runtime, runtime_flags::DEAD, dead))
    }

    pub fn set_position(&mut self, form_id: u32, position: [f32; 3]) -> bool {
        self.update(form_id, |state| state.position = position)
    }

    pub fn set_parent(&mut self, form_id: u32, cell_id: u32, worldspace_id: u32) -> bool {
        self.update(form_id, |state| {
            state.cell_id = cell_id;
            state.worldspace_id = worldspace_id;
        })
    }

    /// GECK GetInCell: the argument CELL EditorID must prefix the current
    /// interior CELL EditorID. Exterior cells and unresolved cells return false.
    pub fn get_in_cell(&self, reference_id: u32, wanted_cell_id: u32) -> bool {
        let Some(reference) = self.get(reference_id) else { return false; };
        let Some(current_cell) = self.cell(reference.cell_id()) else { return false; };
        let Some(wanted_cell) = self.cell(wanted_cell_id) else { return false; };
        if !current_cell.is_interior() || !wanted_cell.is_interior() { return false; }
        ascii_prefix_case_insensitive(current_cell.editor_id(), wanted_cell.editor_id())
    }

    /// GECK GetInWorldspace: always false for an interior CELL.
    pub fn get_in_worldspace(&self, reference_id: u32, wanted_worldspace_id: u32) -> bool {
        let Some(reference) = self.get(reference_id) else { return false; };
        let Some(cell) = self.cell(reference.cell_id()) else { return false; };
        !cell.is_interior()
            && wanted_worldspace_id != 0
            && reference.worldspace_id() == wanted_worldspace_id
    }
}

fn ascii_prefix_case_insensitive(value: &str, prefix: &str) -> bool {
    if prefix.is_empty() || prefix.len() > value.len() { return false; }
    value.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// One QUST's runtime state plus its authored stage/objective identifiers.
/// Stage/objective vectors are sized at load; changing state never allocates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldQuestEntry {
    quest_id: u32,
    current_stage: u16,
    running: bool,
    initially_running: bool,
    /// Value of GECK GetQuestCompleted: true for either complete or failed.
    completed: bool,
    stages: Vec<WorldStageState>,
    objectives: Vec<WorldObjectiveState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WorldStageState {
    id: u16,
    done: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WorldObjectiveState {
    id: u32,
    displayed: bool,
    completed: bool,
}

impl WorldQuestEntry {
    pub fn new(
        quest_id: u32,
        initially_running: bool,
        stages: &[u16],
        objectives: &[u32],
    ) -> Option<Self> {
        if quest_id == 0 { return None; }
        let mut stage_rows: Vec<WorldStageState> = stages.iter().copied()
            .map(|id| WorldStageState { id, done: false }).collect();
        stage_rows.sort_unstable_by_key(|row| row.id);
        stage_rows.dedup_by_key(|row| row.id);
        let mut objective_rows: Vec<WorldObjectiveState> = objectives.iter().copied()
            .map(|id| WorldObjectiveState { id, displayed: false, completed: false }).collect();
        objective_rows.sort_unstable_by_key(|row| row.id);
        objective_rows.dedup_by_key(|row| row.id);
        Some(Self {
            quest_id,
            current_stage: 0,
            initially_running,
            running: initially_running,
            completed: false,
            stages: stage_rows,
            objectives: objective_rows,
        })
    }
    pub const fn quest_id(&self) -> u32 { self.quest_id }
    pub const fn current_stage(&self) -> u16 { self.current_stage }
    pub const fn is_running(&self) -> bool { self.running }
    pub const fn is_completed(&self) -> bool { self.completed }

    pub(crate) const fn initially_running(&self) -> bool { self.initially_running }

    pub(crate) fn stage_states(&self) -> impl Iterator<Item = (u16, bool)> + '_ {
        self.stages.iter().map(|row| (row.id, row.done))
    }

    pub(crate) fn objective_states(&self) -> impl Iterator<Item = (u32, bool, bool)> + '_ {
        self.objectives.iter().map(|row| (row.id, row.displayed, row.completed))
    }

    /// Replaces runtime state after validating every referenced authored ID.
    pub(crate) fn restore_runtime_state(
        &mut self,
        current_stage: u16,
        running: bool,
        completed: bool,
        stages: &[(u16, bool)],
        objectives: &[(u32, bool, bool)],
    ) -> bool {
        if current_stage != 0
            && self.stages.binary_search_by_key(&current_stage, |row| row.id).is_err()
        {
            return false;
        }
        for (index, (stage, _)) in stages.iter().enumerate() {
            if self.stages.binary_search_by_key(stage, |row| row.id).is_err()
                || stages[..index].iter().any(|(old, _)| old == stage)
            {
                return false;
            }
        }
        for (index, (objective, _, _)) in objectives.iter().enumerate() {
            if self.objectives.binary_search_by_key(objective, |row| row.id).is_err()
                || objectives[..index].iter().any(|(old, _, _)| old == objective)
            {
                return false;
            }
        }
        for row in &mut self.stages { row.done = false; }
        for row in &mut self.objectives {
            row.displayed = false;
            row.completed = false;
        }
        for (stage, done) in stages {
            let index = self.stages.binary_search_by_key(stage, |row| row.id).unwrap();
            self.stages[index].done = *done;
        }
        for (objective, displayed, completed) in objectives {
            let index = self.objectives.binary_search_by_key(objective, |row| row.id).unwrap();
            self.objectives[index].displayed = *displayed;
            self.objectives[index].completed = *completed;
        }
        self.current_stage = current_stage;
        self.running = running;
        self.completed = completed;
        true
    }

    pub fn stage_done(&self, stage: u16) -> bool {
        self.stages.binary_search_by_key(&stage, |row| row.id)
            .ok().map(|index| self.stages[index].done).unwrap_or(false)
    }

    pub fn objective_displayed(&self, objective: u32) -> bool {
        self.objectives.binary_search_by_key(&objective, |row| row.id)
            .ok().map(|index| self.objectives[index].displayed).unwrap_or(false)
    }

    pub fn objective_completed(&self, objective: u32) -> bool {
        self.objectives.binary_search_by_key(&objective, |row| row.id)
            .ok().map(|index| self.objectives[index].completed).unwrap_or(false)
    }

    /// Return false for a stage not authored by this QUST.
    pub fn set_stage(&mut self, stage: u16) -> bool {
        let Ok(index) = self.stages.binary_search_by_key(&stage, |row| row.id) else {
            return false;
        };
        self.current_stage = stage;
        self.stages[index].done = true;
        self.running = true;
        true
    }

    pub fn set_running(&mut self, running: bool) { self.running = running; }
    pub fn set_completed(&mut self, completed: bool) { self.completed = completed; }

    /// Return false for an objective the QUST did not author.
    pub fn set_objective_displayed(&mut self, objective: u32, displayed: bool) -> bool {
        let Ok(index) = self.objectives.binary_search_by_key(&objective, |row| row.id) else {
            return false;
        };
        self.objectives[index].displayed = displayed;
        // GECK's SetObjectiveDisplayed path also starts a stopped quest when
        // an objective is made visible.
        if displayed { self.running = true; }
        true
    }

    /// Return false for an objective the QUST did not author.
    pub fn set_objective_completed(&mut self, objective: u32, completed: bool) -> bool {
        let Ok(index) = self.objectives.binary_search_by_key(&objective, |row| row.id) else {
            return false;
        };
        self.objectives[index].completed = completed;
        true
    }
    /// Complete only objectives that are currently displayed in the Pip-Boy.
    pub fn complete_all_displayed_objectives(&mut self) -> usize {
        let mut changed = 0usize;
        for objective in &mut self.objectives {
            if objective.displayed && !objective.completed {
                objective.completed = true;
                changed += 1;
            }
        }
        if changed != 0 { self.running = true; }
        changed
    }
}

/// Sorted registry of every QUST. Unknown quests use the vanilla-style zero / false
/// defaults exposed by the query helpers; callers can still use `get` to tell
/// an absent FormID from an authored quest whose state is currently empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorldQuests {
    entries: Vec<WorldQuestEntry>,
}

impl WorldQuests {
    pub fn new(mut entries: Vec<WorldQuestEntry>) -> Result<Self, WorldError> {
        entries.sort_unstable_by_key(WorldQuestEntry::quest_id);
        if entries.windows(2).any(|w| w[0].quest_id == w[1].quest_id) {
            return Err(WorldError::DuplicateQuest);
        }
        Ok(Self { entries })
    }

    pub fn empty() -> Self { Self::default() }
    pub fn len(&self) -> usize { self.entries.len() }
    pub fn is_empty(&self) -> bool { self.entries.is_empty() }
    pub fn entries(&self) -> &[WorldQuestEntry] { &self.entries }

    pub fn get(&self, quest_id: u32) -> Option<&WorldQuestEntry> {
        let index = self.entries.binary_search_by_key(&quest_id, WorldQuestEntry::quest_id).ok()?;
        self.entries.get(index)
    }

    pub fn get_mut(&mut self, quest_id: u32) -> Option<&mut WorldQuestEntry> {
        let index = self.entries.binary_search_by_key(&quest_id, WorldQuestEntry::quest_id).ok()?;
        self.entries.get_mut(index)
    }

    pub fn stage(&self, quest_id: u32) -> u16 {
        self.get(quest_id).map(WorldQuestEntry::current_stage).unwrap_or(0)
    }

    pub fn stage_done(&self, quest_id: u32, stage: u16) -> bool {
        self.get(quest_id).map(|q| q.stage_done(stage)).unwrap_or(false)
    }

    pub fn is_running(&self, quest_id: u32) -> bool {
        self.get(quest_id).map(WorldQuestEntry::is_running).unwrap_or(false)
    }

    pub fn is_completed(&self, quest_id: u32) -> bool {
        self.get(quest_id).map(WorldQuestEntry::is_completed).unwrap_or(false)
    }

    pub fn objective_displayed(&self, quest_id: u32, objective: u32) -> bool {
        self.get(quest_id).map(|q| q.objective_displayed(objective)).unwrap_or(false)
    }

    pub fn objective_completed(&self, quest_id: u32, objective: u32) -> bool {
        self.get(quest_id).map(|q| q.objective_completed(objective)).unwrap_or(false)
    }

    pub fn set_stage(&mut self, quest_id: u32, stage: u16) -> bool {
        self.get_mut(quest_id).map(|q| q.set_stage(stage)).unwrap_or(false)
    }

    pub fn set_running(&mut self, quest_id: u32, running: bool) -> bool {
        let Some(quest) = self.get_mut(quest_id) else { return false; };
        quest.set_running(running);
        true
    }

    pub fn set_completed(&mut self, quest_id: u32, completed: bool) -> bool {
        let Some(quest) = self.get_mut(quest_id) else { return false; };
        quest.set_completed(completed);
        true
    }

    pub fn set_objective_displayed(&mut self, quest_id: u32, objective: u32, displayed: bool) -> bool {
        self.get_mut(quest_id).map(|q| q.set_objective_displayed(objective, displayed)).unwrap_or(false)
    }

    pub fn set_objective_completed(&mut self, quest_id: u32, objective: u32, completed: bool) -> bool {
        self.get_mut(quest_id).map(|q| q.set_objective_completed(objective, completed)).unwrap_or(false)
    }
    pub fn complete_all_displayed_objectives(&mut self, quest_id: u32) -> usize {
        self.get_mut(quest_id).map(WorldQuestEntry::complete_all_displayed_objectives).unwrap_or(0)
    }
}
/// Combined data attached to GameState. Both registries are loaded once from
/// QPK2; only the runtime bits/stage/objective state mutate during execution.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorldState {
    pub refs: WorldRefs,
    pub quests: WorldQuests,
    pub effects: WorldCommandLedger,
}

/// Semantic kinds stored in the world-command ledger. `form_id` is the note,
/// marker, actor, or player key appropriate to the effect kind.
pub mod world_effect {
    pub const NOTE_OWNED: u16 = 1;
    pub const MAP_MARKER: u16 = 2;
    pub const UNLOCKED: u16 = 3;
    pub const FAST_TRAVEL: u16 = 4;
    pub const RESTRAINED: u16 = 5;
    pub const ACTOR_BASE_DEAD_COUNT: u16 = 6;
}
pub const WORLD_COMMAND_LEDGER_CAPACITY: usize = 4096;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorldCommandState {
    pub kind: u16,
    pub form_id: u32,
    pub value: i32,
    pub aux1: i32,
    pub aux2: i32,
}
#[derive(Debug, PartialEq, Eq)]
pub struct WorldCommandLedger {
    entries: Vec<WorldCommandState>,
}
impl Default for WorldCommandLedger {
    fn default() -> Self {
        Self { entries: Vec::with_capacity(WORLD_COMMAND_LEDGER_CAPACITY) }
    }
}
impl Clone for WorldCommandLedger {
    fn clone(&self) -> Self {
        let mut entries = Vec::with_capacity(WORLD_COMMAND_LEDGER_CAPACITY);
        entries.extend_from_slice(&self.entries);
        Self { entries }
    }
}
impl WorldCommandLedger {
    pub fn get(&self, kind: u16, form_id: u32) -> Option<WorldCommandState> {
        self.entries
            .binary_search_by_key(&(kind, form_id), |row| (row.kind, row.form_id))
            .ok()
            .and_then(|index| self.entries.get(index).copied())
    }
    /// Read the sorted, keyed world-effect rows for save serialization.
    pub fn entries(&self) -> &[WorldCommandState] {
        &self.entries
    }

    /// Restore a complete, already-sorted snapshot without allocating.
    ///
    /// The normal `set` path keeps rows ordered by `(kind, form_id)`; reject
    /// malformed snapshots rather than silently sorting or merging them.
    pub fn restore_entries(&mut self, entries: &[WorldCommandState]) -> bool {
        if entries.len() > WORLD_COMMAND_LEDGER_CAPACITY
            || entries.windows(2).any(|pair| {
                (pair[0].kind, pair[0].form_id) >= (pair[1].kind, pair[1].form_id)
            })
        {
            return false;
        }
        self.entries.clear();
        self.entries.extend_from_slice(entries);
        true
    }

    /// Insert or replace a keyed effect without allocating during script execution.
    pub fn set(&mut self, kind: u16, form_id: u32, value: i32, aux1: i32, aux2: i32) -> bool {
        match self.entries.binary_search_by_key(&(kind, form_id), |row| (row.kind, row.form_id)) {
            Ok(index) => self.entries[index] = WorldCommandState { kind, form_id, value, aux1, aux2 },
            Err(index) => {
                if self.entries.len() >= WORLD_COMMAND_LEDGER_CAPACITY { return false; }
                self.entries.insert(index, WorldCommandState { kind, form_id, value, aux1, aux2 });
            }
        }
        true
    }
    pub fn len(&self) -> usize { self.entries.len() }
    pub fn is_empty(&self) -> bool { self.entries.is_empty() }
}

impl WorldState {
    pub fn new(refs: WorldRefs, quests: WorldQuests) -> Self {
        Self { refs, quests, effects: WorldCommandLedger::default() }
    }
    /// Fresh per-quest state sharing immutable world data but resetting ref
    /// mutations and cloning the quest runtime state.
    pub fn fresh_clone(&self) -> Self {
        Self { refs: self.refs.fresh_clone(), quests: self.quests.clone(), effects: self.effects.clone() }
    }

    /// Fresh save-restore baseline: authored references and quest definitions
    /// remain, while all mutable world overlays return to their initial state.
    pub(crate) fn fresh_save_clone(&self) -> Self {
        let mut quests = self.quests.clone();
        for quest in &mut quests.entries {
            quest.current_stage = 0;
            quest.running = quest.initially_running;
            quest.completed = false;
            for stage in &mut quest.stages {
                stage.done = false;
            }
            for objective in &mut quest.objectives {
                objective.displayed = false;
                objective.completed = false;
            }
        }
        Self {
            refs: self.refs.fresh_clone(),
            quests,
            effects: WorldCommandLedger::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldError {
    DuplicateReference,
    DuplicateCell,
    DuplicateQuest,
}

impl fmt::Display for WorldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateReference => f.write_str("duplicate world-reference FormID"),
            Self::DuplicateCell => f.write_str("duplicate world-cell FormID"),
            Self::DuplicateQuest => f.write_str("duplicate world-quest FormID"),
        }
    }
}

impl std::error::Error for WorldError {}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_ledger_updates_existing_keys_and_preserves_distinct_effects() {
        let mut ledger = WorldCommandLedger::default();
        assert!(ledger.set(world_effect::MAP_MARKER, 0x100, 1, 0, 0));
        assert!(ledger.set(world_effect::FAST_TRAVEL, 0x14, 0, 1, 1));
        assert!(ledger.set(world_effect::MAP_MARKER, 0x100, 1, 1, 0));
        assert_eq!(ledger.len(), 2);
        assert_eq!(ledger.get(world_effect::MAP_MARKER, 0x100).unwrap().aux1, 1);
        assert_eq!(ledger.get(world_effect::FAST_TRAVEL, 0x14).unwrap().value, 0);
        assert!(ledger.get(world_effect::UNLOCKED, 0x100).is_none());
    }
    #[test]
    fn restore_entries_rejects_unsorted_and_duplicate_keys_without_mutating() {
        let mut ledger = WorldCommandLedger::default();
        let valid = [
            WorldCommandState { kind: 1, form_id: 0x100, value: 1, aux1: 0, aux2: 0 },
            WorldCommandState { kind: 3, form_id: 0x100, value: 0, aux1: 75, aux2: 0x1234 },
        ];
        assert!(ledger.restore_entries(&valid));
        assert_eq!(ledger.entries(), &valid);

        let reversed = [valid[1], valid[0]];
        assert!(!ledger.restore_entries(&reversed));
        assert_eq!(ledger.entries(), &valid);

        let duplicate = [valid[0], valid[0]];
        assert!(!ledger.restore_entries(&duplicate));
        assert_eq!(ledger.entries(), &valid);
    }
    #[test]
    fn complete_all_objectives_only_completes_visible_objectives() {
        let quest = WorldQuestEntry::new(0x100, false, &[], &[10, 20, 30]).unwrap();
        let mut quests = WorldQuests::new(vec![quest]).unwrap();
        assert!(quests.set_objective_displayed(0x100, 10, true));
        assert!(quests.set_objective_displayed(0x100, 20, false));
        assert_eq!(quests.complete_all_displayed_objectives(0x100), 1);
        assert!(quests.objective_completed(0x100, 10));
        assert!(!quests.objective_completed(0x100, 20));
        assert!(!quests.objective_completed(0x100, 30));
        assert!(quests.is_running(0x100));
    }
    fn reference(id: u32, cell: u32, worldspace: u32, kind: WorldRefKind) -> WorldRefEntry {
        let mut bytes = [0u8; WORLD_REF_ENTRY_BYTES];
        bytes[0..4].copy_from_slice(&id.to_le_bytes());
        bytes[4..8].copy_from_slice(&(id + 0x1000).to_le_bytes());
        bytes[8..12].copy_from_slice(&cell.to_le_bytes());
        bytes[12..16].copy_from_slice(&worldspace.to_le_bytes());
        for (index, value) in [1.0f32, 2.0, 3.0].iter().enumerate() {
            let at = 16 + index * 4;
            bytes[at..at + 4].copy_from_slice(&value.to_bits().to_le_bytes());
        }
        let flags = if kind.is_actor() { ref_flags::ACTOR } else { 0 };
        bytes[28..30].copy_from_slice(&flags.to_le_bytes());
        bytes[30] = kind as u8;
        WorldRefEntry::from_pack_bytes(&bytes).unwrap()
    }

    #[test]
    fn world_reference_table_sorts_and_binary_searches() {
        let refs = WorldRefs::new(
            vec![reference(0x30, 0x100, 0x500, WorldRefKind::Reference),
                 reference(0x10, 0x100, 0x500, WorldRefKind::PlacedNpc),
                 reference(0x20, 0x100, 0x500, WorldRefKind::PlacedCreature)],
            vec![WorldCellEntry::new(0x100, 0x500, false, false, "WastelandNorth").unwrap()],
        ).unwrap();
        assert_eq!(refs.entries().iter().map(WorldRefEntry::form_id).collect::<Vec<_>>(),
                   vec![0x10, 0x20, 0x30]);
        assert_eq!(refs.get(0x20).unwrap().base_form_id(), 0x1020);
        assert!(refs.get(0x21).is_none());
        assert_eq!(core::mem::size_of::<WorldRefEntry>(), WORLD_REF_ENTRY_BYTES);
        assert_eq!(refs.get(0x20).unwrap().entry.to_pack_bytes(), reference(0x20, 0x100, 0x500, WorldRefKind::PlacedCreature).to_pack_bytes());
    }

    #[test]
    fn initially_disabled_and_dead_are_runtime_fallbacks_and_can_be_changed() {
        let mut actor_bytes = reference(0x20, 0x100, 0x500, WorldRefKind::PlacedNpc).to_pack_bytes();
        let flags = ref_flags::PERSISTENT | ref_flags::INITIALLY_DISABLED
            | ref_flags::ACTOR | ref_flags::INITIALLY_DEAD;
        actor_bytes[28..30].copy_from_slice(&flags.to_le_bytes());
        actor_bytes[31] = runtime_flags::DISABLED | runtime_flags::DEAD;
        let actor = WorldRefEntry::from_pack_bytes(&actor_bytes).unwrap();
        let mut refs = WorldRefs::new(vec![actor], vec![]).unwrap();
        assert!(refs.get(0x20).unwrap().is_persistent());
        assert!(refs.is_disabled(0x20).unwrap());
        assert!(refs.is_dead(0x20).unwrap());
        assert!(refs.set_disabled(0x20, false));
        assert!(refs.set_dead(0x20, false));
        assert_eq!(refs.is_disabled(0x20), Some(false));
        assert_eq!(refs.is_dead(0x20), Some(false));
        assert_eq!(refs.is_disabled(0x99), None);
    }

    #[test]
    fn get_in_cell_uses_interior_editor_id_prefix() {
        let refs = WorldRefs::new(
            vec![reference(0x20, 0x100, 0, WorldRefKind::PlacedNpc)],
            vec![
                WorldCellEntry::new(0x100, 0, true, false, "GoodspringsSchoolhouse").unwrap(),
                WorldCellEntry::new(0x101, 0, true, false, "goodsprings").unwrap(),
                WorldCellEntry::new(0x102, 0x500, false, false, "WastelandNV").unwrap(),
            ],
        ).unwrap();
        assert!(refs.get_in_cell(0x20, 0x101));
        assert!(!refs.get_in_cell(0x20, 0x102));
    }

    #[test]
    fn get_in_worldspace_rejects_interiors() {
        let refs = WorldRefs::new(
            vec![reference(0x20, 0x100, 0x500, WorldRefKind::PlacedNpc),
                 reference(0x21, 0x101, 0, WorldRefKind::PlacedNpc)],
            vec![
                WorldCellEntry::new(0x100, 0x500, false, false, "WastelandNV").unwrap(),
                WorldCellEntry::new(0x101, 0, true, false, "Goodsprings").unwrap(),
            ],
        ).unwrap();
        assert!(refs.get_in_worldspace(0x20, 0x500));
        assert!(!refs.get_in_worldspace(0x21, 0x500));
        assert!(!refs.get_in_worldspace(0x20, 0x501));
    }

    #[test]
    fn world_quest_registry_keeps_stage_history_and_objective_bits() {
        let q = WorldQuestEntry::new(0x100, true, &[10, 20, 30], &[10, 20]).unwrap();
        let mut quests = WorldQuests::new(vec![q]).unwrap();
        assert!(quests.is_running(0x100));
        assert_eq!(quests.stage(0x100), 0);
        assert!(quests.set_stage(0x100, 10));
        assert!(quests.set_stage(0x100, 20));
        assert_eq!(quests.stage(0x100), 20);
        assert!(quests.stage_done(0x100, 10));
        assert!(quests.stage_done(0x100, 20));
        assert!(!quests.stage_done(0x100, 30));
        assert!(!quests.set_stage(0x100, 99));
        assert!(quests.set_objective_displayed(0x100, 10, true));
        assert!(quests.set_objective_completed(0x100, 10, true));
        assert!(quests.objective_displayed(0x100, 10));
        assert!(quests.objective_completed(0x100, 10));
        assert!(!quests.objective_displayed(0x100, 99));
        assert!(quests.set_completed(0x100, true));
        assert!(quests.is_completed(0x100));
        assert!(!quests.is_running(0x999));
    }
}
