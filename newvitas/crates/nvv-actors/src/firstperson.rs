//! The player's first-person arms (`--firstperson <WEAP Editor ID>`), as NVForever's
//! `fnv_actor::first_person` describes the game's view (docs/design/player-body.md §1.1):
//! the first-person skeleton `characters\_1stperson\skeleton.nif`; of the player's
//! appearance only the upper body's sleeves (`Arms…` shapes, and the `PipBoyOn…` sleeve with
//! a Pip-Boy worn), the hands (their `…1st.nif` variants) and the worn Pip-Boy; the weapon
//! held at the skeleton's `Weapon` node. The clips are the weapon type's
//! (`fnv_actor::player_clips`): holding it out (`1hpaim.kf`), firing (its WEAP attack
//! animation, `1hpattackright.kf` by default), reloading (its WEAP reload animation,
//! `1hpreloada.kf` …) and drawing it (`1hpequip.kf`).
//!
//! The player wears the Vault 21 jumpsuit and the Pip-Boy, as when leaving Doc Mitchell's
//! house [design: the start of the game; the inventory is not simulated yet].
//!
//! Writes `actors/firstperson.txt`:
//! `skeleton <file>`, `model <file>`, `weapon <file>`, `aim|attack|reload|equip <clip file>`.

use crate::{short_hash, Out, PartSpec};
use fnv_actor::first_person::{self, Show};
use fnv_actor::player_clips::{self, Stance};
use fnv_actor::weapon::AnimType;
use fnv_actor::{ActorForms, Resolver};
use fnv_esm::{LoadOrder, Schema};
use fnv_sim::FormId;

/// The player (NPC_ and its reference).
const PLAYER: (u32, u32) = (0x0000_0007, 0x0000_0014);
/// `VaultSuit21` and `PipBoy` (ARMO, FalloutNV.esm).
const WORN: [u32; 2] = [0x0010_4184, 0x0001_5038];

/// The shapes of an outfit's upper body shown in first person, a Pip-Boy worn.
fn arms_shape(name: &str) -> bool {
    first_person::is_first_person_shape(name) && !fnv_actor::mesh::hidden_for_pipboy(name, true)
}

/// The shapes of a whole part (hands, the Pip-Boy) shown, a Pip-Boy worn.
fn whole_shape(name: &str) -> bool {
    !fnv_actor::mesh::hidden_for_pipboy(name, true)
}

/// The player's left hand as first person shows it (the race's hand, its skin), for the
/// open Pip-Boy's arm (`--pipboy`), which has the Pip-Boy and the forearm but no hand.
pub fn left_hand_parts(actors: &ActorForms, resolver: &Resolver, out: &mut Out) -> Vec<PartSpec> {
    let worn: Vec<FormId> = WORN.iter().map(|&f| FormId(f)).collect();
    let Ok(a) = resolver.resolve_wearing(FormId(PLAYER.0), FormId(PLAYER.1), Some(&worn)) else { return Vec::new() };
    let skin = crate::skin_of(out, &a);
    let present: std::collections::HashSet<String> = a.parts.iter().filter_map(|p| first_person::first_person_variant(&p.model)).filter(|v| out.vfs.read(v).is_some()).collect();
    let (fp, _) = first_person::appearance(actors, &a, |p| present.contains(p));
    // The first-person left hand (`…lefthand1st.nif`; its role reads "armor" there).
    fp.parts
        .iter()
        .filter(|pt| pt.role == "body:left_hand" || pt.model.to_ascii_lowercase().contains("lefthand"))
        .map(|pt| PartSpec { model: pt.model.clone(), texture: pt.texture.clone(), tint: None, skin_mul: skin.hand_mul, filter: Some(whole_shape) })
        .collect()
}

/// The player's arms as first person shows them, but the right hand (the outfit's sleeves
/// and the skin under them, the left hand): the open Pip-Boy's arm, which held the Pip-Boy
/// and the hand alone, the forearm behind it missing (2026-11-29).
pub fn arm_parts(actors: &ActorForms, resolver: &Resolver, out: &mut Out) -> Vec<PartSpec> {
    let worn: Vec<FormId> = WORN.iter().map(|&f| FormId(f)).collect();
    let Ok(a) = resolver.resolve_wearing(FormId(PLAYER.0), FormId(PLAYER.1), Some(&worn)) else { return Vec::new() };
    let skin = crate::skin_of(out, &a);
    let present: std::collections::HashSet<String> = a.parts.iter().filter_map(|p| first_person::first_person_variant(&p.model)).filter(|v| out.vfs.read(v).is_some()).collect();
    let (fp, shows) = first_person::appearance(actors, &a, |p| present.contains(p));
    fp.parts
        .iter()
        .zip(&shows)
        .filter(|(pt, _)| {
            let m = pt.model.to_ascii_lowercase();
            pt.role != "body:right_hand" && !m.contains("righthand") && !m.contains("pipboy")
        })
        .map(|(pt, show)| PartSpec {
            model: pt.model.clone(),
            texture: pt.texture.clone(),
            tint: None,
            skin_mul: match pt.role.as_str() {
                "body:upper_body" => skin.body_mul,
                "body:left_hand" => skin.hand_mul,
                _ if pt.model.to_ascii_lowercase().contains("lefthand") => skin.hand_mul,
                _ => None,
            },
            filter: Some(if *show == Show::Arms { arms_shape } else { whole_shape }),
        })
        .collect()
}

/// The first-person arms (the jumpsuit's sleeves, the hands, the Pip-Boy) of the player looking
/// as `look` (a Reflectron face: its race, sex and skin), as a cooked model of the first-person
/// skeleton; `tag` tells the looks apart in the model's name.
pub fn arms_model(actors: &ActorForms, resolver: &Resolver, out: &mut Out, look: &fnv_actor::resolve::Look, tag: &str) -> Option<String> {
    let worn: Vec<FormId> = WORN.iter().map(|&f| FormId(f)).collect();
    let a = resolver.resolve_as(FormId(PLAYER.0), FormId(PLAYER.1), Some(&worn), Some(look)).ok()?;
    let skin = crate::skin_of(out, &a);
    let present: std::collections::HashSet<String> = a.parts.iter().filter_map(|p| first_person::first_person_variant(&p.model)).filter(|v| out.vfs.read(v).is_some()).collect();
    let (fp, shows) = first_person::appearance(actors, &a, |p| present.contains(p));
    let parts: Vec<PartSpec> = fp
        .parts
        .iter()
        .zip(&shows)
        .map(|(pt, show)| PartSpec {
            model: pt.model.clone(),
            texture: pt.texture.clone(),
            tint: None,
            skin_mul: match pt.role.as_str() {
                "body:upper_body" => skin.body_mul,
                "body:left_hand" | "body:right_hand" => skin.hand_mul,
                _ => None,
            },
            filter: Some(if *show == Show::Arms { arms_shape } else { whole_shape }),
        })
        .collect();
    if parts.is_empty() {
        return None;
    }
    let (_, sk) = out.skeleton(first_person::SKELETON)?;
    let key = format!("firstperson|{tag}|{}", parts.iter().map(|p| p.model.as_str()).collect::<Vec<_>>().join("|"));
    out.model(&key, &sk, &parts, false, Some(&skin))
}

/// A hand-to-hand weapon's own addons (WEAP BIPL) as the first-person arms wear them
/// (`first_person::wears_weapon_addons`: the brass and spiked knuckles, the Bladed
/// Gauntlet, the deathclaw and yao guai gauntlets…, which have no model of their own for
/// the view): a model of the first-person skeleton drawn over the arms as a layer
/// (`fp_worn` in the weapon's `weapon/<id>.txt`). Its skin shapes, the hand under the
/// knuckles, are left out: the arms' own hand, in the player's skin, is drawn there.
/// [design: the arms are one model per starting face (80), so the addon is drawn on top
/// rather than cooked into each.]
pub fn weapon_addon_layer(actors: &ActorForms, resolver: &Resolver, out: &mut Out, weapon: u32) -> Option<String> {
    let w = actors.weapons.get(&FormId(weapon))?;
    if !first_person::wears_weapon_addons(w) {
        return None;
    }
    let mut worn: Vec<FormId> = WORN.iter().map(|&f| FormId(f)).collect();
    worn.push(FormId(weapon));
    let a = resolver.resolve_wearing(FormId(PLAYER.0), FormId(PLAYER.1), Some(&worn)).ok()?;
    let skin = crate::skin_of(out, &a);
    let present: std::collections::HashSet<String> = a.parts.iter().filter_map(|p| first_person::first_person_variant(&p.model)).filter(|v| out.vfs.read(v).is_some()).collect();
    let (fp, _) = first_person::appearance(actors, &a, |p| present.contains(p));
    let parts: Vec<PartSpec> = fp
        .parts
        .iter()
        .filter(|pt| pt.role == "armor" && w.addons.contains(&pt.form))
        .map(|pt| PartSpec { model: pt.model.clone(), texture: pt.texture.clone(), tint: None, skin_mul: None, filter: None })
        .collect();
    if parts.is_empty() {
        return None;
    }
    let (_, sk) = out.skeleton(first_person::SKELETON)?;
    let skin_textures: Vec<String> = skin.hand_texture.iter().chain(skin.body_texture.iter()).cloned().collect();
    let kept = std::mem::replace(&mut out.skip_textures, skin_textures);
    let key = format!("firstperson-addon|{weapon:08X}|{}", parts.iter().map(|p| p.model.as_str()).collect::<Vec<_>>().join("|"));
    let m = out.model(&key, &sk, &parts, false, Some(&skin));
    out.skip_textures = kept;
    m
}

pub fn cook(lo: &LoadOrder, schema: &Schema, actors: &ActorForms, resolver: &Resolver, out: &mut Out, edid: &str) -> Result<String, String> {
    let combat = fnv_combat::CombatForms::build(lo, schema);
    let wid = combat.by_edid(edid).ok_or_else(|| format!("no form {edid}"))?;
    let w = combat.weapons.get(&wid).ok_or_else(|| format!("{edid} is not a weapon"))?;
    let prefix = w.anim_type.as_deref().and_then(AnimType::from_name).map_or("1hp", |a| a.prefix());

    let worn: Vec<FormId> = WORN.iter().map(|&f| FormId(f)).collect();
    let a = resolver.resolve_wearing(FormId(PLAYER.0), FormId(PLAYER.1), Some(&worn)).map_err(|e| format!("player: {e:?}"))?;
    let skin = crate::skin_of(out, &a);
    // Which `…1st.nif` variants exist (the archive reader needs `&mut`).
    let present: std::collections::HashSet<String> = a.parts.iter().filter_map(|p| first_person::first_person_variant(&p.model)).filter(|v| out.vfs.read(v).is_some()).collect();
    let (fp, shows) = first_person::appearance(actors, &a, |p| present.contains(p));
    let mut parts = Vec::new();
    for (pt, show) in fp.parts.iter().zip(&shows) {
        eprintln!("firstperson part {} {} ({show:?})", pt.role, pt.model);
        parts.push(PartSpec {
            model: pt.model.clone(),
            texture: pt.texture.clone(),
            tint: None,
            skin_mul: match pt.role.as_str() {
                "body:upper_body" => skin.body_mul,
                "body:left_hand" | "body:right_hand" => skin.hand_mul,
                _ => None,
            },
            filter: Some(if *show == Show::Arms { arms_shape } else { whole_shape }),
        });
    }
    let (skel_name, sk) = out.skeleton(first_person::SKELETON).ok_or("no first-person skeleton")?;
    let key = format!("firstperson|{}", parts.iter().map(|p| p.model.as_str()).collect::<Vec<_>>().join("|"));
    let model = out.model(&key, &sk, &parts, false, Some(&skin)).ok_or("no shapes for the arms")?;

    // The weapon at the `Weapon` node.
    let (_, rec) = fnv_world::fields::winner(lo, wid.0).ok_or("no weapon record")?;
    let modl = rec
        .subrecords()
        .map_err(|e| e.to_string())?
        .iter()
        .find(|s| &s.sig == b"MODL")
        .map(|s| s.data.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect::<String>())
        .ok_or("no MODL")?;
    let weapon = crate::weapon::weapon_model(out, &modl)?;

    let folder = first_person::SKELETON.rsplit_once('\\').map_or("", |(f, _)| f).to_string();
    let full = |names: Vec<String>| names.into_iter().map(|n| format!("{folder}\\{n}")).collect::<Vec<_>>();
    let attack = player_clips::attack_stem(w.attack_anim.as_deref());
    let reload = w.reload_anim.clone().unwrap_or_else(|| "ReloadA".into()).replace(' ', "");
    let clips = [
        ("aim", full(player_clips::aim_clips(Stance::Stand, prefix, player_clips::Aim::Level, false))),
        ("attack", full(player_clips::attack_clips(Stance::Stand, prefix, &attack, false))),
        ("reload", full(player_clips::reload_clips(Stance::Stand, prefix, &reload))),
        ("equip", full(player_clips::equip_clips(Stance::Stand, prefix, true))),
        ("unequip", full(player_clips::equip_clips(Stance::Stand, prefix, false))),
    ];
    let mut text = format!("skeleton {skel_name}\nmodel {model}\nweapon {weapon}\n");
    for (kind, cands) in clips {
        let got = out.clip(&folder, &format!("fp_{prefix}_{kind}_{}", short_hash(&cands.join("|"))), &cands, &sk);
        eprintln!("firstperson {kind}: {:?} from {:?}", got, cands.first());
        if let Some(c) = got {
            text += &format!("{kind} {c}\n");
            // The weapon's moment in or out of the hand (`weapon_key`).
            if let Some(t) = (kind == "equip" || kind == "unequip").then(|| out.weapon_key(&c, kind == "equip")).flatten() {
                text += &format!("{} {t:.3}\n", if kind == "equip" { "attach" } else { "detach" });
            }
        }
    }
    std::fs::create_dir_all(out.dir.join(nvv_cooked::actors::ACTOR_DIR)).map_err(|e| e.to_string())?;
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("firstperson.txt"), &text).map_err(|e| e.to_string())?;
    Ok(text)
}

/// The player's body for the third-person view (`--player <WEAP Editor ID>`): the
/// appearance as an NPC's (the same outfit), the weapon at its `Weapon` node, the clips of
/// standing (`mtidle.kf`), moving with the weapon out in four directions walking and
/// running (`locomotion\1hpforward.kf` …, `fnv_actor::player_clips::move_clips`), and the
/// weapon type's aim, attack and reload, laid over them (`1hpaim.kf` …).
///
/// Writes `actors/player.txt`: `skeleton`, `model`, `weapon`, `scale`, and a line per clip
/// (`idle`, `aim`, `attack`, `reload`, `forward`, `fastforward`, `backward`, `left`,
/// `right`).
pub fn cook_body(lo: &LoadOrder, schema: &Schema, resolver: &Resolver, out: &mut Out, edid: &str) -> Result<String, String> {
    let combat = fnv_combat::CombatForms::build(lo, schema);
    let wid = combat.by_edid(edid).ok_or_else(|| format!("no form {edid}"))?;
    let w = combat.weapons.get(&wid).ok_or_else(|| format!("{edid} is not a weapon"))?;
    let prefix = w.anim_type.as_deref().and_then(AnimType::from_name).map_or("1hp", |a| a.prefix());
    let worn: Vec<FormId> = WORN.iter().map(|&f| FormId(f)).collect();
    let a = resolver.resolve_wearing(FormId(PLAYER.0), FormId(PLAYER.1), Some(&worn)).map_err(|e| format!("player: {e:?}"))?;
    let skin = crate::skin_of(out, &a);
    let parts: Vec<PartSpec> = a
        .parts
        .iter()
        .map(|pt| PartSpec {
            model: pt.model.clone(),
            texture: pt.texture.clone(),
            tint: if pt.role == "hair" || pt.role == "head_part" { a.hair_color } else { None },
            skin_mul: match pt.role.as_str() {
                "head:head" => skin.head_mul,
                "body:upper_body" => skin.body_mul,
                "body:left_hand" | "body:right_hand" => skin.hand_mul,
                _ => None,
            },
            filter: Some(whole_shape),
        })
        .collect();
    for p in &a.parts {
        eprintln!("player part {} {}", p.role, p.model);
    }
    let (skel_name, sk) = out.skeleton(&a.skeleton).ok_or("no skeleton")?;
    let key = format!("player|{}", parts.iter().map(|p| p.model.as_str()).collect::<Vec<_>>().join("|"));
    let model = out.model(&key, &sk, &parts, a.hat, Some(&skin)).ok_or("no shapes for the body")?;
    let (_, rec) = fnv_world::fields::winner(lo, wid.0).ok_or("no weapon record")?;
    let modl = rec
        .subrecords()
        .map_err(|e| e.to_string())?
        .iter()
        .find(|s| &s.sig == b"MODL")
        .map(|s| s.data.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect::<String>())
        .ok_or("no MODL")?;
    let weapon = crate::weapon::weapon_model(out, &modl)?;
    let folder = a.skeleton.rsplit_once('\\').map_or("", |(f, _)| f).to_string();
    let full = |names: Vec<String>| names.into_iter().map(|n| format!("{folder}\\{n}")).collect::<Vec<_>>();
    use player_clips::Dir;
    let attack = player_clips::attack_stem(w.attack_anim.as_deref());
    let reload = w.reload_anim.clone().unwrap_or_else(|| "ReloadA".into()).replace(' ', "");
    let clips = [
        ("idle", full(player_clips::idle_clips(Stance::Stand))),
        ("aim", full(player_clips::aim_clips(Stance::Stand, prefix, player_clips::Aim::Level, false))),
        ("attack", full(player_clips::attack_clips(Stance::Stand, prefix, &attack, false))),
        ("reload", full(player_clips::reload_clips(Stance::Stand, prefix, &reload))),
        ("forward", full(player_clips::move_clips(Stance::Stand, false, false, Dir::Forward, Some(prefix)))),
        ("fastforward", full(player_clips::move_clips(Stance::Stand, false, true, Dir::Forward, Some(prefix)))),
        ("backward", full(player_clips::move_clips(Stance::Stand, false, false, Dir::Backward, Some(prefix)))),
        ("left", full(player_clips::move_clips(Stance::Stand, false, false, Dir::Left, Some(prefix)))),
        ("right", full(player_clips::move_clips(Stance::Stand, false, false, Dir::Right, Some(prefix)))),
    ];
    let mut text = format!("skeleton {skel_name}\nmodel {model}\nweapon {weapon}\nscale {:.3}\n", a.height);
    for (kind, cands) in clips {
        let got = out.clip(&folder, &format!("pl_{prefix}_{kind}_{}", short_hash(&cands.join("|"))), &cands, &sk);
        eprintln!("player {kind}: {:?} from {:?}", got, cands.first());
        if let Some(c) = got {
            text += &format!("{kind} {c}\n");
        }
    }
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("player.txt"), &text).map_err(|e| e.to_string())?;
    cook_locomotion(out)?;
    Ok(text)
}

/// The player's clips for weapon `w`, as lines of its `weapon/<id>.txt`: on the arms rig
/// `fp_aim|fp_attack|fp_reload|fp_reloadstart|fp_equip <clip>`, on the body `tp_aim|tp_attack|tp_reload|
/// tp_forward|tp_fastforward|tp_backward|tp_left|tp_right <clip>`, and `prefix <type>`.
pub fn weapon_clips(out: &mut Out, w: &fnv_combat::data::WeaponStats) -> String {
    weapon_clips_with_reload(out, w).0
}

/// Same as [`weapon_clips`], also returning the cooked `fp_reload` clip name when found.
pub fn weapon_clips_with_reload(out: &mut Out, w: &fnv_combat::data::WeaponStats) -> (String, Option<String>) {
    use player_clips::{Aim, Dir};
    const BODY: &str = "meshes\\characters\\_male\\skeleton.nif";
    let prefix = w.anim_type.as_deref().and_then(AnimType::from_name).map_or("1hp", |a| a.prefix());
    let attack = player_clips::attack_stem(w.attack_anim.as_deref());
    let reload = w.reload_anim.clone().unwrap_or_else(|| "ReloadA".into()).replace(' ', "");
    let mut text = format!("prefix {prefix}\n");
    let mut reload_clip = None;
    // Melee and unarmed weapons swing (`melee <reach multiplier>`, × fCombatDistance).
    let melee = matches!(prefix, "1hm" | "2hm" | "h2h");
    if melee {
        text += &format!("melee {:.3}\n", if w.reach > 0.0 { w.reach } else { 1.0 });
    }
    let rigs: [(&str, &str, Vec<(&str, Vec<String>)>); 2] = [
        (
            first_person::SKELETON,
            "fp",
            vec![
                ("aim", player_clips::aim_clips(Stance::Stand, prefix, Aim::Level, false)),
                ("attack", player_clips::attack_clips(Stance::Stand, prefix, &attack, false)),
                ("reload", player_clips::reload_clips(Stance::Stand, prefix, &reload)),
                ("reloadstart", player_clips::reload_open_clips(Stance::Stand, prefix, &reload)),
                ("equip", player_clips::equip_clips(Stance::Stand, prefix, true)),
                ("unequip", player_clips::equip_clips(Stance::Stand, prefix, false)),
                // Melee and fists: the left swing a right one chains into, and the
                // standing power attack (NVForever `fnv_combat::melee`).
                ("attackleft", if melee { player_clips::attack_clips(Stance::Stand, prefix, "attackleft", false) } else { Vec::new() }),
                ("attackpower", if melee { player_clips::attack_clips(Stance::Stand, prefix, "attackpower", false) } else { Vec::new() }),
                // Down the sights (held L): the iron-sights hold and attack.
                ("aimis", player_clips::aim_clips(Stance::Stand, prefix, Aim::Level, true)),
                ("attackis", player_clips::attack_clips(Stance::Stand, prefix, &attack, true)),
            ],
        ),
        (
            BODY,
            "tp",
            vec![
                ("aim", player_clips::aim_clips(Stance::Stand, prefix, Aim::Level, false)),
                ("attack", player_clips::attack_clips(Stance::Stand, prefix, &attack, false)),
                ("reload", player_clips::reload_clips(Stance::Stand, prefix, &reload)),
                ("forward", player_clips::move_clips(Stance::Stand, false, false, Dir::Forward, Some(prefix))),
                ("fastforward", player_clips::move_clips(Stance::Stand, false, true, Dir::Forward, Some(prefix))),
                ("backward", player_clips::move_clips(Stance::Stand, false, false, Dir::Backward, Some(prefix))),
                ("left", player_clips::move_clips(Stance::Stand, false, false, Dir::Left, Some(prefix))),
                ("right", player_clips::move_clips(Stance::Stand, false, false, Dir::Right, Some(prefix))),
                // Crouched (sneaking): its idle, moving, holding the weapon out.
                ("sneakidle", player_clips::idle_clips(Stance::Sneak)),
                ("sneakforward", player_clips::move_clips(Stance::Sneak, false, false, Dir::Forward, Some(prefix))),
                ("sneakbackward", player_clips::move_clips(Stance::Sneak, false, false, Dir::Backward, Some(prefix))),
                ("sneakleft", player_clips::move_clips(Stance::Sneak, false, false, Dir::Left, Some(prefix))),
                ("sneakright", player_clips::move_clips(Stance::Sneak, false, false, Dir::Right, Some(prefix))),
                ("sneakaim", player_clips::aim_clips(Stance::Sneak, prefix, Aim::Level, false)),
            ],
        ),
    ];
    for (skel, tag, sets) in rigs {
        let Some((_, sk)) = out.skeleton(skel) else { continue };
        let folder = skel.rsplit_once('\\').map_or("", |(f, _)| f).to_string();
        for (kind, cands) in sets {
            if cands.is_empty() {
                continue;
            }
            let cands: Vec<String> = cands.into_iter().map(|n| format!("{folder}\\{n}")).collect();
            if kind == "reloadstart" && !cands.iter().any(|p| out.vfs.read(p).is_some()) {
                continue;
            }
            let memo = format!("{tag}_{prefix}_{kind}_{}", short_hash(&cands.join("|")));
            if let Some(c) = out.clip(&folder, &memo, &cands, &sk) {
                text += &format!("{tag}_{kind} {c}\n");
                if tag == "fp" && kind == "reload" {
                    reload_clip = Some(c.clone());
                    if let Some(hit) = out.reload_hit_key(&c) {
                        text += &format!("fp_reload_hit {hit:.3}\n");
                    }
                }
                if tag == "fp" && kind == "attack" {
                    if let Some(spin) = out.spin_up_key(&c) {
                        text += &format!("fp_spin_up {spin:.3}\n");
                    }
                }
                // Attack hit and chain keys (`fp_attack_hit`, `fp_attack_chain <t> <next>`).
                if tag == "fp" && kind.starts_with("attack") {
                    let (hit, chain) = out.swing_keys(&c);
                    if let Some(t) = hit {
                        text += &format!("fp_{kind}_hit {t:.3}\n");
                    }
                    if let Some((t, next)) = chain {
                        text += &format!("fp_{kind}_chain {t:.3} {}\n", if next.is_empty() { "-" } else { &next });
                    }
                }
                // When the weapon reaches and leaves the hand (`fp_attach`, `fp_detach`).
                if tag == "fp" && (kind == "equip" || kind == "unequip") {
                    if let Some(t) = out.weapon_key(&c, kind == "equip") {
                        text += &format!("fp_{} {t:.3}\n", if kind == "equip" { "attach" } else { "detach" });
                    }
                }
            }
        }
    }
    text += &thirdperson_action_clips(out, w);
    (text, reload_clip)
}

const BODY_SKELETON: &str = r"meshes\characters\_male\skeleton.nif";
const BODY_FOLDER: &str = r"meshes\characters\_male";

pub fn cook_locomotion(out: &mut Out) -> Result<String, String> {
    use player_clips::Dir;
    let (_, skeleton) = out.skeleton(BODY_SKELETON).ok_or("no player skeleton")?;
    let mut text = String::new();
    let clips = [
        ("forward", player_clips::move_clips(Stance::Stand, false, false, Dir::Forward, None)),
        ("fastforward", player_clips::move_clips(Stance::Stand, false, true, Dir::Forward, None)),
        ("backward", player_clips::move_clips(Stance::Stand, false, false, Dir::Backward, None)),
        ("left", player_clips::move_clips(Stance::Stand, false, false, Dir::Left, None)),
        ("right", player_clips::move_clips(Stance::Stand, false, false, Dir::Right, None)),
        ("sneakidle", player_clips::idle_clips(Stance::Sneak)),
        ("sneakforward", player_clips::move_clips(Stance::Sneak, false, false, Dir::Forward, None)),
        ("sneakbackward", player_clips::move_clips(Stance::Sneak, false, false, Dir::Backward, None)),
        ("sneakleft", player_clips::move_clips(Stance::Sneak, false, false, Dir::Left, None)),
        ("sneakright", player_clips::move_clips(Stance::Sneak, false, false, Dir::Right, None)),
        ("fastbackward", player_clips::move_clips(Stance::Stand, false, true, Dir::Backward, None)),
        ("fastleft", player_clips::move_clips(Stance::Stand, false, true, Dir::Left, None)),
        ("fastright", player_clips::move_clips(Stance::Stand, false, true, Dir::Right, None)),
        ("jump", player_clips::jump_clips(Stance::Stand, None, None, false)),
        ("land", player_clips::jump_clips(Stance::Stand, None, None, true)),
        ("swimidle", player_clips::idle_clips(Stance::Swim)),
        ("swimforward", player_clips::move_clips(Stance::Swim, false, false, Dir::Forward, None)),
        ("swimbackward", player_clips::move_clips(Stance::Swim, false, false, Dir::Backward, None)),
        ("swimleft", player_clips::move_clips(Stance::Swim, false, false, Dir::Left, None)),
        ("swimright", player_clips::move_clips(Stance::Swim, false, false, Dir::Right, None)),
    ];
    for (kind, paths) in clips {
        let paths: Vec<_> = paths.into_iter().map(|p| format!(r"{BODY_FOLDER}\{p}")).collect();
        if let Some(clip) = out.clip(BODY_FOLDER, &format!("pl_motion_{kind}"), &paths, &skeleton) {
            text += &format!("{kind} {clip}\n");
        }
    }
    let path = out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("player_locomotion.txt");
    std::fs::write(path, &text).map_err(|e| e.to_string())?;
    Ok(text)
}

pub const THIRD_PERSON_ACTIONS: &[&str] = &[
    "tp_equip", "tp_unequip", "tp_aimup", "tp_aimdown", "tp_reloadstart", "tp_attackleft",
    "tp_attackpower", "tp_attack_hit",
];

pub fn thirdperson_action_clips(out: &mut Out, w: &fnv_combat::data::WeaponStats) -> String {
    use player_clips::Aim;
    let Some((_, skeleton)) = out.skeleton(BODY_SKELETON) else { return String::new() };
    let prefix = w.anim_type.as_deref().and_then(AnimType::from_name).map_or("1hp", |a| a.prefix());
    let reload = w.reload_anim.clone().unwrap_or_else(|| "ReloadA".into()).replace(' ', "");
    let attack = player_clips::attack_stem(w.attack_anim.as_deref());
    let melee = matches!(prefix, "1hm" | "2hm" | "h2h");
    let mut clips = vec![
        ("equip", player_clips::equip_clips(Stance::Stand, prefix, true)),
        ("unequip", player_clips::equip_clips(Stance::Stand, prefix, false)),
        ("aimup", player_clips::aim_clips(Stance::Stand, prefix, Aim::Up, false)),
        ("aimdown", player_clips::aim_clips(Stance::Stand, prefix, Aim::Down, false)),
        ("reloadstart", player_clips::reload_open_clips(Stance::Stand, prefix, &reload)),
        ("attack", player_clips::attack_clips(Stance::Stand, prefix, &attack, false)),
    ];
    if melee {
        clips.push(("attackleft", player_clips::attack_clips(Stance::Stand, prefix, "attackleft", false)));
        clips.push(("attackpower", player_clips::attack_clips(Stance::Stand, prefix, "attackpower", false)));
    }
    let mut text = String::new();
    for (kind, paths) in clips {
        let paths: Vec<_> = paths.into_iter().map(|p| format!(r"{BODY_FOLDER}\{p}")).collect();
        let key = format!("tp_{prefix}_{kind}_{}", short_hash(&paths.join("|")));
        if let Some(clip) = out.clip(BODY_FOLDER, &key, &paths, &skeleton) {
            if kind == "attack" {
                let hit = out.clip_keys.get(&clip).and_then(|(_, keys)| keys.iter().find_map(|(t, key)| {
                    key.lines().any(|s| ["release", "hit", "fire"].iter().any(|k| s.trim().eq_ignore_ascii_case(k))).then_some(*t)
                }));
                if let Some(hit) = hit {
                    text += &format!("tp_attack_hit {hit:.3}\n");
                }
            } else {
                text += &format!("tp_{kind} {clip}\n");
            }
        }
    }
    text
}
