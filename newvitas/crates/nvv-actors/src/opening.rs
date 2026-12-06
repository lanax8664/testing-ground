//! `nvv-actors --opening`: what the opening in Doc Mitchell's house needs beyond the
//! actors' own clips, from the player's install.
//!
//! - `actors/opening_camera.txt`: where the player's eyes are, frame by frame, in the
//!   clips the opening plays on the player: VCG01PlayerSection0's idles
//!   `SpecialIdle_NVCG01PlayerWakeup.kf` then `SpecialIdle_NVCG01PlayerSitUp.kf`,
//!   VCG01PlayerSection1's `SpecialIdle_NVCG01PlayerBedsit.kf`, and
//!   `SpecialIdle_NVCG01PlayerStandUp.kf` [observed: the PACK IDLA lists 0x001055BE,
//!   0x001055C3 and the IDLE records' models]. Each frame: the eye point and the way the
//!   head faces, in the player's own space (+Y ahead, +Z up, game units), the clip's own
//!   root motion kept. The first-person view follows them as the original's camera
//!   follows the head in those idles [hypothesis: the eye taken 7 up and 5 ahead of the
//!   head bone in its bind pose].
//! - `actors/sit.txt`: the loop a seated person plays (`DynamicIdle_ChairSit.kf`, the IDLE
//!   tree's chair loop, NVForever furniture.md §4) as a cooked clip, with its root's place
//!   and turn (the clip's `Bip01`, which the cooked clips leave at the actor's origin):
//!   `<skeleton> <clip> <x> <y> <turn>`.
//! - `actors/swaps.txt`: the references scripts SwapTexture on in the opening (the
//!   psych test's card, `TempRorschachTest01REF`) with their one-bone model and the
//!   textures the swaps name, cooked: `<REF> <I|W><space> <x> <y> <z> <rx> <ry> <rz>
//!   <scale> <model>` then `tex <game path> <cooked name>` lines.

use crate::Out;
use fnv_esm::LoadOrder;
use glam::{Quat, Vec3};

/// The player's opening clips, by the name New Vitas plays them under.
const CAMERA_CLIPS: [(&str, &str); 4] = [
    ("wakeup", "meshes\\characters\\_male\\idleanims\\specialidle_nvcg01playerwakeup.kf"),
    ("situp", "meshes\\characters\\_male\\idleanims\\specialidle_nvcg01playersitup.kf"),
    ("bedsit", "meshes\\characters\\_male\\idleanims\\specialidle_nvcg01playerbedsit.kf"),
    ("standup", "meshes\\characters\\_male\\idleanims\\specialidle_nvcg01playerstandup.kf"),
];
const SKELETON: &str = "meshes\\characters\\_male\\skeleton.nif";
const FIRST_PERSON: &str = "meshes\\characters\\_1stperson\\skeleton.nif";
const SIT_LOOP: &str = "meshes\\characters\\_male\\idleanims\\dynamicidle_chairsit.kf";
/// The psych test's card and the pictures the opening's dialogue swaps onto it
/// [observed: the INFO scripts' SwapTexture calls, NVForever's run of the opening].
///
/// Then the slide boards of the endings and the add-ons' intros and endings, which the
/// ending scripts swap their slides onto (`SwapTexture <board> "##gs01:0" ...`): the main
/// game's 0x001680A7 and the add-ons' (load order Dead Money 01, Honest Hearts 02, Old
/// World Blues 03, Lonesome Road 04) [observed: fnvtool script decompile, 383 calls].
const SWAP_REFS: [u32; 7] = [0x0010_84B0, 0x0016_80A7, 0x0101_0A0B, 0x0101_38B2, 0x0201_0138, 0x0300_326B, 0x0400_923F];
/// The slides those calls name (`interface\endgame\endscrn_*` and the add-ons'), without
/// `textures\` and `.dds` [observed: the same decompile].
const END_SLIDES: &str = include_str!("end_slides.txt");
const SWAP_TEXTURES: [&str; 8] = [
    "textures\\clutter\\rorchachtest\\pipboycard01.dds",
    "textures\\clutter\\rorchachtest\\pipboycard02.dds",
    "textures\\clutter\\rorchachtest\\pipboycard03.dds",
    "textures\\clutter\\rorchachtest\\pipboycard04.dds",
    "textures\\clutter\\rorchachtest\\pipboycard05.dds",
    "textures\\clutter\\rorchachtest\\inkblot01.dds",
    "textures\\clutter\\rorchachtest\\inkblot02.dds",
    "textures\\clutter\\rorchachtest\\inkblot03.dds",
];
const FPS: f32 = 30.0;

fn quat_of(q: [f32; 4]) -> Quat {
    Quat::from_xyzw(q[1], q[2], q[3], q[0]).normalize()
}

/// A clip's bones in the skeleton's space, frame by frame (the root's keyed motion kept),
/// with the clip's `Bip01` place and turn at its start.
fn sample(out: &mut Out, sk: &nvv_mesh::actor::Skeleton, path: &str) -> Option<(Vec<Vec<(Vec3, Quat)>>, f32)> {
    let bytes = out.vfs.read(path)?;
    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)).ok()?;
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
    let seq = fnv_nif::anim::sequences(&file, &dec).into_iter().next()?;
    let len = (seq.stop_time - seq.start_time).max(0.0);
    let n = ((len * FPS).round() as usize).max(1) + 1;
    let tracks: Vec<_> = seq
        .tracks
        .iter()
        .filter_map(|t| match (&t.node_name, &t.data) {
            (Some(name), fnv_nif::anim::TrackData::Transform(tt)) => sk.by_name.get(name).map(|&b| (b, tt)),
            _ => None,
        })
        .collect();
    if tracks.is_empty() {
        return None;
    }
    let mut frames = Vec::with_capacity(n);
    for f in 0..n {
        let t = seq.start_time + (f as f32 / FPS).min(len);
        let mut local: Vec<(Vec3, Quat)> = sk.bones.iter().map(|b| (Vec3::from(b.local.translation), quat_of(crate::quat(&b.local.rotation)))).collect();
        for (b, tt) in &tracks {
            if let Some(p) = tt.translation.sample(t) {
                local[*b].0 = Vec3::from(p);
            }
            if let Some(q) = tt.rotation_at(t) {
                local[*b].1 = quat_of(q);
            }
        }
        // Composed down the skeleton, parents first whatever their order in the file.
        let mut world: Vec<Option<(Vec3, Quat)>> = vec![None; local.len()];
        fn compose(i: usize, sk: &nvv_mesh::actor::Skeleton, local: &[(Vec3, Quat)], world: &mut Vec<Option<(Vec3, Quat)>>, depth: u32) -> (Vec3, Quat) {
            if let Some(w) = world[i] {
                return w;
            }
            let (lt, lq) = local[i];
            let w = match sk.bones[i].parent.filter(|_| depth < 128) {
                Some(p) => {
                    let (pt, pq) = compose(p, sk, local, world, depth + 1);
                    (pt + pq * lt, pq * lq)
                }
                None => (lt, lq),
            };
            world[i] = Some(w);
            w
        }
        for i in 0..local.len() {
            compose(i, sk, &local, &mut world, 0);
        }
        frames.push(world.into_iter().map(|w| w.unwrap_or((Vec3::ZERO, Quat::IDENTITY))).collect());
    }
    Some((frames, len))
}

pub fn cook(out: &mut Out, lo: &LoadOrder, schema: &fnv_esm::Schema, ix: &fnv_world::WorldIndex) -> String {
    let mut report = Vec::new();
    let Some((sk_name, sk)) = out.skeleton(SKELETON) else { return format!("opening: no skeleton {SKELETON}") };
    // The first-person skeleton: the opening's player clips key its `Camera1st` node, the
    // view itself (its +Y ahead, +Z up: at the end of the stand-up it stands 118 up looking
    // along +Y, the eye height of the game's player).
    let Some((_, fsk)) = out.skeleton(FIRST_PERSON) else { return format!("opening: no skeleton {FIRST_PERSON}") };
    let Some(&cam_bone) = fsk.by_name.get("Camera1st") else { return "opening: no Camera1st".into() };
    // The runtime composes a skeleton parents first by index: any bone listed before its
    // parent would be drawn away from it (a stretched limb).
    for (n, s) in [("male", &sk), ("first person", &fsk)] {
        let late = s.bones.iter().enumerate().filter(|(i, b)| b.parent.is_some_and(|p| p > *i)).count();
        report.push(format!("{n} skeleton: {} bones, {late} before their parent", s.bones.len()));
    }
    let mut cam = String::new();
    for (name, path) in CAMERA_CLIPS {
        let Some((frames, len)) = sample(out, &fsk, path) else {
            report.push(format!("{name}: missing"));
            continue;
        };
        cam += &format!("clip {name} {FPS} {} {len:.3}\n", frames.len());
        for w in &frames {
            let (at, q) = w[cam_bone];
            let ahead = (q * Vec3::Y).normalize();
            cam += &format!("{:.2} {:.2} {:.2} {:.4} {:.4} {:.4}\n", at.x, at.y, at.z, ahead.x, ahead.y, ahead.z);
        }
        let (first, last) = (frames[0][cam_bone].0, frames[frames.len() - 1][cam_bone].0);
        report.push(format!("{name} {len:.2} s, eye z {:.0} -> {:.0}", first.z, last.z));
    }
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("opening_camera.txt"), &cam).expect("opening_camera.txt");

    // The seated loop and where its root is.
    let mut sit = String::new();
    if let Some(clip) = out.clip("sit", "sit", &[SIT_LOOP.to_string()], &sk) {
        let root = sk.by_name.get("Bip01").copied();
        let (x, y, turn) = match (root, sample(out, &sk, SIT_LOOP)) {
            (Some(r), Some((frames, _))) => {
                // Against the root's bind (which the cooked clips keep the actor at): the
                // stand-up idle's root has the same bind turn.
                let (t, q) = frames[0][r];
                let bt = Vec3::from(sk.bones[r].local.translation);
                let bq = quat_of(crate::quat(&sk.bones[r].local.rotation));
                let (yaw, _, _) = (bq.inverse() * q).to_euler(glam::EulerRot::ZXY);
                let d = t - bt;
                eprintln!("sit loop root: clip {t:?} bind {bt:?}, turn against the bind {:.1} deg", yaw.to_degrees());
                (d.x, d.y, yaw)
            }
            _ => (0.0, 0.0, 0.0),
        };
        sit += &format!("{sk_name} {clip} {x:.2} {y:.2} {turn:.4}\n");
        report.push(format!("sit loop {clip}: root at ({x:.0}, {y:.0}), turned {:.0} deg", turn.to_degrees()));
    }
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("sit.txt"), &sit).expect("sit.txt");

    // The swapped references.
    let mut swaps = String::new();
    for r in SWAP_REFS {
        let Some(p) = fnv_world::placed::placement(lo, schema, r) else { continue };
        let Some(base) = p.base else { continue };
        let Some(modl) = model_of(lo, base) else { continue };
        let Ok(model) = crate::weapon::weapon_model_with(out, &modl, false) else { continue };
        let Some(cell) = ix.refs.get(&r).map(|e| e.cell) else { continue };
        let place = match ix.cells.get(&cell).and_then(|c| c.world) {
            Some(w) => format!("W{w:08X}"),
            None => format!("I{cell:08X}"),
        };
        swaps += &format!(
            "{r:08X} {place} {:.2} {:.2} {:.2} {:.5} {:.5} {:.5} {:.3} {model}\n",
            p.position[0], p.position[1], p.position[2], p.rotation[0], p.rotation[1], p.rotation[2], p.scale
        );
    }
    let slides = END_SLIDES.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| format!("textures\\{l}.dds"));
    let mut missing = 0;
    for t in SWAP_TEXTURES.iter().map(|t| t.to_string()).chain(slides) {
        match out.texture(&t) {
            Some(name) => swaps += &format!("tex {t} {name}\n"),
            None => missing += 1,
        }
    }
    if missing > 0 {
        report.push(format!("swaps: {missing} textures not found"));
    }
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("swaps.txt"), &swaps).expect("swaps.txt");
    report.push(format!("swaps: {} lines", swaps.lines().count()));
    report.push(player_furniture(out, lo, schema, &sk));
    format!("opening: {}", report.join("; "))
}

/// The furniture markers the player uses (beds 1-6, chairs 11-14, stool 15, the floor 17,
/// the wall 19, the bar 20).
const PLAYER_MARKERS: [u8; 14] = [1, 2, 3, 4, 5, 6, 11, 12, 13, 14, 15, 17, 19, 20];

/// A clip's `Bip01` place at its start and stop and its `Bip01 NonAccum` turn about Z at
/// its start and stop (NVForever furniture.md §4: the getting-on clip carries the body from
/// the entry point, the loop holds the turn).
fn clip_ends(out: &mut Out, path: &str) -> Option<([f32; 2], [f32; 2], Option<(f32, f32)>)> {
    let bytes = out.vfs.read(path)?;
    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)).ok()?;
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
    let seq = fnv_nif::anim::sequences(&file, &dec).into_iter().next()?;
    let track = |name: &str| {
        seq.tracks.iter().find_map(|t| match (&t.node_name, &t.data) {
            (Some(n), fnv_nif::anim::TrackData::Transform(tt)) if n.eq_ignore_ascii_case(name) => Some(tt.clone()),
            _ => None,
        })
    };
    let (a, b) = (seq.start_time, seq.stop_time);
    let (start, stop) = match track("Bip01") {
        Some(t) => {
            let p = |x: f32| t.translation.sample(x).map_or([0.0, 0.0], |v| [v[0], v[1]]);
            (p(a), p(b))
        }
        None => ([0.0; 2], [0.0; 2]),
    };
    let turn = track("Bip01 NonAccum").and_then(|t| {
        let yaw = |x: f32| t.rotation_at(x).map(|q| quat_of(q).to_euler(glam::EulerRot::ZXY).0);
        Some((yaw(a)?, yaw(b)?))
    });
    Some((start, stop, turn))
}

/// `actors/player_furniture.txt`: for each furniture marker the player sits or lies on,
/// the loop the IDLE tree gives the player there in the third person (NVForever
/// `fnv_actor::furniture::UseIdles`) as a cooked clip, and where its getting-on clip
/// leaves the body against the entry point and how it turns it:
/// `use <marker> <loop clip> <x> <y> <turn at the end of getting on> <the loop's turn>`.
fn player_furniture(out: &mut Out, lo: &LoadOrder, schema: &fnv_esm::Schema, sk: &nvv_mesh::actor::Skeleton) -> String {
    use fnv_actor::furniture::{state, UseIdles, User};
    let idles = fnv_actor::idle::Idles::build(lo, schema);
    let tree = UseIdles::build(&idles, lo);
    let folder = SKELETON.rsplit_once('\\').map_or("", |(f, _)| f).to_string();
    let mut text = String::new();
    let mut lines = Vec::new();
    for m in PLAYER_MARKERS {
        let user = |st: u8| User {
            state: st,
            marker_id: m,
            furniture_ref: fnv_sim::FormId(0),
            furniture_base: fnv_sim::FormId(0),
            actor_base: fnv_sim::FormId(7),
            first_person: false,
            female: false,
            child: false,
            alerted: false,
            attacked: false,
            random_percent: 50,
        };
        let (Some(on), Some(lp)) = (tree.pick(&user(state::GETTING_ON)), tree.pick(&user(state::LOOP))) else {
            lines.push(format!("{m}: none"));
            continue;
        };
        let on_path = on.clip.to_ascii_lowercase();
        let loop_path = lp.clip.to_ascii_lowercase();
        let Some(clip) = out.clip(&folder, &format!("furniture_loop_{m}"), &[loop_path.clone()], sk) else {
            lines.push(format!("{m}: {loop_path} not read"));
            continue;
        };
        let Some((start, stop, turn)) = clip_ends(out, &on_path) else { continue };
        let looped = clip_ends(out, &loop_path).and_then(|e| e.2).map_or(0.0, |t| t.0);
        let end_turn = turn.map_or(looped, |t| t.1);
        let (x, y) = (stop[0] - start[0], stop[1] - start[1]);
        text += &format!("use {m} {clip} {x:.2} {y:.2} {end_turn:.4} {looped:.4}\n");
        // Getting on and off (NVForever furniture.md §4): the clips, their `Bip01` travel
        // against the getting-on clip's start (the entry point) every tenth of a second,
        // the body's turn at their ends, and the sounds their text keys name.
        let off = tree.pick(&user(state::GETTING_OFF)).map(|o| o.clip.to_ascii_lowercase());
        // A woman's (the `ChairSkirt_*` clips, §3: `GetIsSex Female` before the plain
        // ones), written only where the tree gives her another clip.
        let her = |st: u8| User { female: true, actor_base: fnv_sim::FormId(0), ..user(st) };
        let her_on = tree.pick(&her(state::GETTING_ON)).map(|o| o.clip.to_ascii_lowercase()).filter(|p| *p != on_path);
        let her_off = tree.pick(&her(state::GETTING_OFF)).map(|o| o.clip.to_ascii_lowercase()).filter(|p| Some(p) != off.as_ref());
        for (kind, path) in [("on", Some(on_path.clone())), ("off", off.clone()), ("onf", her_on), ("offf", her_off)] {
            let Some(path) = path else { continue };
            let Some(name) = out.clip(&folder, &format!("furniture_{kind}_{m}"), &[path.clone()], sk) else { continue };
            let Some((len, travel, turns, sounds)) = clip_travel(out, &path, start) else { continue };
            let (t0, t1) = turns.unwrap_or((looped, looped));
            let snd = if sounds.is_empty() { "-".to_string() } else { sounds.iter().map(|(t, s)| format!("{t:.2}@{s}")).collect::<Vec<_>>().join(";") };
            let pts = travel.iter().map(|p| format!("{:.1},{:.1}", p[0], p[1])).collect::<Vec<_>>().join(" ");
            text += &format!("{kind} {m} {name} {len:.3} {t0:.4} {t1:.4} {:.2},{:.2} {snd} {pts}\n", start[0], start[1]);
            lines.push(format!("{m} {kind}: {} {len:.2}s, sounds {snd}", path.rsplit('\\').next().unwrap_or("")));
        }
        lines.push(format!("{m}: {} -> {} ({x:.1}, {y:.1}; turn {end_turn:.2} / {looped:.2})", on_path.rsplit('\\').next().unwrap_or(""), loop_path.rsplit('\\').next().unwrap_or("")));
    }
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("player_furniture.txt"), &text).expect("player_furniture.txt");
    eprintln!("player furniture:\n  {}", lines.join("\n  "));
    format!("player furniture: {} markers", text.lines().count())
}

/// A clip's length, its `Bip01` place against `origin` every tenth of a second (the last
/// at its stop), its `Bip01 NonAccum` turn at start and stop, and the sounds its text keys
/// name (`Sound: <SOUN>`, at their time from the start).
#[allow(clippy::type_complexity)]
fn clip_travel(out: &mut Out, path: &str, origin: [f32; 2]) -> Option<(f32, Vec<[f32; 2]>, Option<(f32, f32)>, Vec<(f32, String)>)> {
    let bytes = out.vfs.read(path)?;
    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)).ok()?;
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
    let seq = fnv_nif::anim::sequences(&file, &dec).into_iter().next()?;
    let track = |name: &str| {
        seq.tracks.iter().find_map(|t| match (&t.node_name, &t.data) {
            (Some(n), fnv_nif::anim::TrackData::Transform(tt)) if n.eq_ignore_ascii_case(name) => Some(tt.clone()),
            _ => None,
        })
    };
    let (a, b) = (seq.start_time, seq.stop_time);
    let len = (b - a).max(0.0);
    let n = (len * 10.0).ceil() as usize;
    let bip = track("Bip01");
    let travel = (0..=n)
        .map(|k| {
            let t = (a + k as f32 / 10.0).min(b);
            let p = bip.as_ref().and_then(|tt| tt.translation.sample(t)).map_or(origin, |v| [v[0], v[1]]);
            [p[0] - origin[0], p[1] - origin[1]]
        })
        .collect();
    let turns = track("Bip01 NonAccum").and_then(|t| {
        let yaw = |x: f32| t.rotation_at(x).map(|q| quat_of(q).to_euler(glam::EulerRot::ZXY).0);
        Some((yaw(a)?, yaw(b)?))
    });
    let sounds = seq
        .text_keys
        .iter()
        .flat_map(|(t, k)| k.split(['\r', '\n']).map(move |l| (*t, l.trim().to_string())).collect::<Vec<_>>())
        .filter_map(|(t, l)| {
            let lower = l.to_ascii_lowercase();
            let s = lower.strip_prefix("sound:").map(|_| l[6..].trim().to_string())?;
            (!s.is_empty() && !s.contains(char::is_whitespace)).then(|| ((t - a).clamp(0.0, len), s))
        })
        .collect();
    Some((len, travel, turns, sounds))
}

/// A base record's model path (MODL), as the record stores it.
fn model_of(lo: &LoadOrder, base: u32) -> Option<String> {
    let d = lo.index.get(&base).and_then(|d| d.last())?;
    let r = lo.records[d.plugin as usize][d.ordinal as usize];
    let subs = r.subrecords().ok()?;
    let m = subs.iter().find(|s| &s.sig == b"MODL")?;
    Some(String::from_utf8_lossy(&m.data).trim_end_matches('\0').to_string())
}
