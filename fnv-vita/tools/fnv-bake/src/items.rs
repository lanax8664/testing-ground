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

