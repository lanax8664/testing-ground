#![allow(dead_code)] // c-086: helper-delivered API, used by later rounds
use std::fs;
use std::path::Path;

pub const FRM_MAGIC: &[u8; 4] = b"FRM1";
pub const FRM_VERSION: u32 = 1;

/// ~40 MiB runtime form store budget on Vita (48-byte entry + string/raw buffers)
pub const MAX_FORMS: usize = 131_072; // c-079: FalloutNV.esm has 72 910 (65 536 silently truncated)
pub const MAX_FORM_STRINGS: usize = 4 * 1024 * 1024;
pub const MAX_FORM_RAW: usize = 4 * 1024 * 1024;

pub const MAX_ACTIVE_CELL_SETS: usize = 16;
pub const MAX_ACTIVE_DIALOGUE_SETS: usize = 8;
pub const DEFAULT_STORE_BUDGET_BYTES: usize = 24 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum FormKind {
    #[default]
    Unknown = 0,
    Npc = 1,
    Crea = 2,
    Race = 3,
    Armo = 4,
    Weap = 5,
    Ammo = 6,
    Misc = 7,
    Alch = 8,
    Book = 9,
    Note = 10,
    Keym = 11,
    Cont = 12,
    Door = 13,
    Acti = 14,
    Furn = 15,
    Ligh = 16,
    Qust = 17,
    Dial = 18,
    Info = 19,
    Scpt = 20,
    Glob = 21,
    Fact = 22,
    Pack = 23,
    Idle = 24,
    Soun = 25,
    Mesg = 26,
    Perk = 27,
    Avif = 28,
    Clas = 29,
    Eyes = 30,
    Hair = 31,
    Hdpt = 32,
    Lvli = 33,
    Lvln = 34,
    Lvlc = 35,
    Flst = 36,
    Term = 37,
    Refr = 38,
    Achr = 39,
    Acre = 40,
}

impl FormKind {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Npc,
            2 => Self::Crea,
            3 => Self::Race,
            4 => Self::Armo,
            5 => Self::Weap,
            6 => Self::Ammo,
            7 => Self::Misc,
            8 => Self::Alch,
            9 => Self::Book,
            10 => Self::Note,
            11 => Self::Keym,
            12 => Self::Cont,
            13 => Self::Door,
            14 => Self::Acti,
            15 => Self::Furn,
            16 => Self::Ligh,
            17 => Self::Qust,
            18 => Self::Dial,
            19 => Self::Info,
            20 => Self::Scpt,
            21 => Self::Glob,
            22 => Self::Fact,
            23 => Self::Pack,
            24 => Self::Idle,
            25 => Self::Soun,
            26 => Self::Mesg,
            27 => Self::Perk,
            28 => Self::Avif,
            29 => Self::Clas,
            30 => Self::Eyes,
            31 => Self::Hair,
            32 => Self::Hdpt,
            33 => Self::Lvli,
            34 => Self::Lvln,
            35 => Self::Lvlc,
            36 => Self::Flst,
            37 => Self::Term,
            38 => Self::Refr,
            39 => Self::Achr,
            40 => Self::Acre,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FormEntry {
    pub form_id: u32,
    pub kind: FormKind,
    pub flags: u32,
    pub eid_off: u32,
    pub eid_len: u32,
    pub name_off: u32,
    pub name_len: u32,
    pub primary_ref: u32,
    pub secondary_ref: u32,
    pub num_f32: f32,
    pub num_i32: i32,
    pub raw_off: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormSetScope {
    Global,
    Cell,
    Dialogue,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FormMemoryStats {
    pub global_bytes: usize,
    pub cell_bytes: usize,
    pub dialogue_bytes: usize,
    pub total_bytes: usize,
    pub peak_bytes: usize,
    pub budget_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormLoadError {
    Io(String),
    Format(&'static str),
    SlotLimit(&'static str),
    BudgetExceeded {
        needed: usize,
        available: usize,
        budget: usize,
    },
}

struct LoadedFormSet {
    key: String,
    scope: FormSetScope,
    bytes_accounted: usize,
    entries: Vec<FormEntry>,
    strings: Vec<u8>,
    raw: Vec<u8>,
}

impl LoadedFormSet {
    fn new(key: String, scope: FormSetScope) -> Self {
        let mut entries = Vec::new();
        entries.reserve_exact(4096);
        let mut strings = Vec::new();
        strings.reserve_exact(65_536);
        let mut raw = Vec::new();
        raw.reserve_exact(65_536);
        Self {
            key,
            scope,
            bytes_accounted: 0,
            entries,
            strings,
            raw,
        }
    }

    fn memory_bytes(&self) -> usize {
        self.entries.len() * core::mem::size_of::<FormEntry>()
            + self.strings.len()
            + self.raw.len()
    }

    fn find(&self, form_id: u32) -> Option<&FormEntry> {
        self.entries.iter().find(|e| e.form_id == form_id)
    }

    fn editor_id<'a>(&'a self, e: &FormEntry) -> &'a str {
        let s = (e.eid_off as usize).min(self.strings.len());
        let end = (s + e.eid_len as usize).min(self.strings.len());
        core::str::from_utf8(&self.strings[s..end]).unwrap_or("")
    }

    fn full_name<'a>(&'a self, e: &FormEntry) -> &'a str {
        let s = (e.name_off as usize).min(self.strings.len());
        let end = (s + e.name_len as usize).min(self.strings.len());
        core::str::from_utf8(&self.strings[s..end]).unwrap_or("")
    }
}

pub struct FormStore {
    pub entries: Vec<FormEntry>,
    pub strings: Vec<u8>,
    pub raw: Vec<u8>,
    global: Option<LoadedFormSet>,
    cells: Vec<LoadedFormSet>,
    dialogues: Vec<LoadedFormSet>,
    budget_bytes: usize,
    peak_bytes: usize,
}

impl Default for FormStore {
    fn default() -> Self {
        Self::new()
    }
}

impl FormStore {
    pub fn new() -> Self {
        Self::with_budget(DEFAULT_STORE_BUDGET_BYTES)
    }

    pub fn with_budget(budget_bytes: usize) -> Self {
        let mut entries = Vec::new();
        entries.reserve_exact(MAX_FORMS);
        let mut strings = Vec::new();
        strings.reserve_exact(MAX_FORM_STRINGS);
        let mut raw = Vec::new();
        raw.reserve_exact(MAX_FORM_RAW);
        Self {
            entries,
            strings,
            raw,
            global: None,
            cells: Vec::with_capacity(MAX_ACTIVE_CELL_SETS),
            dialogues: Vec::with_capacity(MAX_ACTIVE_DIALOGUE_SETS),
            budget_bytes,
            peak_bytes: 0,
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.strings.clear();
        self.raw.clear();
        self.global = None;
        self.cells.clear();
        self.dialogues.clear();
    }

    pub fn stats(&self) -> FormMemoryStats {
        let global_bytes = self.global.as_ref().map(|g| g.bytes_accounted).unwrap_or(0)
            + (self.entries.len() * core::mem::size_of::<FormEntry>()
                + self.strings.len()
                + self.raw.len());
        let cell_bytes: usize = self.cells.iter().map(|c| c.bytes_accounted).sum();
        let dialogue_bytes: usize = self.dialogues.iter().map(|d| d.bytes_accounted).sum();
        let total_bytes = global_bytes + cell_bytes + dialogue_bytes;
        FormMemoryStats {
            global_bytes,
            cell_bytes,
            dialogue_bytes,
            total_bytes,
            peak_bytes: self.peak_bytes.max(total_bytes),
            budget_bytes: self.budget_bytes,
        }
    }

    fn refresh_peak(&mut self) {
        let cur = self.stats().total_bytes;
        if cur > self.peak_bytes {
            self.peak_bytes = cur;
        }
    }

    fn check_budget(&self, adding_bytes: usize) -> Result<(), FormLoadError> {
        let cur = self.stats().total_bytes;
        let next = cur.saturating_add(adding_bytes);
        if next > self.budget_bytes {
            return Err(FormLoadError::BudgetExceeded {
                needed: adding_bytes,
                available: self.budget_bytes.saturating_sub(cur),
                budget: self.budget_bytes,
            });
        }
        Ok(())
    }

    fn decode_set_from_bytes(
        key: String,
        scope: FormSetScope,
        bytes: &[u8],
        filter_kind: Option<FormKind>,
    ) -> Result<LoadedFormSet, FormLoadError> {
        let (parsed_entries, parsed_raw, parsed_strings) = parse_frm1_parts(bytes, filter_kind)
            .map_err(FormLoadError::Format)?;
        let mut set = LoadedFormSet::new(key, scope);
        for e in parsed_entries {
            if set.entries.len() >= MAX_FORMS {
                break;
            }
            set.entries.push(e);
        }
        let copy_str = parsed_strings.len().min(MAX_FORM_STRINGS);
        set.strings.extend_from_slice(&parsed_strings[..copy_str]);
        let copy_raw = parsed_raw.len().min(MAX_FORM_RAW);
        set.raw.extend_from_slice(&parsed_raw[..copy_raw]);
        set.bytes_accounted = set.memory_bytes();
        Ok(set)
    }

    /// Loads `forms_global.frm` once at startup. Replaces any previously loaded global set.
    pub fn load_global_file(&mut self, path: &Path) -> Result<usize, FormLoadError> {
        let bytes = fs::read(path).map_err(|e| FormLoadError::Io(format!("{}: {e}", path.display())))?;
        self.load_global_bytes(&bytes)
    }

    /// Loads a global FRM1 slice once at startup without per-frame allocations.
    pub fn load_global_bytes(&mut self, bytes: &[u8]) -> Result<usize, FormLoadError> {
        let (parsed_entries, parsed_raw, parsed_strings) =
            parse_frm1_parts(bytes, None).map_err(FormLoadError::Format)?;
        let raw_cap = parsed_raw.len().min(MAX_FORM_RAW);
        let str_cap = parsed_strings.len().min(MAX_FORM_STRINGS);
        let entry_cap = parsed_entries.len().min(MAX_FORMS);
        let needed = entry_cap * core::mem::size_of::<FormEntry>() + raw_cap + str_cap;

        let prior_global = self.global.take().map(|g| g.bytes_accounted).unwrap_or(0)
            + (self.entries.len() * core::mem::size_of::<FormEntry>()
                + self.strings.len()
                + self.raw.len());
        let cur_without_global = self.stats().total_bytes.saturating_sub(prior_global);
        if cur_without_global.saturating_add(needed) > self.budget_bytes {
            return Err(FormLoadError::BudgetExceeded {
                needed,
                available: self.budget_bytes.saturating_sub(cur_without_global),
                budget: self.budget_bytes,
            });
        }

        self.entries.clear();
        self.strings.clear();
        self.raw.clear();
        for e in parsed_entries.into_iter().take(entry_cap) {
            self.entries.push(e);
        }
        self.raw.extend_from_slice(&parsed_raw[..raw_cap]);
        self.strings.extend_from_slice(&parsed_strings[..str_cap]);

        let mut marker = LoadedFormSet::new("global".to_string(), FormSetScope::Global);
        marker.bytes_accounted = needed;
        self.global = Some(marker);
        self.refresh_peak();
        Ok(self.entries.len())
    }

    /// Loads a per-cell form set when a cell streams in.
    pub fn load_cell_file(&mut self, cell_key: &str, path: &Path) -> Result<usize, FormLoadError> {
        let bytes = fs::read(path).map_err(|e| FormLoadError::Io(format!("{}: {e}", path.display())))?;
        self.load_cell_bytes(cell_key, &bytes)
    }

    /// Loads a per-cell FRM1 slice when a cell streams in.
    pub fn load_cell_bytes(&mut self, cell_key: &str, bytes: &[u8]) -> Result<usize, FormLoadError> {
        if let Some(pos) = self.cells.iter().position(|c| c.key == cell_key) {
            self.cells.remove(pos);
        }
        if self.cells.len() >= MAX_ACTIVE_CELL_SETS {
            return Err(FormLoadError::SlotLimit("max active cell form sets reached"));
        }
        let set = Self::decode_set_from_bytes(cell_key.to_string(), FormSetScope::Cell, bytes, None)?;
        self.check_budget(set.bytes_accounted)?;
        let count = set.entries.len();
        self.cells.push(set);
        self.refresh_peak();
        Ok(count)
    }

    /// Drops a per-cell form set when that cell streams out.
    pub fn unload_cell(&mut self, cell_key: &str) -> bool {
        if let Some(pos) = self.cells.iter().position(|c| c.key == cell_key) {
            self.cells.remove(pos);
            true
        } else {
            false
        }
    }

    /// Loads a per-topic/per-conversation dialogue form set when a conversation starts.
    pub fn load_dialogue_file(&mut self, dial_key: &str, path: &Path) -> Result<usize, FormLoadError> {
        let bytes = fs::read(path).map_err(|e| FormLoadError::Io(format!("{}: {e}", path.display())))?;
        self.load_dialogue_bytes(dial_key, &bytes)
    }

    /// Loads a dialogue FRM1 slice when a conversation starts.
    pub fn load_dialogue_bytes(&mut self, dial_key: &str, bytes: &[u8]) -> Result<usize, FormLoadError> {
        if let Some(pos) = self.dialogues.iter().position(|d| d.key == dial_key) {
            self.dialogues.remove(pos);
        }
        if self.dialogues.len() >= MAX_ACTIVE_DIALOGUE_SETS {
            return Err(FormLoadError::SlotLimit("max active dialogue form sets reached"));
        }
        let set = Self::decode_set_from_bytes(
            dial_key.to_string(),
            FormSetScope::Dialogue,
            bytes,
            None,
        )?;
        self.check_budget(set.bytes_accounted)?;
        let count = set.entries.len();
        self.dialogues.push(set);
        self.refresh_peak();
        Ok(count)
    }

    /// Drops a dialogue form set when a conversation ends.
    pub fn unload_dialogue(&mut self, dial_key: &str) -> bool {
        if let Some(pos) = self.dialogues.iter().position(|d| d.key == dial_key) {
            self.dialogues.remove(pos);
            true
        } else {
            false
        }
    }

    pub fn unload_all_dialogues(&mut self) {
        self.dialogues.clear();
    }

    /// Searches loaded sets in order: active dialogues -> active cells -> global store.
    pub fn find(&self, form_id: u32) -> Option<&FormEntry> {
        for d in &self.dialogues {
            if let Some(e) = d.find(form_id) {
                return Some(e);
            }
        }
        for c in &self.cells {
            if let Some(e) = c.find(form_id) {
                return Some(e);
            }
        }
        self.entries.iter().find(|e| e.form_id == form_id)
    }

    /// Finds a form and returns its string pool so `editor_id` / `full_name` work across all loaded sets.
    pub fn find_with_strings(&self, form_id: u32) -> Option<(&FormEntry, &[u8])> {
        for d in &self.dialogues {
            if let Some(e) = d.find(form_id) {
                return Some((e, d.strings.as_slice()));
            }
        }
        for c in &self.cells {
            if let Some(e) = c.find(form_id) {
                return Some((e, c.strings.as_slice()));
            }
        }
        self.entries
            .iter()
            .find(|e| e.form_id == form_id)
            .map(|e| (e, self.strings.as_slice()))
    }

    pub fn editor_id<'a>(&'a self, e: &FormEntry) -> &'a str {
        let s = (e.eid_off as usize).min(self.strings.len());
        let end = (s + e.eid_len as usize).min(self.strings.len());
        core::str::from_utf8(&self.strings[s..end]).unwrap_or("")
    }

    pub fn full_name<'a>(&'a self, e: &FormEntry) -> &'a str {
        let s = (e.name_off as usize).min(self.strings.len());
        let end = (s + e.name_len as usize).min(self.strings.len());
        core::str::from_utf8(&self.strings[s..end]).unwrap_or("")
    }

    pub fn load_frm1(&mut self, bytes: &[u8], filter_kind: Option<FormKind>) -> Result<usize, &'static str> {
        let (parsed_entries, parsed_raw, parsed_strings) = parse_frm1_parts(bytes, filter_kind)?;

        self.entries.clear();
        self.strings.clear();
        self.raw.clear();
        self.global = None;

        let copy_str = parsed_strings.len().min(MAX_FORM_STRINGS);
        self.strings.extend_from_slice(&parsed_strings[..copy_str]);
        let copy_raw = parsed_raw.len().min(MAX_FORM_RAW);
        self.raw.extend_from_slice(&parsed_raw[..copy_raw]);

        let mut loaded = 0usize;
        for e in parsed_entries {
            if self.entries.len() >= MAX_FORMS {
                break;
            }
            self.entries.push(e);
            loaded += 1;
        }
        self.refresh_peak();
        Ok(loaded)
    }
}

fn parse_frm1_parts(
    bytes: &[u8],
    filter_kind: Option<FormKind>,
) -> Result<(Vec<FormEntry>, Vec<u8>, Vec<u8>), &'static str> {
    if bytes.len() < 12 || &bytes[0..4] != FRM_MAGIC {
        return Err("bad FRM1 magic");
    }
    let ver = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if ver != FRM_VERSION {
        return Err("bad FRM1 version");
    }
    let body_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if 12 + body_len > bytes.len() {
        return Err("truncated FRM1 body");
    }
    let buf = &bytes[12..12 + body_len];
    if buf.len() < 4 {
        return Err("FRM1 missing count");
    }
    let n_forms = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    let table_bytes = n_forms.checked_mul(48).ok_or("FRM1 overflow")?;
    if 4 + table_bytes + 8 > buf.len() {
        return Err("FRM1 truncated table");
    }

    let raw_pool_len = u32::from_le_bytes([
        buf[4 + table_bytes],
        buf[4 + table_bytes + 1],
        buf[4 + table_bytes + 2],
        buf[4 + table_bytes + 3],
    ]) as usize;
    let raw_pool_start = 4 + table_bytes + 4;
    if raw_pool_start + raw_pool_len + 4 > buf.len() {
        return Err("FRM1 truncated raw pool");
    }
    let raw_pool = &buf[raw_pool_start..raw_pool_start + raw_pool_len];

    let str_len_off = raw_pool_start + raw_pool_len;
    let str_len = u32::from_le_bytes([
        buf[str_len_off],
        buf[str_len_off + 1],
        buf[str_len_off + 2],
        buf[str_len_off + 3],
    ]) as usize;
    let str_start = str_len_off + 4;
    if str_start + str_len > buf.len() {
        return Err("FRM1 truncated string pool");
    }
    let str_pool = &buf[str_start..str_start + str_len];

    let mut out_entries = Vec::with_capacity(n_forms.min(MAX_FORMS));
    for i in 0..n_forms {
        if out_entries.len() >= MAX_FORMS {
            break;
        }
        let o = 4 + i * 48;
        let form_id = u32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);
        let kind = FormKind::from_u8(buf[o + 4]);
        if let Some(fk) = filter_kind {
            if kind != fk {
                continue;
            }
        }
        let flags = u32::from_le_bytes([buf[o + 8], buf[o + 9], buf[o + 10], buf[o + 11]]);
        let eid_off = u32::from_le_bytes([buf[o + 12], buf[o + 13], buf[o + 14], buf[o + 15]]);
        let eid_len = u32::from_le_bytes([buf[o + 16], buf[o + 17], buf[o + 18], buf[o + 19]]);
        let name_off = u32::from_le_bytes([buf[o + 20], buf[o + 21], buf[o + 22], buf[o + 23]]);
        let name_len = u32::from_le_bytes([buf[o + 24], buf[o + 25], buf[o + 26], buf[o + 27]]);
        let primary_ref = u32::from_le_bytes([buf[o + 28], buf[o + 29], buf[o + 30], buf[o + 31]]);
        let secondary_ref = u32::from_le_bytes([buf[o + 32], buf[o + 33], buf[o + 34], buf[o + 35]]);
        let num_f32 = f32::from_le_bytes([buf[o + 36], buf[o + 37], buf[o + 38], buf[o + 39]]);
        let num_i32 = i32::from_le_bytes([buf[o + 40], buf[o + 41], buf[o + 42], buf[o + 43]]);
        let raw_off = u32::from_le_bytes([buf[o + 44], buf[o + 45], buf[o + 46], buf[o + 47]]);

        out_entries.push(FormEntry {
            form_id,
            kind,
            flags,
            eid_off,
            eid_len,
            name_off,
            name_len,
            primary_ref,
            secondary_ref,
            num_f32,
            num_i32,
            raw_off,
        });
    }

    Ok((out_entries, raw_pool.to_vec(), str_pool.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_single_form_frm1(form_id: u32, kind: FormKind, eid: &str, name: &str) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&1u32.to_le_bytes());

        let eid_bytes = eid.as_bytes();
        let name_bytes = name.as_bytes();
        let eid_off = 0u32;
        let eid_len = eid_bytes.len() as u32;
        let name_off = eid_len;
        let name_len = name_bytes.len() as u32;

        let mut rec = [0u8; 48];
        rec[0..4].copy_from_slice(&form_id.to_le_bytes());
        rec[4] = kind as u8;
        rec[12..16].copy_from_slice(&eid_off.to_le_bytes());
        rec[16..20].copy_from_slice(&eid_len.to_le_bytes());
        rec[20..24].copy_from_slice(&name_off.to_le_bytes());
        rec[24..28].copy_from_slice(&name_len.to_le_bytes());
        body.extend_from_slice(&rec);

        body.extend_from_slice(&0u32.to_le_bytes()); // raw_pool_len
        let str_total = eid_len + name_len;
        body.extend_from_slice(&str_total.to_le_bytes());
        body.extend_from_slice(eid_bytes);
        body.extend_from_slice(name_bytes);

        let mut out = Vec::with_capacity(12 + body.len());
        out.extend_from_slice(FRM_MAGIC);
        out.extend_from_slice(&FRM_VERSION.to_le_bytes());
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn form_store_loads_filtered_and_finds_by_id() {
        let raw = build_single_form_frm1(0x0010_4C0C, FormKind::Npc, "DocMitchell", "Doc Mitchell");
        let mut store = FormStore::new();
        assert_eq!(store.load_frm1(&raw, Some(FormKind::Weap)).unwrap(), 0);
        assert_eq!(store.load_frm1(&raw, None).unwrap(), 1);
        let found = store.find(0x0010_4C0C).expect("form");
        assert_eq!(found.kind, FormKind::Npc);
        assert_eq!(store.full_name(found), "Doc Mitchell");
    }

    #[test]
    fn split_sets_load_lookup_unload_and_track_memory() {
        let blob_global = build_single_form_frm1(0x0010_4C0C, FormKind::Npc, "DocMitchell", "Doc Mitchell");
        let blob_cell = build_single_form_frm1(0x0020_0001, FormKind::Refr, "BedRef", "");
        let blob_dlg = build_single_form_frm1(0x0030_0001, FormKind::Info, "GreetInfo", "");

        let mut store = FormStore::new();
        assert_eq!(store.load_global_bytes(&blob_global).unwrap(), 1);
        assert_eq!(store.load_cell_bytes("0_0", &blob_cell).unwrap(), 1);
        assert_eq!(store.load_dialogue_bytes("DocGreet", &blob_dlg).unwrap(), 1);

        assert!(store.find(0x0010_4C0C).is_some());
        assert!(store.find(0x0020_0001).is_some());
        assert!(store.find(0x0030_0001).is_some());

        let s1 = store.stats();
        assert!(s1.global_bytes > 0);
        assert!(s1.cell_bytes > 0);
        assert!(s1.dialogue_bytes > 0);
        assert_eq!(s1.total_bytes, s1.global_bytes + s1.cell_bytes + s1.dialogue_bytes);
        assert_eq!(s1.peak_bytes, s1.total_bytes);

        assert!(store.unload_cell("0_0"));
        assert!(store.find(0x0020_0001).is_none());
        assert!(store.unload_dialogue("DocGreet"));
        assert!(store.find(0x0030_0001).is_none());

        let s2 = store.stats();
        assert_eq!(s2.cell_bytes, 0);
        assert_eq!(s2.dialogue_bytes, 0);
        assert!(s2.total_bytes < s1.total_bytes);
        assert_eq!(s2.peak_bytes, s1.peak_bytes);

        let err = store.load_cell_file("missing_cell", Path::new("/nonexistent/forms_cell_missing.frm"));
        assert!(matches!(err, Err(FormLoadError::Io(_))));
    }
}

