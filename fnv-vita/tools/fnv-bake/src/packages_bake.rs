//! PC baker for Fallout New Vegas AI package records (`fnv-bake packages`).
//!
//! PACK field sizes and enums follow fopdoc's FalloutNV/PACK page. The runtime
//! package conditions remain byte-for-byte CTDA rows using game::conditions' 28
//! byte reader. Non-selection subrecords are retained in PKG1's tagged payload.

use esm::{FourCC, Plugin, Subrecord};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const HEADER_SIZE: usize = 44;
const PACKAGE_SIZE: usize = 112;
const NPC_SIZE: usize = 12;
const CTDA_SIZE: usize = 28;
const MAX_PACKAGE_CONDITIONS: usize = 64;
const NPC_USE_TEMPLATE: u32 = 0x0000_0100;
const TEMPLATE_USE_AI_PACKAGES: u16 = 0x0020;

#[derive(Debug, Clone, Copy, Default)]
struct Schedule {
    month: i8,
    day_of_week: i8,
    date: u8,
    start_hour: i8,
    duration: i32,
}
#[derive(Debug, Clone, Copy, Default)]
struct Location {
    kind: u32,
    form_or_value: u32,
    radius: i32,
}
#[derive(Debug, Clone, Copy, Default)]
struct Target {
    kind: i32,
    form_or_value: u32,
    count_or_distance: i32,
    unknown: f32,
}
#[derive(Debug, Clone)]
struct Package {
    form_id: u32,
    editor_id: String,
    package_type: u8,
    general_flags: u32,
    fallout_flags: u16,
    type_flags: u16,
    schedule: Schedule,
    location1: Location,
    location2: Location,
    target1: Target,
    target2: Target,
    conditions: Vec<[u8; CTDA_SIZE]>,
    extra_subrecords: Vec<(FourCC, Vec<u8>)>,
}
#[derive(Debug, Clone)]
struct Npc {
    form_id: u32,
    editor_id: String,
    actor_flags: u32,
    template_flags: u16,
    template_id: Option<u32>,
    package_ids: Vec<u32>,
}
#[derive(Debug, Clone)]
struct ResolvedNpc {
    npc: Npc,
    package_ids: Vec<u32>,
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
fn put_u16(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
}
fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn put_i32(bytes: &mut [u8], at: usize, value: i32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn put_f32(bytes: &mut [u8], at: usize, value: f32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn zbytes(bytes: &[u8]) -> &[u8] {
    &bytes[..bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len())]
}
fn tag(bytes: [u8; 4]) -> FourCC { FourCC::new(&bytes) }
fn has_kind(sub: &Subrecord, expected: [u8; 4]) -> bool { sub.kind == tag(expected) }
fn find<'a>(subs: &'a [Subrecord], expected: [u8; 4]) -> Option<&'a Subrecord> {
    subs.iter().find(|sub| has_kind(sub, expected))
}
fn read_location(sub: Option<&Subrecord>, label: &str) -> Result<Location, String> {
    let Some(sub) = sub else { return Ok(Location::default()) };
    if sub.data.len() < 12 { return Err(format!("{label} is shorter than 12 bytes")); }
    Ok(Location {
        kind: u32_at(&sub.data, 0).ok_or_else(|| format!("{label} missing type"))?,
        form_or_value: u32_at(&sub.data, 4).ok_or_else(|| format!("{label} missing location"))?,
        radius: i32_at(&sub.data, 8).ok_or_else(|| format!("{label} missing radius"))?,
    })
}
fn read_target(sub: Option<&Subrecord>, label: &str) -> Result<Target, String> {
    let Some(sub) = sub else { return Ok(Target::default()) };
    if sub.data.len() < 16 { return Err(format!("{label} is shorter than 16 bytes")); }
    Ok(Target {
        kind: i32_at(&sub.data, 0).ok_or_else(|| format!("{label} missing type"))?,
        form_or_value: u32_at(&sub.data, 4).ok_or_else(|| format!("{label} missing target"))?,
        count_or_distance: i32_at(&sub.data, 8).ok_or_else(|| format!("{label} missing count/distance"))?,
        unknown: f32_at(&sub.data, 12).ok_or_else(|| format!("{label} missing trailing float"))?,
    })
}

/// Parse a hand-supplied PACK subrecord stream (also used by synthetic tests).
fn parse_pack_record(form_id: u32, subs: &[Subrecord]) -> Result<Package, String> {
    if form_id == 0 { return Err("PACK has a zero FormID".to_owned()); }
    let editor_id = find(subs, *b"EDID")
        .map(|sub| String::from_utf8_lossy(zbytes(&sub.data)).into_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("PACK {form_id:08X} has no EDID"))?;
    let pkdt = find(subs, *b"PKDT").ok_or_else(|| format!("PACK {editor_id} has no PKDT"))?;
    let (general_flags, package_type, fallout_flags, type_flags) = match pkdt.data.len() {
        // Legacy PKDT: general flags, package type, then three unused bytes.
        8 => (
            u32_at(&pkdt.data, 0).ok_or_else(|| format!("PACK {editor_id} truncated PKDT flags"))?,
            pkdt.data[4],
            0,
            0,
        ),
        // Current FalloutNV PKDT additionally carries Fallout behaviour and
        // type-specific flags; keep accepting longer records as before.
        12.. => (
            u32_at(&pkdt.data, 0).ok_or_else(|| format!("PACK {editor_id} truncated PKDT flags"))?,
            pkdt.data[4],
            u16_at(&pkdt.data, 6).ok_or_else(|| format!("PACK {editor_id} truncated PKDT behavior flags"))?,
            u16_at(&pkdt.data, 8).ok_or_else(|| format!("PACK {editor_id} truncated PKDT type flags"))?,
        ),
        size => return Err(format!("PACK {editor_id} PKDT has {size} bytes, expected 8 or at least 12")),
    };
    let psdt = find(subs, *b"PSDT").ok_or_else(|| format!("PACK {editor_id} has no PSDT"))?;
    if psdt.data.len() < 8 { return Err(format!("PACK {editor_id} PSDT is shorter than 8 bytes")); }
    let mut conditions = Vec::new();
    let mut extra_subrecords = Vec::new();
    for sub in subs {
        if has_kind(sub, *b"CTDA") {
            if !matches!(sub.data.len(), 20 | 24 | CTDA_SIZE) {
                return Err(format!("PACK {editor_id} CTDA has {} bytes, expected 20, 24 or {CTDA_SIZE}", sub.data.len()));
            }
            if conditions.len() >= MAX_PACKAGE_CONDITIONS {
                return Err(format!("PACK {editor_id} exceeds the runtime limit of {MAX_PACKAGE_CONDITIONS} CTDA rows"));
            }
            let mut row = [0u8; CTDA_SIZE];
            // PKG1 and the runtime use the full CTDA shape. Older rows end
            // before Run On (20 bytes) or before Reference (24 bytes).
            row[..sub.data.len()].copy_from_slice(&sub.data);
            conditions.push(row);
        } else if ![
            *b"EDID", *b"PKDT", *b"PSDT", *b"PLDT", *b"PLD2", *b"PTDT", *b"PTD2",
        ].iter().any(|kind| has_kind(sub, *kind)) {
            // Preserve all other package data in source order: idles, event
            // idles/topics/scripts, markers, and type-specific parameters.
            extra_subrecords.push((sub.kind, sub.data.clone()));
        }
    }

    Ok(Package {
        form_id,
        editor_id,
        general_flags,
        package_type,
        fallout_flags,
        type_flags,
        schedule: Schedule {
            month: psdt.data[0] as i8,
            day_of_week: psdt.data[1] as i8,
            date: psdt.data[2],
            start_hour: psdt.data[3] as i8,
            duration: i32_at(&psdt.data, 4).ok_or_else(|| format!("PACK {form_id:08X} truncated PSDT duration"))?,
        },
        location1: read_location(find(subs, *b"PLDT"), "PLDT")?,
        location2: read_location(find(subs, *b"PLD2"), "PLD2")?,
        target1: read_target(find(subs, *b"PTDT"), "PTDT")?,
        target2: read_target(find(subs, *b"PTD2"), "PTD2")?,
        conditions,
        extra_subrecords,
    })
}

/// Parse a hand-supplied NPC_ subrecord stream (also used by synthetic tests).
fn parse_npc_record(form_id: u32, subs: &[Subrecord]) -> Result<Npc, String> {
    if form_id == 0 { return Err("NPC_ has a zero FormID".to_owned()); }
    let editor_id = find(subs, *b"EDID")
        .map(|sub| String::from_utf8_lossy(zbytes(&sub.data)).into_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("NPC_ {form_id:08X} has no EDID"))?;
    let acbs = find(subs, *b"ACBS").ok_or_else(|| format!("NPC_ {editor_id} has no ACBS"))?;
    if acbs.data.len() < 24 {
        return Err(format!("NPC_ {editor_id} ACBS is shorter than 24 bytes"));
    }
    let actor_flags = u32_at(&acbs.data, 0).ok_or_else(|| format!("NPC_ {editor_id} truncated ACBS flags"))?;
    let template_flags = u16_at(&acbs.data, 22).ok_or_else(|| format!("NPC_ {editor_id} truncated ACBS template flags"))?;
    let template_id = find(subs, *b"TPLT").map(|sub| {
        u32_at(&sub.data, 0).ok_or_else(|| format!("NPC_ {editor_id} TPLT is shorter than 4 bytes"))
    }).transpose()?;
    let mut package_ids = Vec::new();
    for sub in subs.iter().filter(|sub| has_kind(sub, *b"PKID")) {
        let package_id = u32_at(&sub.data, 0)
            .ok_or_else(|| format!("NPC_ {editor_id} has a PKID shorter than 4 bytes"))?;
        if package_id != 0 { package_ids.push(package_id); }
    }
    Ok(Npc { form_id, editor_id, actor_flags, template_flags, template_id, package_ids })
}

fn resolve_npc_packages(npc_id: u32, npcs: &[Npc], visiting: &mut Vec<u32>) -> Result<Vec<u32>, String> {
    if visiting.contains(&npc_id) {
        return Err(format!("NPC template package cycle at {npc_id:08X}"));
    }
    let npc = npcs.iter().find(|npc| npc.form_id == npc_id)
        .ok_or_else(|| format!("missing NPC_ template {npc_id:08X}"))?;
    if npc.actor_flags & NPC_USE_TEMPLATE != 0 && npc.template_flags & TEMPLATE_USE_AI_PACKAGES != 0 {
        let Some(template_id) = npc.template_id else {
            return Err(format!("NPC_ {} uses template AI packages but has no TPLT", npc.editor_id));
        };
        // TPLT may legally point to LVLN; a levelled-list template has no NPC
        // PKID collection to inherit. NPC_ templates recurse through the chain.
        if npcs.iter().any(|entry| entry.form_id == template_id) {
            visiting.push(npc_id);
            let inherited = resolve_npc_packages(template_id, npcs, visiting)?;
            visiting.pop();
            return Ok(inherited);
        }
        return Ok(Vec::new());
    }
    Ok(npc.package_ids.clone())
}
fn keep_available_package_ids(npc: &Npc, package_ids: Vec<u32>, packages: &[Package]) -> Vec<u32> {
    let mut available = Vec::with_capacity(package_ids.len());
    for package_id in package_ids {
        if packages.binary_search_by_key(&package_id, |package| package.form_id).is_ok() {
            available.push(package_id);
        } else {
            // The engine ignores unresolved package FormIDs in an NPC list.
            eprintln!("warning: NPC_ {} references missing PACK {package_id:08X}; ignoring reference", npc.editor_id);
        }
    }
    available
}
fn type_name(package_type: u8) -> &'static str {
    match package_type {
        0 => "Find", 1 => "Follow", 2 => "Escort", 3 => "Eat", 4 => "Sleep",
        5 => "Wander", 6 => "Travel", 7 => "Accompany", 8 => "UseItemAt",
        9 => "Ambush", 10 => "FleeNotCombat", 11 => "Unknown11", 12 => "Sandbox",
        13 => "Patrol", 14 => "Guard", 15 => "Dialogue", 16 => "UseWeapon",
        _ => "Unknown",
    }
}
fn u32_len(value: usize, what: &str) -> Result<u32, String> {
    u32::try_from(value).map_err(|_| format!("{what} exceeds the PKG1 u32 limit"))
}
fn u16_len(value: usize, what: &str) -> Result<u16, String> {
    u16::try_from(value).map_err(|_| format!("{what} exceeds the PKG1 u16 limit"))
}

fn encode_pkg1(packages: &[Package], npcs: &[ResolvedNpc]) -> Result<Vec<u8>, String> {
    let package_count = u32_len(packages.len(), "package count")?;
    let npc_count = u32_len(npcs.len(), "NPC count")?;
    let mut npc_package_count = 0usize;
    let mut ctda_count = 0usize;
    for npc in npcs { npc_package_count = npc_package_count.checked_add(npc.package_ids.len()).ok_or("NPC package count overflow")?; }
    for package in packages { ctda_count = ctda_count.checked_add(package.conditions.len()).ok_or("CTDA count overflow")?; }
    let npc_package_count_u32 = u32_len(npc_package_count, "NPC package count")?;
    let ctda_count_u32 = u32_len(ctda_count, "CTDA count")?;
    let package_at = HEADER_SIZE;
    let npc_at = package_at.checked_add(packages.len().checked_mul(PACKAGE_SIZE).ok_or("package table overflow")?).ok_or("package table overflow")?;
    let refs_at = npc_at.checked_add(npcs.len().checked_mul(NPC_SIZE).ok_or("NPC table overflow")?).ok_or("NPC table overflow")?;
    let ctda_at = refs_at.checked_add(npc_package_count.checked_mul(4).ok_or("NPC package index overflow")?).ok_or("NPC package index overflow")?;
    let data_at = ctda_at.checked_add(ctda_count.checked_mul(CTDA_SIZE).ok_or("CTDA pool overflow")?).ok_or("CTDA pool overflow")?;
    let mut ctda_pool = Vec::with_capacity(ctda_count * CTDA_SIZE);
    let mut data_pool = Vec::new();
    let mut package_rows = vec![0u8; packages.len() * PACKAGE_SIZE];
    let mut npc_rows = vec![0u8; npcs.len() * NPC_SIZE];
    let mut npc_package_indices = Vec::<u32>::with_capacity(npc_package_count);
    let package_indices: BTreeMap<u32, u32> = packages.iter().enumerate()
        .map(|(index, package)| Ok((package.form_id, u32_len(index, "package index")?)))
        .collect::<Result<_, String>>()?;

    for (index, package) in packages.iter().enumerate() {
        let at = index * PACKAGE_SIZE;
        put_u32(&mut package_rows, at, package.form_id);
        package_rows[at + 4] = package.package_type;
        put_u16(&mut package_rows, at + 6, package.fallout_flags);
        put_u32(&mut package_rows, at + 8, package.general_flags);
        put_u16(&mut package_rows, at + 12, package.type_flags);
        put_u16(&mut package_rows, at + 14, u16_len(package.conditions.len(), "per-package CTDA count")?);
        put_u32(&mut package_rows, at + 16, u32_len(ctda_pool.len() / CTDA_SIZE, "CTDA start")?);
        package_rows[at + 20] = package.schedule.month as u8;
        package_rows[at + 21] = package.schedule.day_of_week as u8;
        package_rows[at + 22] = package.schedule.date;
        package_rows[at + 23] = package.schedule.start_hour as u8;
        put_i32(&mut package_rows, at + 24, package.schedule.duration);
        put_u32(&mut package_rows, at + 28, package.location1.kind);
        put_u32(&mut package_rows, at + 32, package.location1.form_or_value);
        put_i32(&mut package_rows, at + 36, package.location1.radius);
        put_u32(&mut package_rows, at + 40, package.location2.kind);
        put_u32(&mut package_rows, at + 44, package.location2.form_or_value);
        put_i32(&mut package_rows, at + 48, package.location2.radius);
        put_i32(&mut package_rows, at + 52, package.target1.kind);
        put_u32(&mut package_rows, at + 56, package.target1.form_or_value);
        put_i32(&mut package_rows, at + 60, package.target1.count_or_distance);
        put_f32(&mut package_rows, at + 64, package.target1.unknown);
        put_i32(&mut package_rows, at + 68, package.target2.kind);
        put_u32(&mut package_rows, at + 72, package.target2.form_or_value);
        put_i32(&mut package_rows, at + 76, package.target2.count_or_distance);
        put_f32(&mut package_rows, at + 80, package.target2.unknown);

        let name_off = u32_len(data_pool.len(), "package name offset")?;
        let name_len = u32_len(package.editor_id.len(), "package name length")?;
        data_pool.extend_from_slice(package.editor_id.as_bytes());
        put_u32(&mut package_rows, at + 84, name_off);
        put_u32(&mut package_rows, at + 88, name_len);
        let extra_off = u32_len(data_pool.len(), "package payload offset")?;
        for (kind, data) in &package.extra_subrecords {
            data_pool.extend_from_slice(&kind.0);
            data_pool.extend_from_slice(&u32_len(data.len(), "package subrecord length")?.to_le_bytes());
            data_pool.extend_from_slice(data);
        }
        let extra_len = data_pool.len().checked_sub(extra_off as usize).ok_or("package payload length overflow")?;
        put_u32(&mut package_rows, at + 92, extra_off);
        put_u32(&mut package_rows, at + 96, u32_len(extra_len, "package payload length")?);
        for row in &package.conditions { ctda_pool.extend_from_slice(row); }
    }

    for (index, resolved) in npcs.iter().enumerate() {
        let at = index * NPC_SIZE;
        put_u32(&mut npc_rows, at, resolved.npc.form_id);
        put_u32(&mut npc_rows, at + 4, u32_len(npc_package_indices.len(), "NPC package-list start")?);
        put_u16(&mut npc_rows, at + 8, u16_len(resolved.package_ids.len(), "per-NPC package count")?);
        for package_id in &resolved.package_ids {
            let package_index = package_indices.get(package_id)
                .copied().ok_or_else(|| format!("NPC_ {} references missing PACK {package_id:08X}", resolved.npc.editor_id))?;
            npc_package_indices.push(package_index);
        }
    }

    let total_len = data_at.checked_add(data_pool.len()).ok_or("PKG1 output length overflow")?;
    let mut bytes = vec![0u8; HEADER_SIZE];
    bytes[0..4].copy_from_slice(b"PKG1");
    put_u16(&mut bytes, 4, 1);
    put_u16(&mut bytes, 6, HEADER_SIZE as u16);
    put_u32(&mut bytes, 8, package_count);
    put_u32(&mut bytes, 12, npc_count);
    put_u32(&mut bytes, 16, npc_package_count_u32);
    put_u32(&mut bytes, 20, ctda_count_u32);
    put_u32(&mut bytes, 24, u32_len(package_at, "package table offset")?);
    put_u32(&mut bytes, 28, u32_len(npc_at, "NPC table offset")?);
    put_u32(&mut bytes, 32, u32_len(refs_at, "NPC package-list offset")?);
    put_u32(&mut bytes, 36, u32_len(ctda_at, "CTDA pool offset")?);
    put_u32(&mut bytes, 40, u32_len(data_at, "data pool offset")?);
    bytes.extend_from_slice(&package_rows);
    bytes.extend_from_slice(&npc_rows);
    for package_index in npc_package_indices { bytes.extend_from_slice(&package_index.to_le_bytes()); }
    bytes.extend_from_slice(&ctda_pool);
    bytes.extend_from_slice(&data_pool);
    if bytes.len() != total_len { return Err("internal PKG1 size mismatch".to_owned()); }
    Ok(bytes)
}

/// Bake FalloutNV.esm package data into `out_dir/packages.pk1`.
pub fn run(plugin: &Plugin, out_dir: &Path, npc_selector: &str) -> Result<(), String> {
    let mut packages = Vec::<Package>::new();
    let mut skipped_packs = 0usize;
    for (index, entry) in plugin.records_of_type(tag(*b"PACK")).enumerate() {
        let record = plugin.record(&entry).map_err(|error| format!("reading PACK record #{index}: {error}"))?;
        if record.header.flags & 0x20 != 0 { continue; }
        // c-184: malformed PACK records are still skipped with a warning;
        // recognized legacy PKDT and CTDA sizes are normalized by the parser.
        let package = match parse_pack_record(record.header.form_id.0, &record.subrecords) {
            Ok(p) => p,
            Err(error) => { skipped_packs += 1; if skipped_packs <= 10 { eprintln!("warning: PACK record #{index} skipped: {error}"); } continue; }
        };
        packages.push(package);
    }
    packages.sort_by_key(|package| package.form_id);
    if packages.windows(2).any(|pair| pair[0].form_id == pair[1].form_id) {
        return Err("duplicate PACK FormID".to_owned());
    }

    let mut npcs = Vec::<Npc>::new();
    for (index, entry) in plugin.records_of_type(tag(*b"NPC_")).enumerate() {
        let record = plugin.record(&entry).map_err(|error| format!("reading NPC_ record #{index}: {error}"))?;
        if record.header.flags & 0x20 != 0 { continue; }
        let npc = parse_npc_record(record.header.form_id.0, &record.subrecords)
            .map_err(|error| format!("NPC_ record #{index}: {error}"))?;
        npcs.push(npc);
    }
    npcs.sort_by_key(|npc| npc.form_id);
    if npcs.windows(2).any(|pair| pair[0].form_id == pair[1].form_id) {
        return Err("duplicate NPC_ FormID".to_owned());
    }
    let mut resolved_npcs = Vec::<ResolvedNpc>::with_capacity(npcs.len());
    for npc in &npcs {
        let package_ids = resolve_npc_packages(npc.form_id, &npcs, &mut Vec::new())?;
        let package_ids = keep_available_package_ids(npc, package_ids, &packages);
        resolved_npcs.push(ResolvedNpc { npc: npc.clone(), package_ids });
    }
    let bytes = encode_pkg1(&packages, &resolved_npcs)?;
    fs::create_dir_all(out_dir).map_err(|error| format!("creating {}: {error}", out_dir.display()))?;
    let path = out_dir.join("packages.pk1");
    fs::write(&path, &bytes).map_err(|error| format!("writing {}: {error}", path.display()))?;

    let mut type_counts = BTreeMap::<u8, usize>::new();
    for package in &packages { *type_counts.entry(package.package_type).or_insert(0) += 1; }
    println!("PACK: {} records; skipped PACK records: {}; NPC_: {}; PKG1: {} bytes", packages.len(), skipped_packs, npcs.len(), bytes.len());
    for package_type in 0..=16 {
        println!("  {:>2} {:<15} {}", package_type, type_name(package_type), type_counts.get(&package_type).copied().unwrap_or(0));
    }
    println!("Wrote {}", path.display());

    if !npc_selector.is_empty() {
        let matches: Vec<&ResolvedNpc> = resolved_npcs.iter()
            .filter(|entry| entry.npc.editor_id.eq_ignore_ascii_case(npc_selector)).collect();
        if matches.is_empty() { return Err(format!("NPC_ EditorID '{npc_selector}' not found in FalloutNV.esm")); }
        if matches.len() > 1 { return Err(format!("NPC_ EditorID '{npc_selector}' is ambiguous ({} records)", matches.len())); }
        let selected = matches[0];
        println!("NPC {} [{:08X}] packages={}{}", selected.npc.editor_id, selected.npc.form_id,
            selected.package_ids.len(),
            if selected.package_ids != selected.npc.package_ids { " (template package list)" } else { "" });
        for (priority, package_id) in selected.package_ids.iter().enumerate() {
            let package = packages.binary_search_by_key(package_id, |entry| entry.form_id)
                .ok().and_then(|index| packages.get(index)).ok_or_else(|| format!("missing package {package_id:08X}"))?;
            println!("  {priority:>2}: {:<24} [{:08X}] {:<15} day={} month={} date={} start={:02} duration={}h conditions={}",
                package.editor_id, package.form_id, type_name(package.package_type),
                package.schedule.day_of_week, package.schedule.month, package.schedule.date,
                package.schedule.start_hour, package.schedule.duration, package.conditions.len());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(kind: [u8; 4], data: Vec<u8>) -> Subrecord {
        Subrecord { kind: FourCC::new(&kind), data }
    }
    fn set_u16(bytes: &mut [u8], at: usize, value: u16) { bytes[at..at + 2].copy_from_slice(&value.to_le_bytes()); }
    fn set_u32(bytes: &mut [u8], at: usize, value: u32) { bytes[at..at + 4].copy_from_slice(&value.to_le_bytes()); }

    #[test]
    fn parses_pack_schedule_locations_targets_ctda_and_opaque_idle_data() {
        let mut pkdt = vec![0u8; 12];
        set_u32(&mut pkdt, 0, 0x0000_2004);
        pkdt[4] = 12; // Sandbox
        set_u16(&mut pkdt, 6, 0x0081);
        set_u16(&mut pkdt, 8, 0x0013);
        let mut psdt = vec![0u8; 8];
        psdt[0] = 0xff;
        psdt[1] = 7;
        psdt[2] = 0;
        psdt[3] = 19;
        psdt[4..8].copy_from_slice(&8i32.to_le_bytes());
        let mut pldt = vec![0u8; 12];
        set_u32(&mut pldt, 0, 1);
        set_u32(&mut pldt, 4, 0x0100_0001);
        pldt[8..12].copy_from_slice(&256i32.to_le_bytes());
        let mut ptdt = vec![0u8; 16];
        ptdt[0..4].copy_from_slice(&0i32.to_le_bytes());
        set_u32(&mut ptdt, 4, 0x0100_0002);
        ptdt[8..12].copy_from_slice(&3i32.to_le_bytes());
        ptdt[12..16].copy_from_slice(&1.5f32.to_le_bytes());
        let mut ctda = vec![0u8; CTDA_SIZE];
        ctda[8..10].copy_from_slice(&14u16.to_le_bytes());
        let record = parse_pack_record(0x0200_0001, &[
            sub(*b"EDID", b"pSandboxTest\0".to_vec()),
            sub(*b"PKDT", pkdt), sub(*b"PSDT", psdt), sub(*b"PLDT", pldt),
            sub(*b"PTDT", ptdt), sub(*b"CTDA", ctda), sub(*b"IDLF", vec![5]),
            sub(*b"INAM", 0x0300_0001u32.to_le_bytes().to_vec()),
            sub(*b"TNAM", 0x0400_0001u32.to_le_bytes().to_vec()),
        ]).unwrap();
        assert_eq!(record.editor_id, "pSandboxTest");
        assert_eq!(record.package_type, 12);
        assert_eq!(record.general_flags, 0x2004);
        assert_eq!(record.fallout_flags, 0x0081);
        assert_eq!(record.type_flags, 0x0013);
        assert_eq!(record.schedule.day_of_week, 7);
        assert_eq!(record.schedule.start_hour, 19);
        assert_eq!(record.schedule.duration, 8);
        assert_eq!(record.location1.form_or_value, 0x0100_0001);
        assert_eq!(record.target1.form_or_value, 0x0100_0002);
        assert_eq!(record.conditions.len(), 1);
        assert_eq!(record.extra_subrecords.len(), 3);
    }

    #[test]
    fn parses_npc_pkid_order_and_template_ai_package_flags() {
        let mut acbs = vec![0u8; 24];
        set_u32(&mut acbs, 0, NPC_USE_TEMPLATE);
        set_u16(&mut acbs, 22, TEMPLATE_USE_AI_PACKAGES);
        let npc = parse_npc_record(0x0100_0010, &[
            sub(*b"EDID", b"TestChild\0".to_vec()),
            sub(*b"ACBS", acbs),
            sub(*b"TPLT", 0x0100_0020u32.to_le_bytes().to_vec()),
            sub(*b"PKID", 0x0200_0002u32.to_le_bytes().to_vec()),
            sub(*b"PKID", 0x0200_0001u32.to_le_bytes().to_vec()),
        ]).unwrap();
        assert_eq!(npc.template_id, Some(0x0100_0020));
        assert_eq!(npc.template_flags, TEMPLATE_USE_AI_PACKAGES);
        assert_eq!(npc.package_ids, [0x0200_0002, 0x0200_0001]);
    }

    #[test]
    fn encoded_pkg1_is_accepted_by_the_runtime_reader() {
        let package = Package {
            form_id: 0x100,
            editor_id: "pTestPackage".to_owned(),
            package_type: 12,
            general_flags: 0x2000,
            fallout_flags: 0,
            type_flags: 0,
            schedule: Schedule { month: -1, day_of_week: -1, date: 0, start_hour: 0, duration: 24 },
            location1: Location::default(),
            location2: Location::default(),
            target1: Target::default(),
            target2: Target::default(),
            conditions: Vec::new(),
            extra_subrecords: vec![(tag(*b"IDLF"), vec![1])],
        };
        let npc = Npc {
            form_id: 0x200,
            editor_id: "TestNPC".to_owned(),
            actor_flags: 0,
            template_flags: 0,
            template_id: None,
            package_ids: vec![0x100],
        };
        let resolved = ResolvedNpc { npc, package_ids: vec![0x100] };
        let bytes = encode_pkg1(&[package], &[resolved]).unwrap();
        let view = game::packages::PackageTable::parse(&bytes).unwrap();
        assert_eq!(view.package_count(), 1);
        assert_eq!(view.npc_count(), 1);
    }

    #[test]
    fn resolves_template_package_inheritance_without_reordering() {
        let parent = Npc {
            form_id: 0x20, editor_id: "Parent".into(), actor_flags: 0,
            template_flags: 0, template_id: None, package_ids: vec![0x31, 0x30],
        };
        let child = Npc {
            form_id: 0x10, editor_id: "Child".into(), actor_flags: NPC_USE_TEMPLATE,
            template_flags: TEMPLATE_USE_AI_PACKAGES, template_id: Some(0x20), package_ids: vec![0x32],
        };
        assert_eq!(resolve_npc_packages(0x10, &[child, parent], &mut Vec::new()).unwrap(), [0x31, 0x30]);
    }
}
