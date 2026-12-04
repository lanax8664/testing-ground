use esm::plugin::Plugin;
use esm::types::{sig, FormId, FourCC};

use crate::cell::load_cell;

pub const ITM_MAGIC: &[u8; 4] = b"ITM1";
pub const ITM_VERSION: u32 = 1;
pub const ITEM_ENTRY_BYTES: usize = 48;

const SIG_CNTO: FourCC = FourCC::new(b"CNTO");

#[derive(Debug, Clone)]
pub struct ContainerItemBake {
    pub item_id: u32,
    pub count: i32,
}

#[derive(Debug, Clone)]
pub struct ItemRefBake {
    pub form_id: u32,
    pub base_fid: u32,
    pub kind_code: u8,
    pub name: String,
    pub modl: String,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: f32,
    pub value: i32,
    pub weight: f32,
    pub contents: Vec<ContainerItemBake>,
}

fn kind_to_code(kind: &str) -> Option<u8> {
    match kind {
        "MISC" => Some(1),
        "WEAP" => Some(2),
        "AMMO" => Some(3),
        "ALCH" => Some(4),
        "BOOK" => Some(5),
        "NOTE" => Some(6),
        "KEYM" => Some(7),
        "ARMO" => Some(8),
        "CONT" => Some(9),
        _ => None,
    }
}

fn parse_value_weight(kind_code: u8, data: &[u8]) -> (i32, f32) {
    // Unverified across all 9 record DATA layouts; guarded by slice lengths.
    if kind_code == 2 {
        // WEAP: WeaponStats has value (i32) at 0..4 and weight (f32) at 8..12
        let val = if data.len() >= 4 {
            i32::from_le_bytes([data[0], data[1], data[2], data[3]])
        } else {
            0
        };
        let wt = if data.len() >= 12 {
            f32::from_le_bytes([data[8], data[9], data[10], data[11]])
        } else {
            0.0
        };
        return (val, wt);
    }
    let val = if data.len() >= 4 {
        i32::from_le_bytes([data[0], data[1], data[2], data[3]])
    } else {
        0
    };
    let wt = if data.len() >= 8 {
        f32::from_le_bytes([data[4], data[5], data[6], data[7]])
    } else {
        0.0
    };
    (val, wt)
}

pub fn bake_cell_items(plugin: &Plugin, cell_eid: &str) -> Result<Vec<u8>, String> {
    let cell = load_cell(plugin, cell_eid)?;
    let mut strings: Vec<u8> = Vec::new();
    let mut push_str = |s: &str| -> (u32, u32) {
        let off = strings.len() as u32;
        let b = s.as_bytes();
        strings.extend_from_slice(b);
        (off, b.len() as u32)
    };

    let mut entries: Vec<ItemRefBake> = Vec::new();
    for r in &cell.refs {
        let Some(kcode) = kind_to_code(&r.base_kind) else {
            continue;
        };
        let mut name = r.base_eid.clone();
        let mut value = 0i32;
        let mut weight = 0.0f32;
        let mut contents = Vec::new();

        if let Some(base_entry) = plugin.get(r.base_fid) {
            if let Ok(base_rec) = plugin.record(base_entry) {
                if let Some(fn_str) = base_rec.full_name() {
                    if !fn_str.is_empty() {
                        name = fn_str;
                    }
                }
                if let Some(d_sub) = base_rec.get(sig::DATA) {
                    let (v, w) = parse_value_weight(kcode, &d_sub.data);
                    value = v;
                    weight = w;
                }
                for c_sub in base_rec.get_all(SIG_CNTO) {
                    if c_sub.data.len() >= 8 {
                        let item_id = u32::from_le_bytes([
                            c_sub.data[0],
                            c_sub.data[1],
                            c_sub.data[2],
                            c_sub.data[3],
                        ]);
                        let count = i32::from_le_bytes([
                            c_sub.data[4],
                            c_sub.data[5],
                            c_sub.data[6],
                            c_sub.data[7],
                        ]);
                        contents.push(ContainerItemBake { item_id, count });
                    }
                }
            }
        }

        entries.push(ItemRefBake {
            form_id: r.form_id.0,
            base_fid: r.base_fid.0,
            kind_code: kcode,
            name,
            modl: r.modl.clone(),
            pos: r.pos,
            rot: r.rot,
            scale: r.scale,
            value,
            weight,
            contents,
        });
    }

    let mut body: Vec<u8> = Vec::new();
    body.extend_from_slice(&(entries.len() as u32).to_le_bytes());

    let mut flat_contents: Vec<(u32, &ContainerItemBake)> = Vec::new();
    for e in &entries {
        let (name_off, name_len) = push_str(&e.name);
        let (modl_off, modl_len) = push_str(&e.modl);
        let c_start = flat_contents.len() as u32;
        for c in &e.contents {
            flat_contents.push((e.form_id, c));
        }

        let mut rec_bytes = [0u8; ITEM_ENTRY_BYTES];
        rec_bytes[0..4].copy_from_slice(&e.form_id.to_le_bytes());
        rec_bytes[4..8].copy_from_slice(&e.base_fid.to_le_bytes());
        rec_bytes[8] = e.kind_code;
        rec_bytes[9..12].copy_from_slice(&[0u8; 3]);
        rec_bytes[12..16].copy_from_slice(&e.pos[0].to_le_bytes());
        rec_bytes[16..20].copy_from_slice(&e.pos[1].to_le_bytes());
        rec_bytes[20..24].copy_from_slice(&e.pos[2].to_le_bytes());
        rec_bytes[24..28].copy_from_slice(&e.value.to_le_bytes());
        rec_bytes[28..32].copy_from_slice(&e.weight.to_le_bytes());
        rec_bytes[32..36].copy_from_slice(&name_off.to_le_bytes());
        rec_bytes[36..40].copy_from_slice(&name_len.to_le_bytes());
        rec_bytes[40..44].copy_from_slice(&c_start.to_le_bytes());
        rec_bytes[44..48].copy_from_slice(&(e.contents.len() as u32).to_le_bytes());
        body.extend_from_slice(&rec_bytes);
        let _ = (modl_off, modl_len);
    }

    body.extend_from_slice(&(flat_contents.len() as u32).to_le_bytes());
    for (owner_fid, c) in &flat_contents {
        body.extend_from_slice(&owner_fid.to_le_bytes());
        body.extend_from_slice(&c.item_id.to_le_bytes());
        body.extend_from_slice(&c.count.to_le_bytes());
    }

    body.extend_from_slice(&(strings.len() as u32).to_le_bytes());
    body.extend_from_slice(&strings);

    let mut out = Vec::with_capacity(12 + body.len());
    out.extend_from_slice(ITM_MAGIC);
    out.extend_from_slice(&ITM_VERSION.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    let _ = FormId(0);
    Ok(out)
}


// ---------------------------------------------------------------------------
// Master item metadata (`items.it1`); distinct from per-cell placed-item ITM1.
// ---------------------------------------------------------------------------
const MASTER_ITEM_TYPES: [(&[u8; 4], &str); 11] = [
    (b"ALCH", "ALCH"),
    (b"AMMO", "AMMO"),
    (b"ARMO", "ARMO"),
    (b"BOOK", "BOOK"),
    (b"CCRD", "CCRD"),
    (b"CHIP", "CHIP"),
    (b"IMOD", "IMOD"),
    (b"KEYM", "KEYM"),
    (b"MISC", "MISC"),
    (b"NOTE", "NOTE"),
    (b"WEAP", "WEAP"),
];
const MASTER_ITEM_ENTRY_BYTES: usize = 80;
const MASTER_ITEM_FLAG_QUEST: u8 = 1 << 0;
const MASTER_ITEM_FLAG_PLAYABLE: u8 = 1 << 1;
#[derive(Debug, Clone, Copy, Default)]
struct MasterWeaponBake {
    base_damage: i16,
    clip_size: u8,
    ammo_use: u8,
    ammo_form_id: u32,
    projectile_form_id: u32,
    min_range: f32,
    max_range: f32,
    fire_rate: f32,
    attack_shots_per_sec: f32,
    fire_sound_3d: u32,
    fire_sound_3d_loop: u32,
    fire_sound_2d: u32,
    no_ammo_sound: u32,
    skill: i32,
}
#[derive(Debug)]
struct MasterItemBake {
    form_id: u32,
    kind_code: u8,
    flags: u8,
    value: i32,
    weight: f32,
    name: String,
    icon: String,
    weapon: MasterWeaponBake,
}
pub(crate) fn master_item_kind_code(kind: &str) -> Option<u8> {
    match kind {
        "ALCH" => Some(1),
        "AMMO" => Some(2),
        "ARMO" => Some(3),
        "BOOK" => Some(4),
        "CCRD" => Some(5),
        "CHIP" => Some(6),
        "IMOD" => Some(7),
        "KEYM" => Some(8),
        "MISC" => Some(9),
        "NOTE" => Some(10),
        "WEAP" => Some(11),
        _ => None,
    }
}

fn optional_u32(data: Option<&[u8]>, offset: usize) -> Option<u32> {
    let data = data?;
    let b = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn optional_i32(data: Option<&[u8]>, offset: usize) -> Option<i32> {
    optional_u32(data, offset).map(|v| v as i32)
}

fn optional_f32(data: Option<&[u8]>, offset: usize) -> Option<f32> {
    optional_u32(data, offset).map(f32::from_bits).filter(|v| v.is_finite())
}
fn optional_i16(data: Option<&[u8]>, offset: usize) -> Option<i16> {
    let b = data?.get(offset..offset.checked_add(2)?)?;
    Some(i16::from_le_bytes([b[0], b[1]]))
}
fn optional_u8(data: Option<&[u8]>, offset: usize) -> Option<u8> {
    data?.get(offset).copied()
}
fn parse_master_weapon_fields(
    kind: &str,
    data: Option<&[u8]>,
    dnam: Option<&[u8]>,
    ammo: Option<&[u8]>,
    fire_sounds: [u32; 2],
    fire_2d: Option<&[u8]>,
    no_ammo: Option<&[u8]>,
) -> MasterWeaponBake {
    if kind != "WEAP" {
        return MasterWeaponBake::default();
    }
    MasterWeaponBake {
        base_damage: optional_i16(data, 12).unwrap_or(0),
        clip_size: optional_u8(data, 14).unwrap_or(0),
        ammo_use: optional_u8(dnam, 14).unwrap_or(0),
        ammo_form_id: optional_u32(ammo, 0).unwrap_or(0),
        projectile_form_id: optional_u32(dnam, 36).unwrap_or(0),
        min_range: optional_f32(dnam, 44).unwrap_or(0.0),
        max_range: optional_f32(dnam, 48).unwrap_or(0.0),
        fire_rate: optional_f32(dnam, 64).unwrap_or(0.0),
        attack_shots_per_sec: optional_f32(dnam, 88).unwrap_or(0.0),
        fire_sound_3d: fire_sounds[0],
        fire_sound_3d_loop: fire_sounds[1],
        fire_sound_2d: optional_u32(fire_2d, 0).unwrap_or(0),
        no_ammo_sound: optional_u32(no_ammo, 0).unwrap_or(0),
        skill: optional_i32(dnam, 104).unwrap_or(0),
    }
}
/// Decode only the display fields needed by the Vita. All offsets are relative
/// to the documented record-specific subrecord layouts, not one shared DATA layout.
pub(crate) fn parse_master_item_fields(
    kind: &str,
    data: Option<&[u8]>,
    dat2: Option<&[u8]>,
    enit: Option<&[u8]>,
    bmdt: Option<&[u8]>,
    dnam: Option<&[u8]>,
    record_flags: u32,
) -> (i32, f32, u8) {
    let (value, weight, non_playable) = match kind {
        // DATA: value i32, health i32, weight f32.
        "WEAP" => (
            optional_i32(data, 0).unwrap_or(0),
            optional_f32(data, 8).unwrap_or(0.0),
            dnam.and_then(|d| d.get(12)).is_some_and(|f| f & 0x80 != 0),
        ),
        // DATA has the same value/health/weight field order as WEAP.
        // BMDT: 4-byte biped flags followed by General Flags; 0x40 is Non-Playable.
        // FNV's ARMO record header also uses bit 0x04 for Not Playable.
        "ARMO" => (
            optional_i32(data, 0).unwrap_or(0),
            optional_f32(data, 8).unwrap_or(0.0),
            bmdt.and_then(|d| d.get(4)).is_some_and(|f| f & 0x40 != 0)
                || record_flags & 0x0000_0004 != 0,
        ),
        // DATA: speed f32, flags u8, 3 unused bytes, value i32. DAT2 weight is at byte 8.
        "AMMO" => (
            optional_i32(data, 8).unwrap_or(0),
            optional_f32(dat2, 8).unwrap_or(0.0),
            data.and_then(|d| d.get(4)).is_some_and(|f| f & 0x02 != 0),
        ),
        // DATA: value i32, weight f32.
        "MISC" | "KEYM" | "IMOD" => (
            optional_i32(data, 0).unwrap_or(0),
            optional_f32(data, 4).unwrap_or(0.0),
            false,
        ),
        // ALCH: DATA is weight only; ENIT begins with value and flags.
        "ALCH" => (
            optional_i32(enit, 0).unwrap_or(0),
            optional_f32(data, 0).unwrap_or(0.0),
            false,
        ),
        // BOOK DATA: flags u8, skill i8, value i32, weight f32.
        "BOOK" => (
            optional_i32(data, 2).unwrap_or(0),
            optional_f32(data, 6).unwrap_or(0.0),
            data.and_then(|d| d.first()).is_some_and(|f| f & 0x02 != 0),
        ),
        // NOTE DATA is a note media-type byte, not item economics.
        "NOTE" => (0, 0.0, false),
        // CCRD DATA is a uint32 value; cards have no documented weight field.
        "CCRD" => (optional_i32(data, 0).unwrap_or(0), 0.0, false),
        // fopdoc's CHIP schema has no DATA/value/weight subrecord.
        "CHIP" => (0, 0.0, false),
        _ => (0, 0.0, false),
    };
    let mut flags = if record_flags & 0x0000_0400 != 0 { MASTER_ITEM_FLAG_QUEST } else { 0 };
    if !non_playable {
        flags |= MASTER_ITEM_FLAG_PLAYABLE;
    }
    (value, weight, flags)
}

fn append_master_item_string(pool: &mut Vec<u8>, text: &str) -> Result<(u32, u32), String> {
    let offset = u32::try_from(pool.len()).map_err(|_| "items.it1 string pool exceeds u32".to_owned())?;
    let len = u32::try_from(text.len()).map_err(|_| "items.it1 string exceeds u32".to_owned())?;
    pool.extend_from_slice(text.as_bytes());
    Ok((offset, len))
}

/// Bake all FalloutNV.esm item base forms into the compact `IT1\0` table.
/// Returns the complete file bytes and counts in alphabetical type order.
pub fn bake_items_it1(plugin: &Plugin) -> Result<(Vec<u8>, [usize; 11]), String> {
    let mut rows = Vec::<MasterItemBake>::new();
    let mut counts = [0usize; 11];
    for (signature, kind) in MASTER_ITEM_TYPES {
        let kind_code = master_item_kind_code(kind).ok_or_else(|| format!("unsupported item kind {kind}"))?;
        for entry in plugin.records_of_type(FourCC::new(signature)) {
            let record = plugin.record(entry)
                .map_err(|e| format!("{kind} {:08X}: {e}", entry.header.form_id.0))?;
            let data = record.get(FourCC::new(b"DATA")).map(|s| s.data.as_slice());
            let dat2 = record.get(FourCC::new(b"DAT2")).map(|s| s.data.as_slice());
            let enit = record.get(FourCC::new(b"ENIT")).map(|s| s.data.as_slice());
            let bmdt = record.get(FourCC::new(b"BMDT")).map(|s| s.data.as_slice());
            let dnam = record.get(FourCC::new(b"DNAM")).map(|s| s.data.as_slice());
            let ammo = record.get(FourCC::new(b"NAM0")).map(|s| s.data.as_slice());
            let fire_2d = record.get(FourCC::new(b"XNAM")).map(|s| s.data.as_slice());
            let no_ammo = record.get(FourCC::new(b"TNAM")).map(|s| s.data.as_slice());
            let mut fire_sounds = [0u32; 2];
            let mut fire_sound_count = 0usize;
            for subrecord in &record.subrecords {
                if (subrecord.kind == FourCC::new(b"SNAM")
                    || subrecord.kind == FourCC::new(b"NAM7"))
                    && fire_sound_count < fire_sounds.len()
                {
                    fire_sounds[fire_sound_count] = optional_u32(Some(&subrecord.data), 0).unwrap_or(0);
                    fire_sound_count += 1;
                }
            }
            let (value, weight, flags) = parse_master_item_fields(
                kind, data, dat2, enit, bmdt, dnam, entry.header.flags,
            );
            let weapon = parse_master_weapon_fields(kind, data, dnam, ammo, fire_sounds, fire_2d, no_ammo);
            let form_id = entry.header.form_id.0;
            let name = record.full_name()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| record.editor_id().filter(|s| !s.trim().is_empty()))
                .unwrap_or_else(|| format!("{kind} {form_id:08X}"));
            let icon = record.get(FourCC::new(b"ICON"))
                .map(|s| s.zstring())
                .unwrap_or_default();
            rows.push(MasterItemBake { form_id, kind_code, flags, value, weight, name, icon, weapon });
            counts[(kind_code - 1) as usize] += 1;
        }
    }
    rows.sort_unstable_by_key(|row| row.form_id);
    for pair in rows.windows(2) {
        if pair[0].form_id == pair[1].form_id {
            return Err(format!("duplicate item FormID {:08X}", pair[0].form_id));
        }
    }

    let mut strings = Vec::<u8>::new();
    let mut entries = Vec::<u8>::with_capacity(rows.len() * MASTER_ITEM_ENTRY_BYTES);
    for row in &rows {
        let (name_offset, name_len) = append_master_item_string(&mut strings, &row.name)?;
        let (icon_offset, icon_len) = append_master_item_string(&mut strings, &row.icon)?;
        let mut entry = [0u8; MASTER_ITEM_ENTRY_BYTES];
        entry[0..4].copy_from_slice(&row.form_id.to_le_bytes());
        entry[4] = row.kind_code;
        entry[5] = row.flags;
        entry[8..12].copy_from_slice(&row.value.to_le_bytes());
        entry[12..16].copy_from_slice(&row.weight.to_le_bytes());
        entry[16..20].copy_from_slice(&name_offset.to_le_bytes());
        entry[20..24].copy_from_slice(&name_len.to_le_bytes());
        entry[24..28].copy_from_slice(&icon_offset.to_le_bytes());
        entry[28..32].copy_from_slice(&icon_len.to_le_bytes());
        entry[32..34].copy_from_slice(&row.weapon.base_damage.to_le_bytes());
        entry[34] = row.weapon.clip_size;
        entry[35] = row.weapon.ammo_use;
        entry[36..40].copy_from_slice(&row.weapon.ammo_form_id.to_le_bytes());
        entry[40..44].copy_from_slice(&row.weapon.projectile_form_id.to_le_bytes());
        entry[44..48].copy_from_slice(&row.weapon.min_range.to_le_bytes());
        entry[48..52].copy_from_slice(&row.weapon.max_range.to_le_bytes());
        entry[52..56].copy_from_slice(&row.weapon.fire_rate.to_le_bytes());
        entry[56..60].copy_from_slice(&row.weapon.attack_shots_per_sec.to_le_bytes());
        entry[60..64].copy_from_slice(&row.weapon.fire_sound_3d.to_le_bytes());
        entry[64..68].copy_from_slice(&row.weapon.fire_sound_3d_loop.to_le_bytes());
        entry[68..72].copy_from_slice(&row.weapon.fire_sound_2d.to_le_bytes());
        entry[72..76].copy_from_slice(&row.weapon.no_ammo_sound.to_le_bytes());
        entry[76..80].copy_from_slice(&row.weapon.skill.to_le_bytes());
        entries.extend_from_slice(&entry);
    }
    let count = u32::try_from(rows.len()).map_err(|_| "too many item records for items.it1".to_owned())?;
    let pool_len = u32::try_from(strings.len()).map_err(|_| "items.it1 string pool exceeds u32".to_owned())?;
    let mut out = Vec::with_capacity(16 + entries.len() + strings.len());
    out.extend_from_slice(b"IT1\0");
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&pool_len.to_le_bytes());
    out.extend_from_slice(&entries);
    out.extend_from_slice(&strings);
    Ok((out, counts))
}

#[cfg(test)]
mod items_it1_tests {
    use super::*;

    fn put_i32(data: &mut [u8], offset: usize, value: i32) {
        data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn put_f32(data: &mut [u8], offset: usize, value: f32) {
        data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    #[test]
    fn decodes_weap_fire_fields_from_documented_data_and_dnam_offsets() {
        let mut data = [0u8; 15];
        data[12..14].copy_from_slice(&18i16.to_le_bytes());
        data[14] = 12;
        let mut dnam = [0u8; 108];
        dnam[14] = 1;
        dnam[36..40].copy_from_slice(&0x0100_1234u32.to_le_bytes());
        put_f32(&mut dnam, 44, 10.0);
        put_f32(&mut dnam, 48, 120.0);
        put_f32(&mut dnam, 64, 1.25);
        put_f32(&mut dnam, 88, 2.5);
        dnam[104..108].copy_from_slice(&41i32.to_le_bytes());
        let ammo = 0x0100_2345u32.to_le_bytes();
        let fire_2d = 0x0100_3456u32.to_le_bytes();
        let no_ammo = 0x0100_4567u32.to_le_bytes();
        let weapon = parse_master_weapon_fields(
            "WEAP", Some(&data), Some(&dnam), Some(&ammo),
            [0x0100_5678, 0x0100_6789], Some(&fire_2d), Some(&no_ammo),
        );
        assert_eq!(weapon.base_damage, 18);
        assert_eq!(weapon.clip_size, 12);
        assert_eq!(weapon.ammo_use, 1);
        assert_eq!(weapon.ammo_form_id, 0x0100_2345);
        assert_eq!(weapon.projectile_form_id, 0x0100_1234);
        assert_eq!((weapon.min_range, weapon.max_range), (10.0, 120.0));
        assert_eq!((weapon.fire_rate, weapon.attack_shots_per_sec), (1.25, 2.5));
        assert_eq!(weapon.skill, 41);
        assert_eq!(weapon.fire_sound_3d, 0x0100_5678);
        assert_eq!(weapon.fire_sound_3d_loop, 0x0100_6789);
        assert_eq!(weapon.fire_sound_2d, 0x0100_3456);
        assert_eq!(weapon.no_ammo_sound, 0x0100_4567);
    }
    #[test]
    fn decodes_each_falloutnv_item_record_layout() {
        let mut weap = [0u8; 12];
        put_i32(&mut weap, 0, 100);
        put_f32(&mut weap, 8, 3.5);
        let mut dnam = [0u8; 13];
        dnam[12] = 0x80;
        let (v, w, flags) = parse_master_item_fields("WEAP", Some(&weap), None, None, None, Some(&dnam), 0x400);
        assert_eq!((v, w), (100, 3.5));
        assert_eq!(flags, MASTER_ITEM_FLAG_QUEST);

        let mut armo = [0u8; 12];
        put_i32(&mut armo, 0, 50);
        put_i32(&mut armo, 4, 150);
        put_f32(&mut armo, 8, 12.0);
        let mut bmdt = [0u8; 5];
        bmdt[4] = 0x40;
        let (v, w, flags) = parse_master_item_fields("ARMO", Some(&armo), None, None, Some(&bmdt), None, 0);
        assert_eq!((v, w), (50, 12.0));
        assert_eq!(flags & MASTER_ITEM_FLAG_PLAYABLE, 0);
        let empty_bmdt = [0u8; 5];
        let (_, _, header_flags) = parse_master_item_fields("ARMO", Some(&armo), None, None, Some(&empty_bmdt), None, 0x0000_0004);
        assert_eq!(header_flags & MASTER_ITEM_FLAG_PLAYABLE, 0);

        let mut ammo = [0u8; 13];
        put_f32(&mut ammo, 0, 1.0);
        put_i32(&mut ammo, 8, 25);
        let mut dat2 = [0u8; 12];
        put_f32(&mut dat2, 8, 0.02);
        let (v, w, _) = parse_master_item_fields("AMMO", Some(&ammo), Some(&dat2), None, None, None, 0);
        assert_eq!((v, w), (25, 0.02));

        let mut misc = [0u8; 8];
        put_i32(&mut misc, 0, 4);
        put_f32(&mut misc, 4, 0.5);
        assert_eq!(parse_master_item_fields("MISC", Some(&misc), None, None, None, None, 0).0, 4);
        assert_eq!(parse_master_item_fields("KEYM", Some(&misc), None, None, None, None, 0).1, 0.5);
        assert_eq!(parse_master_item_fields("IMOD", Some(&misc), None, None, None, None, 0).0, 4);

        let mut alch_weight = [0u8; 4];
        put_f32(&mut alch_weight, 0, 0.1);
        let mut enit = [0u8; 8];
        put_i32(&mut enit, 0, 10);
        enit[4] = 0x02; // Food Item; not a non-playable bit.
        let (v, w, flags) = parse_master_item_fields("ALCH", Some(&alch_weight), None, Some(&enit), None, None, 0);
        assert_eq!((v, w), (10, 0.1));
        assert_ne!(flags & MASTER_ITEM_FLAG_PLAYABLE, 0);

        let mut book = [0u8; 10];
        book[0] = 0x02; // Can't be taken.
        put_i32(&mut book, 2, 75);
        put_f32(&mut book, 6, 1.0);
        let (v, w, flags) = parse_master_item_fields("BOOK", Some(&book), None, None, None, None, 0);
        assert_eq!((v, w), (75, 1.0));
        assert_eq!(flags & MASTER_ITEM_FLAG_PLAYABLE, 0);

        let note = [1u8];
        assert_eq!(parse_master_item_fields("NOTE", Some(&note), None, None, None, None, 0).0, 0);
        assert_eq!(parse_master_item_fields("CHIP", None, None, None, None, None, 0).1, 0.0);
        let mut ccrd = [0u8; 4];
        put_i32(&mut ccrd, 0, 5);
        assert_eq!(parse_master_item_fields("CCRD", Some(&ccrd), None, None, None, None, 0).0, 5);
    }
}
