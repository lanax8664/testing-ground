//! Placed actors (`cooked/actors`): their models skinned on the GPU with up to 64 palette bones
//! and four influences per vertex, posed by their idle clip sampled on the CPU (rotations
//! slerped and translations blended between the cooked frames, then composed down the
//! skeleton). Lit, fogged and graded like the world (the world's fragment shader).

use crate::{GpuPart, Lighting, Renderer, ATTR_BONES, ATTR_WEIGHTS};
use glam::{Affine3A, Mat4, Quat, Vec3, Vec4};
use nvv_cooked::actors::{self as fmt, AnimFile, ModelFile, Placed, Pose, SkeletonFile};
use nvv_cooked::interiors::Place;
use nvv_mesh::Alpha;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

/// Model files read at once on the workers, at most.
const MAX_MODEL_READS: usize = 2;
/// Main-thread time per frame for uploading read models.
const UPLOAD_BUDGET_MS: f32 = 4.0;

/// A model read and parsed on a worker, with the texture files it names that were not
/// uploaded yet.
type ModelLoad = (String, Option<(ModelFile, Vec<(String, Option<Vec<u8>>)>)>);

const VS: &str = r#"
uniform highp mat4 u_viewproj;
uniform highp mat4 u_model;
uniform highp vec3 u_camera;
uniform mediump vec3 u_sun_dir;
uniform highp float u_fog_near;
uniform highp float u_fog_far;
uniform highp vec4 u_pal[192];
uniform highp vec4 u_hl;
uniform lowp vec4 u_skin_tint;
uniform lowp vec4 u_hlcol;
uniform lowp float u_opacity;
uniform highp vec4 u_point;
attribute highp vec3 a_pos;
attribute mediump vec3 a_nrm;
attribute highp vec2 a_uv;
attribute lowp vec4 a_col;
attribute mediump vec4 a_bones;
attribute mediump vec4 a_weights;
varying highp vec2 v_uv;
varying lowp vec4 v_col;
varying mediump float v_light;
varying mediump float v_point;
varying mediump float v_fog;
mediump float hl_at(highp float b) {
    highp float g = floor(b * 0.0625);
    highp float m = g < 1.5 ? (g < 0.5 ? u_hl.x : u_hl.y) : (g < 2.5 ? u_hl.z : u_hl.w);
    highp float bit = b - g * 16.0;
    m *= (bit >= 8.0) ? 0.00390625 : 1.0;
    bit -= (bit >= 8.0) ? 8.0 : 0.0;
    m *= (bit >= 4.0) ? 0.0625 : 1.0;
    bit -= (bit >= 4.0) ? 4.0 : 0.0;
    m *= (bit >= 2.0) ? 0.25 : 1.0;
    bit -= (bit >= 2.0) ? 2.0 : 0.0;
    m *= (bit >= 1.0) ? 0.5 : 1.0;
    highp float q = floor(m);
    return q - 2.0 * floor(q * 0.5);
}
void main() {
    highp vec4 p = vec4(a_pos, 1.0);
    int i0 = int(a_bones.x) * 3;
    int i1 = int(a_bones.y) * 3;
    int i2 = int(a_bones.z) * 3;
    int i3 = int(a_bones.w) * 3;
    highp vec3 sp = a_weights.x * vec3(dot(u_pal[i0], p), dot(u_pal[i0 + 1], p), dot(u_pal[i0 + 2], p))
                  + a_weights.y * vec3(dot(u_pal[i1], p), dot(u_pal[i1 + 1], p), dot(u_pal[i1 + 2], p))
                  + a_weights.z * vec3(dot(u_pal[i2], p), dot(u_pal[i2 + 1], p), dot(u_pal[i2 + 2], p))
                  + a_weights.w * vec3(dot(u_pal[i3], p), dot(u_pal[i3 + 1], p), dot(u_pal[i3 + 2], p));
    mediump vec3 sn = a_weights.x * vec3(dot(u_pal[i0].xyz, a_nrm), dot(u_pal[i0 + 1].xyz, a_nrm), dot(u_pal[i0 + 2].xyz, a_nrm))
                    + a_weights.y * vec3(dot(u_pal[i1].xyz, a_nrm), dot(u_pal[i1 + 1].xyz, a_nrm), dot(u_pal[i1 + 2].xyz, a_nrm))
                    + a_weights.z * vec3(dot(u_pal[i2].xyz, a_nrm), dot(u_pal[i2 + 1].xyz, a_nrm), dot(u_pal[i2 + 2].xyz, a_nrm))
                    + a_weights.w * vec3(dot(u_pal[i3].xyz, a_nrm), dot(u_pal[i3 + 1].xyz, a_nrm), dot(u_pal[i3 + 2].xyz, a_nrm));
    highp vec4 wp = u_model * vec4(sp, 1.0);
    gl_Position = u_viewproj * wp;
    mediump vec3 n = normalize((u_model * vec4(sn, 0.0)).xyz);
    v_light = max(dot(n, u_sun_dir), 0.0);
    highp vec3 pd = u_point.xyz - wp.xyz;
    highp float pl = length(pd);
    v_point = (0.5 + 0.5 * dot(n, pd / max(pl, 1.0))) * clamp(1.0 - pl / max(u_point.w, 1.0), 0.0, 1.0) * step(1.0, u_point.w);
    v_uv = a_uv;
    // V.A.T.S.: the picked part (the vertices carried mostly by its bones, u_hl per palette
    // slot) filled in the HUD's colour u_hlcol; the rest of the body as it is (the original
    // neither tints nor darkens the target). All in this shader, folded into the vertex
    // colour: a varying of its own for it, read by the shared fragment shader, stretched
    // the lit part's models on the Vita (vitaGL, device 2026-12-01).
    mediump float h = u_hlcol.a > 0.0
        ? dot(a_weights, vec4(hl_at(a_bones.x), hl_at(a_bones.y), hl_at(a_bones.z), hl_at(a_bones.w)))
        : 0.0;
    lowp vec3 skin = mix(a_col.rgb, u_skin_tint.rgb, u_skin_tint.a);
    // A Fresnel rim (the edges turned from the eye glow): the picked part filled and its
    // rim brighter, the rest of the target only a faint rim so its outline reads in the
    // dark (u_hlcol.a: the pulse; 0 for every other actor).
    mediump float rim = pow(1.0 - max(dot(n, normalize(u_camera - wp.xyz)), 0.0), 2.2);
    mediump float sel = step(0.5, h) * u_hlcol.a;
    mediump float edge = step(0.001, u_hlcol.a) * (1.0 - step(0.5, h)) * 0.4 * rim;
    lowp vec3 lit = u_hlcol.rgb * (1.5 + 0.9 * rim);
    v_col = vec4(mix(skin, lit, clamp(sel * (0.65 + 0.35 * rim) + edge, 0.0, 1.0)), a_col.a * u_opacity);
    v_fog = clamp((length(wp.xyz - u_camera) - u_fog_near) / (u_fog_far - u_fog_near), 0.0, 1.0);
}
"#;

/// Actors are drawn within this distance of the camera.
pub const ACTOR_DISTANCE: f32 = 6000.0;

#[derive(Clone, Copy)]
pub(crate) struct Uniforms {
    viewproj: Option<glow::UniformLocation>,
    model: Option<glow::UniformLocation>,
    camera: Option<glow::UniformLocation>,
    sun_dir: Option<glow::UniformLocation>,
    fog_near: Option<glow::UniformLocation>,
    fog_far: Option<glow::UniformLocation>,
    pal: Option<glow::UniformLocation>,
    hl: Option<glow::UniformLocation>,
    hlcol: Option<glow::UniformLocation>,
    skin_tint: Option<glow::UniformLocation>,
    opacity: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    alpha_ref: Option<glow::UniformLocation>,
    tex_alpha: Option<glow::UniformLocation>,
    ambient: Option<glow::UniformLocation>,
    sun_col: Option<glow::UniformLocation>,
    fog_col: Option<glow::UniformLocation>,
    grade: [Option<glow::UniformLocation>; 4],
    point: Option<glow::UniformLocation>,
    point_col: Option<glow::UniformLocation>,
}

#[derive(Clone)]
struct SkelRt {
    parents: Vec<Option<usize>>,
    bind_local: Vec<Affine3A>,
    orig_bind_local: Vec<Affine3A>,
    inv_bind_world: Vec<Affine3A>,
    /// The node a held weapon hangs from (`Weapon`, else the right hand).
    weapon_bone: Option<usize>,
    names: Vec<String>,
    /// The upper body: `Bip01 Spine` and the bones under it (a clip laid over another
    /// moves only these: aiming over walking).
    upper: Vec<bool>,
    /// The accumulation root (`Bip01`): the bone a walk or run clip moves forward. The game
    /// takes that travel out of the clip and moves the actor itself; drawn with it, actors
    /// slid forward through each cycle and snapped back at its end (2026-11-28).
    accum: Option<usize>,
}

struct ModelRt {
    palette: Vec<usize>,
    batches: Vec<GpuPart>,
    /// Unique texture slots retained by this model (non-empty for streamed world models).
    tex_ids: Vec<usize>,
    /// True for runtime-synthesized models (`add_model`: decals, custom faces, gore pieces),
    /// which are never dropped by `trim_away`.
    custom: bool,
    /// Per batch: the cooked model's batch it came from (they are drawn in another order).
    file_index: Vec<usize>,
    /// Per batch: drawn with no light on it (cooked alpha bit 0x10, a Securitron's face).
    unlit: Vec<bool>,
    /// Per batch: a worn model's skin (cooked bits 0x20 body, 0x40 hands): 0 none, 1 body,
    /// 2 hands.
    skin: Vec<u8>,
    center: Vec3,
    radius: f32,
    body_size: (f32, f32),
    /// Its blended batches add their light (a muzzle flash; cooked alpha 3).
    additive: bool,
    /// Every cooked batch's texture and alpha (the dismemberment caps, not uploaded, too).
    file_batches: Vec<(Option<usize>, Alpha)>,
}

/// An actor's own copies of some batches of a model, drawn instead of the shared ones: its
/// body without the parts that are gone, the caps of the parts that are (`cut_begin`).
#[derive(Default)]
pub struct CutSet {
    /// Cooked batches replaced (or, past the model's uploaded ones, a cap added).
    parts: Vec<(usize, GpuPart)>,
    /// Cooked batches not drawn at all.
    hide: Vec<usize>,
}

/// An actor's skeleton and pose as it is drawn now, for what is cut from it.
pub struct SkinPose {
    pub names: Vec<String>,
    pub parents: Vec<Option<usize>>,
    /// Each bone's matrix in the world.
    pub bone_world: Vec<Mat4>,
    /// Each bone's skinning matrix in the world (the bone's x the inverse of its bind).
    pub skin: Vec<Mat4>,
}

struct AnimRt {
    fps: f32,
    bones: Vec<usize>,
    frames: Vec<Vec<Pose>>,
}

fn affine(p: &Pose) -> Affine3A {
    Affine3A::from_scale_rotation_translation(Vec3::splat(p.s), Quat::from_xyzw(p.q[1], p.q[2], p.q[3], p.q[0]).normalize(), Vec3::from(p.t))
}

/// What an actor is doing, for its clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clip {
    Idle,
    Walk,
    Run,
    Attack,
    /// On a seat: the seated loop of its skeleton (`ActorSet::sit`), else its idle.
    Sit,
}

/// The clip file an actor plays for `clip`: its walk (`walk.txt`), else its run; its run,
/// else its idle; its attack, else its idle.
fn clip_file<'a>(p: &'a Placed, walk: Option<&'a String>, clip: Clip) -> Option<&'a str> {
    match clip {
        Clip::Walk => walk.map(String::as_str).or(p.run.as_deref()).or(p.anim.as_deref()),
        Clip::Run => p.run.as_deref().or(p.anim.as_deref()),
        Clip::Attack => p.attack.as_deref().or(p.anim.as_deref()),
        Clip::Idle | Clip::Sit => p.anim.as_deref(),
    }
}

/// Seconds a clip change takes to blend from the pose shown into the new clip [design: the
/// game crosses between clips; the length is a guess].
const BLEND: f32 = 0.25;
/// The furthest a head turns to look at something, radians (neck and head together)
/// [design].
const LOOK_LIMIT: f32 = 1.05;

/// An object drawn with a texture the game's scripts swapped onto it (SwapTexture: the
/// psych test's card), while the game has it in the world.
#[derive(Clone, Debug)]
pub struct SwapObject {
    pub place: Place,
    pub world: Mat4,
    /// One-bone model in `actors/models`.
    pub model: String,
    pub texture: Option<glow::Texture>,
    pub shown: bool,
}

/// An object that moves in place (`nvv_cooked::objects`: a door that opens where it
/// stands, an object scripts animate): drawn from its own nodes with the clip it plays.
#[derive(Clone, Debug)]
pub struct AnimObject {
    pub place: Place,
    pub world: Mat4,
    /// Its nodes (`actors/skeletons`) and its model bound to them (`actors/models`).
    pub skeleton: String,
    pub model: String,
    /// The clip it plays, seconds into it and whether it holds at its end (a clamped
    /// sequence); none: its stored pose.
    pub clip: Option<(String, f32, bool)>,
    pub shown: bool,
}

/// The models an actor is drawn from when its clothes changed in play.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layers {
    pub models: Vec<String>,
    pub body: Option<String>,
    pub hands: Option<String>,
    /// A colour each layer is drawn in instead of its own (hair and beards cooked white,
    /// HCLR × 2), by position in `models`; empty: none.
    pub tints: Vec<Option<[f32; 3]>>,
}

/// Packs the 64-bone V.A.T.S. highlight mask into 4 × 16-bit integer bitmasks (`0..=65535.0`)
/// stored in a single `highp vec4 u_hl` uniform instead of `float u_hl[64]`.
fn pack_part_mask(palette: &[usize], parents: &[Option<usize>], part: Option<usize>) -> [f32; 4] {
    let Some(part) = part else { return [0.0; 4] };
    let mut bits = [0u16; 4];
    for (slot, &bone) in palette.iter().take(64).enumerate() {
        let mut b = bone;
        for _ in 0..parents.len() {
            if b == part {
                bits[slot >> 4] |= 1u16 << (slot & 15);
                break;
            }
            let Some(parent) = parents.get(b).copied().flatten() else { break };
            b = parent;
        }
    }
    bits.map(|w| w as f32)
}

/// A placed actor as the game moves it: where it is, how it faces, its health and clip.
#[derive(Clone, Copy, Debug)]
pub struct ActorState {
    pub pos: Vec3,
    /// The z rotation as the records store it (radians, clockwise from north).
    pub rot_z: f32,
    pub health: f32,
    pub max_health: f32,
    pub clip: Clip,
    /// Seconds into the current clip.
    pub anim_t: f32,
    pub dead: bool,
    /// 0 standing .. 1 lying (the fall after death).
    pub fall: f32,
}

/// Statistics for the log.
#[derive(Default, Clone, Copy, Debug)]
pub struct ActorStats {
    pub placed: usize,
    pub drawn: usize,
    pub models_loaded: usize,
    pub triangles: u64,
}

pub struct ActorSet {
    dir: PathBuf,
    /// Each actor's walk clip (`actors/walk.txt`), when cooked.
    pub walk: Vec<Option<String>>,
    /// Actors not in the world now (disabled by the game's scripts): not drawn, shot or
    /// talked to.
    pub hidden: std::collections::HashSet<usize>,
    /// Actors drawn see-through by their scripts (`SetActorAlpha`: Dead Money's holograms,
    /// Lonesome Road's Marked Men): their opacity, below 1; at 0 not drawn (still in the
    /// world: shot and talked to as before).
    pub opacity: HashMap<usize, f32>,
    /// V.A.T.S.'s highlight: the actor, the skeleton bone of the part picked, its strength
    /// (0 to 1, pulsing) and its colour (New Vegas's HUD amber).
    pub highlight: Option<(usize, Option<usize>, f32, [f32; 3])>,
    pub placed: Vec<Placed>,
    pub states: Vec<ActorState>,
    skeletons: HashMap<String, Option<Rc<SkelRt>>>,
    models: HashMap<String, Option<Rc<ModelRt>>>,
    anims: HashMap<String, Option<Rc<AnimRt>>>,
    programs: [(glow::Program, Uniforms); 2],
    pub stats: ActorStats,
    /// Load models on the calling thread (the PC examples); else on workers.
    pub sync: bool,
    /// Models held in the hand (actor index → one-bone model in `actors/models`).
    pub held: HashMap<usize, String>,
    /// A change laid over an actor's whole pose (model space), its weapon included: the
    /// first-person arms brought up onto the eye down the sights (true iron sights).
    pub adjust: HashMap<usize, Mat4>,
    /// Models drawn at an actor's weapon node, each with its place under the node (the
    /// muzzle flash), while `attached_on`.
    pub attached: HashMap<usize, Vec<(String, Mat4)>>,
    pub attached_on: bool,
    /// A texture drawn on an actor instead of its own (the Pip-Boy's glass shows the menu).
    pub texture_override: HashMap<usize, glow::Texture>,
    /// A clip laid over an actor's upper body and its time (the player aiming while walking).
    pub overlay: HashMap<usize, (String, f32)>,
    pub(crate) overlay_whole: HashSet<usize>,
    /// An idle the game asks an actor to play (a speaker idle, a script's PlayIdle, a
    /// talking gesture): its clip, its time and its weight (0 to 1, its fades), laid over
    /// the bones the clip moves (the game's `crate::gameidles` drives it).
    pub idle_layer: HashMap<usize, (String, f32, f32)>,
    /// A speaking actor's own copies of its head parts' batches (by the cooked model's
    /// batch), their vertices moved by its lip sync (`face_begin`, `face_update`).
    face: HashMap<usize, Vec<(usize, GpuPart)>>,
    /// Bones a ragdoll moves, in the world (bone, matrix): they replace the clip's, and the
    /// bones under them follow (`nvv_ragdoll`).
    pub ragdoll: HashMap<usize, Vec<(usize, Mat4)>>,
    /// The seated loop by skeleton (`actors/sit.txt`): what an actor on a seat plays.
    pub sit: HashMap<String, String>,
    /// An actor's own clip on furniture (getting on, the marker's loop, getting off),
    /// played for `Clip::Sit` instead of its skeleton's seated loop.
    pub seat_clip: HashMap<usize, String>,
    /// Actors whose next clip change is a cut, not a blend (furniture clips play in
    /// different frames, NVForever furniture.md §7).
    no_fade: std::collections::HashSet<usize>,
    /// Where an actor looks (a point in the world): its neck and head turn toward it within
    /// [`LOOK_LIMIT`], easing there and back.
    pub look_at: HashMap<usize, Vec3>,
    /// An actor drawn in layers (its clothes changed in play, `actors/outfits.txt`): the
    /// models drawn (the head first), and its bare body's and hands' models, whose skins its
    /// worn layers take.
    pub layers: HashMap<usize, Layers>,
    /// A speaking actor's head turn from its voice's lip file (pitch up, roll right, yaw to
    /// its right; radians), on top of its pose and its look (NVForever lipsync.md §5.1).
    pub nod: HashMap<usize, [f32; 3]>,
    /// What was cut from an actor (dismemberment): by actor, then by cooked model's name.
    cut: HashMap<usize, HashMap<String, CutSet>>,
    look_now: HashMap<usize, glam::Quat>,
    /// The clip each actor was last drawn with and that pose's bones (its parents' space),
    /// and a pose being blended out of after a change (bones, seconds since).
    shown: HashMap<usize, (Option<String>, Vec<Affine3A>)>,
    fading: HashMap<usize, (Vec<Affine3A>, f32)>,
    last_seconds: f32,
    /// Objects drawn with a swapped texture (`SwapObject`).
    pub objects: Vec<SwapObject>,
    /// The loose objects near the player (items, clutter that can be held), drawn on
    /// their own within [`LOOSE_DISTANCE`] and the view.
    pub loose: Vec<SwapObject>,
    /// The objects that move in place in the place shown (`AnimObject`).
    pub animated: Vec<AnimObject>,
    pending: std::collections::HashSet<String>,
    tx: Sender<ModelLoad>,
    rx: Receiver<ModelLoad>,
    /// Clips read on the workers (the streamed set: a clip read on the main thread on first
    /// use, run or attack when a fight starts, cost frames of 170 ms on the Vita, observed
    /// 2026-11-28).
    clip_tx: Sender<(String, Option<AnimFile>)>,
    clip_rx: Receiver<(String, Option<AnimFile>)>,
    clips_pending: std::collections::HashSet<String>,
    /// Longest main-thread upload in one frame since the last `take_upload_ms`.
    upload_ms_max: f32,
}

impl ActorSet {
    /// Set a committed attack that animates the whole skeleton.
    pub fn full_attack(&mut self, actor: usize, clip: Option<(&str, f32)>) {
        if let Some((file, elapsed)) = clip {
            self.overlay.insert(actor, (file.to_string(), elapsed));
            self.overlay_whole.insert(actor);
        } else if self.overlay_whole.remove(&actor) {
            self.overlay.remove(&actor);
        }
    }

    /// Reads `dir/actors/actors.txt` and builds the skinning shaders; None without actors.
    pub fn load(r: &mut Renderer, dir: &Path) -> Option<Result<ActorSet, String>> {
        let text = std::fs::read_to_string(dir.join(fmt::ACTOR_DIR).join("actors.txt")).ok()?;
        let placed = fmt::read_placed(&text);
        // Walk clips by reference (`nvv-actors`: `actors/walk.txt`, "REF clip" a line).
        let walks: HashMap<u32, String> = std::fs::read_to_string(dir.join(fmt::ACTOR_DIR).join("walk.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let (r, c) = l.split_once(' ')?;
                Some((u32::from_str_radix(r, 16).ok()?, c.trim().to_string()))
            })
            .collect();
        let walk: Vec<Option<String>> = placed.iter().map(|p| walks.get(&p.form_id).cloned()).collect();
        // Initially disabled (`actors/disabled.txt`): hidden until the game enables them.
        let disabled: std::collections::HashSet<u32> = std::fs::read_to_string(dir.join(fmt::ACTOR_DIR).join("disabled.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| u32::from_str_radix(l.trim(), 16).ok())
            .collect();
        let hidden: std::collections::HashSet<usize> = placed.iter().enumerate().filter(|(_, p)| disabled.contains(&p.form_id)).map(|(i, _)| i).collect();
        let programs = match shared_programs(r) {
            Ok(p) => p,
            Err(e) => return Some(Err(e)),
        };
        let stats = ActorStats { placed: placed.len(), ..Default::default() };
        let states = placed
            .iter()
            .map(|p| ActorState {
                pos: Vec3::from(p.pos),
                rot_z: p.rot[2],
                health: p.health.max(1) as f32,
                max_health: p.health.max(1) as f32,
                clip: Clip::Idle,
                anim_t: (p.form_id % 997) as f32 * 0.37,
                dead: false,
                fall: 0.0,
            })
            .collect();
        let (tx, rx) = channel();
        let (clip_tx, clip_rx) = channel();
        // The seated loop by skeleton (`nvv-actors --opening`): "<skeleton> <clip> ...".
        let sit_text = std::fs::read_to_string(dir.join(fmt::ACTOR_DIR).join("sit.txt")).unwrap_or_default();
        let sit: HashMap<String, String> = sit_text
            .lines()
            .filter_map(|l| {
                let mut f = l.split_whitespace();
                Some((f.next()?.to_string(), f.next()?.to_string()))
            })
            .collect();
        Some(Ok(ActorSet {
            dir: dir.to_path_buf(),
            placed,
            walk,
            hidden,
            opacity: HashMap::new(),
            highlight: None,
            states,
            skeletons: HashMap::new(),
            models: HashMap::new(),
            anims: HashMap::new(),
            programs,
            stats,
            sync: false,
            held: HashMap::new(),
            adjust: HashMap::new(),
            attached: HashMap::new(),
            attached_on: false,
            texture_override: HashMap::new(),
            overlay: HashMap::new(),
            overlay_whole: HashSet::new(),
            idle_layer: HashMap::new(),
            face: HashMap::new(),
            ragdoll: HashMap::new(),
            cut: HashMap::new(),
            sit,
            look_at: HashMap::new(),
            layers: HashMap::new(),
            nod: HashMap::new(),
            look_now: HashMap::new(),
            shown: HashMap::new(),
            fading: HashMap::new(),
            seat_clip: HashMap::new(),
            no_fade: Default::default(),
            last_seconds: 0.0,
            objects: Vec::new(),
            loose: Vec::new(),
            animated: Vec::new(),
            pending: Default::default(),
            tx,
            rx,
            clip_tx,
            clip_rx,
            clips_pending: Default::default(),
            upload_ms_max: 0.0,
        }))
    }

    /// A set with no placed actors (actors are pushed by the caller: the Pip-Boy rig).
    pub fn empty(r: &mut Renderer, dir: &Path) -> Result<ActorSet, String> {
        let programs = shared_programs(r)?;
        let (tx, rx) = channel();
        let (clip_tx, clip_rx) = channel();
        Ok(ActorSet {
            dir: dir.to_path_buf(),
            placed: Vec::new(),
            walk: Vec::new(),
            hidden: Default::default(),
            opacity: HashMap::new(),
            highlight: None,
            states: Vec::new(),
            skeletons: HashMap::new(),
            models: HashMap::new(),
            anims: HashMap::new(),
            programs,
            stats: ActorStats::default(),
            sync: true,
            held: HashMap::new(),
            adjust: HashMap::new(),
            attached: HashMap::new(),
            attached_on: false,
            texture_override: HashMap::new(),
            overlay: HashMap::new(),
            overlay_whole: HashSet::new(),
            idle_layer: HashMap::new(),
            face: HashMap::new(),
            ragdoll: HashMap::new(),
            sit: HashMap::new(),
            look_at: HashMap::new(),
            layers: HashMap::new(),
            cut: HashMap::new(),
            nod: HashMap::new(),
            look_now: HashMap::new(),
            shown: HashMap::new(),
            fading: HashMap::new(),
            seat_clip: HashMap::new(),
            no_fade: Default::default(),
            last_seconds: 0.0,
            objects: Vec::new(),
            loose: Vec::new(),
            animated: Vec::new(),
            pending: Default::default(),
            tx,
            rx,
            clip_tx,
            clip_rx,
            clips_pending: Default::default(),
            upload_ms_max: 0.0,
        })
    }

    /// Reads and uploads every placed actor's skeleton, model and idle clip now (a small set
    /// drawn all at once later: the Pip-Boy rig).
    pub fn preload(&mut self, r: &mut Renderer) {
        for i in 0..self.placed.len() {
            let p = self.placed[i].clone();
            let _ = self.skeleton(&p.skeleton);
            let _ = self.model(r, &p.model, &|_| {});
            if let Some(a) = p.anim.as_deref() {
                let _ = self.anim(a);
            }
        }
    }

    fn read(&self, sub: &str, name: &str) -> Option<Vec<u8>> {
        nvv_cooked::texpak::read_actor_file(&self.dir, sub, name)
    }

    /// Lays corpse `i` out in the pose its reference stores (`XRGD`, cooked as
    /// `actors/poses.txt`), as NVForever does for a corpse placed by the designers
    /// (dead-on-spawn.md §5, engine `authored_pose`): `bodies` are its skeleton's ragdoll
    /// bodies in order, each (position, angles, node name); the first, the root body, lies
    /// at the reference (`at`, its `angles` and drawn `scale`) turned by its own angles; the
    /// others are their bone's transform under its parent node; the nodes without a body
    /// keep their bind pose. Drawn as a ragdoll at rest (its bones' world matrices), it does
    /// not fall. False when the skeleton or the root body's node is missing.
    pub fn set_stored_pose(&mut self, i: usize, at: Vec3, angles: [f32; 3], scale: f32, bodies: &[([f32; 3], [f32; 3], String)]) -> bool {
        let Some(p) = self.placed.get(i).cloned() else { return false };
        let Some(sk) = self.skeleton(&p.skeleton) else { return false };
        let find = |n: &str| sk.names.iter().position(|m| m.eq_ignore_ascii_case(n));
        let Some((first, rest)) = bodies.split_first() else { return false };
        let Some(root) = find(&first.2) else { return false };
        // A reference's rotation: Rx(-x) Ry(-y) Rz(-z) (`nvv_esm::typed::Placement::rotation`).
        let turn = |a: [f32; 3]| glam::Mat3::from_rotation_x(-a[0]) * glam::Mat3::from_rotation_y(-a[1]) * glam::Mat3::from_rotation_z(-a[2]);
        let mut local = sk.bind_local.clone();
        for (pos, ang, name) in rest {
            let Some(b) = find(name) else { continue };
            let (sc, _, _) = local[b].to_scale_rotation_translation();
            local[b] = Affine3A::from_mat3_translation(turn(*ang) * glam::Mat3::from_diagonal(sc), Vec3::from(*pos));
        }
        let reference = turn(angles);
        let root_world = Affine3A::from_mat3_translation(reference * turn(first.1) * glam::Mat3::from_diagonal(Vec3::splat(scale)), at + reference * (Vec3::from(first.0) * scale));
        let mut world: Vec<Option<Affine3A>> = vec![None; sk.parents.len()];
        world[root] = Some(root_world);
        // Parents come before their children in the cooked skeleton.
        for b in 0..world.len() {
            if b == root {
                continue;
            }
            if let Some(pw) = sk.parents[b].filter(|&p| p < b).and_then(|p| world[p]) {
                world[b] = Some(pw * local[b]);
            }
        }
        let rag: Vec<(usize, Mat4)> = world.iter().enumerate().filter_map(|(b, w)| Some((b, Mat4::from(*w.as_ref()?)))).collect();
        self.ragdoll.insert(i, rag);
        true
    }

    fn skeleton(&mut self, name: &str) -> Option<Rc<SkelRt>> {
        if let Some(s) = self.skeletons.get(name) {
            return s.clone();
        }
        let s = self.read("skeletons", name).and_then(|b| SkeletonFile::from_bytes(&b).ok()).map(|f| Rc::new(skel_rt(&f)));
        self.skeletons.insert(name.to_string(), s.clone());
        s
    }

    /// Sets `bone_name`'s rest local transform on `actor`'s skeleton from the last frame of
    /// `clip_name` when that clip keys it, or restores the skeleton bind pose when absent
    /// [NVForever weapons.rs `WeaponHold::rest`].
    pub fn set_bone_rest_from_clip(&mut self, actor: usize, bone_name: &str, clip_name: Option<&str>) {
        let Some(skel_name) = self.placed.get(actor).map(|p| p.skeleton.clone()) else { return };
        let _ = self.skeleton(&skel_name);
        let anim = clip_name.and_then(|c| self.anim(c));
        let Some(Some(rc)) = self.skeletons.get_mut(&skel_name) else { return };
        let sk = Rc::make_mut(rc);
        let Some(b) = sk.names.iter().position(|n| n.eq_ignore_ascii_case(bone_name)) else { return };
        sk.bind_local[b] = anim
            .as_ref()
            .and_then(|a| {
                let k = a.bones.iter().position(|&ab| ab == b)?;
                a.frames.last()?.get(k).map(affine)
            })
            .unwrap_or(sk.orig_bind_local[b]);
    }

    fn anim(&mut self, name: &str) -> Option<Rc<AnimRt>> {
        if let Some(a) = self.anims.get(name) {
            return a.clone();
        }
        let t = std::time::Instant::now();
        let a = self.read("anims", name).and_then(|b| AnimFile::from_bytes(&b).ok()).filter(|a| !a.frames.is_empty()).map(|a| {
            Rc::new(AnimRt { fps: a.fps.max(1.0), bones: a.bones.iter().map(|&b| b as usize).collect(), frames: a.frames })
        });
        SYNC_LOAD_US[2].fetch_add(t.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        SYNC_LOAD_US[3].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.anims.insert(name.to_string(), a.clone());
        a
    }

    /// Every bone of actor `i` in the world as it is drawn now (where a ragdoll starts) and
    /// its skeleton's file name.
    pub fn bones_world(&mut self, i: usize) -> Option<(String, Vec<Mat4>)> {
        let p = self.placed.get(i)?.clone();
        let st = self.states[i];
        let sk = self.skeleton(&p.skeleton)?;
        let walk = self.walk.get(i).cloned().flatten();
        // Seated: the seated loop, as drawn (the idle put a sitting actor's head where a
        // standing one's is).
        let sit = if st.clip == Clip::Sit { self.seat_clip.get(&i).or_else(|| self.sit.get(&p.skeleton)).cloned() } else { None };
        let clip = sit.as_deref().or(clip_file(&p, walk.as_ref(), st.clip));
        let anim = clip.and_then(|a| self.anims.get(a).cloned().flatten());
        let world_m = state_matrix(&p, &ActorState { fall: 0.0, ..st });
        let w = pose(&sk, anim.as_deref(), st.anim_t);
        Some((p.skeleton.clone(), w.iter().map(|b| world_m * Mat4::from(*b)).collect()))
    }

    /// Reads clip `name` now (a clip laid over later); its length in seconds.
    /// Reads model `name` now (a weapon's attached model).
    /// Gives actor `i` its own copies of batches of its model (cooked batch, vertices,
    /// indices), drawn instead of the shared ones until [`Self::face_end`]: a speaking
    /// face. False when its model is not in.
    pub fn face_begin(&mut self, r: &mut Renderer, i: usize, batches: &[(usize, &[u8], &[u16])]) -> bool {
        self.face_end(r, i);
        let Some(name) = self.model_of(i).map(|(n, _)| n.to_string()) else { return false };
        let Some(m) = self.models.get(&name).cloned().flatten() else { return false };
        let mut own = Vec::new();
        for (fb, verts, idx) in batches {
            let Some(k) = m.file_index.iter().position(|x| x == fb) else { continue };
            let shared = &m.batches[k];
            if let Ok(p) = r.upload_actor(verts, idx, shared.texture, shared.alpha) {
                own.push((*fb, p));
            }
        }
        let any = !own.is_empty();
        if any {
            self.face.insert(i, own);
        }
        any
    }

    /// New vertices for actor `i`'s own copy of cooked batch `fb`.
    pub fn face_update(&mut self, r: &mut Renderer, i: usize, fb: usize, verts: &[u8]) {
        if let Some(p) = self.face.get(&i).and_then(|f| f.iter().find(|(b, _)| *b == fb)) {
            r.update_vertices(&p.1, verts);
        }
    }

    /// Actor `i` back on its model's shared batches.
    pub fn face_end(&mut self, r: &mut Renderer, i: usize) {
        if let Some(own) = self.face.remove(&i) {
            for (_, p) in own {
                r.delete_part(p);
            }
        }
    }

    /// Actor `i`'s skeleton and pose as it is drawn now (a ragdoll included), for the parts
    /// cut from it: the names and parents of its bones, the bones' matrices and their
    /// skinning matrices in the world.
    pub fn skin_pose(&mut self, i: usize) -> Option<SkinPose> {
        let p = self.placed.get(i)?.clone();
        let st = self.states[i];
        let sk = self.skeleton(&p.skeleton)?;
        let walk = self.walk.get(i).cloned().flatten();
        let sit = if st.clip == Clip::Sit { self.seat_clip.get(&i).or_else(|| self.sit.get(&p.skeleton)).cloned() } else { None };
        let clip = sit.as_deref().or(clip_file(&p, walk.as_ref(), st.clip));
        let anim = clip.and_then(|a| self.anims.get(a).cloned().flatten());
        let ragdolled = self.ragdoll.contains_key(&i);
        let world_m = if ragdolled { state_matrix(&p, &ActorState { fall: 0.0, ..st }) } else { state_matrix(&p, &st) };
        let mut world = pose(&sk, anim.as_deref(), st.anim_t);
        if let Some(rag) = self.ragdoll.get(&i) {
            apply_ragdoll(&sk, &mut world, rag, &world_m);
        }
        let bone_world: Vec<Mat4> = world.iter().map(|b| world_m * Mat4::from(*b)).collect();
        let skin: Vec<Mat4> = world.iter().enumerate().map(|(b, w)| world_m * Mat4::from(*w * sk.inv_bind_world.get(b).copied().unwrap_or(Affine3A::IDENTITY))).collect();
        Some(SkinPose { names: sk.names.clone(), parents: sk.parents.clone(), bone_world, skin })
    }

    /// The cooked model `name` of an actor, as the renderer holds it: how many of its cooked
    /// batches there are (the caps included) and which it uploaded, for a cut to be made.
    pub fn model_batches(&mut self, r: &mut Renderer, name: &str) -> Option<usize> {
        let m = self.model(r, name, &|_| {})?;
        Some(m.file_batches.len())
    }

    /// Gives actor `i` its own copies of batches of its model `model` (cooked batch,
    /// vertices, indices), drawn instead of the shared ones, and leaves `hide` out: what is
    /// left of it with parts gone, and the caps of those. A batch past the model's uploaded
    /// ones is a cap, drawn too. False when the model is not in.
    pub fn cut_begin(&mut self, r: &mut Renderer, i: usize, model: &str, batches: &[(usize, &[u8], &[u16])], hide: &[usize]) -> bool {
        let Some(m) = self.models.get(model).cloned().flatten() else { return false };
        let mut set = CutSet { hide: hide.to_vec(), ..Default::default() };
        for (fb, verts, idx) in batches {
            let Some((tex, alpha)) = m.file_batches.get(*fb).copied() else { continue };
            if idx.is_empty() {
                set.hide.push(*fb);
                continue;
            }
            if let Ok(p) = r.upload_actor(verts, idx, tex, alpha) {
                set.parts.push((*fb, p));
            }
        }
        // What was cut before is replaced.
        if let Some(old) = self.cut.entry(i).or_default().insert(model.to_string(), set) {
            for (_, p) in old.parts {
                r.delete_part(p);
            }
        }
        true
    }

    /// Takes back what was cut from actor `i` (it is whole again).
    pub fn cut_end(&mut self, r: &mut Renderer, i: usize) {
        if let Some(all) = self.cut.remove(&i) {
            for (_, set) in all {
                for (_, p) in set.parts {
                    r.delete_part(p);
                }
            }
        }
    }

    /// Whether actor `i` has had parts cut.
    pub fn is_cut(&self, i: usize) -> bool {
        self.cut.contains_key(&i)
    }

    /// Makes model `name` from a cooked model made now (a severed limb: its triangles skinned
    /// where they were), drawn like any one-bone model (`SwapObject`). The textures it names
    /// are those of models already up.
    pub fn add_model(&mut self, r: &mut Renderer, name: &str, f: &ModelFile) {
        let m = upload_model(r, Some(&self.dir), f, &[], false, true);
        if let Some(Some(old)) = self.models.insert(name.to_string(), Some(Rc::new(m))) {
            if let Ok(old) = Rc::try_unwrap(old) {
                free_model_rt(r, old);
            }
        }
    }

    /// Forgets a model made by [`ActorSet::add_model`] (its parts' memory is let go).
    pub fn drop_model(&mut self, r: &mut Renderer, name: &str) {
        if let Some(Some(m)) = self.models.remove(name) {
            if let Ok(m) = Rc::try_unwrap(m) {
                free_model_rt(r, m);
            }
        }
    }

    /// Evicts cached disk-backed actor models and distant clips not needed near `(here, camera)`
    /// (called on interior/exterior transitions and worldspace switches). Custom models created
    /// by [`Self::add_model`] and models referenced by active `face`/`cut` overrides are kept.
    pub fn trim_away(&mut self, r: &mut Renderer, here: Place, camera: Vec3) {
        if self.sync {
            return;
        }
        let mut keep_models: HashSet<String> = HashSet::new();
        let mut keep_anims: HashSet<String> = HashSet::new();
        let keep_dist = ACTOR_DISTANCE * 2.0;
        for (i, p) in self.placed.iter().enumerate() {
            let active_override = self.face.contains_key(&i) || self.cut.contains_key(&i);
            let near = p.place == here && !self.hidden.contains(&i) && self.states[i].pos.distance(camera) < keep_dist;
            if !near && !active_override {
                continue;
            }
            keep_models.insert(p.model.clone());
            if let Some(l) = self.layers.get(&i) {
                for m in &l.models {
                    keep_models.insert(m.clone());
                }
                if let Some(b) = &l.body {
                    keep_models.insert(b.clone());
                }
                if let Some(h) = &l.hands {
                    keep_models.insert(h.clone());
                }
            }
            if let Some(h) = self.held.get(&i) {
                keep_models.insert(h.clone());
            }
            if let Some(att) = self.attached.get(&i) {
                for (m, _) in att {
                    keep_models.insert(m.clone());
                }
            }
            if let Some(cuts) = self.cut.get(&i) {
                for m in cuts.keys() {
                    keep_models.insert(m.clone());
                }
            }
            if let Some(a) = &p.anim {
                keep_anims.insert(a.clone());
            }
            if let Some(a) = &p.run {
                keep_anims.insert(a.clone());
            }
            if let Some(a) = &p.attack {
                keep_anims.insert(a.clone());
            }
            if let Some(Some(w)) = self.walk.get(i) {
                keep_anims.insert(w.clone());
            }
            if let Some(s) = self.sit.get(&p.skeleton) {
                keep_anims.insert(s.clone());
            }
            if let Some((c, _)) = self.overlay.get(&i) {
                keep_anims.insert(c.clone());
            }
            if let Some((c, _, _)) = self.idle_layer.get(&i) {
                keep_anims.insert(c.clone());
            }
        }
        for o in self.objects.iter().chain(&self.loose) {
            if o.shown && o.place == here {
                keep_models.insert(o.model.clone());
            }
        }
        for o in &self.animated {
            if o.shown && o.place == here {
                keep_models.insert(o.model.clone());
                if let Some((c, _, _)) = &o.clip {
                    keep_anims.insert(c.clone());
                }
            }
        }
        let drop_names: Vec<String> = self
            .models
            .iter()
            .filter_map(|(name, opt)| {
                let rc = opt.as_ref()?;
                if rc.custom || keep_models.contains(name) || Rc::strong_count(rc) > 1 {
                    return None;
                }
                Some(name.clone())
            })
            .collect();
        for name in drop_names {
            if let Some(Some(rc)) = self.models.remove(&name) {
                if let Ok(m) = Rc::try_unwrap(rc) {
                    free_model_rt(r, m);
                }
            }
        }
        if self.anims.len() > 96 {
            self.anims.retain(|name, opt| opt.is_none() || keep_anims.contains(name));
        }
    }

    /// Forgets the poses shown (no blend from them into the next clips): a weapon change on
    /// the player's rigs.
    pub fn forget_poses(&mut self) {
        self.shown.clear();
        self.fading.clear();
    }

    /// The cooked model file name of actor `i`, and whether it is uploaded.
    pub fn model_of(&self, i: usize) -> Option<(&str, bool)> {
        let p = self.placed.get(i)?;
        let name = self.layers.get(&i).and_then(|l| l.models.first()).unwrap_or(&p.model);
        Some((name.as_str(), self.models.get(name).is_some_and(|m| m.is_some())))
    }

    pub fn preload_model(&mut self, r: &mut Renderer, name: &str) {
        let _ = self.model(r, name, &|_| {});
    }

    /// Actor `i`'s clip on furniture (None: its skeleton's seated loop), changed with a
    /// cut. Whether it is this actor's skeleton's clip to play is the caller's to know.
    pub fn set_seat_clip(&mut self, i: usize, clip: Option<&str>) {
        if self.seat_clip.get(&i).map(String::as_str) == clip {
            return;
        }
        match clip {
            Some(c) => {
                self.seat_clip.insert(i, c.to_string());
            }
            None => {
                self.seat_clip.remove(&i);
            }
        }
        self.no_fade.insert(i);
    }

    /// The index of bone `name` in actor `i`'s skeleton (as [`Self::bones_world`] orders them).
    pub fn bone_index(&mut self, i: usize, name: &str) -> Option<usize> {
        let skeleton = self.placed.get(i)?.skeleton.clone();
        let sk = self.skeleton(&skeleton)?;
        sk.names.iter().position(|n| n.eq_ignore_ascii_case(name))
    }

    /// Actor `i`'s next clip change is a cut, not a blend.
    pub fn cut(&mut self, i: usize) {
        self.no_fade.insert(i);
    }

    pub fn preload_clip(&mut self, name: &str) -> Option<f32> {
        let a = self.anim(name)?;
        Some((a.frames.len().max(2) - 1) as f32 / a.fps)
    }

    /// An actor's bounding sphere in the world (once its model is in).
    pub fn bounds(&self, i: usize) -> Option<(Vec3, f32)> {
        let p = &self.placed[i];
        let m = self.models.get(&p.model)?.as_ref()?;
        let w = state_matrix(p, &self.states[i]);
        Some((w.transform_point3(m.center), m.radius * p.scale.abs()))
    }

    /// Horizontal radius and height for movement around actors, separate from hit volumes.
    pub fn movement_body_size(&self, i: usize) -> (f32, f32) {
        let p = &self.placed[i];
        let (radius, height) = self.models.get(&p.model).and_then(Option::as_ref).map_or((22.0, 128.0), |m| m.body_size);
        let scale = p.scale.abs();
        ((radius * scale).clamp(10.0, 64.0), (height * scale).clamp(24.0, 240.0))
    }

    /// The length (seconds) of an actor's clip, once it is in.
    pub fn clip_length(&self, i: usize, clip: Clip) -> Option<f32> {
        let p = &self.placed[i];
        let name = clip_file(p, self.walk.get(i).and_then(|w| w.as_ref()), clip)?;
        let a = self.anims.get(name)?.as_ref()?;
        Some((a.frames.len().max(2) - 1) as f32 / a.fps)
    }

    /// The nearest living actor of `place` a ray from `o` along unit `d` hits within `max`,
    /// tested against a sphere of 0.6 × its bounding radius around its bounds' centre.
    pub fn hit(&self, place: Place, o: Vec3, d: Vec3, max: f32) -> Option<(usize, f32)> {
        self.hit_in(0..self.placed.len(), place, o, d, max)
    }

    /// [`ActorSet::hit`] among the actors `ids` only (the fight's near list).
    pub fn hit_in(&self, ids: impl IntoIterator<Item = usize>, place: Place, o: Vec3, d: Vec3, max: f32) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32)> = None;
        for i in ids {
            if self.placed[i].place != place || self.states[i].dead || self.hidden.contains(&i) || self.states[i].pos.distance(o) > max + 500.0 {
                continue;
            }
            let Some((c, r)) = self.bounds(i) else { continue };
            let r = r * 0.6;
            let oc = c - o;
            let t = oc.dot(d);
            if t < 0.0 || t > max {
                continue;
            }
            if (oc - d * t).length_squared() <= r * r && best.is_none_or(|b| t < b.1) {
                best = Some((i, t));
            }
        }
        best
    }

    /// The corpse among `ids` a line from `o` along `d` (a unit vector) strikes first within
    /// `max`: its index, how far along, and the bone nearest the line (within 22 units of
    /// it; a head's 14). Bodies lying as ragdolls are read by their bones as they lie.
    pub fn corpse_in(&mut self, ids: impl IntoIterator<Item = usize>, place: Place, o: Vec3, d: Vec3, max: f32) -> Option<(usize, f32, usize)> {
        let mut best: Option<(usize, f32, usize)> = None;
        for i in ids {
            if i >= self.placed.len() || self.placed[i].place != place || !self.states[i].dead || self.hidden.contains(&i) || self.states[i].pos.distance(o) > max + 500.0 {
                continue;
            }
            // Far from the line: no need to read its bones (a body's reach is about 200).
            let c = self.states[i].pos + Vec3::Z * 40.0;
            let oc = c - o;
            let t = oc.dot(d);
            if t < -150.0 || t > max + 150.0 || (oc - d * t).length() > 230.0 {
                continue;
            }
            let bones: Vec<(usize, Vec3)> = match self.ragdoll.get(&i) {
                Some(r) => r.iter().map(|(b, m)| (*b, m.w_axis.truncate())).collect(),
                None => match self.bones_world(i) {
                    Some((_, ws)) => ws.iter().enumerate().map(|(b, m)| (b, m.w_axis.truncate())).collect(),
                    None => continue,
                },
            };
            let skel = self.placed[i].skeleton.clone();
            let names = self.skeleton(&skel).map(|s| s.names.clone());
            for (b, p) in bones {
                let along = (p - o).dot(d);
                if along <= 0.0 || along > max {
                    continue;
                }
                let off = (p - (o + d * along)).length();
                let head = names.as_ref().and_then(|n| n.get(b)).is_some_and(|n| n.to_ascii_lowercase().contains("head"));
                if off < if head { 14.0 } else { 22.0 } && best.is_none_or(|x| along < x.1) {
                    best = Some((i, along, b));
                }
            }
        }
        best
    }

    /// Where bone `name` of actor `i` is in the world, posed by its idle clip at its clip
    /// time (`None` without the skeleton or the bone). For placing a camera (the Pip-Boy bake).
    pub fn bone_world(&mut self, i: usize, name: &str) -> Option<Mat4> {
        let p = self.placed.get(i)?.clone();
        let st = self.states[i];
        let sk = self.skeleton(&p.skeleton)?;
        let b = sk.names.iter().position(|n| n.eq_ignore_ascii_case(name))?;
        let anim = p.anim.as_deref().and_then(|a| self.anim(a));
        let world = pose(&sk, anim.as_deref(), st.anim_t);
        Some(state_matrix(&p, &st) * Mat4::from(world[b]))
    }

    /// Longest main-thread upload in one frame since the last call (for the log).
    pub fn take_upload_ms(&mut self) -> f32 {
        std::mem::take(&mut self.upload_ms_max)
    }

    /// Reads a model and its textures (on a worker).
    /// The models among `names` that are not in yet, with the folder to read them from: the
    /// caller reads them on its workers ([`ActorSet::read_model_file`]) and hands them back
    /// ([`ActorSet::take_model`]), so several are read at once instead of one after another in
    /// the frame (a new look in the Reflectron held it for 5 s on the device).
    pub fn missing_models(&self, names: &[String]) -> (std::path::PathBuf, Vec<String>) {
        (self.dir.clone(), names.iter().filter(|n| !self.models.contains_key(*n)).cloned().collect())
    }

    /// A model's file and textures read (any thread).
    pub fn read_model_file(dir: &Path, name: &str) -> ModelRead {
        Self::read_model(dir, name)
    }

    /// A model read by [`ActorSet::read_model_file`] is uploaded and kept.
    pub fn take_model(&mut self, r: &mut Renderer, name: &str, load: ModelRead) {
        if !self.models.contains_key(name) {
            let _ = self.upload(r, name, load);
        }
    }

    fn read_model(dir: &Path, name: &str) -> Option<(ModelFile, Vec<(String, Option<Vec<u8>>)>)> {
        use std::sync::atomic::Ordering::Relaxed;
        let t = std::time::Instant::now();
        let bytes = nvv_cooked::texpak::read_actor_file(dir, "models", name)?;
        let t1 = t.elapsed().as_micros() as u64;
        let f = ModelFile::from_bytes(&bytes).ok()?;
        let t2 = t.elapsed().as_micros() as u64;
        let tex: Vec<(String, Option<Vec<u8>>)> = f.textures.iter().map(|n| (n.clone(), nvv_cooked::read_texture(dir, n))).collect();
        let t3 = t.elapsed().as_micros() as u64;
        MODEL_READ_US[0].fetch_add(t1, Relaxed);
        MODEL_READ_US[1].fetch_add(t2 - t1, Relaxed);
        MODEL_READ_US[2].fetch_add(t3 - t2, Relaxed);
        MODEL_READ_US[3].fetch_add((bytes.len() + tex.iter().map(|x| x.1.as_ref().map_or(0, |b| b.len())).sum::<usize>()) as u64 / 1024, Relaxed);
        Some((f, tex))
    }

    /// The model if it is in; otherwise asks for it (read on a worker, or here when `sync`).
    fn model(&mut self, r: &mut Renderer, name: &str, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) -> Option<Rc<ModelRt>> {
        if let Some(m) = self.models.get(name) {
            return m.clone();
        }
        if self.sync {
            let t = std::time::Instant::now();
            let load = Self::read_model(&self.dir, name);
            let read = t.elapsed().as_micros() as u64;
            let out = self.upload(r, name, load);
            SYNC_LOAD_US[0].fetch_add(read, std::sync::atomic::Ordering::Relaxed);
            SYNC_LOAD_US[1].fetch_add((t.elapsed().as_micros() as u64).saturating_sub(read), std::sync::atomic::Ordering::Relaxed);
            SYNC_LOAD_US[3].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return out;
        }
        if !self.pending.contains(name) && self.pending.len() < MAX_MODEL_READS {
            self.pending.insert(name.to_string());
            let (dir, n, tx) = (self.dir.clone(), name.to_string(), self.tx.clone());
            spawn(Box::new(move || {
                let load = Self::read_model(&dir, &n);
                let _ = tx.send((n, load));
            }));
        }
        None
    }

    /// A clip for drawing: at once in a set read in place (`sync`), else once a worker has
    /// read it (None until then).
    fn anim_async(&mut self, name: &str, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) -> Option<Rc<AnimRt>> {
        if self.sync {
            return self.anim(name);
        }
        if let Some(a) = self.anims.get(name) {
            return a.clone();
        }
        if self.clips_pending.insert(name.to_string()) {
            let (dir, n, tx) = (self.dir.clone(), name.to_string(), self.clip_tx.clone());
            spawn(Box::new(move || {
                let a = nvv_cooked::texpak::read_actor_file(&dir, "anims", &n).and_then(|b| AnimFile::from_bytes(&b).ok()).filter(|a| !a.frames.is_empty());
                let _ = tx.send((n, a));
            }));
        }
        None
    }

    /// Uploads models the workers read, within the frame budget.
    fn collect(&mut self, r: &mut Renderer) {
        while let Ok((name, a)) = self.clip_rx.try_recv() {
            self.clips_pending.remove(&name);
            let a = a.map(|a| Rc::new(AnimRt { fps: a.fps.max(1.0), bones: a.bones.iter().map(|&b| b as usize).collect(), frames: a.frames }));
            self.anims.insert(name, a);
        }
        let t = Instant::now();
        while t.elapsed().as_secs_f32() * 1000.0 < UPLOAD_BUDGET_MS {
            let Ok((name, load)) = self.rx.try_recv() else { break };
            self.pending.remove(&name);
            self.upload(r, &name, load);
        }
        self.upload_ms_max = self.upload_ms_max.max(t.elapsed().as_secs_f32() * 1000.0);
    }

    fn upload(&mut self, r: &mut Renderer, name: &str, load: Option<(ModelFile, Vec<(String, Option<Vec<u8>>)>)>) -> Option<Rc<ModelRt>> {
        let streamed = !self.sync;
        let dir = &self.dir;
        let m = load.map(|(f, tex)| Rc::new(upload_model(r, Some(dir), &f, &tex, streamed, false)));
        if m.is_some() {
            self.stats.models_loaded += 1;
        }
        if let Some(Some(old)) = self.models.insert(name.to_string(), m.clone()) {
            if let Ok(old) = Rc::try_unwrap(old) {
                free_model_rt(r, old);
            }
        }
        m
    }

    /// Draws the actors of `place` near `camera`. `seconds` drives their idle clips; models
    /// not in yet are read with `spawn` (a worker) and drawn once uploaded.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        r: &mut Renderer,
        place: Place,
        viewproj: &Mat4,
        planes: &[Vec4; 6],
        camera: Vec3,
        light: &Lighting,
        seconds: f32,
        spawn: &dyn Fn(Box<dyn FnOnce() + Send>),
    ) {
        self.collect(r);
        self.stats.drawn = 0;
        self.stats.triangles = 0;
        let dt = (seconds - self.last_seconds).clamp(0.0, 0.1);
        self.last_seconds = seconds;
        let near: Vec<usize> = (0..self.placed.len())
            .filter(|&i| self.placed[i].place == place && !self.hidden.contains(&i) && self.opacity.get(&i).is_none_or(|&o| o > 0.0) && self.states[i].pos.distance(camera) < ACTOR_DISTANCE)
            .collect();
        let objects: Vec<SwapObject> = self.objects.iter().filter(|o| o.shown && o.place == place && o.world.w_axis.truncate().distance(camera) < ACTOR_DISTANCE).cloned().collect();
        if near.is_empty() && objects.is_empty() && self.loose.is_empty() && self.animated.is_empty() {
            return;
        }
        let mut drew_any = false;
        for i in near {
            let p = self.placed[i].clone();
            let st = self.states[i];
            let (Some(sk), Some(m)) = (self.skeleton(&p.skeleton), self.model(r, &p.model, spawn)) else { continue };
            // In layers: each layer's model (all in before it is drawn so), and the skins.
            let layered: Option<(Vec<Rc<ModelRt>>, [Option<usize>; 2], Vec<Option<[f32; 3]>>)> = self.layers.get(&i).cloned().and_then(|l| {
                let ms: Vec<Option<Rc<ModelRt>>> = l.models.iter().map(|n| self.model(r, n, spawn)).collect();
                // The skin texture of the body (hands) layer: its batch marked as skin (the
                // race upper body's underwear is a batch of its own), else its first.
                let mut skin_of = |this: &mut Self, n: &Option<String>, kind: u8| {
                    n.as_ref().and_then(|n| this.model(r, n, spawn)).and_then(|m| {
                        let k = m.skin.iter().position(|&s| s == kind).unwrap_or(0);
                        m.batches.get(k).and_then(|b| b.texture)
                    })
                };
                let skins = [skin_of(self, &l.body, 1), skin_of(self, &l.hands, 2)];
                ms.into_iter().collect::<Option<Vec<_>>>().map(|v| (v, skins, l.tints.clone()))
            });
            let walk = self.walk.get(i).cloned().flatten();
            let sit = if st.clip == Clip::Sit { self.seat_clip.get(&i).or_else(|| self.sit.get(&p.skeleton)).cloned() } else { None };
            let clip_name = sit.as_deref().or(clip_file(&p, walk.as_ref(), st.clip));
            // A clip still being read: the idle one meanwhile. The walk and fight clips are
            // asked for as soon as the actor is drawn, before it needs them.
            for c in [walk.as_deref(), p.run.as_deref(), p.attack.as_deref()].into_iter().flatten() {
                let _ = self.anim_async(c, spawn);
            }
            let anim = clip_name.and_then(|a| self.anim_async(a, spawn)).or_else(|| p.anim.as_deref().and_then(|a| self.anim_async(a, spawn)));
            // Not drawn until a clip is in: in its bind pose it stood a frame or more with
            // its arms out (a T-pose) as it came into view.
            if anim.is_none() && p.anim.is_some() && !self.ragdoll.contains_key(&i) {
                continue;
            }
            let drawn_clip = if anim.is_some() { clip_name.map(str::to_string) } else { None };
            // A ragdoll lies where its bodies are: no falling over on top.
            let ragdolled = self.ragdoll.contains_key(&i);
            let world_m = if ragdolled { state_matrix(&p, &ActorState { fall: 0.0, ..st }) } else { state_matrix(&p, &st) };
            let world_m = self.adjust.get(&i).map_or(world_m, |a| world_m * *a);
            let c = world_m.transform_point3(m.center);
            let rad = m.radius * p.scale.abs();
            if !planes.iter().all(|pl| pl.truncate().dot(c) + pl.w >= -rad * pl.truncate().length()) {
                continue;
            }
            let _ = seconds;
            let over = self.overlay.get(&i).cloned().and_then(|(c, t)| Some((self.anim_async(&c, spawn)?, c, t)));
            let whole = self.overlay_whole.contains(&i);
            let mut local = pose_locals(&sk, anim.as_deref(), st.anim_t, over.as_ref().map(|(a, _, t)| (a.as_ref(), *t, whole)));
            let drawn_clip = if whole || p.form_id == crate::thirdperson::PLAYER_BODY_REF {
                over.as_ref().map(|(_, n, _)| format!("{}|{n}", drawn_clip.as_deref().unwrap_or(""))).or(drawn_clip)
            } else {
                drawn_clip
            };
            // The idle the game asks for, over the bones its clip moves; a clip that is not
            // in yet is asked for and left out this frame.
            let idle = self.idle_layer.get(&i).cloned().and_then(|(c, t, w)| Some((self.anim_async(&c, spawn)?, c, t, w)));
            if let (Some((a, _, t, w)), false) = (&idle, st.dead) {
                layer_idle(&mut local, a, *t, *w, sk.accum);
            }
            // The clip and the idle shown: a change of either blends in from the pose shown
            // before it (two idles in a row cross-fade).
            let drawn_clip = match (&drawn_clip, &idle) {
                (Some(c), Some((_, n, ..))) => Some(format!("{c}|{n}")),
                _ => drawn_clip,
            };
            // A new clip blends in from the pose shown before it, when this set's clock runs:
            // the player's rigs draw with no time (`seconds` 0), and a blend that never moved
            // on held the old weapon's pose on the new one (the 9mm drawn in the Varmint
            // Rifle's hands, 2026-11-30).
            let changed = self.shown.get(&i).is_some_and(|(c, _)| *c != drawn_clip);
            if changed && self.no_fade.remove(&i) {
                self.fading.remove(&i);
            } else if changed && !ragdolled && seconds > 0.0 {
                if let Some((_, before)) = self.shown.get(&i) {
                    self.fading.insert(i, (before.clone(), 0.0));
                }
            }
            if let Some((from, age)) = self.fading.get_mut(&i) {
                *age += dt;
                let k = (*age / BLEND).clamp(0.0, 1.0);
                if k >= 1.0 || from.len() != local.len() {
                    self.fading.remove(&i);
                } else {
                    let k = k * k * (3.0 - 2.0 * k);
                    for (l, f) in local.iter_mut().zip(from.iter()) {
                        *l = blend_affine(f, l, k);
                    }
                }
            }
            self.shown.insert(i, (drawn_clip, local.clone()));
            let mut world = compose(&sk, &local);
            if let Some(rag) = self.ragdoll.get(&i) {
                apply_ragdoll(&sk, &mut world, rag, &world_m);
            } else if !st.dead {
                // The head turned toward what it looks at, eased.
                let want = self.look_at.get(&i).map(|t| Affine3A::from_mat4(world_m.inverse()).transform_point3(*t));
                let now = self.look_now.get(&i).copied().unwrap_or(glam::Quat::IDENTITY);
                let goal = want.and_then(|t| look_rotation(&sk, &world, t)).unwrap_or(glam::Quat::IDENTITY);
                let eased = now.slerp(goal, 1.0 - (-dt * 5.0).exp());
                if eased.angle_between(glam::Quat::IDENTITY) > 0.002 {
                    turn_head(&sk, &mut world, eased);
                    self.look_now.insert(i, eased);
                } else {
                    self.look_now.remove(&i);
                }
                if let Some(n) = self.nod.get(&i).copied() {
                    nod_head(&sk, &mut world, n);
                }
            }
            let mut pal = Vec::with_capacity(m.palette.len() * 12);
            for &b in &m.palette {
                let k = world.get(b).copied().unwrap_or(Affine3A::IDENTITY) * sk.inv_bind_world.get(b).copied().unwrap_or(Affine3A::IDENTITY);
                let mm = Mat4::from(k);
                for row in 0..3 {
                    let r4 = mm.row(row);
                    pal.extend_from_slice(&[r4.x, r4.y, r4.z, r4.w]);
                }
            }
            if !drew_any {
                unsafe { begin(r) };
                drew_any = true;
            }
            let over = self.texture_override.get(&i).copied();
            let highlight = self.highlight.filter(|h| h.0 == i);
            let fade = 1.0 - self.opacity.get(&i).copied().unwrap_or(1.0);
            let look = |model: &ModelRt, tint: Option<[f32; 3]>| {
                let glow = highlight.map(|(_, part, strength, colour)| {
                    (pack_part_mask(&model.palette, &sk.parents, part), [colour[0], colour[1], colour[2], strength])
                });
                SkinLook { tint, glow, fade }
            };
            let face = self.face.get(&i).map(Vec::as_slice);
            let cuts = self.cut.get(&i);
            match &layered {
                Some((ms, skins, tints)) => {
                    let names = self.layers.get(&i).map(|l| l.models.clone()).unwrap_or_default();
                    for (k, lm) in ms.iter().enumerate() {
                        let mut lpal = Vec::with_capacity(lm.palette.len() * 12);
                        for &b in &lm.palette {
                            let km = world.get(b).copied().unwrap_or(Affine3A::IDENTITY) * sk.inv_bind_world.get(b).copied().unwrap_or(Affine3A::IDENTITY);
                            let mm = Mat4::from(km);
                            for row in 0..3 {
                                let r4 = mm.row(row);
                                lpal.extend_from_slice(&[r4.x, r4.y, r4.z, r4.w]);
                            }
                        }
                        let f = if k == 0 { face } else { None };
                        let tint = tints.get(k).copied().flatten();
                        let cut_k = names.get(k).and_then(|n| cuts.and_then(|c| c.get(n)));
                        self.stats.triangles += unsafe { draw_model_skin(r, &self.programs, lm, &lpal, viewproj, &world_m, camera, light, over, &look(lm, tint), f, *skins, cut_k) };
                    }
                }
                None => {
                    let cut_m = cuts.and_then(|c| c.get(&p.model));
                    self.stats.triangles += unsafe { draw_model_skin(r, &self.programs, &m, &pal, viewproj, &world_m, camera, light, over, &look(&m, None), face, [None; 2], cut_m) }
                }
            }
            // A weapon in hand, at the skeleton's weapon node (not on the dead).
            if let (Some(name), Some(b), false) = (self.held.get(&i).cloned(), sk.weapon_bone, st.dead) {
                if let (Some(hm), Some(bw)) = (self.model(r, &name, spawn), world.get(b)) {
                    let hand = world_m * Mat4::from(*bw);
                    if self.attached_on {
                        for (an, local) in self.attached.get(&i).cloned().unwrap_or_default() {
                            if let Some(am) = self.model(r, &an, spawn) {
                                let at = hand * local;
                                self.stats.triangles += unsafe { draw_model(r, &self.programs, &am, &ONE_BONE, viewproj, &at, camera, light, None, None) };
                            }
                        }
                    }
                    self.stats.triangles += unsafe { draw_model(r, &self.programs, &hm, &ONE_BONE, viewproj, &hand, camera, light, None, None) };
                }
            }
            self.stats.drawn += 1;
        }
        for o in objects {
            let Some(m) = self.model(r, &o.model, spawn) else { continue };
            if !drew_any {
                unsafe { begin(r) };
                drew_any = true;
            }
            self.stats.triangles += unsafe { draw_model(r, &self.programs, &m, &ONE_BONE, viewproj, &o.world, camera, light, o.texture, None) };
        }
        // The loose objects: within their distance (a small one nearer) and the view.
        let loose = std::mem::take(&mut self.loose);
        for o in loose.iter().filter(|o| o.shown && o.place == place) {
            let d = o.world.w_axis.truncate().distance(camera);
            if d > LOOSE_DISTANCE {
                continue;
            }
            let Some(m) = self.model(r, &o.model, spawn) else { continue };
            let rad = m.radius * o.world.x_axis.truncate().length();
            if rad < SMALL_RADIUS && d > SMALL_DISTANCE {
                continue;
            }
            let c = o.world.transform_point3(m.center);
            if !planes.iter().all(|pl| pl.truncate().dot(c) + pl.w >= -rad * pl.truncate().length()) {
                continue;
            }
            if !drew_any {
                unsafe { begin(r) };
                drew_any = true;
            }
            self.stats.triangles += unsafe { draw_model(r, &self.programs, &m, &ONE_BONE, viewproj, &o.world, camera, light, o.texture, None) };
        }
        self.loose = loose;
        // The objects that move in place: posed by their clip, within their distance.
        let animated = std::mem::take(&mut self.animated);
        // Skeletons are read on this thread: a few a frame (twenty at once held the frame
        // seconds on entering Goodsprings, 2026-11-30).
        let mut reads = 0;
        for o in animated.iter().filter(|o| o.shown && o.place == place) {
            let d = o.world.w_axis.truncate().distance(camera);
            if d > ACTOR_DISTANCE {
                continue;
            }
            if !self.skeletons.contains_key(&o.skeleton) {
                if reads >= 2 {
                    continue;
                }
                reads += 1;
            }
            let (Some(sk), Some(m)) = (self.skeleton(&o.skeleton), self.model(r, &o.model, spawn)) else { continue };
            let rad = m.radius * o.world.x_axis.truncate().length();
            if (rad < SMALL_RADIUS && d > SMALL_DISTANCE) || (rad < BIG_RADIUS && d > LOOSE_DISTANCE) {
                continue;
            }
            let c = o.world.transform_point3(m.center);
            if !planes.iter().all(|pl| pl.truncate().dot(c) + pl.w >= -rad * pl.truncate().length()) {
                continue;
            }
            let world = self.object_pose(&sk, o, Some(spawn)).unwrap_or_else(|| compose(&sk, &sk.bind_local));
            let mut pal = Vec::with_capacity(m.palette.len() * 12);
            for &b in &m.palette {
                let k = world.get(b).copied().unwrap_or(Affine3A::IDENTITY) * sk.inv_bind_world.get(b).copied().unwrap_or(Affine3A::IDENTITY);
                let mm = Mat4::from(k);
                for row in 0..3 {
                    let r4 = mm.row(row);
                    pal.extend_from_slice(&[r4.x, r4.y, r4.z, r4.w]);
                }
            }
            if !drew_any {
                unsafe { begin(r) };
                drew_any = true;
            }
            self.stats.triangles += unsafe { draw_model(r, &self.programs, &m, &pal, viewproj, &o.world, camera, light, None, None) };
        }
        self.animated = animated;
        if drew_any {
            unsafe { finish(r) };
        }
    }

    /// An animated object's bones in its model's space, posed by its clip (a clip not read
    /// yet is asked for with `spawn`, else only looked up): None while it is not in.
    fn object_pose(&mut self, sk: &SkelRt, o: &AnimObject, spawn: Option<&dyn Fn(Box<dyn FnOnce() + Send>)>) -> Option<Vec<Affine3A>> {
        let mut local = sk.bind_local.clone();
        if let Some((c, t, clamp)) = &o.clip {
            let a = match spawn {
                Some(sp) => self.anim_async(c, sp)?,
                None => self.anims.get(c).cloned().flatten()?,
            };
            if *clamp {
                layer_idle(&mut local, &a, *t, 1.0, None);
            } else {
                sample_into(&mut local, &a, *t, None, None);
            }
        }
        Some(compose(sk, &local))
    }

    /// Animated object `k`'s bones in the world as it is drawn now (its collision follows
    /// them), None while its skeleton or clip is not in.
    pub fn object_bones(&mut self, k: usize) -> Option<Vec<Mat4>> {
        let o = self.animated.get(k)?.clone();
        // Only once the draw has read it (no read here).
        let sk = self.skeletons.get(&o.skeleton).cloned().flatten()?;
        let world = self.object_pose(&sk, &o, None)?;
        Some(world.iter().map(|b| o.world * Mat4::from(*b)).collect())
    }
}

/// Animated objects smaller than this radius are drawn within [`LOOSE_DISTANCE`], bigger
/// ones (gates, reflectors) within [`ACTOR_DISTANCE`] [design].
const BIG_RADIUS: f32 = 250.0;

/// Loose objects are drawn within this many units of the camera, and those smaller than
/// [`SMALL_RADIUS`] within [`SMALL_DISTANCE`] [design: a cup is a few pixels beyond it].
pub const LOOSE_DISTANCE: f32 = 3500.0;
const SMALL_RADIUS: f32 = 12.0;
const SMALL_DISTANCE: f32 = 1800.0;

/// Blends two bone transforms: `k` 0 is `a`, 1 is `b`.
fn blend_affine(a: &Affine3A, b: &Affine3A, k: f32) -> Affine3A {
    let (sa, ra, ta) = a.to_scale_rotation_translation();
    let (sb, rb, tb) = b.to_scale_rotation_translation();
    Affine3A::from_scale_rotation_translation(sa.lerp(sb, k), ra.slerp(rb, k), ta.lerp(tb, k))
}

/// The bone named `name`, if the skeleton has it.
fn bone(sk: &SkelRt, name: &str) -> Option<usize> {
    sk.names.iter().position(|n| n == name)
}

/// The turn (in the actor's space) that brings the head's ahead toward `target` (a point
/// in the actor's space), None past [`LOOK_LIMIT`] (behind it) or without a head.
fn look_rotation(sk: &SkelRt, world: &[Affine3A], target: Vec3) -> Option<glam::Quat> {
    let head = bone(sk, "Bip01 Head")?;
    let w = world.get(head)?;
    // The head's ahead in its own space, from the bind pose (where the body faces +Y).
    let ahead_local = sk.inv_bind_world.get(head)?.transform_vector3(Vec3::Y).normalize_or_zero();
    let ahead = w.transform_vector3(ahead_local).normalize_or_zero();
    let to = (target - Vec3::from(w.translation)).normalize_or_zero();
    if ahead == Vec3::ZERO || to == Vec3::ZERO {
        return None;
    }
    let q = glam::Quat::from_rotation_arc(ahead, to);
    (q.angle_between(glam::Quat::IDENTITY) <= LOOK_LIMIT).then_some(q)
}

/// Turns the neck (two fifths) and the head (the rest) by `q`, the bones under each with
/// them.
fn turn_head(sk: &SkelRt, world: &mut [Affine3A], q: glam::Quat) {
    let under = |b: usize, root: usize| {
        let mut x = Some(b);
        for _ in 0..64 {
            match x {
                Some(y) if y == root => return true,
                Some(y) => x = sk.parents.get(y).copied().flatten(),
                None => return false,
            }
        }
        false
    };
    let parts = [("Bip01 Neck1", 0.4), ("Bip01 Head", 1.0)];
    let mut done = glam::Quat::IDENTITY;
    for (name, share) in parts {
        let Some(root) = bone(sk, name) else { continue };
        // What is left of the turn for this bone after the ones above it.
        let step = done.inverse() * glam::Quat::IDENTITY.slerp(q, share);
        done *= step;
        let pivot: Vec3 = world[root].translation.into();
        let m = Affine3A::from_translation(pivot) * Affine3A::from_quat(step) * Affine3A::from_translation(-pivot);
        for b in 0..world.len() {
            if under(b, root) {
                world[b] = m * world[b];
            }
        }
    }
}

/// Turns the head (and the bones under it) by `[pitch, roll, yaw]` in its own frame as it
/// faces now: pitch tips it up, roll tips its top to its right, yaw turns it to its right
/// (NVForever lipsync.md §3.3, §5.1).
fn nod_head(sk: &SkelRt, world: &mut [Affine3A], [pitch, roll, yaw]: [f32; 3]) {
    let Some(head) = bone(sk, "Bip01 Head") else { return };
    let (Some(w), Some(inv)) = (world.get(head).copied(), sk.inv_bind_world.get(head)) else { return };
    let ahead = w.transform_vector3(inv.transform_vector3(Vec3::Y)).normalize_or_zero();
    let up0 = w.transform_vector3(inv.transform_vector3(Vec3::Z)).normalize_or_zero();
    let right = ahead.cross(up0).normalize_or_zero();
    if right == Vec3::ZERO {
        return;
    }
    let up = right.cross(ahead);
    let frame = glam::Quat::from_mat3(&glam::Mat3::from_cols(right, ahead, up));
    let local = glam::Quat::from_rotation_z(-yaw) * glam::Quat::from_rotation_x(pitch) * glam::Quat::from_rotation_y(roll);
    let q = frame * local * frame.inverse();
    let pivot: Vec3 = w.translation.into();
    let m = Affine3A::from_translation(pivot) * Affine3A::from_quat(q) * Affine3A::from_translation(-pivot);
    for b in 0..world.len() {
        let mut x = Some(b);
        let mut under = false;
        for _ in 0..64 {
            match x {
                Some(y) if y == head => {
                    under = true;
                    break;
                }
                Some(y) => x = sk.parents.get(y).copied().flatten(),
                None => break,
            }
        }
        if under {
            world[b] = m * world[b];
        }
    }
}

/// Puts a ragdoll's bones (world matrices) into a pose in the actor's space: those bones
/// where the bodies are, the others kept where they hang from their parents.
fn apply_ragdoll(sk: &SkelRt, world: &mut [Affine3A], rag: &[(usize, Mat4)], world_m: &Mat4) {
    let inv = Affine3A::from_mat4(world_m.inverse());
    let mut set: Vec<Option<Affine3A>> = vec![None; world.len()];
    for (b, m) in rag {
        if *b < set.len() {
            set[*b] = Some(inv * Affine3A::from_mat4(*m));
        }
    }
    let before = world.to_vec();
    for b in 0..world.len() {
        if let Some(m) = set[b] {
            world[b] = m;
        } else if let Some(p) = sk.parents[b].filter(|&p| p < b) {
            // Its place under its parent as the clip had it.
            let local = before[p].inverse() * before[b];
            world[b] = world[p] * local;
        }
    }
}

/// A skeleton's bones in the actor's space (bind locals, the clip's bones replaced at `t`
/// seconds, composed down the skeleton).
fn pose(sk: &SkelRt, anim: Option<&AnimRt>, t: f32) -> Vec<Affine3A> {
    pose_over(sk, anim, t, None)
}

/// A skeleton file as the draw uses it.
fn skel_rt(f: &SkeletonFile) -> SkelRt {
    let parents: Vec<Option<usize>> = f.bones.iter().map(|b| b.parent.map(|p| p as usize)).collect();
    let bind_local: Vec<Affine3A> = f.bones.iter().map(|b| affine(&b.bind)).collect();
    let mut world: Vec<Affine3A> = Vec::with_capacity(bind_local.len());
    for (i, l) in bind_local.iter().enumerate() {
        let w = match parents[i] {
            Some(p) if p < i => world[p] * *l,
            _ => *l,
        };
        world.push(w);
    }
    let find = |n: &str| f.bones.iter().position(|b| b.name.eq_ignore_ascii_case(n));
    let weapon_bone = find("Weapon").or_else(|| find("Bip01 R Hand"));
    let mut upper = vec![false; parents.len()];
    for b in 0..parents.len() {
        upper[b] = f.bones[b].name == "Bip01 Spine" || parents[b].is_some_and(|p| p < b && upper[p]);
    }
    let orig_bind_local = bind_local.clone();
    SkelRt { parents, bind_local, orig_bind_local, inv_bind_world: world.iter().map(|w| w.inverse()).collect(), weapon_bone, names: f.bones.iter().map(|b| b.name.clone()).collect(), upper, accum: find("Bip01") }
}

/// Sets the bones clip `a` keys at `t` seconds (looping) in `local`; with `mask`, only the
/// bones it marks.
fn sample_into(local: &mut [Affine3A], a: &AnimRt, t: f32, mask: Option<&[bool]>, accum: Option<usize>) {
    let n = a.frames.len();
    let f = (t * a.fps).rem_euclid((n.max(2) - 1) as f32);
    let (f0, u) = (f.floor() as usize, f.fract());
    let f1 = (f0 + 1).min(n - 1);
    for (k, &b) in a.bones.iter().enumerate() {
        if b >= local.len() || mask.is_some_and(|m| !m.get(b).copied().unwrap_or(false)) {
            continue;
        }
        let (p0, p1) = (&a.frames[f0][k], &a.frames[f1][k]);
        let q0 = Quat::from_xyzw(p0.q[1], p0.q[2], p0.q[3], p0.q[0]);
        let q1 = Quat::from_xyzw(p1.q[1], p1.q[2], p1.q[3], p1.q[0]);
        let mut tr = Vec3::from(p0.t).lerp(Vec3::from(p1.t), u);
        if Some(b) == accum {
            // The clip's travel taken out (its first key's place kept), its rise and fall kept.
            let first = Vec3::from(a.frames[0][k].t);
            tr.x = first.x;
            tr.y = first.y;
        }
        local[b] = Affine3A::from_scale_rotation_translation(Vec3::splat(p0.s), q0.slerp(q1, u).normalize(), tr);
    }
}

/// An idle clip at `t` laid over the bones it moves with weight `w`; held at its last
/// frame past its end (a one-shot idle holds its last pose while it fades out).
fn layer_idle(local: &mut [Affine3A], a: &AnimRt, t: f32, w: f32, accum: Option<usize>) {
    let n = a.frames.len();
    if w <= 0.001 || n == 0 {
        return;
    }
    let f = (t * a.fps).clamp(0.0, (n - 1) as f32);
    let (f0, u) = (f.floor() as usize, f.fract());
    let f1 = (f0 + 1).min(n - 1);
    for (k, &b) in a.bones.iter().enumerate() {
        if b >= local.len() {
            continue;
        }
        let (p0, p1) = (&a.frames[f0][k], &a.frames[f1][k]);
        let q0 = Quat::from_xyzw(p0.q[1], p0.q[2], p0.q[3], p0.q[0]);
        let q1 = Quat::from_xyzw(p1.q[1], p1.q[2], p1.q[3], p1.q[0]);
        let mut tr = Vec3::from(p0.t).lerp(Vec3::from(p1.t), u);
        if Some(b) == accum {
            let first = Vec3::from(a.frames[0][k].t);
            tr.x = first.x;
            tr.y = first.y;
        }
        let pose = Affine3A::from_scale_rotation_translation(Vec3::splat(p0.s), q0.slerp(q1, u).normalize(), tr);
        local[b] = if w >= 0.999 { pose } else { blend_affine(&local[b], &pose, w) };
    }
}

/// [`pose`] with a second clip laid over the first's upper body (`over`: the clip and its
/// time).
fn pose_over(sk: &SkelRt, anim: Option<&AnimRt>, t: f32, over: Option<(&AnimRt, f32, bool)>) -> Vec<Affine3A> {
    compose(sk, &pose_locals(sk, anim, t, over))
}

/// The bones of a clip at `t` (with `over` laid over the upper body) in their parents' space.
fn pose_locals(sk: &SkelRt, anim: Option<&AnimRt>, t: f32, over: Option<(&AnimRt, f32, bool)>) -> Vec<Affine3A> {
    let mut local = sk.bind_local.clone();
    if let Some(a) = anim {
        sample_into(&mut local, a, t, None, sk.accum);
    }
    if let Some((a, t2, whole)) = over {
        sample_into(&mut local, a, t2, (!whole).then_some(sk.upper.as_slice()), sk.accum);
    }
    local
}

/// Bones in their parents' space composed down the skeleton into the actor's space.
fn compose(sk: &SkelRt, local: &[Affine3A]) -> Vec<Affine3A> {
    let mut world: Vec<Affine3A> = Vec::with_capacity(local.len());
    for (b, l) in local.iter().enumerate() {
        let w = match sk.parents[b] {
            Some(par) if par < b => world[par] * *l,
            _ => *l,
        };
        world.push(w);
    }
    world
}

/// Uploads a cooked model and the textures it names that are not up yet.
/// Where reading models went since the start, microseconds: the file read, its unpacking and
/// parsing, its textures' reads; and the KiB read.
pub static MODEL_READ_US: [std::sync::atomic::AtomicU64; 4] = [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

/// A model's file and its textures' bytes, as read from the cooked folder.
pub type ModelRead = Option<(ModelFile, Vec<(String, Option<Vec<u8>>)>)>;

/// Time spent loading in place (the player's rigs at boot), microseconds: models read and
/// unpacked, models uploaded, clips read and parsed; and how many files.
pub static SYNC_LOAD_US: [std::sync::atomic::AtomicU64; 4] = [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

fn free_model_rt(r: &mut Renderer, m: ModelRt) {
    for p in m.batches {
        r.delete_part(p);
    }
    for id in m.tex_ids {
        r.textures.release(id);
    }
}

fn upload_model(r: &mut Renderer, dir: Option<&Path>, f: &ModelFile, tex: &[(String, Option<Vec<u8>>)], streamed: bool, custom: bool) -> ModelRt {
    let tex_ids: Vec<Option<usize>> = f
        .textures
        .iter()
        .map(|n| {
            let known = if streamed { r.textures.lookup_shared(n) } else { r.textures.lookup(n) };
            if let Some(k) = known {
                return k;
            }
            let from_slice = tex.iter().find(|(t, _)| t == n).and_then(|(_, b)| b.as_deref());
            let fallback = if from_slice.is_none() { dir.and_then(|d| nvv_cooked::read_texture(d, n)) } else { None };
            let bytes = from_slice.or(fallback.as_deref())?;
            let gl = &r.gl;
            if streamed {
                r.textures.load_dds_streamed(gl, n, bytes, 0)
            } else {
                r.textures.load_dds(gl, n, bytes, 0)
            }
        })
        .collect();
    let retained_tex: Vec<usize> = if streamed {
        let mut ids: Vec<usize> = tex_ids.iter().flatten().copied().collect();
        ids.sort_unstable();
        ids.dedup();
        for &id in &ids {
            r.textures.retain(id);
        }
        ids
    } else {
        Vec::new()
    };
    let mut batches = Vec::new();
    // Opaque and tested batches first, then blended, then additive: a see-through batch
    // drawn before what is behind it in the same model hid it (Victor's face under its
    // screen's noise).
    let mut order: Vec<_> = f.batches.iter().enumerate().collect();
    order.sort_by_key(|(_, b)| match b.alpha & 0x0F {
        0 | 1 => 0,
        4 => 2,
        _ => 1,
    });
    let mut unlit = Vec::new();
    let mut skin = Vec::new();
    let mut file_index = Vec::new();
    let mut file_batches: Vec<(Option<usize>, Alpha)> = Vec::new();
    for b in &f.batches {
        let alpha = match b.alpha & 0x0F {
            1 => Alpha::Test(b.alpha_ref),
            2 | 3 => Alpha::Blend,
            4 => Alpha::Add,
            _ => Alpha::Opaque,
        };
        file_batches.push((tex_ids.get(b.texture as usize).copied().flatten(), alpha));
    }
    for (fi, b) in order {
        // A dismemberment cap is drawn only where its part is gone (`cut_begin`).
        if b.alpha & fmt::ALPHA_CAP != 0 {
            continue;
        }
        let alpha = match b.alpha & 0x0F {
            1 => Alpha::Test(b.alpha_ref),
            2 | 3 => Alpha::Blend,
            4 => Alpha::Add,
            _ => Alpha::Opaque,
        };
        let tex = tex_ids.get(b.texture as usize).copied().flatten();
        if let Ok(p) = r.upload_actor(&b.vertices, &b.indices, tex, alpha) {
            batches.push(p);
            unlit.push(b.alpha & 0x10 != 0);
            skin.push(if b.alpha & 0x20 != 0 { 1 } else if b.alpha & 0x40 != 0 { 2 } else { 0 });
            file_index.push(fi);
        }
    }
    let (lo, hi) = (Vec3::from(f.min), Vec3::from(f.max));
    let size = hi - lo;
    // The narrower horizontal dimension avoids counting arms or tails as body width.
    let body_size = ((size.z * 0.17).max(size.x.min(size.y) * 0.375), size.z);
    ModelRt { palette: f.palette.iter().map(|&p| p as usize).collect(), batches, tex_ids: retained_tex, custom, file_index, unlit, skin, center: (lo + hi) * 0.5, radius: size.length() * 0.5, body_size, additive: f.batches.iter().any(|b| b.alpha & 0x0F == 3), file_batches }
}

/// Turns on the skinning attributes before the first skinned model of a pass.
unsafe fn begin(r: &Renderer) {
    use glow::HasContext;
    r.gl.enable_vertex_attrib_array(ATTR_BONES);
    r.gl.enable_vertex_attrib_array(ATTR_WEIGHTS);
    r.gl.depth_mask(true);
}

unsafe fn finish(r: &mut Renderer) {
    use glow::HasContext;
    r.gl.disable_vertex_attrib_array(ATTR_BONES);
    r.gl.disable_vertex_attrib_array(ATTR_WEIGHTS);
    r.gl.disable(glow::BLEND);
    r.release_program();
}

/// Draws one model with its palette (3 rows of 4 floats per slot); returns its triangles.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
unsafe fn draw_model(r: &mut Renderer, programs: &[(glow::Program, Uniforms); 2], m: &ModelRt, pal: &[f32], viewproj: &Mat4, world_m: &Mat4, camera: Vec3, light: &Lighting, tex_override: Option<glow::Texture>, face: Option<&[(usize, GpuPart)]>) -> u64 {
    draw_model_skin(r, programs, m, pal, viewproj, world_m, camera, light, tex_override, &SkinLook::default(), face, [None; 2], None)
}

#[derive(Default)]
struct SkinLook {
    tint: Option<[f32; 3]>,
    glow: Option<([f32; 4], [f32; 4])>,
    /// How see-through (1 - the script's actor alpha): 0 draws it as it is.
    fade: f32,
}

/// [`draw_model`] with the wearer's skins (body, hands: texture ids) on a worn model's skin
/// batches.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_model_skin(r: &mut Renderer, programs: &[(glow::Program, Uniforms); 2], m: &ModelRt, pal: &[f32], viewproj: &Mat4, world_m: &Mat4, camera: Vec3, light: &Lighting, tex_override: Option<glow::Texture>, look: &SkinLook, face: Option<&[(usize, GpuPart)]>, skins: [Option<usize>; 2], cut_set: Option<&CutSet>) -> u64 {
    use glow::HasContext;
    let mut tris = 0;
    let gl = &r.gl;
    // The batches to draw: the model's (with an actor's own copies where it has them, and
    // some left out), then the caps of what is gone.
    let mut items: Vec<(&GpuPart, bool, u8)> = Vec::with_capacity(m.batches.len() + 2);
    for (k, part) in m.batches.iter().enumerate() {
        let fbi = m.file_index.get(k).copied();
        if cut_set.is_some_and(|c| fbi.is_some_and(|f| c.hide.contains(&f))) {
            continue;
        }
        // A speaking face's own copy of this batch, when it has one.
        let part = face.and_then(|f| f.iter().find(|(fb, _)| Some(fb) == m.file_index.get(k))).map_or(part, |(_, p)| p);
        let part = cut_set.and_then(|c| c.parts.iter().find(|(fb, _)| Some(*fb) == fbi)).map_or(part, |(_, p)| p);
        items.push((part, m.unlit.get(k).copied().unwrap_or(false), m.skin.get(k).copied().unwrap_or(0)));
    }
    if let Some(c) = cut_set {
        for (fb, p) in &c.parts {
            if !m.file_index.contains(fb) {
                items.push((p, false, 0));
            }
        }
    }
    for (part, unlit, skin_kind) in items {
        let cut = matches!(part.alpha, Alpha::Test(_));
        let (program, u) = &programs[cut as usize];
        gl.use_program(Some(*program));
        gl.uniform_matrix_4_f32_slice(u.viewproj.as_ref(), false, &viewproj.to_cols_array());
        gl.uniform_matrix_4_f32_slice(u.model.as_ref(), false, &world_m.to_cols_array());
        gl.uniform_3_f32(u.camera.as_ref(), camera.x, camera.y, camera.z);
        gl.uniform_3_f32(u.sun_dir.as_ref(), light.sun_dir.x, light.sun_dir.y, light.sun_dir.z);
        // An unlit batch shows its texture as it is: no sun, full ambient.
        if unlit {
            gl.uniform_3_f32(u.sun_col.as_ref(), 0.0, 0.0, 0.0);
            gl.uniform_3_f32(u.ambient.as_ref(), 1.0, 1.0, 1.0);
        } else {
            gl.uniform_3_f32(u.sun_col.as_ref(), light.sun_col.x, light.sun_col.y, light.sun_col.z);
            gl.uniform_3_f32(u.ambient.as_ref(), light.ambient.x, light.ambient.y, light.ambient.z);
        }
        gl.uniform_3_f32(u.fog_col.as_ref(), light.fog_col.x, light.fog_col.y, light.fog_col.z);
        gl.uniform_1_f32(u.fog_near.as_ref(), light.fog_near);
        gl.uniform_1_f32(u.fog_far.as_ref(), light.fog_far);
        gl.uniform_1_i32(u.tex.as_ref(), 0);
        crate::set_grade(gl, &u.grade, &light.grade);
        crate::set_point(gl, &u.point, &u.point_col, light);
        gl.uniform_4_f32_slice(u.pal.as_ref(), pal);
        match &look.glow {
            Some((mask, c)) => {
                gl.uniform_4_f32(u.hl.as_ref(), mask[0], mask[1], mask[2], mask[3]);
                gl.uniform_4_f32(u.hlcol.as_ref(), c[0], c[1], c[2], c[3]);
            }
            None => {
                gl.uniform_4_f32(u.hl.as_ref(), 0.0, 0.0, 0.0, 0.0);
                gl.uniform_4_f32(u.hlcol.as_ref(), 0.0, 0.0, 0.0, 0.0);
            }
        }
        let tint = look.tint.map_or([0.0; 4], |c| [c[0], c[1], c[2], 1.0]);
        gl.uniform_4_f32(u.skin_tint.as_ref(), tint[0], tint[1], tint[2], tint[3]);
        let alpha_ref = match part.alpha {
            Alpha::Test(t) => t as f32 / 255.0,
            _ => -1.0,
        };
        let opacity = (1.0 - look.fade).clamp(0.0, 1.0);
        gl.uniform_1_f32(u.opacity.as_ref(), opacity);
        // A cut-out's edge where it was, the alpha being lowered with the rest.
        gl.uniform_1_f32(u.alpha_ref.as_ref(), if alpha_ref > 0.0 { alpha_ref * opacity } else { alpha_ref });
        gl.uniform_1_f32(u.tex_alpha.as_ref(), 1.0);
        if opacity < 1.0 && !part.alpha.blended() {
            // See-through by script: blended over what is behind, leaving the depth as it
            // was (its own far side shows through, as a hologram's does).
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.depth_mask(false);
        } else if part.alpha.blended() {
            // Additive: the whole model (a muzzle flash, code 3) or this batch (code 4: a
            // Securitron's screen noise and glass).
            let additive = m.additive || part.alpha == Alpha::Add;
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, if additive { glow::ONE } else { glow::ONE_MINUS_SRC_ALPHA });
            gl.depth_mask(!additive);
        } else {
            gl.disable(glow::BLEND);
            gl.depth_mask(true);
        }
        let own = match skin_kind {
            1 => skins[0],
            2 => skins[1].or(skins[0]),
            _ => None,
        };
        let tex = tex_override.unwrap_or_else(|| own.or(part.texture).map_or(r.textures.white(), |i| r.textures.get(i)));
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        crate::bind_part(gl, part);
        gl.draw_elements(glow::TRIANGLES, part.index_count, part.index_type, 0);
        r.stats.draws += 1;
        r.stats.triangles += part.triangles() as u64;
        tris += part.triangles() as u64;
    }
    tris
}

/// A model held in front of the camera (the player's weapon): one bone at identity, drawn
/// last over a cleared depth buffer with its own projection, so it never sinks into walls.
pub struct ViewModel {
    model: ModelRt,
    programs: [(glow::Program, Uniforms); 2],
    pub triangles: u64,
}

/// Identity palette for one slot.
const ONE_BONE: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];

impl ViewModel {
    /// Reads `actors/models/<name>` under the cooked folder `dir` and uploads it.
    pub fn load(r: &mut Renderer, dir: &Path, name: &str) -> Result<ViewModel, String> {
        let (f, tex) = ActorSet::read_model(dir, name).ok_or_else(|| format!("cannot read model {name}"))?;
        let programs = shared_programs(r)?;
        let model = upload_model(r, Some(dir), &f, &tex, false, false);
        let triangles = model.batches.iter().map(|b| b.triangles() as u64).sum();
        Ok(ViewModel { model, programs, triangles })
    }

    /// Replaces the held weapon model while reusing the compiled shader programs and freeing
    /// the previous model's vertex/index buffers.
    pub fn set_model(&mut self, r: &mut Renderer, dir: &Path, name: &str) -> Result<(), String> {
        let (f, tex) = ActorSet::read_model(dir, name).ok_or_else(|| format!("cannot read model {name}"))?;
        let next = upload_model(r, Some(dir), &f, &tex, false, false);
        let triangles = next.batches.iter().map(|b| b.triangles() as u64).sum();
        let old = std::mem::replace(&mut self.model, next);
        free_model_rt(r, old);
        self.triangles = triangles;
        Ok(())
    }

    /// Frees the model's GPU buffers (shader programs are shared on [`Renderer`]).
    pub fn free(self, r: &mut Renderer) {
        free_model_rt(r, self.model);
    }

    /// Draws the model at `world_m` (model to world), seen from `camera` with `viewproj`.
    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, world_m: &Mat4, camera: Vec3, light: &Lighting) {
        unsafe {
            use glow::HasContext;
            r.gl.depth_mask(true);
            r.gl.clear(glow::DEPTH_BUFFER_BIT);
            begin(r);
            draw_model(r, &self.programs, &self.model, &ONE_BONE, viewproj, world_m, camera, light, None, None);
            finish(r);
        }
    }
}

/// A model drawn on its own by its own nodes and their sequences' clips, with a camera of
/// its own: the lockpicking screen's lock and bobby pin (`actors/lockpick.txt`, nvv-actors
/// --lockpick) [NVForever lockpicking.md §2.1].
pub struct PosedView {
    sk: SkelRt,
    model: ModelRt,
    programs: [(glow::Program, Uniforms); 2],
    /// Its sequences' clips by name, and each one's length (seconds).
    clips: Vec<(String, AnimRt, f32)>,
}

impl PosedView {
    /// Reads the skeleton, the model and the clips (`(sequence, clip file, length)`) under
    /// the cooked folder `dir` and uploads the model.
    pub fn load(r: &mut Renderer, dir: &Path, skeleton: &str, model: &str, clips: &[(String, String, f32)]) -> Result<PosedView, String> {
        let sk = nvv_cooked::texpak::read_actor_file(dir, "skeletons", skeleton).and_then(|b| SkeletonFile::from_bytes(&b).ok()).ok_or_else(|| format!("cannot read skeleton {skeleton}"))?;
        let (f, tex) = ActorSet::read_model(dir, model).ok_or_else(|| format!("cannot read model {model}"))?;
        let programs = shared_programs(r)?;
        let model = upload_model(r, Some(dir), &f, &tex, false, false);
        let clips = clips
            .iter()
            .filter_map(|(name, file, len)| {
                let a = nvv_cooked::texpak::read_actor_file(dir, "anims", file).and_then(|b| AnimFile::from_bytes(&b).ok()).filter(|a| !a.frames.is_empty())?;
                Some((name.clone(), AnimRt { fps: a.fps.max(1.0), bones: a.bones.iter().map(|&b| b as usize).collect(), frames: a.frames }, *len))
            })
            .collect();
        Ok(PosedView { sk: skel_rt(&sk), model, programs, clips })
    }

    /// Its node called `name` (either case).
    pub fn bone(&self, name: &str) -> Option<usize> {
        self.sk.names.iter().position(|n| n.eq_ignore_ascii_case(name))
    }

    /// A sequence's length, seconds (0 without it).
    pub fn length(&self, clip: &str) -> f32 {
        self.clips.iter().find(|c| c.0.eq_ignore_ascii_case(clip)).map_or(0.0, |c| c.2)
    }

    /// Every node in the model's space (the root's own transform left out: the model is
    /// placed by the caller), posed by the sequence `clip` at `t` seconds (played once,
    /// held at its end; none or unknown: the stored pose); then each of `moves` (a node,
    /// a matrix in the model's space) put on that node and every node under it.
    pub fn pose(&self, clip: Option<&str>, t: f32, moves: &[(usize, Mat4)]) -> Vec<Mat4> {
        let mut local = self.sk.bind_local.clone();
        for (b, l) in local.iter_mut().enumerate() {
            if self.sk.parents[b].is_none() {
                *l = Affine3A::IDENTITY;
            }
        }
        if let Some(a) = clip.and_then(|c| self.clips.iter().find(|x| x.0.eq_ignore_ascii_case(c))) {
            layer_idle(&mut local, &a.1, t.max(0.0), 1.0, None);
        }
        let mut world: Vec<Mat4> = Vec::with_capacity(local.len());
        for (b, l) in local.iter().enumerate() {
            let parent = self.sk.parents[b].filter(|&p| p < b).map(|p| world[p]);
            let mut w = parent.unwrap_or(Mat4::IDENTITY) * Mat4::from(*l);
            // A moved node's: put on its world once, those under it get it from it.
            if let Some((_, m)) = moves.iter().find(|(n, _)| *n == b) {
                w = *m * w;
            }
            world.push(w);
        }
        world
    }

    /// Draws the model posed as `bones` (from [`PosedView::pose`]) at `world_m`, seen from
    /// `camera` with `viewproj`; `clear_depth`: the depth buffer cleared first (the first
    /// model drawn over the frame).
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, world_m: &Mat4, camera: Vec3, light: &Lighting, bones: &[Mat4], clear_depth: bool) {
        let mut pal = Vec::with_capacity(self.model.palette.len() * 12);
        for &b in &self.model.palette {
            let k = bones.get(b).copied().unwrap_or(Mat4::IDENTITY) * Mat4::from(self.sk.inv_bind_world.get(b).copied().unwrap_or(Affine3A::IDENTITY));
            for row in 0..3 {
                let r4 = k.row(row);
                pal.extend_from_slice(&[r4.x, r4.y, r4.z, r4.w]);
            }
        }
        unsafe {
            use glow::HasContext;
            r.gl.enable(glow::DEPTH_TEST);
            r.gl.depth_mask(true);
            if clear_depth {
                r.gl.clear(glow::DEPTH_BUFFER_BIT);
            }
            begin(r);
            draw_model(r, &self.programs, &self.model, &pal, viewproj, world_m, camera, light, None, None);
            finish(r);
        }
    }

    /// Frees the model's GPU buffers.
    pub fn free(self, r: &mut Renderer) {
        free_model_rt(r, self.model);
    }
}

/// World matrix of an actor where the game has it: its placement's x and y rotation, its
/// current z rotation and position, tipped over sideways as it falls dead.
fn state_matrix(p: &Placed, st: &ActorState) -> Mat4 {
    let mut q = p.clone();
    q.pos = st.pos.to_array();
    q.rot[2] = st.rot_z;
    let m = placement(&q);
    if st.fall > 0.0 {
        let a = st.fall * std::f32::consts::FRAC_PI_2;
        Mat4::from_translation(st.pos) * Mat4::from_rotation_z(-st.rot_z) * Mat4::from_rotation_y(a) * Mat4::from_rotation_z(st.rot_z) * Mat4::from_translation(-st.pos) * m
    } else {
        m
    }
}

/// World matrix of a placed actor: translation, rotation `Rx(−x)·Ry(−y)·Rz(−z)`, uniform scale
/// (as `crate::placement_matrix`).
fn placement(p: &Placed) -> Mat4 {
    let (sx, cx) = (-p.rot[0]).sin_cos();
    let (sy, cy) = (-p.rot[1]).sin_cos();
    let (sz, cz) = (-p.rot[2]).sin_cos();
    let rx = glam::Mat3::from_cols(Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, cx, sx), Vec3::new(0.0, -sx, cx));
    let ry = glam::Mat3::from_cols(Vec3::new(cy, 0.0, -sy), Vec3::new(0.0, 1.0, 0.0), Vec3::new(sy, 0.0, cy));
    let rz = glam::Mat3::from_cols(Vec3::new(cz, sz, 0.0), Vec3::new(-sz, cz, 0.0), Vec3::new(0.0, 0.0, 1.0));
    let r = rx * ry * rz * p.scale;
    Mat4::from_cols(r.x_axis.extend(0.0), r.y_axis.extend(0.0), r.z_axis.extend(0.0), Vec3::from(p.pos).extend(1.0))
}

/// Compiles the pair of actor skinning shaders once per [`Renderer`] and reuses it across
/// `ActorSet`, `FirstPersonRig`, `PlayerBody`, `PipBoyRig`, and `ViewModel`.
pub(crate) fn shared_programs(r: &mut Renderer) -> Result<[(glow::Program, Uniforms); 2], String> {
    if let Some(cached) = r.actor_programs {
        return Ok(cached);
    }
    let programs = unsafe { [build(r, "")?, build(r, "#define CUTOUT\n")?] };
    r.actor_programs = Some(programs);
    Ok(programs)
}

unsafe fn build(r: &Renderer, defines: &str) -> Result<(glow::Program, Uniforms), String> {
    use glow::HasContext;
    let gl = &r.gl;
    let prelude = if r.vita { crate::PRELUDE_VITA } else { crate::PRELUDE_DESKTOP };
    let program = gl.create_program()?;
    if let Err(e) = crate::compile(gl, program, prelude, r.vita, defines, VS, crate::FS) {
        gl.delete_program(program);
        return Err(format!("actor {e}"));
    }
    let loc = |n: &str| gl.get_uniform_location(program, n);
    Ok((
        program,
        Uniforms {
            viewproj: loc("u_viewproj"),
            model: loc("u_model"),
            camera: loc("u_camera"),
            sun_dir: loc("u_sun_dir"),
            fog_near: loc("u_fog_near"),
            fog_far: loc("u_fog_far"),
            pal: loc("u_pal[0]").or_else(|| loc("u_pal")),
            hl: loc("u_hl"),
            hlcol: loc("u_hlcol"),
            skin_tint: loc("u_skin_tint"),
            opacity: loc("u_opacity"),
            tex: loc("u_tex"),
            alpha_ref: loc("u_alpha_ref"),
            tex_alpha: loc("u_tex_alpha"),
            ambient: loc("u_ambient"),
            sun_col: loc("u_sun_col"),
            fog_col: loc("u_fog_col"),
            grade: ["u_grade_r", "u_grade_g", "u_grade_b", "u_grade_off"].map(|n| gl.get_uniform_location(program, n)),
            point: loc("u_point"),
            point_col: loc("u_point_col"),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exact CPU replica of the GLSL `hl_at` helper in `VS` using IEEE-754 `f32`.
    fn hl_at_cpu(u_hl: [f32; 4], b: f32) -> f32 {
        let g = (b * 0.0625_f32).floor();
        let mut m = if g < 1.5 { if g < 0.5 { u_hl[0] } else { u_hl[1] } } else if g < 2.5 { u_hl[2] } else { u_hl[3] };
        let mut bit = b - g * 16.0;
        if bit >= 8.0 {
            m *= 0.00390625_f32;
            bit -= 8.0;
        }
        if bit >= 4.0 {
            m *= 0.0625_f32;
            bit -= 4.0;
        }
        if bit >= 2.0 {
            m *= 0.25_f32;
            bit -= 2.0;
        }
        if bit >= 1.0 {
            m *= 0.5_f32;
        }
        let q = m.floor();
        q - 2.0 * (q * 0.5_f32).floor()
    }

    #[test]
    fn packed_highlight_mask_round_trips_all_64_bones() {
        // Chain of 64 bones: root 0 -> 1 -> ... -> 63; highlight subtree rooted at bone 23.
        let parents: Vec<Option<usize>> = (0..64usize).map(|i| i.checked_sub(1)).collect();
        let palette: Vec<usize> = (0..64).collect();
        let packed = pack_part_mask(&palette, &parents, Some(23));
        for slot in 0..64 {
            let expected = if slot >= 23 { 1.0 } else { 0.0 };
            assert_eq!(hl_at_cpu(packed, slot as f32), expected, "slot {slot}");
        }
        // Arbitrary alternating / edge-bit pattern (bits 0, 15, 16, 31, 32, 47, 48, 63).
        let u_hl = [0x8001u16 as f32, 0x8001u16 as f32, 0x8001u16 as f32, 0x8001u16 as f32];
        for slot in 0..64 {
            let expected = if slot % 16 == 0 || slot % 16 == 15 { 1.0 } else { 0.0 };
            assert_eq!(hl_at_cpu(u_hl, slot as f32), expected, "edge slot {slot}");
        }
        // All-ones mask (worst case for mantissa bits).
        let all = [65535.0_f32; 4];
        for slot in 0..64 {
            assert_eq!(hl_at_cpu(all, slot as f32), 1.0, "all-ones slot {slot}");
        }
    }

    #[test]
    fn pose_locals_keeps_weapon_rest_when_aim_clip_omits_weapon_bone() {
        let mut sk = SkelRt {
            parents: vec![None, Some(0)],
            bind_local: vec![Affine3A::IDENTITY, Affine3A::from_translation(Vec3::new(1.0, 2.0, 3.0))],
            orig_bind_local: vec![Affine3A::IDENTITY, Affine3A::from_translation(Vec3::new(1.0, 2.0, 3.0))],
            inv_bind_world: vec![Affine3A::IDENTITY; 2],
            weapon_bone: Some(1),
            names: vec!["Bip01 R Hand".into(), "Weapon".into()],
            upper: vec![true, true],
            accum: None,
        };
        let equip = AnimRt {
            fps: 15.0,
            bones: vec![0, 1],
            frames: vec![
                vec![
                    Pose { t: [0.0; 3], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 },
                    Pose { t: [10.0, 20.0, 30.0], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 },
                ],
                vec![
                    Pose { t: [0.0; 3], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 },
                    Pose { t: [4.0, 5.0, 6.0], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 },
                ],
            ],
        };
        // Simulate set_bone_rest_from_clip loading the equip clip's last Weapon pose into bind_local[1].
        if let Some(p) = equip.frames.last().and_then(|f| f.get(1)) {
            sk.bind_local[1] = affine(p);
        }
        // Aim clip only keys bone 0 ("Bip01 R Hand"), leaving bone 1 ("Weapon") unkeyed.
        let aim = AnimRt {
            fps: 15.0,
            bones: vec![0],
            frames: vec![vec![Pose { t: [2.0, 0.0, 0.0], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 }]],
        };
        let local = pose_locals(&sk, Some(&aim), 0.0, None);
        assert_eq!(Vec3::from(local[1].translation), Vec3::new(4.0, 5.0, 6.0));
        // Resetting back to orig_bind_local restores the skeleton's own bind pose.
        sk.bind_local[1] = sk.orig_bind_local[1];
        let local_reset = pose_locals(&sk, Some(&aim), 0.0, None);
        assert_eq!(Vec3::from(local_reset[1].translation), Vec3::new(1.0, 2.0, 3.0));
    }
}
