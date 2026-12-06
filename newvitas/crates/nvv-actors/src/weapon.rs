//! The player's weapon (`--weapon <WEAP Editor ID>`): its model as a one-bone actor model
//! (`actors/models`, every vertex on palette slot 0), its numbers from NVForever's
//! `fnv_combat::data::WeaponStats`, and its sounds, into `weapon/weapon.txt`:
//!
//! - `name <text>`, `model <file>`, `damage <per shot>`, `clip <rounds>`,
//!   `delay <seconds between shots>`, `reload <seconds>`, `range <units>`, `ammo <abbrev>`
//! - `sound <fire|dry|equip|reload1..4> <file,...>` (files under `sound/`, one picked at random)

use crate::{sound_files, Out};
use fnv_esm::LoadOrder;
use fnv_esm::Schema;
use nvv_cooked::actors::{self as fmt, ActorBatch, ModelFile};
use nvv_mesh::Alpha;
use std::collections::HashMap;

fn cstr(d: &[u8]) -> String {
    d.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect()
}

/// Editor ID of a record.
fn edid_of(rec: &fnv_esm::Record) -> Option<String> {
    rec.subrecords().ok()?.iter().find(|s| &s.sig == b"EDID").map(|s| cstr(&s.data))
}

/// A weapon's model (`MODL`, relative to `meshes\`) as a one-bone actor model in
/// `actors/models`; its file name.
pub fn weapon_model(out: &mut Out, modl: &str) -> Result<String, String> {
    weapon_model_with(out, modl, false)
}

/// [`weapon_model`]; `additive`: every batch drawn adding its light (alpha 3, a muzzle
/// flash's: its NiAlphaProperty blends one onto the picture).
pub fn weapon_model_with(out: &mut Out, modl: &str, additive: bool) -> Result<String, String> {
    model_glowing(out, modl, if additive { Glow::All } else { Glow::None })
}

/// Which batches of a model are drawn adding their light.
#[derive(Clone, Copy, PartialEq)]
pub enum Glow {
    None,
    All,
    /// The blended ones (a plasma bolt's glow, a missile's flame): the game blends them
    /// onto the picture adding their light [hypothesis: their NiAlphaProperty's source and
    /// destination are both one].
    Blended,
}

/// [`weapon_model_with`] with a choice of glowing batches.
pub fn model_glowing(out: &mut Out, modl: &str, glow: Glow) -> Result<String, String> {
    model_with_bounds(out, modl, glow).map(|m| m.0)
}

/// [`model_glowing`], with the model's bounds (min, max, model units).
pub fn model_with_bounds(out: &mut Out, modl: &str, glow: Glow) -> Result<(String, [f32; 3], [f32; 3]), String> {
    let additive = glow == Glow::All;
    let path = format!("meshes\\{}", modl.to_ascii_lowercase().replace('/', "\\"));
    let bytes = out.vfs.read(&path).ok_or_else(|| format!("missing {path}"))?;
    let model = nvv_mesh::extract(&bytes, &out.schema).map_err(|e| e.to_string())?;
    eprintln!("weapon model {path}: {} parts, {} triangles, bounds {:?} .. {:?}", model.parts.len(), model.triangle_count(), model.min, model.max);

    // One bone: palette slot 0 is bone 0, which the game leaves at identity.
    let mut file = ModelFile { palette: vec![0], min: model.min, max: model.max, ..Default::default() };
    let mut tex_index: HashMap<String, u16> = HashMap::new();
    let mut batch_of: HashMap<(u16, u8, u8), usize> = HashMap::new();
    for p in &model.parts {
        let tex = match p.texture.as_deref().and_then(|t| out.texture(t)) {
            Some(name) => *tex_index.entry(name.clone()).or_insert_with(|| {
                file.textures.push(name);
                (file.textures.len() - 1) as u16
            }),
            None => u16::MAX,
        };
        let (alpha, aref) = match p.alpha.unwrap_or(Alpha::Opaque) {
            _ if additive => (3, 0),
            Alpha::Opaque => (0, 0),
            Alpha::Test(t) => (1, t),
            Alpha::Blend if glow == Glow::Blended => (3, 0),
            Alpha::Blend => (2, 0),
            Alpha::Add => (4, 0),
        };
        let key = (tex, alpha, aref);
        let n = p.positions.len();
        let i = match batch_of.get(&key) {
            Some(&i) if file.batches[i].vertices.len() / fmt::VERTEX_BYTES + n <= u16::MAX as usize => i,
            _ => {
                file.batches.push(ActorBatch { texture: tex, alpha, alpha_ref: aref, vertices: Vec::new(), indices: Vec::new() });
                batch_of.insert(key, file.batches.len() - 1);
                file.batches.len() - 1
            }
        };
        let b = &mut file.batches[i];
        let base = (b.vertices.len() / fmt::VERTEX_BYTES) as u16;
        for v in 0..n {
            let nrm = p.normals.get(v).copied().unwrap_or([0.0, 0.0, 1.0]);
            let uv = p.uvs.get(v).copied().unwrap_or([0.0, 0.0]);
            let c = p.colors.get(v).copied().unwrap_or([255; 4]);
            fmt::pack_vertex(&mut b.vertices, p.positions[v], nrm, uv, c, [0; 4], [1.0, 0.0, 0.0, 0.0]);
        }
        b.indices.extend(p.indices.iter().map(|&i| base + i as u16));
    }
    let tag = match glow {
        Glow::None => "",
        Glow::All => "|add",
        Glow::Blended => "|glow",
    };
    let model_name = format!("{}.nvm", crate::short_hash(&format!("weapon|{path}{tag}")));
    out.write("models", &model_name, &file.to_packed());

    Ok((model_name, model.min, model.max))
}

/// Cooks the weapon `edid`; returns the lines written.
pub fn cook(lo: &LoadOrder, schema: &Schema, out: &mut Out, edid: &str, listing: &[String]) -> Result<String, String> {
    let forms = fnv_combat::CombatForms::build(lo, schema);
    let id = forms.by_edid(edid).ok_or_else(|| format!("no form {edid}"))?;
    let text = cook_weapon(lo, &forms, out, id, listing)?;
    std::fs::create_dir_all(out.dir.join("weapon")).map_err(|e| e.to_string())?;
    std::fs::write(out.dir.join("weapon").join("weapon.txt"), &text).map_err(|e| e.to_string())?;
    Ok(text)
}

/// Indexes all `SOUN` Editor IDs in `lo` (lowercased -> FormID) once for weapon cooking.
pub fn build_soun_index(lo: &LoadOrder) -> HashMap<String, u32> {
    let mut map = HashMap::new();
    for (&g, defs) in &lo.index {
        let Some(d) = defs.last() else { continue };
        let r = lo.records[d.plugin as usize][d.ordinal as usize];
        if &r.header.sig != b"SOUN" {
            continue;
        }
        if let Some(e) = edid_of(r) {
            map.insert(e.to_ascii_lowercase(), g);
        }
    }
    map
}

/// Extracts `sound reload<n>` lines directly from `Sound:` text keys in the cooked reload clip.
pub fn cook_reload_sounds_from_clip(lo: &LoadOrder, out: &mut Out, reload_clip: &str, soun_edids: &HashMap<String, u32>, listing: &[String]) -> String {
    let mut keys = out.clip_sound_keys(reload_clip);
    if keys.is_empty() {
        return String::new();
    }
    keys.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut cache = HashMap::new();
    let mut text = String::new();
    let mut idx = 1usize;
    for (_, name) in keys {
        let low = name.to_ascii_lowercase();
        let Some(&g) = soun_edids.get(&low) else { continue };
        if let Some(files) = sound_files(lo, out, g, &mut cache, listing) {
            let files = files.splitn(3, ' ').nth(2).unwrap_or("");
            if !files.is_empty() {
                text += &format!("sound reload{idx} {files}\n");
                idx += 1;
                if idx > 4 {
                    break;
                }
            }
        }
    }
    text
}

/// Fallback reload sound lookup using `SOUN` Editor IDs when `.kf` `Sound:` keys were absent.
pub fn cook_reload_sounds_fallback(lo: &LoadOrder, out: &mut Out, edid: &str, soun_edids: &HashMap<String, u32>, listing: &[String]) -> String {
    let stem = edid.to_ascii_lowercase().replace("weapnv", "").replace("weap", "").replace("pistol", "");
    if stem.is_empty() {
        return String::new();
    }
    let mut reload: Vec<(String, u32)> = soun_edids
        .iter()
        .filter(|(l, _)| l.contains("reload") && l.contains(&stem))
        .map(|(l, &g)| (l.clone(), g))
        .collect();
    reload.sort();
    let mut cache = HashMap::new();
    let mut text = String::new();
    for (k, (_, g)) in reload.iter().take(4).enumerate() {
        if let Some(files) = sound_files(lo, out, *g, &mut cache, listing) {
            let files = files.splitn(3, ' ').nth(2).unwrap_or("");
            if !files.is_empty() {
                text += &format!("sound reload{} {files}\n", k + 1);
            }
        }
    }
    text
}

/// The `weapon.txt` lines of weapon `id` (its model cooked on the way).
pub fn cook_weapon(lo: &LoadOrder, forms: &fnv_combat::CombatForms, out: &mut Out, id: fnv_sim::FormId, listing: &[String]) -> Result<String, String> {
    let soun_edids = build_soun_index(lo);
    let mut t = cook_weapon_with(lo, forms, out, id, listing, &soun_edids)?;
    if let Some((_, rec)) = fnv_world::fields::winner(lo, id.0) {
        let edid = edid_of(rec).unwrap_or_else(|| format!("{:08X}", id.0));
        t += &cook_reload_sounds_fallback(lo, out, &edid, &soun_edids, listing);
    }
    Ok(t)
}

/// Same as [`cook_weapon`], without fallback reload scanning (callers add clip keys first).
pub fn cook_weapon_with(lo: &LoadOrder, forms: &fnv_combat::CombatForms, out: &mut Out, id: fnv_sim::FormId, listing: &[String], _soun_edids: &HashMap<String, u32>) -> Result<String, String> {
    let w = forms.weapons.get(&id).ok_or_else(|| format!("{:08X} is not a weapon", id.0))?;
    let (pi, rec) = fnv_world::fields::winner(lo, id.0).ok_or("no record")?;
    let edid = edid_of(rec).unwrap_or_else(|| format!("{:08X}", id.0));
    let edid = edid.as_str();
    let subs = rec.subrecords().map_err(|e| e.to_string())?;
    if std::env::var("NVV_DEBUG_WEAPON").is_ok() {
        eprintln!("WEAP {:08X} subrecords: {:?}", id.0, subs.iter().map(|s| String::from_utf8_lossy(&s.sig).to_string()).collect::<Vec<_>>());
        eprintln!("{w:#?}");
    }
    let modl = subs.iter().find(|s| &s.sig == b"MODL").map(|s| cstr(&s.data)).filter(|m| !m.trim().is_empty());
    // Fists, and the unarmed weapons worn on the hands (brass knuckles, gauntlets, gloves:
    // no MODL, the hands' look from their biped list BIPL, a ground model in MOD4) hold
    // nothing: they punch with the fists' clips and their own numbers (17 were left out
    // as "no MODL", 2026-12-03).
    let unarmed = w.anim_type.as_deref().is_some_and(|a| a.starts_with("Hand to Hand"));
    let model_name = match modl.as_deref() {
        Some(m) => Some(weapon_model(out, m)?),
        None if id.0 == 0x0000_01F4 || unarmed => None,
        None => return Err("no MODL".into()),
    };

    // Seconds between shots: an automatic weapon's fire rate, else the attack shots a second
    // (DNAM), else a stand-in [hypothesis: the game also scales by the attack animation].
    let delay = if w.automatic && w.fire_rate > 0.0 {
        1.0 / w.fire_rate
    } else if w.attack_shots_per_sec > 0.0 {
        1.0 / w.attack_shots_per_sec
    } else {
        0.35
    };
    let ammo = w.ammo.and_then(|a| forms.ammo.get(&a).or_else(|| forms.form_lists.get(&a)?.iter().find_map(|x| forms.ammo.get(x))));
    let abbrev = ammo.and_then(|a| a.abbrev.clone().or(a.short_name.clone())).unwrap_or_default();
    let name = w.name.clone().unwrap_or_else(|| edid.to_string());
    let mut text = format!(
        "name {}\n",
        name.trim()
    );
    if let Some(m) = &model_name {
        text += &format!("model {m}\n");
    }
    // Its look with its mods on (MWD1 to MWD7: the models of mod 1, 2, 1+2, 3, 1+3, 2+3 and
    // all three [documented: xEdit WEAP]; NVForever `Weapon::modded_model`): each cooked as
    // the plain one, with its own sights (a scope moves them).
    if model_name.is_some() {
        for k in 1..=7u8 {
            let sig = [b'M', b'W', b'D', b'0' + k];
            let Some(path) = subs.iter().find(|s| s.sig == sig).map(|s| cstr(&s.data)).filter(|m| !m.trim().is_empty()) else { continue };
            let Ok(m) = weapon_model(out, &path) else { continue };
            text += &format!("model_mod {k} {m}\n");
            let full = format!("meshes\\{}", path.to_ascii_lowercase().replace('/', "\\"));
            if let Some(t) = out.vfs.read(&full).and_then(|b| nvv_mesh::node_transform(&b, &out.schema, &["##SightingNode", "SightingNode"])) {
                text += &format!("sighting_mod {k} {:.3} {:.3} {:.3}\n", t.translation[0], t.translation[1], t.translation[2]);
            }
        }
    }
    text += &format!(
        "damage {}\nclip {}\ndelay {delay:.3}\nreload {:.2}\nrange {:.0}\nammo {}\n",
        w.base_damage,
        w.clip_size.max(1),
        if w.reload_time > 0.0 { w.reload_time } else { 2.0 },
        if w.max_range > 0.0 { w.max_range } else { 6000.0 },
        abbrev.trim()
    );
    // The ammunition it takes, by FormID (the AMMO, or each of its FLST's): the Vita counts
    // them in NVForever's inventory (phase 5).
    let ids: Vec<String> = match w.ammo {
        Some(a) if forms.ammo.contains_key(&a) => vec![format!("{:08X}", a.0)],
        Some(a) => forms.form_lists.get(&a).map(|l| l.iter().filter(|x| forms.ammo.contains_key(x)).map(|x| format!("{:08X}", x.0)).collect()).unwrap_or_default(),
        None => Vec::new(),
    };
    if !ids.is_empty() {
        text += &format!("ammo_ids {}
", ids.join(","));
    }
    // The zoom down the sights: the weapon's own Sight FOV (WEAP DNAM) [documented: xEdit].
    if w.sight_fov > 0.0 {
        text += &format!("sight_fov {:.1}
", w.sight_fov);
    }
    // True iron sights: where the eye goes down the sights, the model's `##SightingNode`
    // (`SightingNode` on 18 guns) in the model's space; the barrel looks along the model's
    // +X [observed by NVForever: engine/nvforever/src/iron_sights.rs].
    if let Some(modl_str) = modl.as_deref() {
        let path = format!("meshes\\{}", modl_str.to_ascii_lowercase().replace('/', "\\"));
        if let Some(t) = out.vfs.read(&path).and_then(|b| nvv_mesh::node_transform(&b, &out.schema, &["##SightingNode", "SightingNode"])) {
            text += &format!("sighting {:.3} {:.3} {:.3}\n", t.translation[0], t.translation[1], t.translation[2]);
        }
    }

    // Sounds: XNAM shoot 2D, WMS2/WMS1 silenced mod shoot, TNAM no ammo, NAM9 equip, NAM8 unequip.
    let u32_of = |d: &[u8]| d.get(0..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let mut cache = HashMap::new();
    let mut add = |kind: &str, soun: Option<u32>, out: &mut Out, text: &mut String| {
        let Some(s) = soun else { return };
        if let Some(files) = sound_files(lo, out, s, &mut cache, listing) {
            let files = files.splitn(3, ' ').nth(2).unwrap_or("").to_string();
            if !files.is_empty() {
                *text += &format!("sound {kind} {files}\n");
            }
        }
    };
    let sub = |sig: &[u8; 4]| subs.iter().find(|s| &s.sig == sig).and_then(|s| u32_of(&s.data)).and_then(|f| fnv_world::fields::global(lo, pi, f));
    add("fire", sub(b"XNAM"), out, &mut text);
    add("fire_silenced", sub(b"WMS2").or_else(|| sub(b"WMS1")), out, &mut text);
    add("dry", sub(b"TNAM"), out, &mut text);
    add("equip", sub(b"NAM9"), out, &mut text);
    add("unequip", sub(b"NAM8"), out, &mut text);
    Ok(text)
}

/// The texture of an effect model (an impact's particles): the first `.dds` path its file
/// names (particle systems are not shapes [`nvv_mesh::extract`] reads).
fn first_texture(bytes: &[u8]) -> Option<String> {
    textures_in(bytes).into_iter().next()
}

/// Every `.dds` path an effect model's file names, in order, each once.
fn textures_in(bytes: &[u8]) -> Vec<String> {
    let low: Vec<u8> = bytes.iter().map(|b| b.to_ascii_lowercase()).collect();
    let mut out: Vec<String> = Vec::new();
    for (at, _) in low.windows(4).enumerate().filter(|(_, w)| *w == b".dds") {
        let mut start = at;
        while start > 0 && (low[start - 1].is_ascii_alphanumeric() || b"\\/_-. ".contains(&low[start - 1])) {
            start -= 1;
        }
        let s = String::from_utf8_lossy(&bytes[start..at + 4]).trim().to_string();
        if let Some(t) = nvv_mesh::normalize_texture(&s) {
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

/// An explosion's fireball among its model's textures: the first named for fire, else the
/// first that is not smoke or dust, else the first.
fn fireball_texture(bytes: &[u8]) -> Option<String> {
    let all = textures_in(bytes);
    let fire = |t: &&String| ["fire", "flame", "explo", "blast", "burst", "flash"].iter().any(|k| t.contains(k));
    let dull = |t: &&String| ["smoke", "dust", "dirt", "debris", "decal", "scorch"].iter().any(|k| t.contains(k));
    all.iter().find(fire).or_else(|| all.iter().find(|t| !dull(t))).or(all.first()).cloned()
}

/// The weapon's muzzle flash and impacts, as lines of `weapon/<id>.txt`:
/// - `muzzle <model> <seconds> <rotation 9> <translation 3> <scale>`: its projectile's
///   flash model (PROJ NAM1, drawn adding its light) and how long it shows, placed by the
///   weapon model's `ProjectileNode` [as NVForever's shot_fx.rs: under that node];
/// - `impact <material> <texture> <seconds>`: the texture of the impact its data set
///   (IPDS) has for organic, stone, dirt, metal and wood (the IPCT's model's particles).
/// - `projectile <PROJ id> <model|-> <kind> [billboard]`: a shot that flies (not hitscan),
///   its model (PROJ MODL, its blended batches glowing; `billboard` when flat, turned to the
///   view) and its PROJ type (Missile, Lobber, Flame);
/// - `explosion <EXPL id> <texture|-> <radius>` and `sound explode <files>`: what it sets
///   off, the texture of the EXPL's model (its fireball's particles) and its sound (SNAM);
/// - `thrown`: a weapon thrown from the hand (grenades, dynamite, spears), its own
///   ammunition (`ammo_ids` itself), each throw from the next in the hand.
#[allow(clippy::too_many_arguments)]
pub fn weapon_fx(lo: &LoadOrder, combat: &fnv_combat::CombatForms, fx: &fnv_combat::fx::FxForms, out: &mut Out, id: fnv_sim::FormId, w: &fnv_combat::data::WeaponStats, modl: &str, listing: &[String]) -> String {
    let mut text = String::new();
    let chain = combat.chain_with(id, w, None);
    let thrown = w.anim_type.as_deref().is_some_and(|a| a.contains("Thrown") || a.contains("Grenade Throw"));
    if thrown {
        text += &format!("thrown\nammo_ids {:08X}\nclip 1\nreload 0.30\n", id.0);
    }
    if let Some((pid, p)) = chain.projectile.and_then(|p| Some((p, combat.projectiles.get(&p)?))) {
        if !p.has("Hitscan") && !matches!(p.kind.as_deref(), Some("Beam") | Some("Continuous Beam")) {
            let model = p.model.as_deref().filter(|m| !m.trim().is_empty()).and_then(|m| match model_glowing(out, m, Glow::Blended) {
                Ok(n) => Some(n),
                Err(e) => {
                    eprintln!("projectile model {m}: {e}");
                    None
                }
            });
            // A flat model (the plasma bolt's quad) is a sprite the game turns to face the
            // view [observed: plasmaprojectile02.nif is 4 triangles in its XY plane].
            let flat = p
                .model
                .as_deref()
                .and_then(|m| out.vfs.read(&format!("meshes\\{}", m.to_ascii_lowercase().replace('/', "\\"))))
                .and_then(|b| nvv_mesh::extract(&b, &out.schema).ok())
                .is_some_and(|m| {
                    let ext = [m.max[0] - m.min[0], m.max[1] - m.min[1], m.max[2] - m.min[2]];
                    // No thickness, and wide both ways (a spear is thin, not flat).
                    ext[2] < 0.02 * ext[0].max(ext[1]) && ext[0].min(ext[1]) > 0.3 * ext[0].max(ext[1])
                });
            text += &format!("projectile {:08X} {} {}{}\n", pid.0, model.as_deref().unwrap_or("-"), p.kind.as_deref().unwrap_or("Missile").replace(' ', "_"), if flat { " billboard" } else { "" });
        }
    }
    if let Some((eid, e)) = chain.explosion.and_then(|x| Some((x, combat.explosions.get(&x)?))) {
        let efx = fx.explosions.get(&eid);
        let tex = efx.and_then(|f| f.model.as_deref()).and_then(|m| {
            let path = format!("meshes\\{}", m.to_ascii_lowercase().replace('/', "\\"));
            let b = out.vfs.read(&path)?;
            eprintln!("explosion {:08X} {path}: textures {:?}", eid.0, textures_in(&b));
            fireball_texture(&b)
        });
        // The fireball textures are flipbooks two frames high, as many across as the
        // picture is wider [observed: grenadeflash01 and fxexplosionburst01 2 x 2 at 64 x 64,
        // fxflamesmallsub01 4 x 2 at 128 x 64].
        let grid = tex.as_ref().and_then(|t| out.vfs.read(t)).filter(|b| b.len() >= 20).map_or((1, 1), |b| {
            let h = u32::from_le_bytes([b[12], b[13], b[14], b[15]]).max(1);
            let w = u32::from_le_bytes([b[16], b[17], b[18], b[19]]).max(1);
            ((2 * w / h).clamp(1, 8), 2)
        });
        let tex = tex.and_then(|t| out.texture(&t));
        text += &format!("explosion {:08X} {} {:.0} {} {}\n", eid.0, tex.as_deref().unwrap_or("-"), e.radius, grid.0, grid.1);
        let mut cache = HashMap::new();
        if let Some(s) = efx.and_then(|f| f.sound_1.or(f.sound_2)) {
            if let Some(files) = sound_files(lo, out, s.0, &mut cache, listing) {
                let files = files.splitn(3, ' ').nth(2).unwrap_or("").to_string();
                if !files.is_empty() {
                    text += &format!("sound explode {files}\n");
                }
            }
        }
    }
    // A mine's tick while its fuse burns and the sound of disarming it (PROJ DATA
    // sound_countdown, sound_disable: NVForever fx.rs).
    if let Some(pfx) = chain.projectile.and_then(|p| fx.projectiles.get(&p)) {
        let mut cache = HashMap::new();
        for (kind, s) in [("countdown", pfx.sound_countdown), ("disable", pfx.sound_disable)] {
            let Some(s) = s else { continue };
            if let Some(files) = sound_files(lo, out, s.0, &mut cache, listing) {
                let files = files.splitn(3, ' ').nth(2).unwrap_or("").to_string();
                if !files.is_empty() {
                    text += &format!("sound {kind} {files}\n");
                }
            }
        }
    }
    if let Some(p) = chain.projectile.and_then(|p| combat.projectiles.get(&p)) {
        if let Some(m) = p.muzzle_flash_model.as_deref().filter(|m| !m.trim().is_empty()) {
            match weapon_model_with(out, m, true) {
                Ok(name) => {
                    let path = format!("meshes\\{}", modl.to_ascii_lowercase().replace('/', "\\"));
                    let t = out.vfs.read(&path).and_then(|b| nvv_mesh::node_transform(&b, &out.schema, &["ProjectileNode"]));
                    let (r, tr, sc) = t.map_or(([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], [0.0; 3], 1.0), |t| (t.rotation, t.translation, t.scale));
                    let dur = if p.muzzle_flash_duration > 0.0 { p.muzzle_flash_duration } else { 0.05 };
                    text += &format!(
                        "muzzle {name} {dur:.3} {} {} {sc}\n",
                        r.iter().map(|v| format!("{v:.5}")).collect::<Vec<_>>().join(" "),
                        tr.iter().map(|v| format!("{v:.3}")).collect::<Vec<_>>().join(" ")
                    );
                }
                Err(e) => eprintln!("muzzle flash {m}: {e}"),
            }
        }
    }
    if let Some(set) = w.impact_dataset {
        for mat in ["organic", "stone", "dirt", "metal", "wood"] {
            let Some(imp) = fx.impact(set, mat) else { continue };
            let Some(model) = imp.model.as_deref() else { continue };
            let path = format!("meshes\\{}", model.to_ascii_lowercase().replace('/', "\\"));
            let Some(tex) = out.vfs.read(&path).and_then(|b| first_texture(&b)) else { continue };
            if let Some(name) = out.texture(&tex) {
                text += &format!("impact {mat} {name} {:.2}\n", if imp.effect_duration > 0.0 { imp.effect_duration } else { 0.5 });
            }
        }
    }
    text
}
