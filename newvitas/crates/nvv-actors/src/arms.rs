//! Hostile actors and their guns (`--arms`, after `nvv-hostility` wrote `actors/hostile.txt`):
//! for each hostile actor, the ranged weapon it would fight with: of the weapons it carries
//! (its carried items rolled as in `loot.rs`), the one with the most damage a second whose
//! ammunition it carries too (or that takes none) [hypothesis: the game's "best weapon"
//! choice]. Each weapon is cooked once: its model (one-bone, `weapon_model`), its numbers
//! (NVForever `fnv_combat`) and its 3D shot sound (WEAP `SNAM`, the first) into
//! `actors/arms.txt`:
//!
//! - `weapon <WEAP> <model> <damage> <seconds between shots> <spread °> <range> <min> <max> <file,...>`
//! - `hostile <REF> <WEAP|->` for every hostile actor (`-`: no gun; it fights up close)

use crate::loot::{add, inventory_base, Rng};
use crate::{sound_files, weapon::weapon_model, Out};
use fnv_actor::Resolver;
use fnv_esm::{LoadOrder, Schema};
use fnv_sim::{FormId, FormStore};
use std::collections::{BTreeMap, HashMap};

/// Ranged animation types [documented: xEdit WEAP DNAM animation types].
fn ranged(anim: Option<&str>) -> bool {
    anim.is_some_and(|a| a.starts_with("Pistol") || a.starts_with("Rifle") || a.starts_with("Handle") || a.starts_with("Launcher"))
}

/// A leveled actor list (LVLN, LVLC) rolled down to an actor: the entries (LVLO: level u16,
/// actor u32 at 4, count u16 at 8 [documented: xEdit]) of the highest level not above 1, one
/// picked at random; `id` itself when it is not a list.
fn leveled_actor(lo: &LoadOrder, id: u32, rng: &mut Rng) -> u32 {
    let mut cur = id;
    for _ in 0..6 {
        let Some((pi, rec)) = fnv_world::fields::winner(lo, cur) else { break };
        if &rec.header.sig != b"LVLN" && &rec.header.sig != b"LVLC" {
            break;
        }
        let Ok(subs) = rec.subrecords() else { break };
        let entries: Vec<(u16, u32)> = subs
            .iter()
            .filter(|s| &s.sig == b"LVLO" && s.data.len() >= 8)
            .filter_map(|s| {
                let level = u16::from_le_bytes([s.data[0], s.data[1]]);
                let f = u32::from_le_bytes([s.data[4], s.data[5], s.data[6], s.data[7]]);
                fnv_world::fields::global(lo, pi, f).map(|g| (level, g))
            })
            .collect();
        let low = entries.iter().map(|e| e.0).min().unwrap_or(1).max(1);
        let pool: Vec<u32> = entries.iter().filter(|e| e.0 <= low).map(|e| e.1).collect();
        if pool.is_empty() {
            break;
        }
        cur = pool[rng.below(pool.len() as u32) as usize];
    }
    cur
}

/// The actor whose carried items count: `id` (a leveled list rolled down), else along its
/// template (TPLT, a leveled list rolled down too) while its own list is empty.
pub(crate) fn inventory_actor(lo: &LoadOrder, forms: &FormStore, id: u32, rng: &mut Rng) -> u32 {
    let mut cur = leveled_actor(lo, id, rng);
    for _ in 0..5 {
        if forms.entries(FormId(cur)).is_some_and(|e| !e.is_empty()) {
            return cur;
        }
        let Some((pi, rec)) = fnv_world::fields::winner(lo, cur) else { break };
        let Some(t) = rec.subrecords().ok().and_then(|s| s.iter().find(|x| &x.sig == b"TPLT").and_then(|x| x.data.get(0..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])))) else { break };
        match fnv_world::fields::global(lo, pi, t) {
            Some(g) => cur = leveled_actor(lo, g, rng),
            None => break,
        }
    }
    let _ = inventory_base;
    cur
}

fn delay_of(w: &fnv_combat::data::WeaponStats) -> f32 {
    if w.automatic && w.fire_rate > 0.0 {
        1.0 / w.fire_rate
    } else if w.attack_shots_per_sec > 0.0 {
        1.0 / w.attack_shots_per_sec
    } else {
        0.5
    }
}

#[allow(clippy::too_many_arguments)]
pub fn cook(lo: &LoadOrder, schema: &Schema, forms: &FormStore, resolver: &Resolver, out: &mut Out, listing: &[String]) -> Result<String, String> {
    let hostile = std::fs::read_to_string(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("hostile.txt")).map_err(|e| format!("hostile.txt (run nvv-hostility first): {e}"))?;
    let combat = fnv_combat::CombatForms::build(lo, schema);
    let ammo_ok = |w: &fnv_combat::data::WeaponStats, items: &BTreeMap<u32, i32>| -> bool {
        match w.ammo {
            None => true,
            Some(a) => {
                let list: Vec<u32> = combat.form_lists.get(&a).map_or(vec![a.0], |l| l.iter().map(|x| x.0).collect());
                list.iter().any(|x| items.get(x).is_some_and(|n| *n > 0))
            }
        }
    };
    let mut weapons: HashMap<u32, Option<String>> = HashMap::new();
    let mut text_w = String::new();
    let mut text_h = String::new();
    let (mut n, mut armed) = (0, 0);
    let mut sound_cache = HashMap::new();
    for l in hostile.lines() {
        let Some(r) = l.split_whitespace().next().and_then(|r| u32::from_str_radix(r, 16).ok()) else { continue };
        n += 1;
        let Some(p) = fnv_world::placed::placement(lo, schema, r) else { continue };
        let Some(base) = p.base else { continue };
        let resolved = match fnv_world::fields::winner(lo, r).map(|(_, rec)| rec.header.sig) {
            Some(s) if &s == b"ACHR" => resolver.resolve(FormId(base), FormId(r)).ok().map(|a| a.npc.0),
            _ => resolver.resolve_creature(FormId(base), FormId(r)).ok().map(|a| a.creature.0),
        };
        let mut rng = Rng(r ^ 0x9e37_79b9);
        let resolved = resolved.map(|b| inventory_actor(lo, forms, b, &mut rng));
        let mut items: BTreeMap<u32, i32> = BTreeMap::new();
        if let Some(b) = resolved {
            for e in forms.entries(FormId(b)).unwrap_or(&[]) {
                add(forms, e.item, e.count, 0, &mut rng, &mut items);
            }
        }
        if std::env::var("NVV_DEBUG_ARMS").is_ok_and(|v| u32::from_str_radix(&v, 16).ok() == Some(r)) {
            let b = resolved.unwrap_or(0);
            let ib = inventory_base(lo, forms, b);
            eprintln!("{r:08X}: base {base:08X} ({:?}) resolved {b:08X} ({:?}) inventory from {ib:08X} ({:?}): {:?}", forms.get(FormId(base)).and_then(|f| f.edid.clone()), forms.get(FormId(b)).and_then(|f| f.edid.clone()), forms.get(FormId(ib)).and_then(|f| f.edid.clone()), forms.entries(FormId(ib)));
            for id in items.keys() {
                eprintln!("  item {id:08X} {:?} weapon {:?}", forms.get(FormId(*id)).and_then(|f| f.edid.clone()), combat.weapons.get(&FormId(*id)).map(|w| (w.anim_type.clone(), w.ammo)));
            }
        }
        // The ranged weapon with the most damage a second.
        let best = items
            .keys()
            .filter_map(|&id| combat.weapons.get(&FormId(id)).map(|w| (id, w)))
            .filter(|(_, w)| ranged(w.anim_type.as_deref()) && ammo_ok(w, &items))
            .max_by(|a, b| (a.1.base_damage as f32 / delay_of(a.1)).total_cmp(&(b.1.base_damage as f32 / delay_of(b.1))))
            .map(|(id, _)| id);
        let mut gun = None;
        if let Some(id) = best {
            let cooked = weapons.entry(id).or_insert_with(|| {
                let w = &combat.weapons[&FormId(id)];
                let (pi, rec) = fnv_world::fields::winner(lo, id)?;
                let subs = rec.subrecords().ok()?;
                let modl = subs.iter().find(|s| &s.sig == b"MODL").map(|s| s.data.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect::<String>())?;
                let model = weapon_model(out, &modl).ok()?;
                let soun = subs.iter().find(|s| &s.sig == b"SNAM").and_then(|s| s.data.get(0..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))).and_then(|f| fnv_world::fields::global(lo, pi, f));
                let sound = soun.and_then(|s| sound_files(lo, out, s, &mut sound_cache, listing)).unwrap_or_else(|| "200 4000 -".into());
                // The weapon type's clips on the human skeleton (fnv_actor::player_clips):
                // holding it out, firing, running with it.
                let clips = human_clips(out, w);
                Some(format!(
                    "weapon {id:08X} {model} {} {:.3} {:.2} {:.0} {sound}\n{clips}",
                    w.base_damage.max(1),
                    delay_of(w),
                    w.min_spread,
                    if w.max_range > 0.0 { w.max_range.max(1500.0) } else { 2500.0 }
                ))
            });
            if let Some(line) = cooked.take() {
                text_w += &line;
                *cooked = Some(String::new());
            }
            if cooked.is_some() {
                gun = Some(id);
                armed += 1;
            }
        }
        text_h += &format!("hostile {r:08X} {}\n", gun.map_or("-".to_string(), |g| format!("{g:08X}")));
    }
    let text = text_w + &text_h;
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("arms.txt"), &text).map_err(|e| e.to_string())?;
    Ok(format!("arms: {n} hostile actors, {armed} with a gun, {} weapons cooked", weapons.values().filter(|w| w.is_some()).count()))
}

/// `clips <aim> <attack> <run> <prefix>` (cooked clip files, `-` where one is missing) for
/// weapon `w` on the human skeleton, after its `weapon` line; empty without the skeleton.
fn human_clips(out: &mut Out, w: &fnv_combat::data::WeaponStats) -> String {
    use fnv_actor::player_clips::{self, Aim, Dir, Stance};
    const SKEL: &str = "meshes\\characters\\_male\\skeleton.nif";
    let Some((_, sk)) = out.skeleton(SKEL) else { return String::new() };
    let prefix = w.anim_type.as_deref().and_then(fnv_actor::weapon::AnimType::from_name).map_or("1hp", |a| a.prefix());
    let folder = "meshes\\characters\\_male";
    let full = |v: Vec<String>| v.into_iter().map(|n| format!("{folder}\\{n}")).collect::<Vec<_>>();
    let attack = player_clips::attack_stem(w.attack_anim.as_deref());
    let sets = [
        ("aim", full(player_clips::aim_clips(Stance::Stand, prefix, Aim::Level, false))),
        ("attack", full(player_clips::attack_clips(Stance::Stand, prefix, &attack, false))),
        ("run", full(player_clips::move_clips(Stance::Stand, false, true, Dir::Forward, Some(prefix)))),
    ];
    let mut names = Vec::new();
    for (kind, cands) in sets {
        let memo = format!("npc_{prefix}_{kind}_{}", crate::short_hash(&cands.join("|")));
        names.push(out.clip(folder, &memo, &cands, &sk).unwrap_or_else(|| "-".into()));
    }
    format!("clips {} {prefix}\n", names.join(" "))
}
