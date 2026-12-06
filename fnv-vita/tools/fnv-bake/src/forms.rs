use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;

use esm::plugin::Plugin;
use esm::record::Record;
use esm::types::{sig, FourCC};

pub const FRM_MAGIC: &[u8; 4] = b"FRM1";
pub const FRM_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum FormKind {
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
    pub const ALL: [Self; 41] = [
        Self::Unknown,
        Self::Npc,
        Self::Crea,
        Self::Race,
        Self::Armo,
        Self::Weap,
        Self::Ammo,
        Self::Misc,
        Self::Alch,
        Self::Book,
        Self::Note,
        Self::Keym,
        Self::Cont,
        Self::Door,
        Self::Acti,
        Self::Furn,
        Self::Ligh,
        Self::Qust,
        Self::Dial,
        Self::Info,
        Self::Scpt,
        Self::Glob,
        Self::Fact,
        Self::Pack,
        Self::Idle,
        Self::Soun,
        Self::Mesg,
        Self::Perk,
        Self::Avif,
        Self::Clas,
        Self::Eyes,
        Self::Hair,
        Self::Hdpt,
        Self::Lvli,
        Self::Lvln,
        Self::Lvlc,
        Self::Flst,
        Self::Term,
        Self::Refr,
        Self::Achr,
        Self::Acre,
    ];

    pub fn from_fourcc(fc: FourCC) -> Self {
        match &fc.0 {
            b"NPC_" => Self::Npc,
            b"CREA" => Self::Crea,
            b"RACE" => Self::Race,
            b"ARMO" => Self::Armo,
            b"WEAP" => Self::Weap,
            b"AMMO" => Self::Ammo,
            b"MISC" => Self::Misc,
            b"ALCH" => Self::Alch,
            b"BOOK" => Self::Book,
            b"NOTE" => Self::Note,
            b"KEYM" => Self::Keym,
            b"CONT" => Self::Cont,
            b"DOOR" => Self::Door,
            b"ACTI" => Self::Acti,
            b"FURN" => Self::Furn,
            b"LIGH" => Self::Ligh,
            b"QUST" => Self::Qust,
            b"DIAL" => Self::Dial,
            b"INFO" => Self::Info,
            b"SCPT" => Self::Scpt,
            b"GLOB" => Self::Glob,
            b"FACT" => Self::Fact,
            b"PACK" => Self::Pack,
            b"IDLE" => Self::Idle,
            b"SOUN" => Self::Soun,
            b"MESG" => Self::Mesg,
            b"PERK" => Self::Perk,
            b"AVIF" => Self::Avif,
            b"CLAS" => Self::Clas,
            b"EYES" => Self::Eyes,
            b"HAIR" => Self::Hair,
            b"HDPT" => Self::Hdpt,
            b"LVLI" => Self::Lvli,
            b"LVLN" => Self::Lvln,
            b"LVLC" => Self::Lvlc,
            b"FLST" => Self::Flst,
            b"TERM" => Self::Term,
            b"REFR" => Self::Refr,
            b"ACHR" => Self::Achr,
            b"ACRE" => Self::Acre,
            _ => Self::Unknown,
        }
    }

    pub fn is_placed_ref(self) -> bool {
        matches!(self, Self::Refr | Self::Achr | Self::Acre)
    }

    pub fn is_excluded_from_global(self) -> bool {
        matches!(self, Self::Refr | Self::Achr | Self::Acre | Self::Info | Self::Unknown)
    }
}

#[derive(Debug, Clone)]
pub struct TypedFormBake {
    pub form_id: u32,
    pub kind: FormKind,
    pub flags: u32,
    pub editor_id: String,
    pub full_name: String,
    pub primary_ref: u32,
    pub secondary_ref: u32,
    pub num_f32: f32,
    pub num_i32: i32,
    pub raw_blob: Vec<u8>,
}

fn read_u32_le(b: &[u8], off: usize) -> u32 {
    if off + 4 > b.len() {
        return 0;
    }
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn read_i32_le(b: &[u8], off: usize) -> i32 {
    if off + 4 > b.len() {
        return 0;
    }
    i32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn read_f32_le(b: &[u8], off: usize) -> f32 {
    if off + 4 > b.len() {
        return 0.0;
    }
    f32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn push_raw_sub(raw_blob: &mut Vec<u8>, kind: &[u8; 4], data: &[u8], cap: usize, max_total: usize) {
    let take = data.len().min(cap);
    if raw_blob.len() + 8 + take > max_total {
        return;
    }
    raw_blob.extend_from_slice(kind);
    raw_blob.extend_from_slice(&(take as u32).to_le_bytes());
    raw_blob.extend_from_slice(&data[..take]);
}

/// Subrecords dropped from `forms_global.frm` because the Vita form store does not need them:
/// - `SCTX`: raw script source text (never executed at runtime)
/// - `MODL`, `MODB`, `MODT`, `MODS`: 3D mesh/model paths & hashes (handled by mesh/NIF pipeline, not form store)
/// - `ICON`, `MICO`: inventory/HUD icon texture paths (handled by UI/asset atlas pipeline)
/// - `OBND`: 12-byte editor object bounds (unused by runtime form store)
/// - `NAM1`, `TRDT`, `NAM2`, `NAM3`: INFO dialogue response text/emotion (moved to `forms_dialogue_<DIAL>.frm`)
fn is_dropped_global_subrecord(kind: FormKind, sub_tag: &[u8; 4]) -> bool {
    match sub_tag {
        b"SCTX" | b"MODL" | b"MODB" | b"MODT" | b"MODS" | b"ICON" | b"MICO" | b"OBND" => true,
        b"NAM1" | b"TRDT" | b"NAM2" | b"NAM3" if kind == FormKind::Info => true,
        _ => false,
    }
}

/// Decodes a non-placed global form for `forms_global.frm`.
/// For `SCPT`, keeps compiled `SCDA` bytecode (capped) and drops `SCTX` source.
/// For `INFO`, keeps compact metadata/conditions/topic refs in `forms_dialogue_<DIAL>.frm`.
pub fn decode_global_form(kind: FormKind, form_id: u32, header_flags: u32, rec: &Record) -> TypedFormBake {
    let editor_id = rec.editor_id().unwrap_or_default();
    let full_name = rec.full_name().unwrap_or_default();
    let mut primary_ref = 0u32;
    let mut secondary_ref = 0u32;
    let mut num_f32 = 0.0f32;
    let mut num_i32 = 0i32;

    match kind {
        FormKind::Npc | FormKind::Crea => {
            if let Some(r) = rec.get(FourCC::new(b"RNAM")) {
                primary_ref = read_u32_le(&r.data, 0);
            }
            if let Some(s) = rec.get(FourCC::new(b"SCRI")) {
                secondary_ref = read_u32_le(&s.data, 0);
            }
        }
        FormKind::Weap => {
            if let Some(d) = rec.get(sig::DATA) {
                num_i32 = read_i32_le(&d.data, 0);
                num_f32 = read_f32_le(&d.data, 8);
            }
        }
        FormKind::Armo
        | FormKind::Ammo
        | FormKind::Misc
        | FormKind::Alch
        | FormKind::Book
        | FormKind::Note
        | FormKind::Keym
        | FormKind::Cont => {
            if let Some(d) = rec.get(sig::DATA) {
                num_i32 = read_i32_le(&d.data, 0);
                num_f32 = read_f32_le(&d.data, 4);
            }
        }
        FormKind::Glob => {
            if let Some(f) = rec.get(FourCC::new(b"FLTV")) {
                num_f32 = read_f32_le(&f.data, 0);
            }
        }
        FormKind::Info => {
            if let Some(q) = rec.get(FourCC::new(b"QSTI")) {
                primary_ref = read_u32_le(&q.data, 0);
            }
            if let Some(d) = rec.get(sig::DATA) {
                num_i32 = read_i32_le(&d.data, 0);
            }
        }
        FormKind::Dial => {
            if let Some(d) = rec.get(sig::DATA) {
                num_i32 = d.data.first().copied().unwrap_or(0) as i32;
            }
        }
        FormKind::Door | FormKind::Acti | FormKind::Furn | FormKind::Ligh => {
            if let Some(s) = rec.get(FourCC::new(b"SCRI")) {
                primary_ref = read_u32_le(&s.data, 0);
            }
        }
        // c-355: RACE DATA (36 bytes): 7 skill boosts, pad, heights, weights, flags u32 at 32 (0x1 = Playable).
        FormKind::Race => {
            if let Some(d) = rec.get(sig::DATA) {
                num_i32 = read_i32_le(&d.data, 32);
            }
        }
        FormKind::Scpt => {
            if let Some(scda) = rec.get(FourCC::new(b"SCDA")) {
                num_i32 = scda.data.len() as i32;
            }
        }
        _ => {
            if let Some(d) = rec.get(sig::DATA) {
                num_i32 = read_i32_le(&d.data, 0);
                num_f32 = read_f32_le(&d.data, 0);
            }
        }
    }

    let mut raw_blob = Vec::new();
    let max_raw = if kind == FormKind::Scpt { 512 } else { 256 };
    for sub in &rec.subrecords {
        if is_dropped_global_subrecord(kind, &sub.kind.0) {
            continue;
        }
        let cap = if kind == FormKind::Scpt && &sub.kind.0 == b"SCDA" {
            384
        } else {
            64
        };
        push_raw_sub(&mut raw_blob, &sub.kind.0, &sub.data, cap, max_raw);
    }

    TypedFormBake {
        form_id,
        kind,
        flags: header_flags,
        editor_id,
        full_name,
        primary_ref,
        secondary_ref,
        num_f32,
        num_i32,
        raw_blob,
    }
}

/// Decodes a placed reference (`REFR` / `ACHR` / `ACRE`) for per-cell/worldspace FRM files.
/// Exact byte layouts of `XESP`, `XLKR`, `XLOC`, `XBSD`, `XVRS` are unverified where noted.
pub fn decode_placed_ref(kind: FormKind, form_id: u32, header_flags: u32, rec: &Record) -> TypedFormBake {
    let editor_id = rec.editor_id().unwrap_or_default();
    let base_id = rec
        .get(FourCC::new(b"NAME"))
        .map(|s| read_u32_le(&s.data, 0))
        .unwrap_or(0);
    let scale = rec
        .get(FourCC::new(b"XSCL"))
        .map(|s| {
            let v = read_f32_le(&s.data, 0);
            if v.is_finite() && v > 0.0 {
                v
            } else {
                1.0
            }
        })
        .unwrap_or(1.0);

    let mut parent_or_link = 0u32;
    if let Some(xesp) = rec.get(FourCC::new(b"XESP")) {
        parent_or_link = read_u32_le(&xesp.data, 0);
    } else if let Some(xlkr) = rec.get(FourCC::new(b"XLKR")) {
        parent_or_link = read_u32_le(&xlkr.data, 0);
    }

    let lock_val = rec
        .get(FourCC::new(b"XLOC"))
        .map(|s| s.data.first().copied().unwrap_or(0) as i32)
        .unwrap_or(0);

    let mut raw_blob = Vec::new();
    for tag in [b"DATA", b"XOWN", b"XLOC", b"XESP", b"XLKR", b"XBSD", b"XVRS"] {
        if let Some(sub) = rec.get(FourCC::new(tag)) {
            let cap = if tag == b"DATA" { 24 } else { 64 };
            push_raw_sub(&mut raw_blob, &sub.kind.0, &sub.data, cap, 256);
        }
    }

    TypedFormBake {
        form_id,
        kind,
        flags: header_flags,
        editor_id,
        full_name: String::new(),
        primary_ref: base_id,
        secondary_ref: parent_or_link,
        num_f32: scale,
        num_i32: lock_val,
        raw_blob,
    }
}

pub fn sanitize_file_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "unnamed".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn extract_ref_xy(rec: &Record) -> Option<(f32, f32)> {
    let d = rec.get(sig::DATA)?;
    if d.data.len() < 8 {
        return None;
    }
    let x = read_f32_le(&d.data, 0);
    let y = read_f32_le(&d.data, 4);
    if x.is_finite() && y.is_finite() {
        Some((x, y))
    } else {
        None
    }
}

pub fn grid_from_xy(x: f32, y: f32) -> (i32, i32) {
    ((x / 4096.0).floor() as i32, (y / 4096.0).floor() as i32)
}

pub fn serialize_forms(forms: &[TypedFormBake]) -> Vec<u8> {
    let mut strings: Vec<u8> = Vec::new();
    let mut push_str = |s: &str| -> (u32, u32) {
        let off = strings.len() as u32;
        let b = s.as_bytes();
        strings.extend_from_slice(b);
        (off, b.len() as u32)
    };

    let mut raw_pool: Vec<u8> = Vec::new();
    let mut body: Vec<u8> = Vec::new();
    body.extend_from_slice(&(forms.len() as u32).to_le_bytes());

    for f in forms {
        let (eid_off, eid_len) = push_str(&f.editor_id);
        let (fn_off, fn_len) = push_str(&f.full_name);
        let raw_off = raw_pool.len() as u32;
        raw_pool.extend_from_slice(&f.raw_blob);

        let mut rec = [0u8; 48];
        rec[0..4].copy_from_slice(&f.form_id.to_le_bytes());
        rec[4] = f.kind as u8;
        rec[5..8].copy_from_slice(&[0u8; 3]);
        rec[8..12].copy_from_slice(&f.flags.to_le_bytes());
        rec[12..16].copy_from_slice(&eid_off.to_le_bytes());
        rec[16..20].copy_from_slice(&eid_len.to_le_bytes());
        rec[20..24].copy_from_slice(&fn_off.to_le_bytes());
        rec[24..28].copy_from_slice(&fn_len.to_le_bytes());
        rec[28..32].copy_from_slice(&f.primary_ref.to_le_bytes());
        rec[32..36].copy_from_slice(&f.secondary_ref.to_le_bytes());
        rec[36..40].copy_from_slice(&f.num_f32.to_le_bytes());
        rec[40..44].copy_from_slice(&f.num_i32.to_le_bytes());
        rec[44..48].copy_from_slice(&raw_off.to_le_bytes());
        body.extend_from_slice(&rec);
    }

    body.extend_from_slice(&(raw_pool.len() as u32).to_le_bytes());
    body.extend_from_slice(&raw_pool);
    body.extend_from_slice(&(strings.len() as u32).to_le_bytes());
    body.extend_from_slice(&strings);

    let mut out = Vec::with_capacity(12 + body.len());
    out.extend_from_slice(FRM_MAGIC);
    out.extend_from_slice(&FRM_VERSION.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

pub fn bake_all_forms(plugin: &Plugin) -> Result<Vec<u8>, String> {
    let mut forms: Vec<TypedFormBake> = Vec::new();
    let mut seen: HashMap<u32, usize> = HashMap::new();

    for entry in plugin.records() {
        let kind = FormKind::from_fourcc(entry.header.kind);
        if kind.is_excluded_from_global() {
            continue;
        }
        let rec = plugin
            .record(entry)
            .map_err(|e| format!("failed reading {:08x}: {e}", entry.header.form_id.0))?;
        let baked = decode_global_form(kind, entry.header.form_id.0, entry.header.flags, &rec);
        if let Some(&idx) = seen.get(&baked.form_id) {
            forms[idx] = baked;
        } else {
            seen.insert(baked.form_id, forms.len());
            forms.push(baked);
        }
    }

    Ok(serialize_forms(&forms))
}

#[derive(Debug, Default, Clone, Copy)]
struct KindStats {
    count: usize,
    bytes: usize,
}

#[derive(Debug, Default, Clone, Copy)]
struct RefPlacementStats {
    by_xclc: usize,
    by_position: usize,
    unresolved: usize,
}

#[derive(Clone, Debug)]
struct CellContext {
    key: String,
    is_exterior_grid: Option<(i32, i32)>,
    world_key: Option<String>,
}

/// Splits ESM records into:
/// - `forms_global.frm` (non-placed forms, excluding `INFO` response bulk & `SCTX` source)
/// - `forms_dialogue_<DIAL_KEY>.frm` (per-topic `INFO` records)
/// - `forms_cell_<CELL_KEY>.frm` or `forms_cell_<WORLD_KEY>_<gx>_<gy>.frm` (placed `REFR`/`ACHR`/`ACRE`)
/// Note: WRLD/CELL parent tracking assumes stream order in `plugin.records()` (unverified for all GRUP forms).
pub fn bake_forms_split(plugin: &Plugin, out_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(out_dir).map_err(|e| format!("mkdir failed: {e}"))?;

    let mut global_forms: Vec<TypedFormBake> = Vec::new();
    let mut global_seen: HashMap<u32, usize> = HashMap::new();
    let mut per_kind_forms: BTreeMap<FormKind, Vec<TypedFormBake>> = BTreeMap::new();
    let mut dialogue_by_topic: BTreeMap<String, Vec<TypedFormBake>> = BTreeMap::new();
    let mut cell_buckets: BTreeMap<String, Vec<TypedFormBake>> = BTreeMap::new();

    let mut current_world_key: Option<String> = None;
    let mut current_cell: Option<CellContext> = None;
    let mut current_dial_key = "misc".to_string();
    let mut placement_stats = RefPlacementStats::default();

    for entry in plugin.records() {
        let kind = FormKind::from_fourcc(entry.header.kind);

        if &entry.header.kind.0 == b"WRLD" {
            let rec = plugin
                .record(entry)
                .map_err(|e| format!("failed reading WRLD {:08x}: {e}", entry.header.form_id.0))?;
            let wkey = rec
                .editor_id()
                .filter(|s| !s.trim().is_empty())
                .map(|s| sanitize_file_key(&s))
                .unwrap_or_else(|| format!("world_{:08x}", entry.header.form_id.0));
            current_world_key = Some(wkey);
            current_cell = None;
        } else if &entry.header.kind.0 == b"CELL" {
            let rec = plugin
                .record(entry)
                .map_err(|e| format!("failed reading CELL {:08x}: {e}", entry.header.form_id.0))?;
            let xclc_grid = rec.get(FourCC::new(b"XCLC")).and_then(|x| {
                if x.data.len() >= 8 {
                    Some((read_i32_le(&x.data, 0), read_i32_le(&x.data, 4)))
                } else {
                    None
                }
            });
            let cell_key = if let Some(edid) = rec.editor_id().filter(|s| !s.trim().is_empty()) {
                sanitize_file_key(&edid)
            } else if let Some((gx, gy)) = xclc_grid {
                format!("{}_{}", gx, gy)
            } else {
                format!("cell_{:08x}", entry.header.form_id.0)
            };
            current_cell = Some(CellContext {
                key: cell_key,
                is_exterior_grid: xclc_grid,
                world_key: current_world_key.clone(),
            });
            continue;
        } else if kind == FormKind::Dial {
            let rec = plugin
                .record(entry)
                .map_err(|e| format!("failed reading DIAL {:08x}: {e}", entry.header.form_id.0))?;
            current_dial_key = rec
                .editor_id()
                .filter(|s| !s.trim().is_empty())
                .map(|s| sanitize_file_key(&s))
                .unwrap_or_else(|| format!("dial_{:08x}", entry.header.form_id.0));
        }

        if kind == FormKind::Info {
            let rec = plugin
                .record(entry)
                .map_err(|e| format!("failed reading INFO {:08x}: {e}", entry.header.form_id.0))?;
            let baked = decode_global_form(kind, entry.header.form_id.0, entry.header.flags, &rec);
            dialogue_by_topic
                .entry(current_dial_key.clone())
                .or_default()
                .push(baked);
            continue;
        }

        if kind.is_placed_ref() {
            let rec = plugin
                .record(entry)
                .map_err(|e| format!("failed reading ref {:08x}: {e}", entry.header.form_id.0))?;
            let baked = decode_placed_ref(kind, entry.header.form_id.0, entry.header.flags, &rec);

            let bucket_key = match &current_cell {
                Some(cell) if cell.is_exterior_grid.is_some() => {
                    placement_stats.by_xclc += 1;
                    if let Some(ref wkey) = cell.world_key {
                        let (gx, gy) = cell.is_exterior_grid.unwrap();
                        format!("{}_{}_{}", wkey, gx, gy)
                    } else {
                        cell.key.clone()
                    }
                }
                Some(cell) if cell.world_key.is_some() => {
                    if let Some((x, y)) = extract_ref_xy(&rec) {
                        placement_stats.by_position += 1;
                        let (gx, gy) = grid_from_xy(x, y);
                        let wkey = cell.world_key.as_ref().unwrap();
                        format!("{}_{}_{}", wkey, gx, gy)
                    } else {
                        placement_stats.unresolved += 1;
                        format!("unresolved_{}", cell.key)
                    }
                }
                Some(cell) => {
                    placement_stats.by_xclc += 1;
                    cell.key.clone()
                }
                None => {
                    if let Some((x, y)) = extract_ref_xy(&rec) {
                        placement_stats.by_position += 1;
                        let (gx, gy) = grid_from_xy(x, y);
                        format!("world_unknown_{}_{}", gx, gy)
                    } else {
                        placement_stats.unresolved += 1;
                        "unresolved_no_cell".to_string()
                    }
                }
            };

            cell_buckets.entry(bucket_key).or_default().push(baked);
            continue;
        }

        if kind.is_excluded_from_global() {
            continue;
        }

        let rec = plugin
            .record(entry)
            .map_err(|e| format!("failed reading {:08x}: {e}", entry.header.form_id.0))?;
        let baked = decode_global_form(kind, entry.header.form_id.0, entry.header.flags, &rec);
        if let Some(&idx) = global_seen.get(&baked.form_id) {
            global_forms[idx] = baked;
        } else {
            global_seen.insert(baked.form_id, global_forms.len());
            global_forms.push(baked);
        }
    }

    for f in &global_forms {
        per_kind_forms.entry(f.kind).or_default().push(f.clone());
    }

    let global_bytes = serialize_forms(&global_forms);
    let global_path = out_dir.join("forms_global.frm");
    fs::write(&global_path, &global_bytes)
        .map_err(|e| format!("write {} failed: {e}", global_path.display()))?;

    let mut kind_stats: BTreeMap<FormKind, KindStats> = BTreeMap::new();
    for (k, list) in &per_kind_forms {
        let kbytes = serialize_forms(list);
        kind_stats.insert(
            *k,
            KindStats {
                count: list.len(),
                bytes: kbytes.len(),
            },
        );
    }

    let mut dlg_total_bytes = 0usize;
    for (dkey, list) in &dialogue_by_topic {
        let dbytes = serialize_forms(list);
        let dpath = out_dir.join(format!("forms_dialogue_{}.frm", dkey));
        fs::write(&dpath, &dbytes)
            .map_err(|e| format!("write {} failed: {e}", dpath.display()))?;
        dlg_total_bytes += dbytes.len();
    }

    let mut cell_total_bytes = 0usize;
    let mut cell_file_count = 0usize;
    for (ckey, refs) in &cell_buckets {
        let cbytes = serialize_forms(refs);
        let cpath = out_dir.join(format!("forms_cell_{}.frm", ckey));
        fs::write(&cpath, &cbytes)
            .map_err(|e| format!("write {} failed: {e}", cpath.display()))?;
        cell_total_bytes += cbytes.len();
        cell_file_count += 1;
    }

    let avg_cell = if cell_file_count > 0 {
        cell_total_bytes / cell_file_count
    } else {
        0
    };
    let grand_total = global_bytes.len() + dlg_total_bytes + cell_total_bytes;

    println!("forms-split (30-C2) report:");
    println!(
        "  global (forms_global.frm): {} forms, {} bytes",
        global_forms.len(),
        global_bytes.len()
    );
    println!("  per-kind global breakdown:");
    for k in FormKind::ALL {
        if let Some(st) = kind_stats.get(&k) {
            println!("    {:?}: {} forms, {} bytes", k, st.count, st.bytes);
        }
    }
    println!(
        "  dialogue ({} files): total {} bytes",
        dialogue_by_topic.len(),
        dlg_total_bytes
    );
    println!(
        "  cells    ({} files): total {} bytes, avg {} bytes",
        cell_file_count, cell_total_bytes, avg_cell
    );
    println!(
        "  ref placement: by_xclc={}, by_position={}, unresolved={}",
        placement_stats.by_xclc, placement_stats.by_position, placement_stats.unresolved
    );
    println!("  grand total: {} bytes", grand_total);

    Ok(())
}

pub fn run_subcommand(cmd: &str, data_dir: &Path, out_dir: &Path) -> Result<bool, String> {
    match cmd {
        "forms-split" => {
            let esm_path = crate::esm_path(&data_dir);
            let plugin = Plugin::open(&esm_path)
                .map_err(|e| format!("open {} failed: {e}", esm_path.display()))?;
            bake_forms_split(&plugin, out_dir)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_and_key_helpers_work_on_hand_built_inputs() {
        assert_eq!(grid_from_xy(0.0, 0.0), (0, 0));
        assert_eq!(grid_from_xy(-1.0, -4096.0), (-1, -1));
        assert_eq!(grid_from_xy(8192.0, 4096.0), (2, 1));
        assert_eq!(sanitize_file_key("WastelandNV"), "WastelandNV");
        assert_eq!(sanitize_file_key("GS DocMitchell's House"), "GS_DocMitchell_s_House");
    }

    #[test]
    fn global_and_placed_ref_serialization_roundtrip() {
        let mut scpt_sub = Vec::new();
        scpt_sub.push(esm::record::Subrecord {
            kind: FourCC::new(b"SCTX"),
            data: b"begin GameMode end".to_vec(),
        });
        scpt_sub.push(esm::record::Subrecord {
            kind: FourCC::new(b"SCDA"),
            data: vec![0x10, 0x00, 0x04, 0x00],
        });
        let scpt = decode_global_form(
            FormKind::Scpt,
            0x0001_0001,
            0,
            &Record {
                header: esm::record::RecordHeader {
                    kind: FourCC::new(b"SCPT"),
                    data_size: 0,
                    flags: 0,
                    form_id: esm::types::FormId(0x0001_0001),
                    revision: 0,
                    version: 0,
                    unknown: 0,
                },
                subrecords: scpt_sub,
            },
        );
        assert_eq!(scpt.num_i32, 4);
        assert!(!scpt.raw_blob.windows(4).any(|w| w == b"SCTX"));
        assert!(scpt.raw_blob.windows(4).any(|w| w == b"SCDA"));

        let mut data_bytes = Vec::with_capacity(24);
        data_bytes.extend_from_slice(&5000.0f32.to_le_bytes());
        data_bytes.extend_from_slice(&(-2000.0f32).to_le_bytes());
        data_bytes.extend_from_slice(&0.0f32.to_le_bytes());
        data_bytes.extend_from_slice(&[0u8; 12]);
        let refr_rec = Record {
            header: esm::record::RecordHeader {
                kind: FourCC::new(b"REFR"),
                data_size: 0,
                flags: 0,
                form_id: esm::types::FormId(0x0002_0001),
                revision: 0,
                version: 0,
                unknown: 0,
            },
            subrecords: vec![esm::record::Subrecord {
                kind: sig::DATA,
                data: data_bytes,
            }],
        };
        assert_eq!(extract_ref_xy(&refr_rec), Some((5000.0, -2000.0)));
        assert_eq!(grid_from_xy(5000.0, -2000.0), (1, -1));

        let placed = decode_placed_ref(FormKind::Refr, 0x0002_0001, 0, &refr_rec);
        let bytes = serialize_forms(&[scpt, placed]);
        assert_eq!(&bytes[0..4], FRM_MAGIC);
        assert!(bytes.len() > 12);
    }
}

