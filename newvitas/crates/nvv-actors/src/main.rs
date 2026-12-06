//! nvv-actors: cooks the placed NPCs and creatures of the Mojave and of the cooked interiors
//! for the Vita. Each actor's appearance is resolved with NVForever's `fnv-actor` (skeleton,
//! race parts, hair, head parts, worn armour; creature NIFZ models) on the PC; its part files
//! are brought into the skeleton's bind pose (`nvv_mesh::actor`) and merged into one model per
//! appearance; the skeleton's idle clip is sampled at 15 frames a second.
//!
//! Usage: nvv-actors <Data dir> <ESM schema dir> <NIF schema dir> <cooked dir> [--near X,Y,R]
//!                   <plugin>...
//! Output under <cooked dir>/actors (`nvv_cooked::actors`) and textures in <cooked>/textures.
//! `--weapon <WEAP Editor ID>` cooks only the player's weapon (`weapon.rs`);
//! `--firstperson <WEAP Editor ID>` the first-person arms holding it (`firstperson.rs`).
//! Not yet: FaceGen face shapes and skin tones (every face is the race's), NPCs' weapons.

use fnv_actor::{ActorForms, Resolver};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_sim::{FormId, FormStore};
use fnv_world::WorldIndex;
use nvv_cooked::actors::{self as fmt, ActorBatch, AnimFile, ModelFile, Placed, Pose, SkeletonBone, SkeletonFile};
use nvv_cooked::interiors::Place;
use nvv_mesh::actor::{part_shapes, part_shapes_morphed, skeleton, ActorShape, Skeleton};
use nvv_mesh::Alpha;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

mod arms;
mod blastfx;
mod creator;
mod destruct;
mod dxt;
mod firstperson;
mod ragdoll;
mod scriptsounds;
mod scopes;
mod spawns;
mod faces;
mod footsteps;
mod gore;
mod idles;
mod loot;
mod loose;
mod objects;
mod outfits;
mod opening;
mod imads;
mod weapon;
mod weatherfx;

/// The main world of the game being cooked (set from the plugin list in `main`; @GP01).
fn world() -> u32 { nvv_cooked::game_profile::current().main_world() }
const FPS: f32 = 15.0;
const SKIP_MIPS: u32 = 2;

/// A rotation matrix (row-major) as a unit quaternion (w, x, y, z).
pub(crate) fn quat(m: &[f32; 9]) -> [f32; 4] {
    let (m00, m01, m02, m10, m11, m12, m20, m21, m22) = (m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7], m[8]);
    let tr = m00 + m11 + m22;
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [0.25 * s, (m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [(m21 - m12) / s, 0.25 * s, (m01 + m10) / s, (m02 + m20) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m02 - m20) / s, (m01 + m10) / s, 0.25 * s, (m12 + m21) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m10 - m01) / s, (m02 + m20) / s, (m12 + m21) / s, 0.25 * s]
    };
    let l = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    q.map(|v| v / l)
}

fn pose_of(t: &fnv_nif::scene::Transform) -> Pose {
    Pose { t: t.translation, q: quat(&t.rotation), s: t.scale }
}

pub(crate) fn short_hash(key: &str) -> String {
    nvv_cook::hash_name(key).trim_end_matches(".dds").to_string()
}

mod creature_attacks;

struct Out {
    dir: PathBuf,
    vfs: nvv_cook::Vfs,
    schema: fnv_nif::schema::Schema,
    skeletons: HashMap<String, Option<(String, Skeleton)>>,
    models: HashMap<String, Option<String>>,
    anims: HashMap<String, Option<String>>,
    /// A cooked clip's length and text keys (seconds from its start), by cooked name.
    clip_keys: HashMap<String, (f32, Vec<(f32, String)>)>,
    textures: HashMap<String, Option<String>>,
    stats: BTreeMap<&'static str, usize>,
    /// Shapes with these textures are left out of models (the Pip-Boy's screen glow).
    skip_textures: Vec<String>,
    /// When set, only shapes with these textures are kept.
    keep_textures: Vec<String>,
    /// A texture path rewrite (from, to): the PC Pip-Boy's textures for the Xbox ones the
    /// model names.
    texture_swap: Option<(String, String)>,
    /// Face morph sets cooked so far (`faces::morph_set`), by part model, shape and size.
    face_sets: HashMap<String, Option<String>>,
    /// `actors/faces.txt`: where the head parts lie in the cooked models.
    face_lines: Vec<String>,
}

impl Out {
    /// When the weapon reaches the hand in equip clip `clip` (its `Attach` key, else its
    /// first `prn:` key naming the right hand, else its start) or leaves it in unequip clip
    /// `clip` (its `Detach` key, else its first `prn:` key naming another bone, else its
    /// end) [observed by NVForever: docs/spec-notes/actors.md, the stance clips' keys].
    /// A melee swing clip's `Hit` key (the strike) and its `a:` key (when the next swing
    /// may cut in, and what it names: `a:L`, `a:R`, `a:7`, blank), seconds from its start
    /// [NVForever `fnv_combat::melee`: the keys of the `h2h`, `1hm`, `2hm` clips].
    fn swing_keys(&self, clip: &str) -> (Option<f32>, Option<(f32, String)>) {
        let Some((_, keys)) = self.clip_keys.get(clip) else { return (None, None) };
        let hit = keys.iter().find(|(_, k)| k.trim().eq_ignore_ascii_case("hit")).map(|(t, _)| *t);
        let chain = keys.iter().find_map(|(t, k)| {
            let k = k.trim();
            k.get(..2).filter(|p| p.eq_ignore_ascii_case("a:")).map(|_| (*t, k[2..].trim().to_string()))
        });
        (hit, chain)
    }

    fn spin_up_key(&self, clip: &str) -> Option<f32> {
        let (_, keys) = self.clip_keys.get(clip)?;
        let has_loop = keys.iter().any(|(_, k)| k.trim().eq_ignore_ascii_case("loop"));
        if !has_loop {
            return None;
        }
        keys.iter().find(|(_, k)| k.trim().eq_ignore_ascii_case("fire")).map(|(t, _)| *t)
    }

    fn reload_hit_key(&self, clip: &str) -> Option<f32> {
        let (len, keys) = self.clip_keys.get(clip)?;
        keys.iter().find(|(_, k)| k.trim().eq_ignore_ascii_case("hit")).map(|(t, _)| *t).filter(|t| *t > 0.01 && *t < *len)
    }

    fn clip_sound_keys(&self, clip: &str) -> Vec<(f32, String)> {
        let Some((_, keys)) = self.clip_keys.get(clip) else { return Vec::new() };
        keys.iter()
            .filter_map(|(t, k)| {
                let s = k.trim();
                let name = s.get(..6).filter(|p| p.eq_ignore_ascii_case("sound:")).map(|_| s[6..].trim())?;
                (!name.is_empty()).then(|| (*t, name.to_string()))
            })
            .collect()
    }

    fn weapon_key(&self, clip: &str, equip: bool) -> Option<f32> {
        let (len, keys) = self.clip_keys.get(clip)?;
        let key = |k: &str| k.trim().to_ascii_lowercase();
        let named = keys.iter().find(|(_, k)| key(k) == if equip { "attach" } else { "detach" }).map(|(t, _)| *t);
        let prn = keys
            .iter()
            .find(|(_, k)| {
                let k = key(k);
                k.strip_prefix("prn:").is_some_and(|b| b.trim().starts_with("bip01 r hand") == equip)
            })
            .map(|(t, _)| *t);
        Some(named.or(prn).unwrap_or(if equip { 0.0 } else { *len }))
    }

    pub(crate) fn bump(&mut self, k: &'static str) {
        *self.stats.entry(k).or_default() += 1;
    }

    pub(crate) fn write(&self, sub: &str, name: &str, bytes: &[u8]) {
        let p = self.dir.join(fmt::ACTOR_DIR).join(sub);
        std::fs::create_dir_all(&p).expect("actor folder");
        std::fs::write(p.join(name), bytes).expect("actor file");
    }

    fn texture(&mut self, path: &str) -> Option<String> {
        if let Some(k) = self.textures.get(path) {
            return k.clone();
        }
        // The Pip-Boy's own textures whole: the STATS, ITEMS and DATA printed by its buttons
        // could not be read with two levels dropped (2026-11-28).
        let lower = path.to_ascii_lowercase();
        let bytes = self.vfs.read(path);
        // A Securitron's screen faces (256 px, `creatures\securitron\victor_neutral.dds` …)
        // whole: two levels dropped left a 64 px smudge of Victor's face (the player's
        // report, 2026-11-29); the body's 1024 px textures still drop theirs.
        let width = bytes.as_ref().filter(|b| b.len() >= 20).map_or(0, |b| u32::from_le_bytes([b[16], b[17], b[18], b[19]]));
        let screen = lower.contains("securitron") && width > 0 && width <= 256;
        // The ending's slides (`textures\interface\...`) fill the screen: whole too.
        let slide = lower.contains("\\interface\\");
        let skip = if lower.contains("pipboy3000") || screen || slide { 0 } else { SKIP_MIPS };
        let name = bytes.and_then(|b| nvv_cook::strip_mips(&b, skip)).and_then(|out| {
            let name = nvv_cook::hash_name(path);
            let p = nvv_cooked::texture_path(&self.dir, &name);
            std::fs::create_dir_all(p.parent()?).ok()?;
            std::fs::write(p, out).ok()?;
            Some(name)
        });
        if name.is_none() {
            self.bump("textures missing");
        }
        self.textures.insert(path.to_string(), name.clone());
        name
    }

    /// Cooked skeleton file name and the skeleton.
    fn skeleton(&mut self, path: &str) -> Option<(String, Skeleton)> {
        if let Some(s) = self.skeletons.get(path) {
            return s.clone();
        }
        let bytes = self.vfs.read(path);
        let r = bytes.as_ref().and_then(|b| skeleton(b, &self.schema).ok()).map(|sk| {
            let name = format!("{}.nvb", short_hash(path));
            let file = SkeletonFile {
                bones: sk.bones.iter().map(|b| SkeletonBone { name: b.name.clone(), parent: b.parent.map(|p| p as u16), bind: pose_of(&b.local) }).collect(),
            };
            self.write("skeletons", &name, &file.to_packed());
            (name, sk)
        });
        // Its ragdoll beside it (the bodies and joints the dead fall with).
        if let (Some(b), Some((name, sk))) = (&bytes, &r) {
            match ragdoll::cook(b, &self.schema, sk) {
                Some((text, bodies, joints)) => {
                    self.write("ragdolls", &name.replace(".nvb", ".txt"), text.as_bytes());
                    self.bump("ragdolls");
                    if std::env::var("NVV_DEBUG_RAGDOLL").is_ok() {
                        eprintln!("ragdoll {path}: {bodies} bodies, {joints} joints");
                    }
                }
                None => self.bump("skeletons without a ragdoll"),
            }
        }
        if r.is_none() {
            self.bump("skeletons missing");
        }
        self.skeletons.insert(path.to_string(), r.clone());
        r
    }

    /// The idle clip of a skeleton folder, sampled (cooked file name).
    fn idle(&mut self, skeleton_path: &str, sk: &Skeleton) -> Option<String> {
        let folder = skeleton_path.rsplit_once('\\').map_or("", |(f, _)| f).to_string();
        self.clip(&folder, "idle", &[format!("{folder}\\locomotion\\mtidle.kf"), format!("{folder}\\mtidle.kf")], sk)
    }

    /// Running: the fast forward clip, else the forward one.
    fn run(&mut self, skeleton_path: &str, sk: &Skeleton) -> Option<String> {
        let folder = skeleton_path.rsplit_once('\\').map_or("", |(f, _)| f).to_string();
        let c = [
            "locomotion\\male\\mtfastforward.kf",
            "locomotion\\mtfastforward.kf",
            "mtfastforward.kf",
            "locomotion\\male\\mtforward.kf",
            "locomotion\\mtforward.kf",
            "mtforward.kf",
        ]
        .map(|f| format!("{folder}\\{f}"));
        self.clip(&folder, "run", &c, sk)
    }

    /// Walking: the forward clip (what an actor's AI package walks it with).
    fn walk(&mut self, skeleton_path: &str, sk: &Skeleton) -> Option<String> {
        let folder = skeleton_path.rsplit_once('\\').map_or("", |(f, _)| f).to_string();
        let c = ["locomotion\\male\\mtforward.kf", "locomotion\\mtforward.kf", "mtforward.kf", "locomotion\\forward.kf", "forward.kf"].map(|f| format!("{folder}\\{f}"));
        self.clip(&folder, "walk", &c, sk)
    }

    /// Attacking: the first `attack*.kf` (or `h2hattack*.kf`) directly in the folder.
    fn attack(&mut self, skeleton_path: &str, sk: &Skeleton) -> Option<String> {
        let folder = skeleton_path.rsplit_once('\\').map_or("", |(f, _)| f).to_string();
        let prefix = format!("{folder}\\");
        let found: Vec<String> = self
            .vfs
            .list(&prefix)
            .into_iter()
            .filter(|p| {
                let rest = &p[prefix.len()..];
                !rest.contains('\\') && rest.ends_with(".kf") && (rest.starts_with("attack") || rest.starts_with("h2hattack"))
            })
            .collect();
        self.clip(&folder, "attack", &found, sk)
    }

    /// The first readable clip of `candidates` that moves the skeleton, sampled (cooked file
    /// name); remembered per folder and kind.
    fn clip(&mut self, folder: &str, kind: &str, candidates: &[String], sk: &Skeleton) -> Option<String> {
        let memo = format!("{folder}|{kind}");
        if let Some(a) = self.anims.get(&memo) {
            return a.clone();
        }
        let mut result = None;
        for c in candidates {
            let Some(bytes) = self.vfs.read(c) else { continue };
            let Ok(file) = fnv_nif::file::NifFile::parse(&bytes, Some(&self.schema)) else { continue };
            let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &self.schema);
            let Some(seq) = fnv_nif::anim::sequences(&file, &dec).into_iter().next() else { continue };
            let mut bones = Vec::new();
            let mut tracks = Vec::new();
            for t in &seq.tracks {
                let (Some(n), fnv_nif::anim::TrackData::Transform(tt)) = (&t.node_name, &t.data) else { continue };
                if let Some(&b) = sk.by_name.get(n) {
                    if !bones.contains(&(b as u16)) {
                        bones.push(b as u16);
                        tracks.push(tt.clone());
                    }
                }
            }
            if bones.is_empty() {
                continue;
            }
            // The accumulation root (`Bip01`) carries the actor's own motion, which the actor's
            // placement replaces: while a clip that keys its `NonAccum` child plays, the root
            // stays at the actor's origin (identity). Its `NonAccum` track holds the height the
            // bind pose gives the root, so keeping the root's bind put Easy Pete 66 units up.
            let n_tracks = tracks.len();
            if let Some(&r) = seq.accum_root_name.as_deref().and_then(|n| sk.by_name.get(n)) {
                let nonaccum = format!("{} NonAccum", sk.bones[r].name);
                if sk.by_name.get(&nonaccum).is_some_and(|&b| bones.contains(&(b as u16))) && !bones.contains(&(r as u16)) {
                    bones.push(r as u16);
                }
            }
            let len = (seq.stop_time - seq.start_time).max(0.0);
            let n = ((len * FPS).round() as usize).max(1) + 1;
            let mut frames = Vec::with_capacity(n);
            for f in 0..n {
                let t = seq.start_time + (f as f32 / FPS).min(len);
                frames.push(
                    bones
                        .iter()
                        .enumerate()
                        .map(|(k, &b)| {
                            let bind = pose_of(&sk.bones[b as usize].local);
                            match tracks.get(k).filter(|_| k < n_tracks) {
                                Some(tt) => Pose { t: tt.translation.sample(t).unwrap_or(bind.t), q: tt.rotation_at(t).unwrap_or(bind.q), s: bind.s },
                                None => Pose::IDENTITY,
                            }
                        })
                        .collect(),
                );
            }
            let name = format!("{}.nvk", short_hash(c));
            self.write("anims", &name, &AnimFile { fps: FPS, bones, frames }.to_packed());
            self.clip_keys.insert(name.clone(), (len, seq.text_keys.iter().map(|(t, k)| ((t - seq.start_time).clamp(0.0, len), k.clone())).collect()));
            result = Some(name);
            break;
        }
        if result.is_none() {
            self.bump(match kind {
                "idle" => "idle clips missing",
                "run" => "run clips missing",
                "walk" => "walk clips missing",
                k if k.starts_with("idle:") => "idle tree clips missing",
                _ => "attack clips missing",
            });
        }
        self.anims.insert(memo, result.clone());
        result
    }

    /// Cooks one appearance's model (once per distinct set of parts).
    fn model(&mut self, key: &str, sk: &Skeleton, parts: &[PartSpec], hat: bool, skin: Option<&Skin>) -> Option<String> {
        if let Some(m) = self.models.get(key) {
            return m.clone();
        }
        let mut shapes: Vec<ActorShape> = Vec::new();
        let face = skin.and_then(|s| s.shape.clone());
        for PartSpec { model, texture, tint, skin_mul, filter } in parts {
            let Some(bytes) = self.vfs.read(model) else {
                self.bump("part models missing");
                continue;
            };
            // The NPC's FaceGen shape on every part with an `.egm` (the head, eyes, mouth,
            // teeth, beards, brows, hats; the hair models one per shape), as NVForever's
            // `FaceGenCache::morph`: the model's `.egm` fits a shape it covers (all of it
            // when the model has more than one), else the shape's own.
            let shaped = face.as_ref().map(|f| {
                let whole = self.egm(&sibling(model, "egm"));
                (f.clone(), whole)
            });
            let mut fitted = 0usize;
            let mut morph = |name: &str, shapes_in_file: usize, pos: &mut [[f32; 3]]| {
                let Some((f, whole)) = shaped.as_ref() else { return };
                let n = pos.len();
                let egm = match whole {
                    Some(e) if n <= e.vertices && (shapes_in_file == 1 || n == e.vertices) => Some(e.clone()),
                    Some(_) => None,
                    None => egm_cached(&mut self.vfs, &shape_sibling(model, name, "egm")).filter(|e| e.vertices == n),
                };
                if let Some(e) = egm {
                    e.apply(pos, &f.fggs, &f.fgga);
                    fitted += 1;
                }
            };
            let read = part_shapes_morphed(&bytes, &self.schema, sk, hat, texture.as_deref(), &mut morph);
            for _ in 0..fitted {
                self.bump("FaceGen shapes morphed");
            }
            match read {
                Ok((mut s, dropped)) => {
                    for _ in 0..dropped {
                        self.bump("shapes with bones the skeleton lacks");
                    }
                    if let Some(keep) = filter {
                        s.retain(|sh| keep(&sh.name));
                    }
                    for sh in s.iter_mut() {
                        sh.source = model.clone();
                    }
                    if let Some(c) = tint {
                        // Only the hair-shader shapes (NVForever: the hair model's, the
                        // head parts' beards and brows).
                        for sh in s.iter_mut().filter(|sh| sh.hair) {
                            for v in sh.colors.iter_mut() {
                                // Hair colour: texture × 2 × HCLR [hypothesis: NVForever actors.md §3].
                                for k in 0..3 {
                                    v[k] = ((v[k] as u32 * c[k] as u32 * 2) / 255).min(255) as u8;
                                }
                            }
                        }
                    }
                    // The part's skin tone goes on its skin shapes when it has any (the race
                    // upper body's underwear keeps its own colour), else on every shape.
                    let any_skin = s.iter().any(|x| x.skin_shader);
                    for sh in s.iter_mut() {
                        // Skin shapes of worn models take the race's skin textures (NVForever
                        // `worn_skin`), and the actor's skin tone with them.
                        let mut mul = if sh.skin_shader || !any_skin { *skin_mul } else { None };
                        if let (Some(sk_info), Some(t)) = (skin, sh.texture.clone()) {
                            match fnv_actor::resolve::worn_skin(Some(&t)) {
                                Some(fnv_actor::resolve::WornSkin::Body) if sk_info.body_texture.is_some() => {
                                    sh.skin = 1;
                                    sh.texture = sk_info.body_texture.clone();
                                    mul = sk_info.body_mul;
                                }
                                Some(fnv_actor::resolve::WornSkin::Hand) if sk_info.hand_texture.is_some() => {
                                    sh.skin = 2;
                                    sh.texture = sk_info.hand_texture.clone();
                                    mul = sk_info.hand_mul;
                                }
                                _ => {}
                            }
                        }
                        if let Some(m) = mul {
                            for v in sh.colors.iter_mut() {
                                for k in 0..3 {
                                    v[k] = (v[k] as f32 * m[k]).round().clamp(0.0, 255.0) as u8;
                                }
                            }
                        }
                    }
                    shapes.extend(s);
                }
                Err(_) => self.bump("part models unreadable"),
            }
        }
        // The open Pip-Boy's arm: the left arm alone (its outfit's sleeves came as a pair, the
        // right one ending where its hand is left out).
        if LEFT_ONLY.load(std::sync::atomic::Ordering::Relaxed) {
            let right = |b: u16| sk.bones.get(b as usize).is_some_and(|x| {
                let n = x.name.replace('_', " ");
                n.contains(" R ") || n.contains("RUpArm")
            });
            for sh in shapes.iter_mut() {
                let side: Vec<bool> = sh.bones.iter().zip(&sh.weights).map(|(b, w)| {
                    let k = (0..4).max_by(|&i, &j| w[i].total_cmp(&w[j])).unwrap_or(0);
                    right(b[k])
                }).collect();
                let tris: Vec<u32> = sh.indices.chunks_exact(3).filter(|t| !t.iter().any(|&i| side.get(i as usize).copied().unwrap_or(false))).flatten().copied().collect();
                sh.indices = tris;
            }
            shapes.retain(|s| !s.indices.is_empty());
        }
        shapes.retain(|s| !s.texture.as_deref().is_some_and(|t| self.skip_textures.iter().any(|k| t.contains(k.as_str()))));
        if !self.keep_textures.is_empty() {
            shapes.retain(|s| s.texture.as_deref().is_some_and(|t| self.keep_textures.iter().any(|k| t.ends_with(k.as_str()))));
        }
        if shapes.is_empty() {
            self.models.insert(key.to_string(), None);
            return None;
        }
        self.write_model(key, sk, &shapes)
    }

    /// Writes the model of `shapes` (bound to `sk`'s bones) as `actors/models/<hash of key>.nvm`.
    pub(crate) fn write_model(&mut self, key: &str, sk: &Skeleton, shapes: &[ActorShape]) -> Option<String> {
        // Palette: the skeleton bones the shapes use.
        let mut palette: Vec<u16> = Vec::new();
        let mut slot: HashMap<u16, u8> = HashMap::new();
        for s in shapes {
            for (bs, ws) in s.bones.iter().zip(&s.weights) {
                for k in 0..4 {
                    if ws[k] > 0.0 && !slot.contains_key(&bs[k]) && palette.len() < fmt::MAX_PALETTE {
                        slot.insert(bs[k], palette.len() as u8);
                        palette.push(bs[k]);
                    }
                }
            }
        }
        let mut file = ModelFile { palette, min: [f32::MAX; 3], max: [f32::MIN; 3], ..Default::default() };
        // The body part of each triangle of each batch, for the sidecar.
        let mut parts: Vec<Vec<u16>> = Vec::new();
        let mut overflow = 0usize;
        let mut tex_index: HashMap<String, u16> = HashMap::new();
        let mut batch_of: HashMap<(u16, u8, u8), usize> = HashMap::new();
        // Head parts with face morphs: (batch, first vertex, vertex count, morph set).
        let mut face_parts: Vec<(usize, usize, usize, String)> = Vec::new();
        for s in shapes {
            let swapped = s.texture.as_deref().map(|t| match &self.texture_swap {
                Some((from, to)) => t.replace(from.as_str(), to.as_str()),
                None => t.to_string(),
            });
            let tex = match swapped.as_deref().and_then(|t| self.texture(t)) {
                Some(name) => *tex_index.entry(name.clone()).or_insert_with(|| {
                    file.textures.push(name);
                    (file.textures.len() - 1) as u16
                }),
                None => u16::MAX,
            };
            let (alpha, aref) = match s.alpha.unwrap_or(Alpha::Opaque) {
                Alpha::Opaque => (0, 0),
                Alpha::Test(t) => (1, t),
                Alpha::Blend => (2, 0),
                Alpha::Add => (4, 0),
            };
            // Unlit shapes keep bit 0x10 (a Securitron's face shows with no light on it); a
            // worn model's skin shapes 0x20 (the body's) or 0x40 (the hands'): drawn in layers,
            // they take the wearer's own skin (`outfits.rs`).
            let alpha = if s.unlit { alpha | 0x10 } else { alpha };
            let alpha = match s.skin {
                1 => alpha | 0x20,
                2 => alpha | 0x40,
                _ => alpha,
            };
            // A dismemberment cap: a batch of its own, not drawn until its part is gone.
            let alpha = if s.cap { alpha | fmt::ALPHA_CAP } else { alpha };
            let n = s.positions.len();
            let key = (tex, alpha, aref);
            let i = match batch_of.get(&key) {
                Some(&i) if file.batches[i].vertices.len() / fmt::VERTEX_BYTES + n <= u16::MAX as usize => i,
                _ => {
                    file.batches.push(ActorBatch { texture: tex, alpha, alpha_ref: aref, vertices: Vec::new(), indices: Vec::new() });
                    parts.push(Vec::new());
                    batch_of.insert(key, file.batches.len() - 1);
                    file.batches.len() - 1
                }
            };
            if !s.source.is_empty() && !s.cap {
                let first = file.batches[i].vertices.len() / fmt::VERTEX_BYTES;
                if let Some(set) = faces::morph_set(self, &s.source, &s.name, n, sk) {
                    face_parts.push((i, first, n, set));
                }
            }
            let b = &mut file.batches[i];
            let base = (b.vertices.len() / fmt::VERTEX_BYTES) as u16;
            for v in 0..n {
                // A bone past the palette's 64 (the shader's limit) goes with its nearest
                // ancestor in the palette: slot 0 (whatever bone came first) stretched those
                // vertices across the body.
                let weights = s.weights[v];
                let mut k_in = 0usize;
                let slots = s.bones[v].map(|bn| match slot.get(&bn) {
                    Some(&k) => {
                        k_in += 1;
                        k
                    }
                    None => {
                        if weights[k_in.min(3)] > 0.0 {
                            overflow += 1;
                        }
                        k_in += 1;
                        let mut x = sk.bones.get(bn as usize).and_then(|b| b.parent);
                        let mut found = 0;
                        for _ in 0..64 {
                            match x {
                                Some(p) => {
                                    if let Some(&k) = slot.get(&(p as u16)) {
                                        found = k;
                                        break;
                                    }
                                    x = sk.bones[p].parent;
                                }
                                None => break,
                            }
                        }
                        found
                    }
                });
                fmt::pack_vertex(&mut b.vertices, s.positions[v], s.normals[v], s.uvs[v], s.colors[v], slots, s.weights[v]);
                for k in 0..3 {
                    file.min[k] = file.min[k].min(s.positions[v][k]);
                    file.max[k] = file.max[k].max(s.positions[v][k]);
                }
            }
            b.indices.extend(s.indices.iter().map(|&i| base + i as u16));
            let tris = s.indices.len() / 3;
            if s.tri_part.len() == tris {
                parts[i].extend_from_slice(&s.tri_part);
            } else {
                parts[i].extend(std::iter::repeat_n(fmt::NO_PART, tris));
            }
        }
        if overflow > 0 {
            self.bump("models past the 64-bone palette (weights moved to an ancestor)");
        }
        let name = format!("{}.nvm", short_hash(key));
        for (b, first, n, set) in face_parts {
            self.face_lines.push(format!("{name} {b} {first} {n} {set}"));
        }
        self.write("models", &name, &file.to_packed());
        // The sidecar: only where something can go (a skinned body: partitions seen).
        if parts.iter().any(|b| b.iter().any(|&p| p != fmt::NO_PART)) {
            let stem = name.trim_end_matches(".nvm");
            self.write("parts", &format!("{stem}.nvp"), &nvv_cooked::actors::PartsFile { batches: parts }.to_packed());
            self.bump("models with body parts");
        }
        self.bump("models");
        self.models.insert(key.to_string(), Some(name.clone()));
        Some(name)
    }
}

/// Models cooked now keep only the left arm's triangles (the open Pip-Boy's arm).
static LEFT_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl Out {
    /// The `.egm` at `path` (parsed once).
    fn egm(&mut self, path: &str) -> Option<std::sync::Arc<fnv_actor::facegen::Egm>> {
        egm_cached(&mut self.vfs, path)
    }
}

/// FaceGen files read so far (`None`: not there).
static EGMS: std::sync::Mutex<Option<HashMap<String, Option<std::sync::Arc<fnv_actor::facegen::Egm>>>>> = std::sync::Mutex::new(None);

fn egm_cached(vfs: &mut nvv_cook::Vfs, path: &str) -> Option<std::sync::Arc<fnv_actor::facegen::Egm>> {
    let mut g = EGMS.lock().unwrap_or_else(|p| p.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    map.entry(path.to_ascii_lowercase()).or_insert_with(|| vfs.read(path).and_then(|b| fnv_actor::facegen::Egm::parse(&b).ok()).map(std::sync::Arc::new)).clone()
}

/// `meshes\a\b.nif` -> `meshes\a\b.<ext>`.
pub(crate) fn sibling(model: &str, ext: &str) -> String {
    match model.rsplit_once('.') {
        Some((stem, _)) => format!("{stem}.{ext}"),
        None => format!("{model}.{ext}"),
    }
}

/// The FaceGen file of one shape of a model: `meshes\a\hairbun.nif`, shape `NoHat` ->
/// `meshes\a\hairbunnohat.<ext>` [observed by NVForever: the hair models].
fn shape_sibling(model: &str, shape: &str, ext: &str) -> String {
    let stem = model.rsplit_once('.').map_or(model, |(stem, _)| stem);
    format!("{stem}{}.{ext}", shape.to_ascii_lowercase())
}

/// An NPC's own face texture: the race's face texture (the level the cooker keeps) with
/// the FaceGen texture offset of the `.egt` beside the head model added texel by texel
/// for `fgts` (NVForever `facegen::add_offset`, which its shader adds), as a DXT1 DDS with
/// its mips in the cooked textures; returns the name the part's texture takes (a path the
/// cooker's texture table knows). The same face for the same inputs is made once.
pub(crate) fn face_texture(out: &mut Out, head_model: &str, base: &str, fgts: &[f64]) -> Option<String> {
    let mut key = format!("facegen|{head_model}|{base}");
    for v in fgts {
        key += &format!("|{:.4}", v);
    }
    // A path as the shapes' textures are written (`nvv_mesh::normalize_texture`).
    let path = format!("textures\\facegen\\{}.dds", short_hash(&key));
    if out.textures.contains_key(&path) {
        return out.textures[&path].as_ref().map(|_| path.clone());
    }
    let made = (|| {
        let egt = fnv_actor::facegen::Egt::parse(&out.vfs.read(&sibling(head_model, "egt"))?).ok()?;
        let bytes = out.vfs.read(base)?;
        let h = fnv_dds::DdsHeader::parse(&bytes).ok()?;
        let f = h.format().ok()?;
        // The level the cooker keeps of an actor's textures (two dropped), within reason.
        let levels = h.levels().max(1);
        let mut offset = h.data_offset();
        let mut pick = None;
        for l in 0..levels {
            let (w, hh) = h.level_dims(l);
            let size = f.level_size(w, hh);
            if l == SKIP_MIPS.min(levels - 1) || (l + 1 == levels) {
                pick = Some((w, hh, bytes.get(offset..offset + size)?.to_vec()));
                break;
            }
            offset += size;
        }
        let (w, hh, data) = pick?;
        let mut rgba = match f.block_bytes() {
            Some(_) => fnv_dds::decode_blocks(f, w, hh, &data)?,
            None => fnv_dds::to_rgba8(f, &data)?,
        };
        let off = egt.offset(fgts, &[]);
        fnv_actor::facegen::add_offset(&mut rgba, w as usize, hh as usize, &off, egt.rows, egt.columns);
        let dds = dxt::dds_dxt1(&rgba, w as usize, hh as usize);
        let name = nvv_cook::hash_name(&key);
        let p = nvv_cooked::texture_path(&out.dir, &name);
        std::fs::create_dir_all(p.parent()?).ok()?;
        std::fs::write(p, dds).ok()?;
        Some(name)
    })();
    if made.is_some() {
        out.bump("FaceGen face textures");
    } else {
        out.bump("FaceGen face textures not made");
    }
    out.textures.insert(path.clone(), made.clone());
    made.map(|_| path)
}

/// One part of an appearance to cook.
pub(crate) struct PartSpec {
    pub(crate) model: String,
    /// Replaces the diffuse texture of every shape (race parts, hair, eyes).
    pub(crate) texture: Option<String>,
    /// Hair colour (HCLR) for hair and head parts.
    pub(crate) tint: Option<[u8; 3]>,
    /// The actor's skin tone as a colour factor (head, upper body, hands).
    pub(crate) skin_mul: Option<[f32; 3]>,
    /// Which shapes (by name) are kept; all without one (the first-person arms keep only
    /// the sleeves of an outfit).
    pub(crate) filter: Option<fn(&str) -> bool>,
}

/// An NPC's skin: the race's skin textures and the actor's skin tone per area.
#[derive(Clone, Default)]
pub(crate) struct Skin {
    /// The NPC's FaceGen shape coefficients (its own and its race's, NVForever's
    /// `shape_facegen(true)`), for every part with an `.egm`.
    pub(crate) shape: Option<fnv_actor::records::FaceGen>,
    pub(crate) body_texture: Option<String>,
    pub(crate) hand_texture: Option<String>,
    pub(crate) head_mul: Option<[f32; 3]>,
    pub(crate) body_mul: Option<[f32; 3]>,
    pub(crate) hand_mul: Option<[f32; 3]>,
}

/// Mean colour (0-255) of a DDS's top level, from its DXT colour blocks (DXT1, DXT3, DXT5).
fn dds_mean(bytes: &[u8]) -> Option<[f32; 3]> {
    if bytes.len() < 128 || &bytes[0..4] != b"DDS " {
        return None;
    }
    let u32_at = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
    let (h, w) = (u32_at(12) as usize, u32_at(16) as usize);
    let fourcc = &bytes[84..88];
    let block = match fourcc {
        b"DXT1" => 8,
        b"DXT3" | b"DXT5" => 16,
        _ => return None,
    };
    let blocks = w.div_ceil(4) * h.div_ceil(4);
    let data = bytes.get(128..128 + blocks * block)?;
    let rgb = |c: u16| [((c >> 11) & 31) as f32 * 255.0 / 31.0, ((c >> 5) & 63) as f32 * 255.0 / 63.0, (c & 31) as f32 * 255.0 / 31.0];
    let mut sum = [0f64; 3];
    for b in data.chunks_exact(block) {
        let cb = &b[block - 8..];
        let (c0, c1) = (u16::from_le_bytes([cb[0], cb[1]]), u16::from_le_bytes([cb[2], cb[3]]));
        let (a, z) = (rgb(c0), rgb(c1));
        let pal = if c0 > c1 || block == 16 {
            [a, z, std::array::from_fn(|k| (2.0 * a[k] + z[k]) / 3.0), std::array::from_fn(|k| (a[k] + 2.0 * z[k]) / 3.0)]
        } else {
            [a, z, std::array::from_fn(|k| (a[k] + z[k]) / 2.0), [0.0; 3]]
        };
        let idx = u32::from_le_bytes([cb[4], cb[5], cb[6], cb[7]]);
        for p in 0..16 {
            let c = pal[((idx >> (2 * p)) & 3) as usize];
            for k in 0..3 {
                sum[k] += c[k] as f64;
            }
        }
    }
    let n = (blocks * 16) as f64;
    Some(sum.map(|s| (s / n) as f32))
}

/// The colour factor a FaceGen texture morph (`egt`, with the actor's FGTS) makes of a
/// texture on average: (mean + mean offset) / mean, per channel, held to 0.4..1.6. An
/// approximation of adding the offset image to the texture (NVForever `facegen::add_offset`)
/// until per-actor face textures are cooked.
fn tone(out: &mut Out, egt_path: &str, texture: Option<&str>, fgts: &[f64]) -> Option<[f32; 3]> {
    let egt = fnv_actor::facegen::Egt::parse(&out.vfs.read(egt_path)?).ok()?;
    let mean = dds_mean(&out.vfs.read(texture?)?)?;
    let off = egt.offset(fgts, &[]);
    let n = off.len().max(1) as f32;
    let mut m = [0f32; 3];
    for o in &off {
        for k in 0..3 {
            m[k] += o[k] / n;
        }
    }
    if std::env::var("NVV_DEBUG_SKIN").is_ok() {
        eprintln!("tone {egt_path}: texture mean {mean:?}, offset mean {m:?}, {} texels, scale0 {:?}", off.len(), egt.modes.first().map(|m| m.0));
    }
    Some(std::array::from_fn(|k| ((mean[k] + m[k]) / mean[k].max(1.0)).clamp(0.4, 1.6)))
}

/// An NPC's skin textures and tones: its own FGTS. NVForever adds the race's (`skin_fgts(true)`,
/// actors.md §4.2); with this mean-colour approximation that turns Easy Pete's face almost black
/// (mean offset −85 against −21…−30 for his own values), so the race's are left out here
/// (`NVV_SKIN_RACE` puts them back).
pub(crate) fn skin_of(out: &mut Out, a: &fnv_actor::Appearance) -> Skin {
    let mut s = Skin { body_texture: a.body_texture.clone(), hand_texture: a.hand_texture.clone(), ..Default::default() };
    let Some(fgts) = a.skin_fgts(std::env::var("NVV_SKIN_RACE").is_ok()) else { return s };
    if let Some(head) = a.parts.iter().find(|p| p.role == "head:head") {
        let egt = head.model.trim_end_matches(".nif").to_string() + ".egt";
        s.head_mul = tone(out, &egt, head.texture.as_deref(), &fgts);
    }
    if let Some(body_egt) = a.body_egt.as_deref() {
        let body_egt = fnv_actor::resolve::mesh_path(body_egt);
        s.body_mul = tone(out, &body_egt, a.body_texture.as_deref(), &fgts);
        if let Some(h) = fnv_actor::resolve::hand_egt(&body_egt, true) {
            s.hand_mul = tone(out, &h, a.hand_texture.as_deref(), &fgts);
        }
    }
    if s.head_mul.is_some() {
        out.bump("skin tones");
    }
    s
}

/// A record's FULL name (in the cook's code page), following its template.
fn full_name(lo: &LoadOrder, id: u32) -> Option<String> {
    let mut id = id;
    for _ in 0..10 {
        let (pi, rec) = fnv_world::fields::winner(lo, id)?;
        let subs = rec.subrecords().ok()?;
        if let Some(f) = subs.iter().find(|x| &x.sig == b"FULL") {
            let t = nvv_cooked::text::decode_z(&f.data);
            if !t.trim().is_empty() {
                return Some(t);
            }
        }
        // A leveled list (a template's often is) has no name: its first entry's (LVLO's
        // reference at bytes 4-8), as its entries share one ("Powder Ganger" for
        // VSpawnSpecialGangerGS01, whose editor ID showed: device log 2026-11-29).
        let next = if &rec.header.sig == b"LVLN" || &rec.header.sig == b"LVLC" {
            subs.iter().find(|x| &x.sig == b"LVLO").and_then(|x| x.data.get(4..8).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])))
        } else {
            subs.iter().find(|x| &x.sig == b"TPLT").and_then(|x| x.data.get(0..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])))
        }?;
        id = fnv_world::fields::global(lo, pi, next)?;
    }
    None
}

/// What combat needs of an actor base.
#[derive(Clone, Copy, Debug)]
struct CombatStats {
    health: i32,
    damage: i32,
    aggression: u8,
    aggro_radius: u32,
}

/// Health, attack damage and aggression of an actor base, following its template (TPLT, when
/// it names an NPC_ or CREA) for what it lacks [documented: xEdit field layouts]: NPC_ DATA
/// base health (i32) and S.P.E.C.I.A.L. (bytes 4-10), CREA DATA health (i16 at 4) and damage
/// (i16 at 8), AIDT aggression (byte 0), aggro radius behaviour (byte 15) and radius (u32 at
/// 16). An NPC's health is taken as base health + Endurance × 20 [hypothesis: the game's
/// formula also adds a level term].
/// Creature sound types written to `sounds.txt` (CREA CSDT: 6 Attack, 7 Hit, 8 Death
/// [documented: xEdit's CREA definition]).
const SOUND_TYPES: [(u32, &str); 3] = [(6, "attack"), (7, "hit"), (8, "death")];

/// A creature's sounds of [`SOUND_TYPES`]: (type, SOUN) from its CSDT/CSDI pairs, or those of
/// the creature its CSCR names (and so on, a few steps).
fn creature_sounds(lo: &LoadOrder, base: u32) -> Vec<(u32, u32)> {
    let mut id = base;
    for _ in 0..4 {
        let Some((pi, rec)) = fnv_world::fields::winner(lo, id) else { break };
        if &rec.header.sig != b"CREA" {
            break;
        }
        let Ok(subs) = rec.subrecords() else { break };
        let u32_of = |d: &[u8]| d.get(0..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let mut out = Vec::new();
        let mut kind: Option<u32> = None;
        for s in &subs {
            match &s.sig {
                b"CSDT" => {
                    kind = u32_of(&s.data);
                    if std::env::var("NVV_DEBUG_SOUND").is_ok() {
                        eprintln!("CREA {id:08X} CSDT {kind:?}");
                    }
                }
                b"CSDI" => {
                    if let (true, Some(k), Some(g)) = (std::env::var("NVV_DEBUG_SOUND").is_ok(), kind, u32_of(&s.data).and_then(|f| fnv_world::fields::global(lo, pi, f))) {
                        let fnam = fnv_world::fields::winner(lo, g).and_then(|(_, r)| r.subrecords().ok()?.iter().find(|x| &x.sig == b"FNAM").map(|x| String::from_utf8_lossy(&x.data).to_string()));
                        eprintln!("CREA {id:08X} kind {k} -> {fnam:?}");
                    }
                    if let (Some(k), Some(f)) = (kind, u32_of(&s.data)) {
                        if SOUND_TYPES.iter().any(|t| t.0 == k) {
                            if let Some(g) = fnv_world::fields::global(lo, pi, f) {
                                out.push((k, g));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if !out.is_empty() {
            return out;
        }
        let Some(next) = subs.iter().find(|s| &s.sig == b"CSCR").and_then(|s| u32_of(&s.data)).and_then(|f| fnv_world::fields::global(lo, pi, f)) else { break };
        id = next;
    }
    Vec::new()
}

/// A sound record's files, cooked: its FNAM under `sound\` is a file, or a folder whose
/// files the game picks from at random [documented: xEdit's SOUN; observed: the creature
/// sounds name folders]. Returns `min max file,file,...` (attenuation distances from SNDD:
/// bytes 0 and 1, × 5 and × 100 [documented: xEdit]).
pub(crate) fn sound_files(lo: &LoadOrder, out: &mut Out, soun: u32, cache: &mut HashMap<u32, Option<String>>, listing: &[String]) -> Option<String> {
    if let Some(c) = cache.get(&soun) {
        return c.clone();
    }
    if std::env::var("NVV_DEBUG_SOUND").is_ok() {
        eprintln!("SOUN {soun:08X} winner {:?}", fnv_world::fields::winner(lo, soun).map(|(p, r)| (p, String::from_utf8_lossy(&r.header.sig).to_string())));
    }
    let found = (|| {
        let (_, rec) = fnv_world::fields::winner(lo, soun)?;
        let subs = rec.subrecords().ok()?;
        if std::env::var("NVV_DEBUG_SOUND").is_ok() {
            eprintln!("SOUN {soun:08X} {:?}: {:?}", String::from_utf8_lossy(&rec.header.sig), subs.iter().map(|s| String::from_utf8_lossy(&s.sig).to_string()).collect::<Vec<_>>());
        }
        let fnam = subs.iter().find(|s| &s.sig == b"FNAM")?;
        let name: String = fnam.data.split(|&b| b == 0).next()?.iter().map(|&b| b as char).collect::<String>().to_ascii_lowercase().replace('/', "\\");
        let (min, max) = subs.iter().find(|s| &s.sig == b"SNDD").map_or((100.0, 2000.0), |s| (s.data.first().copied().unwrap_or(20) as f32 * 5.0, s.data.get(1).copied().unwrap_or(20) as f32 * 100.0));
        let path = format!("sound\\{name}");
        if std::env::var("NVV_DEBUG_SOUND").is_ok() {
            eprintln!("SOUN {soun:08X}: {path} ({} listed)", listing.len());
        }
        let files: Vec<String> = if name.ends_with(".wav") || name.ends_with(".ogg") {
            vec![path]
        } else {
            let folder = if path.ends_with('\\') { path } else { path + "\\" };
            // Files directly in the folder.
            listing.iter().filter(|p| p.starts_with(&folder) && !p[folder.len()..].contains('\\')).cloned().collect()
        };
        let mut cooked = Vec::new();
        for f in files.iter().take(6) {
            // A file named .wav that the archives hold as .ogg (or the other way): the
            // engine takes the other [observed: MUSDeath names fx\mus\mus_death.wav,
            // Fallout - Sound.bsa holds mus_death.ogg].
            let other = f.strip_suffix(".wav").map(|s| format!("{s}.ogg")).or_else(|| f.strip_suffix(".ogg").map(|s| format!("{s}.wav")));
            let (f, bytes) = match out.vfs.read(f) {
                Some(b) => (f.clone(), b),
                None => match other.and_then(|o| out.vfs.read(&o).map(|b| (o, b))) {
                    Some(x) => x,
                    None => continue,
                },
            };
            let f = &f;
            let h = nvv_cook::hash_name(f).trim_end_matches(".dds").to_string();
            let ext = if f.ends_with(".ogg") { "ogg" } else { "wav" };
            let rel = format!("{h}.{ext}");
            let dir = out.dir.join("sound");
            std::fs::create_dir_all(&dir).ok()?;
            std::fs::write(dir.join(&rel), bytes).ok()?;
            cooked.push(rel);
        }
        (!cooked.is_empty()).then(|| format!("{min:.0} {max:.0} {}", cooked.join(",")))
    })();
    cache.insert(soun, found.clone());
    found
}

fn combat_stats(lo: &LoadOrder, base: u32, sig: &[u8; 4]) -> CombatStats {
    let mut st = CombatStats { health: if sig == b"ACHR" { 100 } else { 50 }, damage: 5, aggression: 0, aggro_radius: 0 };
    let mut kind: Option<u8> = None;
    let (mut got_data, mut got_ai) = (false, false);
    let mut id = base;
    for _ in 0..10 {
        let Some((pi, rec)) = fnv_world::fields::winner(lo, id) else { break };
        let Ok(subs) = rec.subrecords() else { break };
        let find = |s: &[u8; 4]| subs.iter().find(|x| &x.sig == s).map(|x| x.data.to_vec());
        let i32_at = |d: &[u8], o: usize| d.get(o..o + 4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let i16_at = |d: &[u8], o: usize| d.get(o..o + 2).map(|b| i16::from_le_bytes([b[0], b[1]]) as i32);
        if !got_data {
            if let Some(d) = find(b"DATA") {
                if &rec.header.sig == b"NPC_" {
                    if let Some(h) = i32_at(&d, 0) {
                        let end = d.get(6).copied().unwrap_or(5) as i32;
                        st.health = (h + end * 20).max(1);
                        got_data = true;
                    }
                } else if &rec.header.sig == b"CREA" {
                    kind = d.first().copied();
                    if let (Some(h), Some(dmg)) = (i16_at(&d, 4), i16_at(&d, 8)) {
                        st.health = h.max(1);
                        st.damage = dmg.max(1);
                        got_data = true;
                    }
                }
            }
        }
        if !got_ai {
            if let Some(d) = find(b"AIDT") {
                st.aggression = d.first().copied().unwrap_or(0);
                if d.get(15).copied().unwrap_or(0) != 0 {
                    st.aggro_radius = d.get(16..20).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                }
                got_ai = true;
            }
        }
        if got_data && got_ai {
            break;
        }
        let Some(t) = find(b"TPLT").and_then(|d| d.get(0..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))) else { break };
        match fnv_world::fields::global(lo, pi, t) {
            Some(g) if fnv_world::fields::winner(lo, g).is_some_and(|(_, r)| &r.header.sig == b"NPC_" || &r.header.sig == b"CREA") => id = g,
            _ => break,
        }
    }
    // Written as aggression towards the player: only creatures of the wild kinds (CREA DATA
    // type Animal 0, Mutated Animal 1, Mutated Insect 2, Abomination 3, Feral Ghoul 5, Giant 7
    // [documented: xEdit]) attack on sight when Aggressive or worse; robots, super mutants and
    // people keep to themselves until the game's factions are in [hypothesis: a stand-in for
    // the faction rules; Victor, Goodsprings' securitron, is Aggressive by AIDT].
    if sig != b"ACRE" || !matches!(kind, Some(0 | 1 | 2 | 3 | 5 | 7)) {
        st.aggression = 0;
    }
    st
}

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, data, cooked] = args.as_slice() {
        if flag == "--lockpick-material" {
            let mut vfs = nvv_cook::Vfs::open(Path::new(data), &[nvv_cooked::game_profile::read(Path::new(cooked)).master()]);
            let source = "textures\\terminals\\lockinterface01.dds";
            let bytes = vfs.read(source).expect("lock material in the player's game archives");
            let output = Path::new(cooked).join("ui");
            std::fs::create_dir_all(&output).expect("create the cooked ui directory");
            std::fs::write(output.join("lock_material.dds"), bytes).expect("write the lock material");
            println!("Cooked {source} into {}", output.display());
            return;
        }
    }
    let near: Option<(f32, f32, f32)> = args.iter().position(|a| a == "--near").and_then(|i| {
        let v: Vec<f32> = args.get(i + 1)?.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        args.drain(i..i + 2);
        (v.len() == 3).then(|| (v[0], v[1], v[2]))
    });
    let footsteps_only = args.iter().position(|a| a == "--footsteps").map(|i| args.remove(i)).is_some();
    let loot_only = args.iter().position(|a| a == "--loot").map(|i| args.remove(i)).is_some();
    let furniture_only = args.iter().position(|a| a == "--furniture").map(|i| args.remove(i)).is_some();
    let loose_only = args.iter().position(|a| a == "--loose").map(|i| args.remove(i)).is_some();
    let opening_only = args.iter().position(|a| a == "--opening").map(|i| args.remove(i)).is_some();
    let arms_only = args.iter().position(|a| a == "--arms").map(|i| args.remove(i)).is_some();
    let pipboy_only = args.iter().position(|a| a == "--pipboy").map(|i| args.remove(i)).is_some();
    let explosion_fx = args.iter().position(|a| a == "--explosion-fx").map(|i| args.remove(i)).is_some();
    let weapons_all = args.iter().position(|a| a == "--weapons").map(|i| args.remove(i)).is_some();
    let scopes_only = args.iter().position(|a| a == "--scopes").map(|i| args.remove(i)).is_some();
    let thirdperson_only = args.iter().position(|a| a == "--thirdperson-animations").map(|i| args.remove(i)).is_some();
    let creature_attacks_only = args.iter().position(|a| a == "--creature-attacks").map(|i| args.remove(i)).is_some();
    let imads_only = args.iter().position(|a| a == "--imads").map(|i| args.remove(i)).is_some();
    let idles_only = args.iter().position(|a| a == "--idles").map(|i| args.remove(i)).is_some();
    let soun_only = args.iter().position(|a| a == "--soun").map(|i| args.remove(i)).is_some();
    let objects_only = args.iter().position(|a| a == "--objects").map(|i| args.remove(i)).is_some();
    let lockpick_only = args.iter().position(|a| a == "--lockpick").map(|i| args.remove(i)).is_some();
    let spawns_only = args.iter().position(|a| a == "--spawns").map(|i| args.remove(i)).is_some();
    let gore_only = args.iter().position(|a| a == "--gore").map(|i| args.remove(i)).is_some();
    let destruct_only = args.iter().position(|a| a == "--destruct").map(|i| args.remove(i)).is_some();
    let calls_names: Option<String> = args.iter().position(|a| a == "--calls").and_then(|i| {
        let v = args.get(i + 1)?.clone();
        args.drain(i..i + 2);
        Some(v)
    });
    let weatherfx_only = args.iter().position(|a| a == "--weatherfx").map(|i| args.remove(i)).is_some();
    let creator_only = args.iter().position(|a| a == "--creator").map(|i| args.remove(i)).is_some();
    let weapon: Option<String> = args.iter().position(|a| a == "--weapon").and_then(|i| {
        let v = args.get(i + 1)?.clone();
        args.drain(i..i + 2);
        Some(v)
    });
    let firstperson: Option<String> = args.iter().position(|a| a == "--firstperson").and_then(|i| {
        let v = args.get(i + 1)?.clone();
        args.drain(i..i + 2);
        Some(v)
    });
    if args.len() < 5 {
        eprintln!("usage: nvv-actors <Data dir> <ESM schema dir> <NIF schema dir> <cooked dir> [--near X,Y,R | --weapon EDID | --weapons | --firstperson EDID | --footsteps | --loot | --arms | --pipboy | --creature-attacks] <plugin>...");
        std::process::exit(2);
    }
    let data = PathBuf::from(&args[0]);
    let t0 = Instant::now();
    let schema = Schema::load_dir(Path::new(&args[1])).expect("ESM schema");
    let nif_schema = fnv_nif::schema::Schema::load_dir(Path::new(&args[2])).expect("NIF schema");
    let out_dir = PathBuf::from(&args[3]);
    let names: Vec<&str> = args[4..].iter().map(|s| s.as_str()).collect();
    nvv_cooked::game_profile::set(nvv_cooked::game_profile::Game::from_plugins(&names));
    if creature_attacks_only {
        let mut out = Out {
            dir: out_dir,
            vfs: nvv_cook::Vfs::open(&data, &names),
            schema: nif_schema,
            skeletons: HashMap::new(),
            models: HashMap::new(),
            anims: HashMap::new(),
            clip_keys: HashMap::new(),
            textures: HashMap::new(),
            stats: BTreeMap::new(),
            skip_textures: Vec::new(),
            keep_textures: Vec::new(),
            texture_swap: None,
            face_sets: HashMap::new(),
            face_lines: Vec::new(),
        };
        let (rigs, clips) = creature_attacks::cook(&mut out).expect("creature attack clips");
        println!("creature attacks: {clips} clips with a Hit key on {rigs} skeletons");
        return;
    }
    let plugins: Vec<Plugin> = names.iter().map(|n| Plugin::open(data.join(n)).expect("plugin")).collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    if explosion_fx {
        let forms = fnv_combat::CombatForms::build(&lo, &schema);
        let mut vfs = nvv_cook::Vfs::open(&data, &names);
        blastfx::cook(&forms, &nif_schema, &mut vfs, &out_dir).expect("cook explosion particles");
        return;
    }
    if imads_only {
        // The image space modifiers (IMAD), for the Vita's own player of them
        // (`newvitas` src/imods.rs): what the game plays when the player is hit (GetHit
        // 0x162), an explosion in the face, a concussion, and those scripts apply (the
        // opening's wake-up). Written to `ui/imads.txt`.
        let text = imads::cook(&lo);
        std::fs::create_dir_all(out_dir.join("ui")).unwrap();
        std::fs::write(out_dir.join("ui").join("imads.txt"), &text).unwrap();
        println!("imads: {} records", text.lines().filter(|l| l.starts_with("imad ")).count());
        // The blood the original puts on the screen when the player is hurt, and scripts
        // with TriggerScreenSplatter: its settings and its splats.
        let mut vfs = nvv_cook::Vfs::open(&data, &names);
        println!("{}", imads::cook_screen_blood(&lo, &mut vfs, &out_dir.join("ui")));
        return;
    }
    if weatherfx_only {
        let mut out = Out {
            dir: out_dir.clone(),
            vfs: nvv_cook::Vfs::open(&data, &names),
            schema: nif_schema,
            skeletons: HashMap::new(),
            models: HashMap::new(),
            anims: HashMap::new(),
            clip_keys: HashMap::new(),
            textures: HashMap::new(),
            stats: BTreeMap::new(),
            skip_textures: Vec::new(),
            keep_textures: Vec::new(),
            texture_swap: None,
            face_sets: HashMap::new(),
            face_lines: Vec::new(),
        };
        println!("{}", weatherfx::cook(&lo, &schema, &mut out));
        return;
    }
    if soun_only {
        // The sounds scripts play: `sound/script_sounds.txt` and their files.
        let mut out = Out {
            dir: out_dir.clone(),
            vfs: nvv_cook::Vfs::open(&data, &names),
            schema: nif_schema,
            skeletons: HashMap::new(),
            models: HashMap::new(),
            anims: HashMap::new(),
            clip_keys: HashMap::new(),
            textures: HashMap::new(),
            stats: BTreeMap::new(),
            skip_textures: Vec::new(),
            keep_textures: Vec::new(),
            texture_swap: None,
            face_sets: HashMap::new(),
            face_lines: Vec::new(),
        };
        let t = Instant::now();
        println!("{} in {:.1} s", scriptsounds::cook(&lo, &mut out), t.elapsed().as_secs_f32());
        return;
    }
    if idles_only {
        // The idle tree's clips (IDLE records) for what the game asks actors to play:
        // `actors/idles.txt` and the clips in `actors/anims`.
        let mut out = Out {
            dir: out_dir.clone(),
            vfs: nvv_cook::Vfs::open(&data, &names),
            schema: nif_schema,
            skeletons: HashMap::new(),
            models: HashMap::new(),
            anims: HashMap::new(),
            clip_keys: HashMap::new(),
            textures: HashMap::new(),
            stats: BTreeMap::new(),
            skip_textures: Vec::new(),
            keep_textures: Vec::new(),
            texture_swap: None,
            face_sets: HashMap::new(),
            face_lines: Vec::new(),
        };
        let t = Instant::now();
        println!("{} in {:.1} s; {:?}", idles::cook(&lo, &schema, &mut out), t.elapsed().as_secs_f32(), out.stats);
        return;
    }
    if pipboy_only {
        // The Pip-Boy on the player's arm, for baking the open Pip-Boy's picture: the
        // first-person skeleton, the arm model, its raising clip (`pipboy.kf`).
        let mut out = Out {
            dir: out_dir.clone(),
            vfs: nvv_cook::Vfs::open(&data, &names),
            schema: nif_schema,
            skeletons: HashMap::new(),
            models: HashMap::new(),
            anims: HashMap::new(),
            clip_keys: HashMap::new(),
            textures: HashMap::new(),
            stats: BTreeMap::new(),
            skip_textures: Vec::new(),
            keep_textures: Vec::new(),
            texture_swap: None,
            face_sets: HashMap::new(),
            face_lines: Vec::new(),
        };
        let skel = "meshes\\characters\\_1stperson\\skeleton.nif";
        let Some((skel_name, sk)) = out.skeleton(skel) else {
            eprintln!("pipboy: no {skel}");
            std::process::exit(1);
        };
        let mut parts = vec![
            PartSpec { model: "meshes\\pipboy3000\\pipboyarm.nif".into(), texture: None, tint: None, skin_mul: None, filter: None },
        ];
        // The player's arm under the Pip-Boy (the arm model is the Pip-Boy alone).
        {
            let actors = ActorForms::build(&lo, &schema);
            let forms = FormStore::build(&lo, &schema);
            let resolver = Resolver { actors: &actors, forms: &forms };
            // The arm itself: the outfit's sleeves and the skin under them, and the hand.
            let hand = firstperson::arm_parts(&actors, &resolver, &mut out);
            eprintln!("pipboy: {} arm part(s): {:?}", hand.len(), hand.iter().map(|h| h.model.as_str()).collect::<Vec<_>>());
            parts.extend(hand);
        }
        if std::env::var("NVV_DEBUG_PARTS").is_ok() {
            for pt in &parts {
                let bytes = out.vfs.read(&pt.model).expect("part");
                let (shapes, dropped) = part_shapes(&bytes, &out.schema, &sk, false, None).expect("shapes");
                eprintln!("{}: {} shapes, {dropped} dropped", pt.model, shapes.len());
                let file = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)).expect("nif");
                let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
                for o in fnv_nif::scene::scene_objects(&file, &dec) {
                    if o.is_node || o.type_name.contains("Camera") {
                        eprintln!("  node {} {:?} parent {:?} at {:?}", o.type_name, o.name, o.parent, o.transform.translation);
                    }
                }
                for s in &shapes {
                    let mut used: std::collections::BTreeMap<u16, usize> = Default::default();
                    for (b, w) in s.bones.iter().zip(&s.weights) {
                        for k in 0..4 {
                            if w[k] > 0.0 {
                                *used.entry(b[k]).or_default() += 1;
                            }
                        }
                    }
                    let names: Vec<String> = used.iter().map(|(b, n)| format!("{}:{n}", sk.bones[*b as usize].name)).collect();
                    let (mut u0, mut v0, mut u1, mut v1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                    for uv in &s.uvs {
                        u0 = u0.min(uv[0]); v0 = v0.min(uv[1]); u1 = u1.max(uv[0]); v1 = v1.max(uv[1]);
                    }
                    eprintln!("  {:?} {} verts, uv {u0:.3},{v0:.3} .. {u1:.3},{v1:.3}, bones {}", s.texture, s.positions.len(), names.join(" "));
                }
            }
        }
        // The screen's own glow and glare are left out: the screen shows the menu, drawn by
        // the game over a dark glass.
        out.skip_textures = vec!["pipboy3000\\screen".into(), "effects\\fxwhite".into(), "pipboybtnglow".into()];
        // The PC game shows the PC textures (the labels above the buttons) [observed: the
        // user's screenshot of the retail game].
        out.texture_swap = Some(("\\xbox\\".into(), "\\pc\\".into()));
        if let Some(b) = out.vfs.read("textures\\pipboy3000\\pipboybtnglow01.dds") {
            std::fs::create_dir_all(out_dir.join("ui")).ok();
            std::fs::write(out_dir.join("ui").join("pipboy_btnglow.dds"), b).ok();
        }
        LEFT_ONLY.store(true, std::sync::atomic::Ordering::Relaxed);
        let model = out.model("pipboy|arm|noscreen|pc|leftarm", &sk, &parts, false, None);
        LEFT_ONLY.store(false, std::sync::atomic::Ordering::Relaxed);
        // The glass alone (its outline masks the screen drawn over the picture).
        out.skip_textures.clear();
        out.keep_textures = vec!["screen.dds".into()];
        let glass = out.model("pipboy|glass", &sk, &parts, false, None);
        let folder = "meshes\\characters\\_1stperson\\locomotion\\male";
        let anim = out.clip(folder, "pipboy", &[format!("{folder}\\pipboy.kf")], &sk);
        let text = format!("skeleton {skel_name}\nmodel {}\nglass {}\nanim {}\nbones {}\n", model.clone().unwrap_or("-".into()), glass.clone().unwrap_or("-".into()), anim.clone().unwrap_or("-".into()), sk.bones.iter().map(|b| b.name.replace(' ', "_")).collect::<Vec<_>>().join(","));
        std::fs::create_dir_all(out_dir.join(fmt::ACTOR_DIR)).unwrap();
        std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("pipboy.txt"), &text).unwrap();
        println!("pipboy: skeleton {skel_name} ({} bones), model {model:?}, clip {anim:?}; {:?}", sk.bones.len(), out.stats);
        return;
    }
    if footsteps_only {
        let mut out = Out {
            dir: out_dir.clone(),
            vfs: nvv_cook::Vfs::open(&data, &names),
            schema: nif_schema,
            skeletons: HashMap::new(),
            models: HashMap::new(),
            anims: HashMap::new(),
            clip_keys: HashMap::new(),
            textures: HashMap::new(),
            stats: BTreeMap::new(),
            skip_textures: Vec::new(),
            keep_textures: Vec::new(),
            texture_swap: None,
            face_sets: HashMap::new(),
            face_lines: Vec::new(),
        };
        let listing = out.vfs.list("sound\\fx\\");
        match footsteps::cook(&lo, &mut out, &listing) {
            Ok(t) => print!("{t}"),
            Err(e) => {
                eprintln!("footsteps: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(edid) = weapon {
        let mut out = Out {
            dir: out_dir.clone(),
            vfs: nvv_cook::Vfs::open(&data, &names),
            schema: nif_schema,
            skeletons: HashMap::new(),
            models: HashMap::new(),
            anims: HashMap::new(),
            clip_keys: HashMap::new(),
            textures: HashMap::new(),
            stats: BTreeMap::new(),
            skip_textures: Vec::new(),
            keep_textures: Vec::new(),
            texture_swap: None,
            face_sets: HashMap::new(),
            face_lines: Vec::new(),
        };
        let listing = out.vfs.list("sound\\fx\\");
        match weapon::cook(&lo, &schema, &mut out, &edid, &listing) {
            Ok(t) => print!("{t}"),
            Err(e) => {
                eprintln!("weapon: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if weapons_all || thirdperson_only || scopes_only {
        // Every weapon the player can hold: the 9mm pistol and the guns the hostile actors
        // carry (`actors/arms.txt`), each into `weapon/<id>.txt` (its numbers, model, sounds
        // and the player's clips for it), listed in `weapon/list.txt`.
        let mut out = Out {
            dir: out_dir.clone(),
            vfs: nvv_cook::Vfs::open(&data, &names),
            schema: nif_schema,
            skeletons: HashMap::new(),
            models: HashMap::new(),
            anims: HashMap::new(),
            clip_keys: HashMap::new(),
            textures: HashMap::new(),
            stats: BTreeMap::new(),
            skip_textures: Vec::new(),
            keep_textures: Vec::new(),
            texture_swap: None,
            face_sets: HashMap::new(),
            face_lines: Vec::new(),
        };
        let combat = fnv_combat::CombatForms::build(&lo, &schema);
        if scopes_only {
            print!("{}", scopes::cook(&combat, &mut out));
            return;
        }
        if thirdperson_only {
            print!("{}", firstperson::cook_locomotion(&mut out).expect("cook third-person locomotion"));
            let mut updated = 0;
            for (id, w) in &combat.weapons {
                let path = out_dir.join("weapon").join(format!("{:08X}.txt", id.0));
                let Ok(old) = std::fs::read_to_string(&path) else { continue };
                let clips = firstperson::thirdperson_action_clips(&mut out, w);
                let mut text = String::new();
                for line in old.lines() {
                    let key = line.split_once(' ').map_or(line, |(k, _)| k);
                    if !firstperson::THIRD_PERSON_ACTIONS.contains(&key) {
                        text.push_str(line);
                        text.push('\n');
                    }
                }
                text.push_str(&clips);
                if old != text {
                    std::fs::write(&path, text).expect("update weapon animation manifest");
                    updated += 1;
                }
            }
            println!("Third-person animation manifests updated: {updated}");
            return;
        }
        let listing = out.vfs.list("sound\\fx\\");
        // NVV_LIST_PROJ=1: the weapons whose shots fly (not hitscan), explode or are thrown.
        if std::env::var("NVV_LIST_PROJ").is_ok() {
            for (id, w) in &combat.weapons {
                let chain = combat.chain_with(*id, w, None);
                let p = chain.projectile.and_then(|p| combat.projectiles.get(&p));
                let hitscan = p.is_some_and(|p| p.flags.iter().any(|f| f == "Hitscan"));
                let thrown = w.anim_type.as_deref().is_some_and(|a| a.contains("Thrown") || a.contains("Grenade") || a.contains("Mine"));
                if (p.is_some() && !hitscan) || chain.explosion.is_some() || thrown {
                    println!(
                        "{:08X} {:40} {:28} anim {:?} proj {:?} {:?} speed {:.0} grav {:.2} expl {:?}",
                        id.0,
                        w.edid.clone().unwrap_or_default(),
                        w.name.clone().unwrap_or_default(),
                        w.anim_type,
                        p.and_then(|p| p.edid.clone()),
                        p.and_then(|p| p.kind.clone()),
                        p.map_or(0.0, |p| p.speed),
                        p.map_or(0.0, |p| p.gravity),
                        chain.explosion.and_then(|e| combat.explosions.get(&e)).map(|e| (e.edid.clone(), e.damage, e.radius))
                    );
                }
            }
            return;
        }
        let mut ids: Vec<FormId> = combat.by_edid("WeapNV9mmPistol").into_iter().collect();
        let arms = std::fs::read_to_string(out_dir.join(fmt::ACTOR_DIR).join("arms.txt")).unwrap_or_default();
        for l in arms.lines().filter_map(|l| l.strip_prefix("weapon ")) {
            if let Some(id) = l.split_whitespace().next().and_then(|h| u32::from_str_radix(h, 16).ok()) {
                if !ids.contains(&FormId(id)) {
                    ids.push(FormId(id));
                }
            }
        }
        // The pre-order packs' guns, which the game gives at the start (ClassicPack's
        // Weathered 10mm Pistol and its kin; observed in NVForever's new game, 2026-11-28).
        // And the weapons whose shots fly or blow up, and those thrown: grenades, dynamite,
        // the launchers, plasma and fire, spears, hatchets and knives (mines wait).
        let flying = [
            "WeapGrenadeFrag",
            "WeapGrenadePulse",
            "WeapGrenadePlasma",
            "WeapNVDynamite",
            "WeapNVLongFuseDynamite",
            "WeapMissileLauncher",
            "WeapFatman",
            "WeapNVGrenadeLauncher",
            "WeapNVGrenadeRifle",
            "WeapNVGrenadeMachinegun",
            "WeapPlasmaPistol",
            "WeapPlasmaRifle",
            "WeapNVPlasmaDefender",
            "WeapNVPlasmaCaster",
            "WeapNVIncinerator",
            "WeapNVThrowingSpear",
            "WeapNVThrowingHatchet",
            "WeapNVThrowingKnife",
        ];
        let mut packs: Vec<FormId> = ["WeapPreord10mmPistol", "WeapPreordGrenadeRifle", "WeapPreordCaravanShotgun"].iter().chain(flying.iter()).filter_map(|e| combat.by_edid(e)).collect();
        packs.sort();
        // And every other weapon the player can carry (picked up from the world with CROSS,
        // taken from containers and bodies): the playable ones with a name and a model,
        // melee and fists among them (NVV_WEAPONS_FEW=1: only the list above).
        if std::env::var("NVV_WEAPONS_FEW").is_err() {
            let mut rest: Vec<FormId> = combat.weapons.iter().filter(|(_, w)| w.playable && w.name.as_deref().is_some_and(|n| !n.trim().is_empty())).map(|(id, _)| *id).collect();
            rest.sort();
            packs.extend(rest);
        }
        for id in packs {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        std::fs::create_dir_all(out_dir.join("weapon")).unwrap();
        // VATS (NVForever's fnv_combat::vats rules on the game's settings): each weapon's
        // AP a shot and the cone its shots leave in for a starting character (Guns 15,
        // Strength 5, standing), and the settings for all in `weapon/vats.txt`.
        let rules = fnv_combat::tuning::Rules::from_forms(&combat);
        let tuning = fnv_combat::tuning::CombatTuning::default();
        let stance = fnv_combat::spread::Stance { skill: 15.0, strength: 5.0, ..Default::default() };
        let h = &rules.vats_hit;
        std::fs::write(
            out_dir.join("weapon").join("vats.txt"),
            format!("ap_restore {:.3}\nmax_chance {:.1}\nhit_mult {:.3}\nspread_mult {:.3}\n", rules.ap_restore_rate, h.max_chance, h.hit_chance_mult, h.spread_mult),
        )
        .unwrap();
        // The combat rules for the Vita (`combat/`): the game settings the damage,
        // critical, spread and VATS formulas name (NVForever's `Rules` from the load order)
        // with NVForever's own tuning, and every weapon's, armour's and ammunition's
        // numbers, a JSON line each (`<id> <json>`), for `fnv_combat::damage::hit` there.
        let cdir = out_dir.join("combat");
        std::fs::create_dir_all(&cdir).unwrap();
        std::fs::write(cdir.join("rules.json"), serde_json::json!({ "rules": rules, "tuning": tuning }).to_string()).unwrap();
        let lines = |m: Vec<(FormId, String)>| m.into_iter().map(|(id, j)| format!("{:08X} {j}\n", id.0)).collect::<String>();
        std::fs::write(cdir.join("weapons.jsonl"), lines(combat.weapons.iter().map(|(id, w)| (*id, serde_json::to_string(w).unwrap())).collect())).unwrap();
        std::fs::write(cdir.join("armor.jsonl"), lines(combat.armor.iter().map(|(id, a)| (*id, serde_json::to_string(a).unwrap())).collect())).unwrap();
        std::fs::write(cdir.join("ammo.jsonl"), lines(combat.ammo.iter().map(|(id, a)| (*id, serde_json::to_string(a).unwrap())).collect())).unwrap();
        // The projectiles and explosions (for `fnv_combat::projectile` there), and the form
        // lists (a weapon's ammunition list, the shot chain's choices).
        std::fs::write(cdir.join("projectiles.jsonl"), lines(combat.projectiles.iter().map(|(id, p)| (*id, serde_json::to_string(p).unwrap())).collect())).unwrap();
        std::fs::write(cdir.join("explosions.jsonl"), lines(combat.explosions.iter().map(|(id, e)| (*id, serde_json::to_string(e).unwrap())).collect())).unwrap();
        std::fs::write(cdir.join("form_lists.jsonl"), lines(combat.form_lists.iter().map(|(id, l)| (*id, serde_json::to_string(l).unwrap())).collect())).unwrap();
        println!(
            "combat: {} weapons, {} armour, {} ammunition, {} projectiles, {} explosions; settings defaulted: {:?}",
            combat.weapons.len(),
            combat.armor.len(),
            combat.ammo.len(),
            combat.projectiles.len(),
            combat.explosions.len(),
            rules.defaulted
        );
        let fx = fnv_combat::fx::FxForms::build(&lo, &schema);
        let soun_edids = weapon::build_soun_index(&lo);
        // The fist weapons' hand models (WEAP BIPL) the first-person arms wear.
        let actor_forms = ActorForms::build(&lo, &schema);
        let form_store = FormStore::build(&lo, &schema);
        let resolver = Resolver { actors: &actor_forms, forms: &form_store };
        let mut list = String::new();
        for id in ids {
            let Some(w) = combat.weapons.get(&id) else { continue };
            match weapon::cook_weapon_with(&lo, &combat, &mut out, id, &listing, &soun_edids) {
                Ok(t) => {
                    let ap = fnv_combat::vats::shot_ap_cost(w, &rules.ap_attack);
                    let actor = fnv_combat::spread::vats_actor_spread(&rules, &tuning, w, &stance);
                    let cone = fnv_combat::spread::cone_deg(actor, 0.0, w, &[]);
                    let modl = fnv_world::fields::winner(&lo, id.0).and_then(|(_, rec)| rec.subrecords().ok()).and_then(|s| s.iter().find(|s| &s.sig == b"MODL").map(|s| s.data.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect::<String>())).unwrap_or_default();
                    let (clips_text, reload_clip) = firstperson::weapon_clips_with_reload(&mut out, w);
                    let mut reload_sounds = reload_clip.as_deref().map(|c| weapon::cook_reload_sounds_from_clip(&lo, &mut out, c, &soun_edids, &listing)).unwrap_or_default();
                    if reload_sounds.is_empty() {
                        let edid_str = w.edid.as_deref().unwrap_or("");
                        reload_sounds = weapon::cook_reload_sounds_fallback(&lo, &mut out, edid_str, &soun_edids, &listing);
                    }
                    let worn = firstperson::weapon_addon_layer(&actor_forms, &resolver, &mut out, id.0).map_or(String::new(), |m| format!("fp_worn {m}\n"));
                    let text = t + &reload_sounds + &format!("vats {ap:.1} {cone:.3}\n") + &clips_text + &worn + &weapon::weapon_fx(&lo, &combat, &fx, &mut out, id, w, &modl, &listing);
                    let name = text.lines().find_map(|l| l.strip_prefix("name ")).unwrap_or("?").to_string();
                    std::fs::write(out_dir.join("weapon").join(format!("{:08X}.txt", id.0)), &text).unwrap();
                    println!("{:08X} {name}: {} clips", id.0, text.lines().filter(|l| l.starts_with("fp_") || l.starts_with("tp_")).count());
                    list += &format!("{:08X} {name}\n", id.0);
                }
                Err(e) => eprintln!("{:08X}: {e}", id.0),
            }
        }
        std::fs::write(out_dir.join("weapon").join("list.txt"), &list).unwrap();
        println!("{:?}", out.stats);
        return;
    }
    let ix = WorldIndex::build(&lo, &schema);
    let actors = ActorForms::build(&lo, &schema);
    let forms = FormStore::build(&lo, &schema);
    let resolver = Resolver { actors: &actors, forms: &forms };
    let body_forms = fnv_combat::CombatForms::build(&lo, &schema);
    let mut parts_done: HashSet<String> = HashSet::new();
    println!("records loaded in {:.1} s", t0.elapsed().as_secs_f32());

    // Interiors that were cooked.
    // The worldspaces cooked (the Mojave and those its doors lead to: `nvv-cook --worlds`).
    let worlds: Vec<u32> = {
        let mut w: Vec<u32> = nvv_cooked::worlds::load(&out_dir).iter().map(|w| w.id).collect();
        if !w.contains(&world()) {
            w.insert(0, world());
        }
        w
    };
    let interiors: HashSet<u32> = std::fs::read_to_string(out_dir.join("interiors").join("interiors.txt"))
        .ok()
        .and_then(|t| nvv_cooked::interiors::InteriorData::read(&t).ok())
        .map(|d| d.interiors.iter().map(|i| i.cell).collect())
        .unwrap_or_default();

    let mut out = Out {
        dir: out_dir.clone(),
        vfs: nvv_cook::Vfs::open(&data, &names),
        schema: nif_schema,
        skeletons: HashMap::new(),
        models: HashMap::new(),
        anims: HashMap::new(),
        clip_keys: HashMap::new(),
        textures: HashMap::new(),
        stats: BTreeMap::new(),
        skip_textures: Vec::new(),
        keep_textures: Vec::new(),
        texture_swap: None,
        face_sets: HashMap::new(),
        face_lines: Vec::new(),
    };
    if let Some(edid) = &firstperson {
        match firstperson::cook(&lo, &schema, &actors, &resolver, &mut out, edid) {
            Ok(t) => print!("{t}"),
            Err(e) => {
                eprintln!("firstperson: {e}");
                std::process::exit(1);
            }
        }
        // And the body for the third-person view.
        match firstperson::cook_body(&lo, &schema, &resolver, &mut out, edid) {
            Ok(t) => print!("{t}"),
            Err(e) => {
                eprintln!("player: {e}");
                std::process::exit(1);
            }
        }
        println!("{:?}", out.stats);
        return;
    }
    if arms_only {
        let listing = out.vfs.list("sound\\fx\\");
        match arms::cook(&lo, &schema, &forms, &resolver, &mut out, &listing) {
            Ok(t) => println!("{t}"),
            Err(e) => {
                eprintln!("arms: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    // --creator: the RobCo Reflectron's faces, hair, beards and the player's armour layers.
    if creator_only {
        let t = Instant::now();
        println!("{} in {:.1} s", creator::cook(&actors, &forms, &resolver, &mut out), t.elapsed().as_secs_f32());
        println!("{:?}", out.stats);
        return;
    }
    // --opening: the opening's player camera, the seated loop, the swapped card (opening.rs).
    if opening_only {
        std::fs::create_dir_all(out_dir.join(fmt::ACTOR_DIR)).unwrap();
        println!("{}", opening::cook(&mut out, &lo, &schema, &ix));
        return;
    }
    // --loose: only actors/loose.txt (items lying about, clutter that can be held) and
    // their models.
    if loose_only {
        println!("{}", loose::cook(&lo, &schema, &ix, &forms, &interiors, &worlds, &mut out));
        return;
    }
    // --objects: only actors/objects.txt (doors that open in place, objects scripts
    // animate), their models and clips; then `nvv-cook --animated` takes them out of the
    // cells' bake.
    if let Some(names) = calls_names.as_deref() {
        let functions = Path::new(&args[1]).join("..").join("script").join("functions.json");
        let table = fnv_script::FunctionTable::load(&functions).expect("functions.json");
        let names: Vec<&str> = names.split(',').collect();
        print!("{}", spawns::calls_report(&lo, &schema, &table, &names));
        return;
    }
    if destruct_only {
        println!("{}", destruct::cook(&lo, &schema, &ix, &forms, &interiors, &worlds, &mut out));
        return;
    }
    if gore_only {
        let forms = fnv_combat::CombatForms::build(&lo, &schema);
        println!("{}", gore::cook(&lo, &forms, &mut out));
        return;
    }
    if spawns_only {
        let functions = Path::new(&args[1]).join("..").join("script").join("functions.json");
        let table = fnv_script::FunctionTable::load(&functions).expect("functions.json");
        let (mut found, unknown) = spawns::scan(&lo, &schema, &table);
        print!("{}", spawns::report(&lo, &forms, &found, unknown));
        // The mines and charges, and the weapons that are them (placed, thrown, disarmed).
        let combat = fnv_combat::CombatForms::build(&lo, &schema);
        for b in spawns::mine_bases(&combat) {
            found.entry(b).or_default();
        }
        println!("{}", spawns::cook_props(&lo, &forms, &found, &mut out));
        return;
    }
    // --lockpick: only the lockpicking screen's lock and bobby pin (actors/lockpick.txt).
    if lockpick_only {
        println!("{}", objects::cook_lockpick(&mut out));
        return;
    }
    if objects_only {
        let functions = Path::new(&args[1]).join("..").join("script").join("functions.json");
        let table = fnv_script::FunctionTable::load(&functions).expect("functions.json");
        let t = Instant::now();
        println!("{} in {:.1} s", objects::cook(&lo, &schema, &ix, &forms, &interiors, &worlds, &mut out, &table), t.elapsed().as_secs_f32());
        println!("{:?}", out.stats);
        return;
    }
    // --furniture: only actors/furniture.txt (the seats and beds), without the loot pass.
    if furniture_only {
        let (furniture, summary) = loot::cook_furniture(&lo, &schema, &ix, &interiors, &worlds, &mut out.vfs, &out.schema);
        std::fs::create_dir_all(out_dir.join(fmt::ACTOR_DIR)).unwrap();
        std::fs::write(out.dir.join(fmt::ACTOR_DIR).join("furniture.txt"), furniture).expect("furniture.txt");
        println!("{summary}");
        return;
    }
    if loot_only {
        // The placed actors the cook keeps (same filters as below), their loot.
        let mut refs: Vec<(u32, u32, [u8; 4])> = Vec::new();
        for (&r, e) in ix.refs.iter().filter(|(_, e)| &e.sig == b"ACHR" || &e.sig == b"ACRE") {
            let Some(c) = ix.cells.get(&e.cell) else { continue };
            if !(c.world.is_some_and(|w| worlds.contains(&w)) || (c.world.is_none() && interiors.contains(&e.cell))) {
                continue;
            }
            let Some(p) = fnv_world::placed::placement(&lo, &schema, r) else { continue };
            if p.flags & (fnv_world::placed::ref_flags::DELETED | fnv_world::placed::ref_flags::INITIALLY_DISABLED) != 0 {
                continue;
            }
            if let Some(b) = p.base {
                refs.push((r, b, e.sig));
            }
        }
        refs.sort();
        let combat = fnv_combat::CombatForms::build(&lo, &schema);
        let ammo_names: HashMap<u32, String> = combat
            .ammo
            .iter()
            .filter_map(|(id, a)| a.abbrev.clone().or(a.short_name.clone()).map(|n| (id.0, n.trim().replace(' ', "_"))))
            .filter(|(_, n)| !n.is_empty())
            .collect();
        let listing = out.vfs.list("sound\\fx\\");
        std::fs::create_dir_all(out_dir.join(fmt::ACTOR_DIR)).unwrap();
        println!("{} actors; {}", refs.len(), loot::cook(&lo, &forms, &resolver, &ammo_names, &refs, &mut out, &listing));
        println!("{}", loot::cook_containers(&lo, &schema, &ix, &forms, &ammo_names, &interiors, &worlds, &out));
        println!("{}", loot::cook_terminals(&lo, &schema, &ix, &forms, &interiors, &worlds, &out));
        println!("{}", loot::cook_vendors(&lo, &ix, &out));
        println!("{}", loot::cook_activators(&lo, &schema, &ix, &forms, &interiors, &worlds, &out));
        println!("{}", loot::cook_triggers(&lo, &schema, &ix, &interiors, &worlds, &mut out));
        let (furniture, summary) = loot::cook_furniture(&lo, &schema, &ix, &interiors, &worlds, &mut out.vfs, &out.schema);
        std::fs::write(out.dir.join(fmt::ACTOR_DIR).join("furniture.txt"), furniture).expect("furniture.txt");
        println!("{summary}");
        return;
    }
    let mut placed: Vec<Placed> = Vec::new();
    // Each actor base's body part data (`actors/gore_map.txt`: `<base> <BPTD>`).
    let mut gore_map: std::collections::BTreeMap<u32, u32> = std::collections::BTreeMap::new();
    // Creature sounds: `sounds.txt`, a line per actor and sound type.
    let listing = out.vfs.list("sound\\fx\\");
    let mut sound_cache: HashMap<u32, Option<String>> = HashMap::new();
    let mut sounds_txt = String::new();
    let mut walk_txt = String::new();
    // The poses the designers left corpses in (`actors/poses.txt`), and each skeleton's
    // ragdoll bodies (their nodes, in the file's order).
    let mut poses_txt = String::new();
    let mut bodies_of: HashMap<String, Option<Vec<String>>> = HashMap::new();
    let mut disabled_txt = String::new();
    let t1 = Instant::now();
    let mut refs: Vec<(u32, [u8; 4], u32)> = ix.refs.iter().filter(|(_, e)| &e.sig == b"ACHR" || &e.sig == b"ACRE").map(|(&r, e)| (r, e.sig, e.cell)).collect();
    refs.sort();
    // The actor bases scripts create while the game runs (`spawns.rs`), cooked as templates.
    let templates: HashMap<u32, [u8; 4]> = if near.is_some() || std::env::var("NVV_NO_SPAWNS").is_ok() {
        HashMap::new()
    } else {
        let functions = Path::new(&args[1]).join("..").join("script").join("functions.json");
        match fnv_script::FunctionTable::load(&functions) {
            Ok(table) => {
                let (found, _) = spawns::scan(&lo, &schema, &table);
                let t = spawns::actor_bases(&forms, &found);
                println!("spawns: {} actor bases scripts create (cooked as templates)", t.len());
                t
            }
            Err(e) => {
                eprintln!("spawns: {e}");
                HashMap::new()
            }
        }
    };
    refs.extend(templates.iter().map(|(&b, &sig)| (b, sig, spawns::TEMPLATE_CELL)));
    // The people whose clothes the game changes (`outfits.rs`): cooked in layers too.
    let dressers = {
        let functions = Path::new(&args[1]).join("..").join("script").join("functions.json");
        match fnv_script::FunctionTable::load(&functions) {
            Ok(table) => {
                let d = outfits::Dressers::find(&lo, &schema, &forms, &table);
                println!("outfits: {} people or bases scripts dress, {} teammates, {} playable armours", d.armour.len(), d.teammates.len(), d.playable.len());
                if std::env::var("NVV_OUTFITS_COUNT").is_ok() {
                    let mut t: Vec<_> = d.teammates.iter().map(|x| format!("{x:08X} {}", full_name(&lo, *x).unwrap_or_default())).collect();
                    t.sort();
                    println!("teammates: {t:?}");
                    let named: usize = d.armour.values().map(|v| v.len()).sum();
                    println!("armour named by scripts: {named}");
                    std::process::exit(0);
                }
                Some(d)
            }
            Err(e) => {
                eprintln!("outfits: {e}");
                None
            }
        }
    };
    let mut outfits_txt = String::new();
    for (r, sig, cell) in refs {
        // A spawn template (`spawns.rs`): an actor base scripts create (PlaceAtMe), cooked
        // as an actor of its own in a place nobody is in, keyed by its base; New Vitas draws
        // the references the game creates from it.
        let template = templates.contains_key(&r);
        let (place, p) = if template {
            let p = fnv_world::placed::Placement { form_id: r, sig, flags: 0, base: Some(r), position: [0.0; 3], rotation: [0.0; 3], scale: 1.0, enable_parent: None, open_by_default: false, teleport: false, emittance: None, imposter: false, primitive: false };
            (Place::Interior(spawns::TEMPLATE_CELL), p)
        } else {
            let Some(c) = ix.cells.get(&cell) else { continue };
            let place = match c.world {
                Some(w) if worlds.contains(&w) => Place::Exterior(w),
                None if interiors.contains(&cell) => Place::Interior(cell),
                _ => continue,
            };
            let Some(p) = fnv_world::placed::placement(&lo, &schema, r) else { continue };
            if p.flags & fnv_world::placed::ref_flags::DELETED != 0 {
                out.bump("deleted");
                continue;
            }
            // Initially disabled: cooked all the same, listed in disabled.txt (hidden until the
            // game's scripts enable them: NVForever on the Vita, phase 4).
            if p.flags & fnv_world::placed::ref_flags::INITIALLY_DISABLED != 0 {
                out.bump("initially disabled (cooked, hidden)");
                disabled_txt += &format!("{r:08X}\n");
            }
            if let (Some((x, y, rad)), Place::Exterior(_)) = (near, place) {
                if ((p.position[0] - x).powi(2) + (p.position[1] - y).powi(2)).sqrt() > rad {
                    continue;
                }
            } else if near.is_some() {
                continue;
            }
            (place, p)
        };
        let Some(base) = p.base else { continue };
        // Appearance: skeleton, parts (model, texture override, tint), headgear, scale, name.
        let resolved = if &sig == b"ACHR" {
            resolver.resolve(FormId(base), FormId(r)).ok().map(|a| {
                let mut skin = skin_of(&mut out, &a);
                // FaceGen (NVForever's rules, the race's coefficients added): the face's
                // shape on the head and its parts, the face's tint in its own texture.
                skin.shape = a.shape_facegen(true);
                let face = a.parts.iter().find(|p| p.role == "head:head").and_then(|h| {
                    let fgts = a.skin_fgts(true)?;
                    face_texture(&mut out, &h.model, h.texture.as_deref()?, &fgts)
                });
                if face.is_some() {
                    skin.head_mul = None;
                }
                if std::env::var("NVV_DEBUG_NPC").is_ok_and(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok() == Some(r)) {
                    eprintln!("NPC {r:08X} {:?}: hair colour {:?}, FaceGen {:?}, face texture {face:?}", a.edid, a.hair_color, a.facegen.as_ref().map(|f| (f.fggs.len(), f.fgga.len(), f.fgts.len())));
                    for pt in &a.parts {
                        eprintln!("  {} {} {:?}", pt.role, pt.model, pt.texture);
                    }
                }
                let parts: Vec<PartSpec> = a
                    .parts
                    .iter()
                    .map(|pt| PartSpec {
                        model: pt.model.clone(),
                        texture: if pt.role == "head:head" && face.is_some() { face.clone() } else { pt.texture.clone() },
                        tint: if pt.role == "hair" || pt.role == "head_part" { a.hair_color } else { None },
                        skin_mul: match pt.role.as_str() {
                            "head:head" => skin.head_mul,
                            "body:upper_body" => skin.body_mul,
                            "body:left_hand" | "body:right_hand" => skin.hand_mul,
                            _ => None,
                        },
                        filter: None,
                    })
                    .collect();
                let name = full_name(&lo, a.npc.0).or(a.edid.clone()).unwrap_or_default();
                (a.skeleton.clone(), parts, a.hat, a.height as f32, name, Some(skin), a.npc.0)
            })
        } else {
            resolver.resolve_creature(FormId(base), FormId(r)).ok().map(|a| {
                let parts = a.parts.iter().map(|pt| PartSpec { model: pt.model.clone(), texture: pt.texture.clone(), tint: None, skin_mul: None, filter: None }).collect();
                let name = full_name(&lo, a.creature.0).or_else(|| full_name(&lo, a.body.0)).or(a.edid.clone()).unwrap_or_default();
                (a.skeleton.clone(), parts, false, a.base_scale as f32, name, None, a.body.0)
            })
        };
        let Some((skel_path, parts, hat, height, name, skin, resolved_base)) = resolved else {
            out.bump("appearance not resolved");
            continue;
        };
        if fnv_actor::resolve::is_editor_marker(&skel_path) {
            out.bump("editor-marker skeleton");
            continue;
        }
        let Some((skel_name, sk)) = out.skeleton(&skel_path) else { continue };
        if let Some(id) = body_forms.body_parts_for(FormId(resolved_base), &skel_path) {
            gore_map.insert(base, id.0);
        }
        // The skeleton's body parts (BPTD: the bone each hangs from, its damage multiplier,
        // the head), once per skeleton: `actors/bodyparts/<stem>.txt`, lines
        // `part <bone> <damage mult> <head 0|1> <name>`.
        if parts_done.insert(skel_name.clone()) {
            if let Some(bp) = body_forms.body_parts_for(FormId(resolved_base), &skel_path).and_then(|id| body_forms.body_parts.get(&id)) {
                let mut text = String::new();
                for p in &bp.parts {
                    let Some(&b) = p.node.as_deref().and_then(|n| sk.by_name.get(n)) else { continue };
                    let h = p.hit_part();
                    // Then its VATS base chance (To Hit Chance) and size against a torso
                    // (fnv_combat::vats::part_size).
                    text += &format!(
                        "part {b} {:.2} {} {} {} {:.2}\n",
                        h.damage_mult,
                        h.head as u8,
                        p.name.as_deref().unwrap_or("-").replace(' ', "_"),
                        p.to_hit_chance,
                        fnv_combat::vats::part_size(p.actor_value.as_deref().map(|s| s.replace(' ', "")).as_deref())
                    );
                }
                if !text.is_empty() {
                    out.write("bodyparts", &skel_name.replace(".nvb", ".txt"), text.as_bytes());
                    out.bump("body part sets");
                }
            }
        }
        let mut key = format!("{skel_path}|{hat}");
        for p in &parts {
            let q = |m: Option<[f32; 3]>| m.map(|m| m.map(|v| (v * 50.0).round() as i32));
            key += &format!("|{}:{}:{:?}:{:?}", p.model, p.texture.as_deref().unwrap_or(""), p.tint, q(p.skin_mul));
        }
        if let Some(s) = &skin {
            key += &format!("|{:?}{:?}", s.body_texture, s.hand_texture);
            if let Some(f) = &s.shape {
                for v in f.fggs.iter().chain(&f.fgga) {
                    key += &format!("|{v:.3}");
                }
            }
        }
        let Some(model) = out.model(&key, &sk, &parts, hat, skin.as_ref()) else {
            out.bump("models empty");
            continue;
        };
        // Its layers, when the game may change its clothes.
        if &sig == b"ACHR" && std::env::var("NVV_NO_OUTFITS").is_err() {
            if let Some(c) = dressers.as_ref().and_then(|d| d.candidates(r, base)) {
                let worn = resolver.resolve(FormId(base), FormId(r)).map(|a| a.worn).unwrap_or_default();
                outfits_txt += &outfits::layers(&mut out, &resolver, base, r, &sk, &skel_path, &c, &worn);
            }
        }
        let anim = out.idle(&skel_path, &sk);
        let run = out.run(&skel_path, &sk);
        if let Some(w) = out.walk(&skel_path, &sk).filter(|w| Some(w) != run.as_ref()) {
            walk_txt += &format!("{r:08X} {w}\n");
        }
        let attack = if &sig == b"ACRE" { out.attack(&skel_path, &sk) } else { None };
        let st = combat_stats(&lo, resolved_base, &sig);
        if &sig == b"ACRE" {
            for (k, soun) in creature_sounds(&lo, resolved_base) {
                let Some(files) = sound_files(&lo, &mut out, soun, &mut sound_cache, &listing) else { continue };
                let name = SOUND_TYPES.iter().find(|t| t.0 == k).map_or("?", |t| t.1);
                if !sounds_txt.ends_with(&format!("{r:08X} {name} {files}\n")) {
                    sounds_txt += &format!("{r:08X} {name} {files}\n");
                }
            }
        }
        // A corpse's stored pose (XRGD), read as NVForever reads it for the human skeleton
        // (dead-on-spawn.md §5, engine `authored_pose`): entry k is the k-th ragdoll body;
        // entry 0, the root body `Bip01 NonAccum`, lies at the reference turned by the
        // reference's rotation then its own; the others are their bone's transform under
        // its parent node. Only where the root body is `Bip01 NonAccum` (a creature's
        // skeleton reads otherwise and is left to fall) and there is one entry a body.
        if let Some(bones) = fnv_world::xrgd::stored(&lo, r) {
            let bodies = bodies_of
                .entry(skel_path.clone())
                .or_insert_with(|| {
                    let bytes = out.vfs.read(&skel_path)?;
                    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)).ok()?;
                    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
                    let names: Option<Vec<String>> = fnv_collide::nif::extract_collision(&file, &dec).objects.iter().map(|o| o.node_name.clone()).collect();
                    names
                })
                .clone();
            match bodies {
                Some(b) if b.len() == bones.len() && b.first().is_some_and(|n| n.eq_ignore_ascii_case("Bip01 NonAccum")) => {
                    let scale = p.scale * if height > 0.0 { height } else { 1.0 };
                    poses_txt += &format!("pose {r:08X} {} {} {} {} {} {} {scale}\n", p.position[0], p.position[1], p.position[2], p.rotation[0], p.rotation[1], p.rotation[2]);
                    for (name, bone) in b.iter().zip(&bones) {
                        poses_txt += &format!("body {} {} {} {} {} {} {name}\n", bone.position[0], bone.position[1], bone.position[2], bone.angles[0], bone.angles[1], bone.angles[2]);
                    }
                    out.bump("corpses posed");
                }
                _ => out.bump("corpses with a pose not read (creature skeletons, counts)"),
            }
        }
        placed.push(Placed {
            form_id: r,
            place,
            pos: p.position,
            rot: p.rotation,
            scale: p.scale * if height > 0.0 { height } else { 1.0 },
            skeleton: skel_name,
            model,
            anim,
            run,
            attack,
            health: st.health,
            damage: st.damage,
            aggression: st.aggression,
            aggro_radius: st.aggro_radius,
            name: name.trim().to_string(),
        });
        if &sig == b"ACHR" {
            out.bump("NPCs placed");
        } else {
            out.bump("creatures placed");
        }
    }
    let text: String = placed.iter().map(|p| p.line() + "\n").collect();
    std::fs::create_dir_all(out_dir.join(fmt::ACTOR_DIR)).unwrap();
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("actors.txt"), text).unwrap();
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("walk.txt"), &walk_txt).unwrap();
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("gore_map.txt"), gore_map.iter().map(|(b, p)| format!("{b:08X} {p:08X}\n")).collect::<String>()).unwrap();
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("outfits.txt"), &outfits_txt).unwrap();
    println!("outfits: {} people in layers, {} armour layers", outfits_txt.lines().filter(|l| l.starts_with("npc ")).count(), outfits_txt.lines().filter(|l| l.starts_with("wear ")).count());
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("poses.txt"), &poses_txt).unwrap();
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("disabled.txt"), &disabled_txt).unwrap();
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("sounds.txt"), &sounds_txt).unwrap();
    let faces_txt: String = out.face_lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(out_dir.join(fmt::ACTOR_DIR).join("faces.txt"), &faces_txt).unwrap();
    println!("faces: {} head parts in models", out.face_lines.len());
    println!("sounds: {} lines, {} sound records", sounds_txt.lines().count(), sound_cache.len());
    println!("cooked in {:.1} s: {:?}", t1.elapsed().as_secs_f32(), out.stats);
}
