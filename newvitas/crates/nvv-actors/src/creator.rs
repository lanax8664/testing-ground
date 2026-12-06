//! `--creator`: what the RobCo Reflectron (the race and face menu, 1036) offers on the
//! Vita, cooked in layers the player's third-person body is drawn from
//! (`actors/creator.txt`): the starting faces (NPC_ "Is CharGen Face Preset", ten per
//! playable race and sex: NVForever docs/spec-notes/character-creator.md §2.3), each as its
//! head (FaceGen shape and face texture, brows) with each of its race's eyes, and its body
//! and hands in its skin tone; the race's hair styles and the beards, cooked white (their
//! colour is laid on when drawn, as HCLR tints them: texture × 2 × colour); the hair
//! colours the authored faces use most; and each playable armour as a layer per sex (the
//! same layers the NPCs' clothes use, `outfits.rs`).
//!
//! Lines:
//! - `colour <r> <g> <b>`
//! - `race <id> <0|1> <default hair|-> <name>`
//! - `preset <race> <0|1> <k> <npc> <face> <body|-> <hands|-> <hair|-> <r,g,b|-> <eyes|->
//!   <head parts,..|-> <fggs,..> <fgga,..> <fgts,..> <name>`
//! - `eyes <npc> <eyes> <model> <name>`
//! - `hair <race> <0|1> <hair> <model> <hat model|-> <name>`
//! - `beard <part> <model> <name>`
//! - `armour <armour> <0|1> <layer|-> <flags>` (b body, h hands, t hat, n no hair, x no head)
//! - `arms <npc> <model>`: the first-person arms (sleeves and hands) of that starting face's skin

use crate::{PartSpec, Skin};
use fnv_actor::creator::{part_kind, Catalogue, PartKind};
use fnv_actor::resolve::Look;
use fnv_actor::{ActorForms, Resolver};
use fnv_sim::{FormId, FormStore};
use std::collections::HashSet;

const PLAYER: FormId = FormId(7);
const PLAYER_REF: FormId = FormId(0x14);

fn csv(v: &[f64]) -> String {
    if v.is_empty() {
        return "-".into();
    }
    v.iter().map(|x| format!("{x:.4}")).collect::<Vec<_>>().join(",")
}

fn spec(pt: &fnv_actor::resolve::Part, skin: &Skin, face: &Option<String>, tint: Option<[u8; 3]>) -> PartSpec {
    PartSpec {
        model: pt.model.clone(),
        texture: if pt.role == "head:head" && face.is_some() { face.clone() } else { pt.texture.clone() },
        tint,
        skin_mul: match pt.role.as_str() {
            "head:head" => skin.head_mul,
            "body:upper_body" => skin.body_mul,
            "body:left_hand" | "body:right_hand" => skin.hand_mul,
            _ => None,
        },
        filter: None,
    }
}

/// The face sliders the Reflectron offers on the Vita (labels of the game's controls file, NVForever
/// `fnv_actor::creator::sliders`): the symmetric shape controls that read best on a small screen.
const SLIDERS: [&str; 14] = [
    "Age - young / old",
    "Face - thin / wide",
    "Face - round / gaunt",
    "Forehead - small / large",
    "Brow Ridge - high / low",
    "Eyes - small / large",
    "Eyes - together / apart",
    "Cheekbones - thin / wide",
    "Nose - short / long",
    "Nose - flat / pointed",
    "Mouth - Lips deflated / inflated",
    "Mouth - happy / sad",
    "Chin - small / large",
    "Jaw - wide / thin",
];

/// The positions of a cooked model's vertices, batch after batch.
fn positions(out: &crate::Out, name: &str) -> Option<Vec<f32>> {
    let bytes = nvv_cooked::texpak::read_actor_file(&out.dir, "models", name)?;
    let m = nvv_cooked::actors::ModelFile::from_bytes(&bytes).ok()?;
    let mut v = Vec::new();
    for b in &m.batches {
        for c in b.vertices.chunks_exact(nvv_cooked::actors::VERTEX_BYTES) {
            for k in 0..3 {
                v.push(f32::from_le_bytes([c[4 * k], c[4 * k + 1], c[4 * k + 2], c[4 * k + 3]]));
            }
        }
    }
    Some(v)
}

/// The FaceGen shape modes, 50 symmetric then 30 asymmetric.
const MODES: usize = 80;

/// What each FaceGen shape mode does to a model: `parts` cooked with `total` (the shape
/// coefficients the model at `base` was cooked with, own and race) and one mode raised by
/// one, less `base` (FaceGen is linear), as 1/128 units: u16 modes, u32 vertices, then per
/// mode the vertices' x, y, z as i16, the model cooked as a hat version (`hat`) as `base`
/// was. None when a model does not cook or does not fit.
fn mode_deltas(out: &mut crate::Out, sk: &crate::Skeleton, key: &str, parts: &[PartSpec], hat: bool, skin: &Skin, total: &fnv_actor::records::FaceGen, base: &[f32]) -> Option<Vec<u8>> {
    let mut file: Vec<u8> = Vec::with_capacity(6 + MODES * base.len() * 2);
    file.extend((MODES as u16).to_le_bytes());
    file.extend(((base.len() / 3) as u32).to_le_bytes());
    for m in 0..MODES {
        let mut fg = fnv_actor::creator::full(total);
        if m < 50 {
            fg.fggs[m] += 1.0;
        } else {
            fg.fgga[m - 50] += 1.0;
        }
        let skin_m = Skin { shape: Some(fg), ..skin.clone() };
        let name = out.model(&format!("{key}|mode{m}"), sk, parts, hat, Some(&skin_m))?;
        let pos = positions(out, &name);
        let _ = std::fs::remove_file(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("models").join(&name));
        let pos = pos.filter(|v| v.len() == base.len())?;
        for (a, b) in pos.iter().zip(base) {
            file.extend((((a - b) * 128.0).round().clamp(-32767.0, 32767.0) as i16).to_le_bytes());
        }
    }
    Some(file)
}

fn write_modes(out: &crate::Out, name: &str, file: &[u8]) {
    let dir = out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("creator_face");
    std::fs::create_dir_all(&dir).expect("creator_face dir");
    std::fs::write(dir.join(name), file).expect("mode deltas");
}

fn space_tag(s: fnv_actor::creator::Space) -> &'static str {
    match s {
        fnv_actor::creator::Space::Shape => "S",
        fnv_actor::creator::Space::Asymmetry => "A",
        fnv_actor::creator::Space::Skin => "T",
    }
}

pub fn cook(actors: &ActorForms, forms: &FormStore, resolver: &Resolver, out: &mut crate::Out) -> String {
    let cat = Catalogue::build(actors, true);
    let ctl = out.vfs.read(fnv_actor::creator::CTL_PATH);
    let creator = fnv_actor::creator::Creator::build(actors, |_| ctl.clone());
    if std::env::var("NVV_SLIDERS").is_ok() {
        for s in &creator.sliders[0] {
            eprintln!("slider {:?} {} | {} | {} | {} | range {:.2}..{:.2} | dir {}", s.space(), s.label, s.group, s.low, s.high, s.range.0, s.range.1, s.parts[0].1.len());
        }
    }
    // The sliders offered, per sex (their ranges are the authored faces' for that sex).
    let chosen: [Vec<&fnv_actor::creator::Slider>; 2] = std::array::from_fn(|s| SLIDERS.iter().filter_map(|l| creator.sliders[s].iter().find(|x| x.label == *l)).collect());
    let mut text = String::new();
    for (s, list) in chosen.iter().enumerate() {
        for (j, sl) in list.iter().enumerate() {
            let dir: Vec<f64> = sl.parts[0].1.clone();
            text += &format!("slider {s} {j} {:.3} {:.3} {} {}\n", sl.range.0, sl.range.1, csv(&dir), sl.label.replace(' ', "_"));
        }
    }
    // Every control of the controls file, per sex (`fslider <sex> <j> <lo> <hi> <offset>
    // <space>:<dir>;... <group>|<aspect>|<low>|<high>`, spaces as `_`): the full menu's.
    for (sx, list) in creator.sliders.iter().enumerate() {
        for (j, sl) in list.iter().enumerate() {
            let parts: Vec<String> = sl.parts.iter().map(|(sp, d)| format!("{}:{}", space_tag(*sp), csv(d))).collect();
            let words = format!("{}|{}|{}|{}", sl.group, sl.aspect, sl.low, sl.high).replace(' ', "_");
            text += &format!("fslider {sx} {j} {:.4} {:.4} {:.4} {} {words}\n", sl.range.0, sl.range.1, sl.offset, parts.join(";"));
        }
    }
    let mut sliders_n = 0;
    let mut modes_n = 0;
    let mut egts: HashSet<String> = HashSet::new();
    // The hair colours: the authored faces' commonest, eight of them.
    for (c, _) in cat.hair_colours.iter().take(8) {
        text += &format!("colour {} {} {}\n", c[0], c[1], c[2]);
    }
    let Ok(base) = resolver.resolve(PLAYER, PLAYER_REF) else { return "creator: the player does not resolve".into() };
    let Some((_, sk)) = out.skeleton(&base.skeleton) else { return "creator: no skeleton".into() };
    let skel = base.skeleton.clone();
    let is_beard = |id: &FormId| actors.head_parts.get(id).is_some_and(|h| h.model.as_deref().map(part_kind) == Some(PartKind::FacialHair) || (h.model.is_none() && !h.extra.is_empty()));
    let (mut presets, mut eyes_n, mut hairs_n) = (0, 0, 0);
    let mut hairs_done: HashSet<(u32, bool)> = HashSet::new();
    // Every race's height (RACE DATA male/female height) and younger race (YNAM): the
    // player's size in the FO3 opening (SetPCYoung: the child race, 0.8) (@VA05).
    let mut all_races: Vec<_> = actors.races.values().collect();
    all_races.sort_by_key(|r| r.id.0);
    for r in all_races {
        text += &format!("raceheight {:08X} {:.3} {:.3} {}\n", r.id.0, r.height[0], r.height[1], r.younger.map_or("-".to_string(), |y| format!("{:08X}", y.0)));
    }
    for race in &cat.races {
        for female in [false, true] {
            let sex = female as usize;
            text += &format!("race {:08X} {} {} {}\n", race.id.0, sex, race.default_hair[sex].map_or("-".to_string(), |h| format!("{:08X}", h.0)), race.name.replace(' ', "_"));
            if let Some(fg) = &race.facegen[sex] {
                text += &format!("racefg {:08X} {sex} {} {} {}\n", race.id.0, csv(&fg.fggs), csv(&fg.fgga), csv(&fg.fgts));
            }
            for (k, p) in cat.presets(race.id, female).into_iter().enumerate() {
                let parts_no_beard: Vec<FormId> = p.head_parts.iter().copied().filter(|h| !is_beard(h)).collect();
                let look = Look { race: race.id, female, hair: None, hair_color: p.hair_color, eyes: p.eyes, head_parts: parts_no_beard, facegen: p.facegen.clone() };
                let Ok(a) = resolver.resolve_as(PLAYER, PLAYER_REF, Some(&[]), Some(&look)) else { continue };
                let mut skin = crate::skin_of(out, &a);
                skin.shape = a.shape_facegen(true);
                let face = a.parts.iter().find(|q| q.role == "head:head").and_then(|h| {
                    let fgts = a.skin_fgts(true)?;
                    crate::face_texture(out, &h.model, h.texture.as_deref()?, &fgts)
                });
                if face.is_some() {
                    skin.head_mul = None;
                }
                let pick = |f: &dyn Fn(&str) -> bool| -> Vec<PartSpec> { a.parts.iter().filter(|q| f(&q.role)).map(|q| spec(q, &skin, &face, a.hair_color)).collect() };
                let key = |what: &str| format!("creator|{:08X}|{what}|{skel}", p.npc.0);
                let face_parts = pick(&|r: &str| (r.starts_with("head:") && !r.contains("eye")) || r == "head_part");
                let Some(face_model) = out.model(&key("face"), &sk, &face_parts, false, Some(&skin)) else { continue };
                let body = out.model(&key("body"), &sk, &pick(&|r: &str| r == "body:upper_body"), false, Some(&skin));
                let hands = out.model(&key("hands"), &sk, &pick(&|r: &str| r == "body:left_hand" || r == "body:right_hand"), false, Some(&skin));
                // The full FaceGen basis of this face (`<npc>.fgm`) and of its eyes
                // (`<npc>e.fgm`: every eye colour is the same mesh), for the Vita's own morph;
                // the head's texture before FaceGen and its `.egt` (`facetex`), for its skin.
                let total = a.shape_facegen(true).unwrap_or_default();
                if std::env::var("NVV_NO_MODES").is_err() {
                    if let Some(base_pos) = positions(out, &face_model) {
                        if let Some(file) = mode_deltas(out, &sk, &key("face"), &face_parts, false, &skin, &total, &base_pos) {
                            write_modes(out, &format!("{:08X}.fgm", p.npc.0), &file);
                            modes_n += 1;
                        }
                    }
                    if let Some(e) = race.eyes[sex].first() {
                        let l2 = Look { eyes: Some(e.id), ..look.clone() };
                        if let Ok(a2) = resolver.resolve_as(PLAYER, PLAYER_REF, Some(&[]), Some(&l2)) {
                            let parts: Vec<PartSpec> = a2.parts.iter().filter(|q| q.role.contains("eye")).map(|q| spec(q, &skin, &None, None)).collect();
                            if let Some(m) = out.model(&key(&format!("eyes{:08X}", e.id.0)), &sk, &parts, false, Some(&skin)) {
                                if let Some(base_pos) = positions(out, &m) {
                                    if let Some(file) = mode_deltas(out, &sk, &key("eyebasis"), &parts, false, &skin, &total, &base_pos) {
                                        write_modes(out, &format!("{:08X}e.fgm", p.npc.0), &file);
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(h) = a.parts.iter().find(|q| q.role == "head:head") {
                    let egt_path = crate::sibling(&h.model, "egt");
                    let egt_key = crate::short_hash(&egt_path);
                    if egts.insert(egt_key.clone()) {
                        if let Some(b) = out.vfs.read(&egt_path) {
                            write_modes(out, &format!("{egt_key}.egt"), &b);
                        }
                    }
                    let base = h.texture.as_deref().and_then(|t| out.texture(t));
                    if let Some(base) = base {
                        text += &format!("facetex {:08X} {base} {egt_key} {}\n", p.npc.0, face.as_deref().map_or("-".to_string(), nvv_cook::hash_name));
                    }
                }
                // Its race's eyes, each fitted to this face.
                for e in &race.eyes[sex] {
                    let l2 = Look { eyes: Some(e.id), ..look.clone() };
                    let Ok(a2) = resolver.resolve_as(PLAYER, PLAYER_REF, Some(&[]), Some(&l2)) else { continue };
                    let parts: Vec<PartSpec> = a2.parts.iter().filter(|q| q.role.contains("eye")).map(|q| spec(q, &skin, &None, None)).collect();
                    if let Some(m) = out.model(&key(&format!("eyes{:08X}", e.id.0)), &sk, &parts, false, Some(&skin)) {
                        text += &format!("eyes {:08X} {:08X} {m} {}\n", p.npc.0, e.id.0, e.name.replace(' ', "_"));
                        eyes_n += 1;
                    }
                }
                if let Some(m) = crate::firstperson::arms_model(actors, resolver, out, &look, &format!("{:08X}", p.npc.0)) {
                    text += &format!("arms {:08X} {m}\n", p.npc.0);
                }
                // What each slider does to this face: the positions of its model's vertices moved by
                // one reading unit of the slider, less the face's own (FaceGen is linear), as 1/128
                // units, kept in `actors/creator_face/<npc>.nvd`: u16 sliders, u32 vertices, then
                // per slider the vertices' x, y, z as i16.
                if !chosen[sex].is_empty() {
                    if let Some(base_pos) = positions(out, &face_model) {
                        let mut file: Vec<u8> = Vec::new();
                        file.extend((chosen[sex].len() as u16).to_le_bytes());
                        file.extend(((base_pos.len() / 3) as u32).to_le_bytes());
                        let mut ok = true;
                        for (j, sl) in chosen[sex].iter().enumerate() {
                            let mut fg = p.facegen.clone();
                            let v0 = sl.value(&fg, None);
                            sl.set(&mut fg, None, v0 + 1.0);
                            let look_j = Look { facegen: fg, ..look.clone() };
                            let Ok(aj) = resolver.resolve_as(PLAYER, PLAYER_REF, Some(&[]), Some(&look_j)) else {
                                ok = false;
                                break;
                            };
                            let mut skin_j = crate::skin_of(out, &aj);
                            skin_j.shape = aj.shape_facegen(true);
                            if face.is_some() {
                                skin_j.head_mul = None;
                            }
                            let parts_j: Vec<PartSpec> = aj.parts.iter().filter(|q| (q.role.starts_with("head:") && !q.role.contains("eye")) || q.role == "head_part").map(|q| spec(q, &skin_j, &face, aj.hair_color)).collect();
                            let Some(m) = out.model(&format!("creator|{:08X}|slider{j}|{skel}", p.npc.0), &sk, &parts_j, false, Some(&skin_j)) else {
                                ok = false;
                                break;
                            };
                            let pos = positions(out, &m);
                            let _ = std::fs::remove_file(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("models").join(&m));
                            let Some(pos) = pos.filter(|v| v.len() == base_pos.len()) else {
                                ok = false;
                                break;
                            };
                            for (a, b) in pos.iter().zip(&base_pos) {
                                file.extend((((a - b) * 128.0).round().clamp(-32767.0, 32767.0) as i16).to_le_bytes());
                            }
                        }
                        if ok {
                            let dir = out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("creator_face");
                            std::fs::create_dir_all(&dir).expect("creator_face dir");
                            std::fs::write(dir.join(format!("{:08X}.nvd", p.npc.0)), &file).expect("face deltas");
                            sliders_n += 1;
                        }
                    }
                }
                let opt = |m: &Option<String>| m.clone().unwrap_or_else(|| "-".into());
                let beards: Vec<String> = p.head_parts.iter().filter(|h| is_beard(h)).map(|h| format!("{:08X}", h.0)).collect();
                text += &format!(
                    "preset {:08X} {sex} {k} {:08X} {face_model} {} {} {} {} {} {} {} {} {} {}\n",
                    race.id.0,
                    p.npc.0,
                    opt(&body),
                    opt(&hands),
                    p.hair.map_or("-".to_string(), |h| format!("{:08X}", h.0)),
                    p.hair_color.map_or("-".to_string(), |c| format!("{},{},{}", c[0], c[1], c[2])),
                    p.eyes.map_or("-".to_string(), |e| format!("{:08X}", e.0)),
                    if beards.is_empty() { "-".to_string() } else { beards.join(",") },
                    csv(&p.facegen.fggs),
                    csv(&p.facegen.fgga),
                    csv(&p.facegen.fgts),
                    p.name.clone().unwrap_or_default().replace(' ', "_")
                );
                presets += 1;
            }
            // The race's hair styles for this sex, white (coloured when drawn).
            for h in &race.hairs[sex] {
                if !hairs_done.insert((h.id.0, female)) {
                    // Cooked for another race: listed for this one too.
                    if let Some(l) = text.lines().find(|l| l.starts_with("hair ") && l.split(' ').nth(3) == Some(&format!("{:08X}", h.id.0)) && l.split(' ').nth(2) == Some(&sex.to_string())).map(str::to_string) {
                        let rest: Vec<&str> = l.split(' ').skip(3).collect();
                        text += &format!("hair {:08X} {sex} {}\n", race.id.0, rest.join(" "));
                    }
                    continue;
                }
                let look = Look { race: race.id, female, hair: Some(h.id), hair_color: None, eyes: None, head_parts: Vec::new(), facegen: Default::default() };
                let Ok(a) = resolver.resolve_as(PLAYER, PLAYER_REF, Some(&[]), Some(&look)) else { continue };
                let parts: Vec<PartSpec> = a.parts.iter().filter(|q| q.role == "hair").map(|q| PartSpec { model: q.model.clone(), texture: q.texture.clone(), tint: None, skin_mul: None, filter: None }).collect();
                if parts.is_empty() {
                    continue;
                }
                let k = format!("creator-hair|{:08X}|{sex}|{skel}", h.id.0);
                let m = out.model(&k, &sk, &parts, false, None);
                let hat = out.model(&format!("{k}|hat"), &sk, &parts, true, None);
                if let Some(m) = m {
                    // Fitted to the face as it changes: the hair's own FaceGen basis.
                    if std::env::var("NVV_NO_MODES").is_err() {
                        if let Some(base_pos) = positions(out, &m) {
                            if let Some(file) = mode_deltas(out, &sk, &k, &parts, false, &Skin::default(), &Default::default(), &base_pos) {
                                write_modes(out, &format!("{m}.fgm"), &file);
                            }
                        }
                        if let Some(hm) = hat.as_ref() {
                            if let Some(base_pos) = positions(out, hm) {
                                if let Some(file) = mode_deltas(out, &sk, &format!("{k}|hat"), &parts, true, &Skin::default(), &Default::default(), &base_pos) {
                                    write_modes(out, &format!("{hm}.fgm"), &file);
                                }
                            }
                        }
                    }
                    text += &format!("hair {:08X} {sex} {:08X} {m} {} {}\n", race.id.0, h.id.0, hat.unwrap_or_else(|| "-".into()), h.name.replace(' ', "_"));
                    hairs_n += 1;
                }
            }
        }
    }
    // The beards and moustaches, white.
    let mut beards_n = 0;
    let first_race = cat.races.first().map(|r| r.id).unwrap_or(FormId(0x19));
    for b in &cat.facial_hair {
        let look = Look { race: first_race, female: false, hair: None, hair_color: None, eyes: None, head_parts: vec![b.id], facegen: Default::default() };
        let Ok(a) = resolver.resolve_as(PLAYER, PLAYER_REF, Some(&[]), Some(&look)) else { continue };
        let parts: Vec<PartSpec> = a.parts.iter().filter(|q| q.role == "head_part").map(|q| PartSpec { model: q.model.clone(), texture: q.texture.clone(), tint: None, skin_mul: None, filter: None }).collect();
        if parts.is_empty() {
            continue;
        }
        if let Some(m) = out.model(&format!("creator-beard|{:08X}|{skel}", b.id.0), &sk, &parts, false, None) {
            if std::env::var("NVV_NO_MODES").is_err() {
                if let Some(base_pos) = positions(out, &m) {
                    if let Some(file) = mode_deltas(out, &sk, &format!("creator-beard|{:08X}|{skel}", b.id.0), &parts, false, &Skin::default(), &Default::default(), &base_pos) {
                        write_modes(out, &format!("{m}.fgm"), &file);
                    }
                }
            }
            text += &format!("beard {:08X} {m} {}\n", b.id.0, b.name.replace(' ', "_"));
            beards_n += 1;
        }
    }
    // Each playable armour on the player, per sex: the layers the NPCs' clothes use.
    let mut armour_n = 0;
    let playable: Vec<u32> = {
        let mut v: Vec<u32> = forms.sigs.iter().filter(|(_, s)| *s == b"ARMO").filter(|(id, _)| forms.item(**id).is_some_and(|i| !i.non_playable)).map(|(id, _)| id.0).collect();
        v.sort();
        v
    };
    for female in [false, true] {
        let race = cat.races.iter().find(|r| r.id == FormId(0x19)).or(cat.races.first());
        let Some(race) = race else { break };
        let look = Look { race: race.id, female, hair: None, hair_color: None, eyes: None, head_parts: Vec::new(), facegen: Default::default() };
        let Ok(bare) = resolver.resolve_as(PLAYER, PLAYER_REF, Some(&[]), Some(&look)) else { continue };
        let skin = Skin { body_texture: bare.body_texture.clone(), hand_texture: bare.hand_texture.clone(), ..Default::default() };
        for &a in &playable {
            let Ok(ap) = resolver.resolve_as(PLAYER, PLAYER_REF, Some(&[FormId(a)]), Some(&look)) else { continue };
            let parts: Vec<PartSpec> = ap.parts.iter().filter(|p| p.role == "armor").map(|p| spec(p, &skin, &None, None)).collect();
            if parts.is_empty() {
                continue;
            }
            let has = |role: &str| ap.parts.iter().any(|p| p.role == role);
            let mut flags = String::new();
            if !has("body:upper_body") {
                flags.push('b');
            }
            if !has("body:left_hand") || !has("body:right_hand") {
                flags.push('h');
            }
            if ap.hat {
                flags.push('t');
            }
            if !has("hair") && bare.parts.iter().any(|p| p.role == "hair") {
                flags.push('n');
            }
            if !has("head:head") {
                flags.push('x');
            }
            let k = format!("outfit-armour|{a:08X}|{female}|{skel}");
            let layer = out.model(&k, &sk, &parts, ap.hat, Some(&skin));
            text += &format!("armour {a:08X} {} {} {}\n", female as u8, layer.unwrap_or_else(|| "-".into()), if flags.is_empty() { "-".to_string() } else { flags });
            armour_n += 1;
        }
    }
    std::fs::create_dir_all(out.dir.join(nvv_cooked::actors::ACTOR_DIR)).expect("actors dir");
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("creator.txt"), &text).expect("creator.txt");
    format!("creator: {modes_n} faces with the full FaceGen basis, {} texture bases, {sliders_n} faces with sliders,", egts.len()) + &format!(" {} races, {presets} starting faces, {eyes_n} eye layers, {hairs_n} hair styles, {beards_n} beards, {armour_n} armour layers", cat.races.len())
}
