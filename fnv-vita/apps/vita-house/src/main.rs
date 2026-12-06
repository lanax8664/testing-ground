//! vita-house — load GSDocMitchellHouse.vpak and draw it on the Vita.
//! std + vpak + vitagl-sys + hand-declared SceCtrl / SceSysmem stubs.

#![allow(non_camel_case_types, non_snake_case, dead_code)]
use vitagl_sys as _; // links libvitaGL + deps via its build script
mod audio;
mod sfx_runtime;
mod ui_sounds;
mod music_runtime; // c-237 (64-E4 part 2)
mod translucent;
mod main_menu; // c-234 (68-B2)
mod hud; // c-164 (50-C): game fonts + HUD textures
mod loadscreen;
mod hud_menu;
mod ui;
mod phys; // c-199 (55-B2): dynamic objects simulated with crates/physics
mod actor_shadows; // S9 (c-371): nearest-two runtime ground blobs
mod npc_runtime;
mod nav;
mod skinning;
mod pick;
mod combat;
mod npc_gpu_skin; // H0b part 1 + c-269 (I4): GPU skinning wired (nif::gpu_skin)
mod ime; // c-322 N7 Vita system keyboard (sceImeDialog)
mod creative; // c-276: creative mode (caps, fast travel) — owner test aid
mod autopilot; // G5: input-driven Goodsprings acceptance runner
mod debug_snapshot; // G6: scene snapshot + event ring
mod vita_ffi; use vita_ffi::*; // c-267 cleanup
mod render_math; use render_math::*; // c-267 cleanup
mod logging; use logging::*; // c-267 cleanup
mod save_io; use save_io::*; // c-267 cleanup
mod cell_loading; use cell_loading::*; // c-267 cleanup
mod camera_dialogue; use camera_dialogue::*; // c-267 cleanup
mod say_runtime; // c-294 SayTo lines
mod world_targets; use world_targets::*; // c-267 cleanup
mod render_lod; use render_lod::*; // c-267 cleanup
use std::ffi::CString;
use std::fmt::Write as FmtWrite;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::raw::{c_char, c_float, c_int, c_uint, c_void};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use game::dialogue_timer::{
    DialogueLineAdvance, DialogueLineTimer, GMST_DIALOG_SPEECH_DELAY_SECONDS,
    GMST_NOTICE_TEXT_TIME_PER_CHARACTER,
};
use game::conditions::World as GameWorld;
use game::dialogue::{DialogueHooks, DialogueSession, DialogueTable};
use game::inventory::Inventory;
use game::quests::QuestLog;
use game::packages::{GameTime, PackageTable};
use ::ui::dialog_driver::DialogView;
use cells::{Cell, Gl};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RenderSize {
    pub(crate) width: u32,
    pub(crate) height: u32,
}

pub(crate) fn render_size() -> RenderSize {
    RenderSize {
        width: RENDER_WIDTH.load(Ordering::Relaxed),
        height: RENDER_HEIGHT.load(Ordering::Relaxed),
    }
}

pub(crate) fn count_gl_draw_elements() {
    FRAME_GL_DRAWS.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn count_gl_bind_texture() {
    FRAME_GL_TEX_BINDS.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn reset_frame_gl_counts() {
    FRAME_GL_DRAWS.store(0, Ordering::Relaxed);
    FRAME_GL_TEX_BINDS.store(0, Ordering::Relaxed);
}

pub(crate) fn frame_gl_counts() -> (u32, u32) {
    (
        FRAME_GL_DRAWS.load(Ordering::Relaxed),
        FRAME_GL_TEX_BINDS.load(Ordering::Relaxed),
    )
}
// ---------------------------------------------------------------------------
// newlib heap — keep modest so vitaGL can claim CDRAM
// ---------------------------------------------------------------------------
// c-219: vita-elf-create needs ~3.5 KiB free between the text and data segments ("Cannot allocate N bytes for SCE data ... segment 1 overlaps"). If it fails again, change this size so the text end lands just past a 4 KiB boundary.
#[used]
static ELF_GAP_PAD: [u8; 11836] = [0; 11836];
// c-220: the export attribute must stay directly on HEAP_SIZE (v74 first build exported the pad array instead → heap 0 → abort before main)
#[used]
#[export_name = "_newlib_heap_size_user"]
static HEAP_SIZE: u32 = 160 << 20; // c-217: 96 → 160 MiB: saloon crashed out of heap (70 MiB in use + physics copy of 92k tris); vitaGL RAM pool had 167 MiB free. Real fix: no duplicate static mesh + free on unload (66B)

// M-16 walk mode (FNV values: walk 77, run x4 = 308 u/s, jump 64 → v0 = sqrt(2*687*64) ≈ 297; round 10 S-1)
const EYE_HEIGHT: f32 = 112.0;
/// c-361 CHOICE (fallback for rows without a seat, c-365): first-person eye height while sitting (the original attaches the camera to the sit clip's head; no
/// player body/clips here yet). Lying in a bed uses the same hold for now. Owner checks on the Vita.
const SEATED_EYE_HEIGHT: f32 = 72.0;
const RUN_SPEED: f32 = 308.0;
const WALK_SPEED: f32 = 150.0;
const GRAVITY: f32 = 687.0;
const JUMP_V0: f32 = 297.0;

/// c-114 (GPT 38-B): the same quest runner as `fnv-bake questrun all`, on the device.
/// Runs once at startup when ux0:data/fnvhouse/quests.qpk + cmdtable.ct1 exist; logs the totals line.
fn run_quest_engine_selftest() {
    let dir = Path::new("ux0:data/fnvhouse");
    if !dir.join("selftest_on").exists() { return; } // c-116: opt-in (owner), costs ~25 s at startup
    let (qpk_path, ct1_path) = (dir.join("quests.qpk"), dir.join("cmdtable.ct1"));
    if !qpk_path.exists() || !ct1_path.exists() {
        log_line("quest-selftest: skipped (quests.qpk / cmdtable.ct1 missing)");
        return;
    }
    let started = Instant::now();
    let (qpk_bytes, ct1_bytes) = match (fs::read(&qpk_path), fs::read(&ct1_path)) {
        (Ok(a), Ok(b)) => (a, b),
        _ => { log_line("quest-selftest: read failed"); return; }
    };
    let pack = match game::qpack::Qpack::parse(&qpk_bytes) {
        Ok(p) => p,
        Err(e) => { log_line(&format!("quest-selftest: QPK1 parse failed: {e}")); return; }
    };
    let table = match game::params::CommandTable::parse(&ct1_bytes) {
        Ok(t) => t,
        Err(e) => { log_line(&format!("quest-selftest: CT1 parse failed: {e}")); return; }
    };
    let report = game::qpack::run_all(&pack, table, 5); // = PC default FNV_QR_STEPS
    log_line(&format!("quest-selftest {}", report.totals_line));
    for f in report.top_failures.iter().take(10) {
        log_line(&format!("quest-selftest top: {} steps={} quests={}", f.label, f.steps, f.quests));
    }
    log_line(&format!("quest-selftest elapsed_ms={}", started.elapsed().as_millis()));
}

extern "C" { fn mallinfo() -> Mallinfo; }
// ---------------------------------------------------------------------------
// v10: per-cell GPU resources live in the `cells` crate (round 11); this is its real vitaGL backend
// ---------------------------------------------------------------------------
/// Interleaved vertex in the VBO: pos f32x3 @0, uv f32x2 @12, color u8x4 @20 → 24 bytes (built by cells).
const VSTRIDE: c_int = 24;
const DATA_DIR: &str = "ux0:data/fnvhouse";
/// c-269 (I4): per-program uniform/attribute locations used by the world draw closure.
#[derive(Clone, Copy)]
struct ProgLocs { u_resist: c_int, u_alpha_test: c_int, u_alpha_ref: c_int, a_pos: c_int, a_uv: c_int, a_col: c_int }
/// c-298: last GL state issued by the world `draw` closure, so redundant calls are skipped
/// (vitaGL validates every call on the CPU; most consecutive draws share all of it).
/// Output is identical: a call is skipped only when the same value is already set.
/// `invalidate()` after any code outside `draw` touches buffers, attribs or programs.
#[derive(Default)]
struct DrawCache {
    locs: std::cell::Cell<usize>,              // &ProgLocs address the uniforms/attribs belong to
    depth_test: std::cell::Cell<Option<bool>>,
    resist: std::cell::Cell<Option<u32>>,      // f32 bits
    alpha_test: std::cell::Cell<Option<bool>>,
    alpha_ref: std::cell::Cell<Option<u32>>,
    blend: std::cell::Cell<Option<(bool, c_uint, c_uint)>>,
    depth_mask: std::cell::Cell<Option<bool>>,
    buffers: std::cell::Cell<Option<(c_uint, c_uint)>>,
}
impl DrawCache {
    fn invalidate(&self) {
        self.locs.set(0);
        self.depth_test.set(None);
        self.resist.set(None);
        self.alpha_test.set(None);
        self.alpha_ref.set(None);
        self.blend.set(None);
        self.depth_mask.set(None);
        self.buffers.set(None);
    }
    /// Uniform and attribute state belongs to one program: drop it when `locs` changes.
    fn use_locs(&self, locs: &ProgLocs) -> bool {
        let key = locs as *const ProgLocs as usize;
        if self.locs.get() == key { return false; }
        self.locs.set(key);
        self.resist.set(None);
        self.alpha_test.set(None);
        self.alpha_ref.set(None);
        self.buffers.set(None);
        true
    }
}
/// c-269 (I4): the GPU-skinned NPC program.
struct SkinProg {
    program: c_uint,
    locs: ProgLocs,
    u_mvp: c_int, u_tex: c_int, u_cam: c_int, u_fog: c_int, u_fog_col: c_int, u_bones: c_int,
    a_bone_indices: c_int, a_bone_weights: c_int,
}
/// Compile + link a program, or load it from the program-binary cache
/// (ux0:data/fnvhouse/shaders/prog_<hash>.bin). Returns (program, link status).
/// c-269: factored out of real_main so the GPU-skin program shares the cache.
unsafe fn build_program(vs_src: &CString, fs_src: &CString) -> (c_uint, c_int) {
    // v33: program-binary cache (v31's per-shader GXP dump crashed in vglGetShaderBinary on device).
    // First launch compiles + links, then glGetProgramBinary → ux0:data/fnvhouse/shaders/prog_<hash>.bin;
    // later launches glProgramBinary it (vitaGL restores attribs, both shaders, relinks) — no runtime compiler.
    let key = [&vs_src, &fs_src].iter().flat_map(|s| s.as_bytes().iter()).fold(0xcbf29ce484222325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    let path = format!("ux0:data/fnvhouse/shaders/prog_{key:016x}.bin");
    let mut status = 0;
    let prog = glCreateProgram();
    let cached = match fs::read(&path) {
        Ok(b) if b.len() > 64 => {
            glProgramBinary(prog, 0, b.as_ptr() as *const c_void, b.len() as c_int);
            glGetProgramiv(prog, GL_LINK_STATUS, &mut status);
            log_line(&format!("shaders: program binary loaded ({} bytes) link status={status}", b.len()));
            status == 1
        }
        _ => false,
    };
    if !cached {
        let vs = glCreateShader(GL_VERTEX_SHADER);
        let fs = glCreateShader(GL_FRAGMENT_SHADER);
        let vs_ptr = vs_src.as_ptr();
        let fs_ptr = fs_src.as_ptr();
        glShaderSource(vs, 1, &vs_ptr, ptr::null());
        glCompileShader(vs);
        glGetShaderiv(vs, GL_COMPILE_STATUS, &mut status);
        log_line(&format!("VS compile status={status}"));
        glShaderSource(fs, 1, &fs_ptr, ptr::null());
        glCompileShader(fs);
        glGetShaderiv(fs, GL_COMPILE_STATUS, &mut status);
        log_line(&format!("FS compile status={status}"));
        glAttachShader(prog, vs);
        glAttachShader(prog, fs);
        glLinkProgram(prog);
        glGetProgramiv(prog, GL_LINK_STATUS, &mut status);
        log_line(&format!("link status={status}"));
        if status == 1 {
            let mut buf = vec![0u8; 512 * 1024];
            let (mut len, mut fmt): (c_int, c_uint) = (0, 0);
            glGetProgramBinary(prog, buf.len() as c_int, &mut len, &mut fmt, buf.as_mut_ptr() as *mut c_void);
            let _ = fs::create_dir_all("ux0:data/fnvhouse/shaders");
            let ok = len > 64 && (len as usize) <= buf.len() && fs::write(&path, &buf[..len as usize]).is_ok();
            log_line(&format!("shaders: program binary saved {path} len={len} ok={ok}"));
        }
    }
    (prog, status)
}
fn write_scene_snapshot(
    cell_name: &str,
    camera: &Camera,
    actors: &npc_runtime::ActorSet,
    audio: &audio::Audio,
    renderer: Option<&hud::Hud>,
    retained_hud: Option<&hud_menu::HudMenu>,
    time_seconds: f32,
) {
    let result = debug_snapshot::write_snapshot(DATA_DIR, |out| {
        let _ = writeln!(out, "camera pos={:?} yaw={} pitch={}", camera.pos, camera.yaw, camera.pitch);
        let _ = writeln!(out, "cell={}", cell_name);
        actors.write_debug_snapshot(out, time_seconds);
        audio.write_debug_snapshot(out);
        if let Some(renderer) = renderer {
            renderer.write_debug_snapshot(out);
        }
        if let Some(menu) = retained_hud {
            menu.write_debug_snapshot(out);
        }
    });
    match result {
        Ok(path) => log_line(&format!("debug snapshot: {path}")),
        Err(error) => log_line(&format!("debug snapshot failed: {error}")),
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UiMode {
    None,
    Dialogue,
    Inventory,
    Container,
    FastTravel, // c-276 creative fast travel list (Pip-Boy, Triangle)
}
// ---------------------------------------------------------------------------
// Main (runs on a large-stack thread)
// ---------------------------------------------------------------------------

/// c-355: chargen data baked by `fnv-bake chargen` (player base race/name, playable races in ESM order).
/// Replaces the 12 MB forms_global.frm the Q5 answer expected (it is not shipped to the card).
struct PlayerNameStore {
    current_name: String,
    race: u32,
    races: Vec<(u32, String)>,
}

impl PlayerNameStore {
    fn load() -> Self {
        let mut store = Self { current_name: String::new(), race: 0, races: Vec::new() };
        match fs::read_to_string(Path::new(DATA_DIR).join("chargen.txt")) {
            Ok(text) => {
                for line in text.lines() {
                    let mut parts = line.splitn(3, '\t');
                    let (Some(kind), Some(id)) = (parts.next(), parts.next()) else { continue; };
                    let id = u32::from_str_radix(id, 16).unwrap_or(0);
                    let name = parts.next().unwrap_or("").to_owned();
                    match kind {
                        "player" => { store.race = id; store.current_name = name; }
                        "race" => store.races.push((id, name)),
                        _ => {}
                    }
                }
                log_line(&format!("chargen: player race {:08X}, {} playable races", store.race, store.races.len()));
            }
            Err(error) => log_line(&format!("chargen: chargen.txt unavailable: {error}")),
        }
        store
    }

    fn current_name(&self) -> &str {
        &self.current_name
    }

    fn set_name(&mut self, name: &str) -> Result<(), &'static str> {
        if name.encode_utf16().count() > 32 {
            return Err("player name exceeds the 32 UTF-16-unit IME limit");
        }
        self.current_name.clear();
        self.current_name.push_str(name);
        Ok(())
    }
}

fn open_player_name_ime(
    gmst_view: Option<&::ui::gmst::GmstView<'_>>,
    player: &PlayerNameStore,
) -> Result<ime::ImeDialog, i32> {
    let title = gmst_view
        .and_then(|view| view.get_string("sEnterName"))
        .unwrap_or("Enter Name");
    ime::ImeDialog::open(title, player.current_name(), 32)
}

/// Poll exactly once per frame while the PlayerName menu is active.
/// `ImeDialog::poll` performs vitaGL's `vglSwapBuffers(1)` while RUNNING.
/// Returns true only while the native keyboard remains open.
fn poll_player_name_ime(
    ime_dialog: &mut Option<ime::ImeDialog>,
    player: &mut PlayerNameStore,
    state: &mut game::host::GameState<'_, '_>,
) -> bool {
    let result = match ime_dialog.as_mut() {
        Some(dialog) => dialog.poll(),
        None => return false,
    };

    match result {
        ime::ImeState::Running => true,
        ime::ImeState::Done(name) => {
            *ime_dialog = None;
            match player.set_name(&name) {
                Ok(()) => log_line(&format!("player name accepted: {name}")),
                Err(error) => log_line(&format!("player name not stored: {error}")),
            }
            state.set_open_menu_type(0);
            state.set_menu_mode_open(false);
            false
        }
        ime::ImeState::Cancelled => {
            *ime_dialog = None;
            log_line("player name entry cancelled; keeping previous name");
            state.set_open_menu_type(0);
            state.set_menu_mode_open(false);
            false
        }
    }
}

fn real_main() {
    log_init();
    run_quest_engine_selftest(); // c-114
    std::panic::set_hook(Box::new(|info| {
        log_line(&format!("PANIC: {info}"));
    }));


    // c-219: the owner tests at the lowest profile 166/83/83/83 on purpose (c-042 target); full clocks only when ux0:data/fnvhouse/maxclocks exists
    let max_clocks = std::path::Path::new("ux0:data/fnvhouse/maxclocks").exists();
    if max_clocks { set_max_clocks(); } else { log_line(&format!("clocks: left as set by the system ({}); create ux0:data/fnvhouse/maxclocks for 444/222", clocks())); }
    // v113: the c-299 GL state cache and clutter batching run only with their flag files (device-unverified; v112 black screen).
    // c-302: start-up data check — every global file in manifest.txt (written at build time) must be on the
    // card with the same size; v113 ran on stale data (no opening, no menu sounds) without any sign of it.
    match fs::read_to_string(format!("{DATA_DIR}/manifest.txt")) {
        Ok(text) => {
            let (mut checked, mut bad) = (0usize, 0usize);
            for line in text.lines() {
                let Some((size, path)) = line.split_once(' ') else { continue };
                let Ok(want) = size.parse::<u64>() else { continue };
                checked += 1;
                let have = fs::metadata(format!("{DATA_DIR}/{path}")).map(|m| m.len()).ok();
                if have != Some(want) {
                    bad += 1;
                    log_line(&format!("DATA CHECK FAIL {path}: card {} vs build {want} bytes", have.map_or("missing".to_owned(), |h| h.to_string())));
                }
            }
            log_line(&format!("check data-manifest checked={checked} bad={bad}"));
        }
        Err(_) => log_line("DATA CHECK FAIL manifest.txt missing (card data older than v114)"),
    }
    let use_draw_cache = std::path::Path::new("ux0:data/fnvhouse/drawcache").exists();
    let use_batches = std::path::Path::new("ux0:data/fnvhouse/batches").exists();
    log_line(&format!("v113 flags: drawcache={use_draw_cache} batches={use_batches}"));
    let render = fs::read_to_string("ux0:data/fnvhouse/resolution.txt")
        .map(|contents| parse_render_size(&contents))
        .unwrap_or(DEFAULT_RENDER_SIZE);
    RENDER_WIDTH.store(render.width, Ordering::Relaxed);
    RENDER_HEIGHT.store(render.height, Ordering::Relaxed);
    log_line(&format!("render resolution: {}x{}", render.width, render.height));
    let actor_shadow_cap = actor_shadows::load_cap(&Path::new(DATA_DIR).join("actor_shadows.txt"));
    log_line(&format!("actor shadow blob cap: {actor_shadow_cap} (ux0:data/fnvhouse/actor_shadows.txt)"));
    // 2. vitaGL init
    // vglInit* returns GL_FALSE on SUCCESS ("resolution fell back"; hardware-verified by open-thunder):
    // call once, log the value, never treat it as failure.
    let ok = unsafe { vglInitExtended(0, render.width as c_int, render.height as c_int, 0x1000000, SCE_GXM_MULTISAMPLE_NONE) };
    log_line(&format!("vglInitExtended -> {ok} (0 is normal)"));
    log_free_mem("after vglInit");
    // v3: present 2 frames NOW. vitaGL keeps a splash thread drawing until the first swap; uploading
    // textures while it runs raced and crashed v2 (psp2core 2026-11-27 20:03). Draw, swap, then load.
    for _ in 0..30 { // v4: 30 frames (~0.5 s) + glFinish: v3 still crashed once in 5 starts during upload
        unsafe {
            glClearColor(0.05, 0.05, 0.08, 1.0);
            glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
            vglSwapBuffers(0);
        }
    }
    unsafe { glFinish(); }
    log_line("first frames presented + glFinish (splash done)");
    unsafe {
        glViewport(0, 0, render.width as c_int, render.height as c_int);
        glEnable(GL_DEPTH_TEST);
        glDepthFunc(GL_LESS);
        glClearColor(0.15, 0.15, 0.2, 1.0);
    }
    // 3. Load the first cell (v10: cells crate; textures level 0, VBO/IBO per chunk)
    let mut gl = VitaGl;
    let mut cell_idx = 0usize;
    debug_snapshot::record(debug_snapshot::Category::Load, debug_snapshot::Code::CellLoadStart, debug_snapshot::hash32(CELL_CYCLE[cell_idx]), 0);
    // c-279: the menu comes up first; the start or saved cell loads after the
    // title menu behind the loading screen (owner: fast into the menu).
    let mut cell = cells::Cell {
        name: "<menu>".to_owned(), textures: Vec::new(), materials: Vec::new(), actor_data: Vec::new(),
        chunks: Vec::new(), world: None, spawn: None, doors: Vec::new(), aabb: ([0.0; 3], [0.0; 3]),
    };
    let mut physics = None;
    set_clear_for(&cell.name);
    let (amin, amax) = cell.aabb;
    let center = [(amin[0] + amax[0]) * 0.5, (amin[1] + amax[1]) * 0.5, (amin[2] + amax[2]) * 0.5];
    log_line(&format!("AABB min={amin:?} max={amax:?} center={center:?}"));

    // 5. Shader
    let vs_src = CString::new(
        r#"
        attribute vec3 a_pos;
        attribute vec2 a_uv;
        attribute vec4 a_col;
        uniform mat4 u_mvp;
        uniform vec3 u_cam;      // v23 fog (round 16 S-6, GPT plan): camera position, world units, Z up
        uniform vec4 u_fog;      // x near, y far, z enabled (0/1), w dark floor
        uniform vec3 u_fog_col;
        uniform float u_resist;  // per chunk: 1 small clutter, <1 big structures fade slower
        varying vec2 v_uv;
        varying vec4 v_col;
        varying float v_trans;
        varying vec3 v_tint;
        void main() {
            gl_Position = u_mvp * vec4(a_pos, 1.0);
            v_uv = a_uv;
            v_col = a_col;
            float d = max(distance(a_pos, u_cam) - u_fog.x, 0.0);
            float x = d * (1.978 / max(u_fog.y - u_fog.x, 1.0)) * u_resist; // exp(-x^2) = 0.02 at the far distance
            v_trans = mix(1.0, exp(-x * x), u_fog.z);
            float lum = dot(a_col.rgb, vec3(0.299, 0.587, 0.114));
            v_tint = u_fog_col * mix(u_fog.w, 1.0, clamp(lum * 1.6, 0.0, 1.0)); // dark masses darken the fog
        }
        "#,
    )
    .unwrap();
    let fs_src = CString::new(
        r#"
        precision mediump float;
        varying vec2 v_uv;
        varying vec4 v_col;
        varying float v_trans;
        varying vec3 v_tint;
        uniform sampler2D u_tex;
        uniform float u_alpha_ref;
        uniform int u_alpha_test;
        void main() {
            vec4 c = texture2D(u_tex, v_uv) * v_col;
            if (u_alpha_test != 0 && c.a < u_alpha_ref) discard;
            gl_FragColor = vec4(mix(v_tint, c.rgb, v_trans), c.a);
        }
        "#,
    )
    .unwrap();

    let program = unsafe { build_program(&vs_src, &fs_src).0 };
    let actor_shadow_renderer = if actor_shadow_cap == 0 { None } else {
        match actor_shadows::BlobRenderer::new() {
            Ok(renderer) => { log_line("actor shadow blobs: radial texture and shader ready"); Some(renderer) }
            Err(error) => { log_line(&format!("actor shadow blobs disabled: {error}")); None }
        }
    };
    let u_mvp = unsafe {
        glGetUniformLocation(program, CString::new("u_mvp").unwrap().as_ptr())
    };
    let u_tex = unsafe {
        glGetUniformLocation(program, CString::new("u_tex").unwrap().as_ptr())
    };
    let u_alpha_ref = unsafe {
        glGetUniformLocation(program, CString::new("u_alpha_ref").unwrap().as_ptr())
    };
    let u_alpha_test = unsafe {
        glGetUniformLocation(program, CString::new("u_alpha_test").unwrap().as_ptr())
    };
    let uloc = |n: &str| unsafe { glGetUniformLocation(program, CString::new(n).unwrap().as_ptr()) };
    let (u_cam, u_fog, u_fog_col, u_resist) = (uloc("u_cam"), uloc("u_fog"), uloc("u_fog_col"), uloc("u_resist"));
    let mut fog = load_fog(&format!("{DATA_DIR}/WastelandNV.fog"));
    log_line(&format!("fog: near {} far {} colour {:?} big_r {} resist {} dark {} enabled {}", fog.near, fog.far, fog.color, fog.big_radius, fog.big_resist, fog.dark_floor, fog.enabled));
    let a_pos = unsafe {
        glGetAttribLocation(program, CString::new("a_pos").unwrap().as_ptr())
    };
    let a_uv = unsafe {
        glGetAttribLocation(program, CString::new("a_uv").unwrap().as_ptr())
    };
    let a_col = unsafe {
        glGetAttribLocation(program, CString::new("a_col").unwrap().as_ptr())
    };
    log_line(&format!(
        "attribs pos={a_pos} uv={a_uv} col={a_col} uniforms mvp={u_mvp}"
    ));
    // c-269 (I4): GPU-skinned NPC program (nif::gpu_skin vertex shader + the world fragment shader).
    let main_locs = ProgLocs { u_resist, u_alpha_test, u_alpha_ref, a_pos, a_uv, a_col };
    let skin_prog = unsafe {
        let skin_vs = CString::new(npc_gpu_skin::NPC_GPU_SKIN_VERTEX_SHADER).unwrap();
        let (prog, status) = build_program(&skin_vs, &fs_src);
        let sloc = |n: &str| glGetUniformLocation(prog, CString::new(n).unwrap().as_ptr());
        let aloc = |n: &str| glGetAttribLocation(prog, CString::new(n).unwrap().as_ptr());
        let skin = SkinProg {
            program: prog,
            locs: ProgLocs {
                u_resist: sloc("u_resist"), u_alpha_test: sloc("u_alpha_test"), u_alpha_ref: sloc("u_alpha_ref"),
                a_pos: aloc("a_pos"), a_uv: aloc("a_uv"), a_col: aloc("a_col"),
            },
            u_mvp: sloc("u_mvp"), u_tex: sloc("u_tex"), u_cam: sloc("u_cam"), u_fog: sloc("u_fog"),
            u_fog_col: sloc("u_fog_col"), u_bones: sloc("bones[0]").max(sloc("bones")),
            a_bone_indices: aloc("a_bone_indices"), a_bone_weights: aloc("a_bone_weights"),
        };
        // Owner A/B switch: ux0:data/fnvhouse/cpuskin forces the CPU skinning path.
        let forced_cpu = Path::new(DATA_DIR).join("cpuskin").exists();
        let ok = !forced_cpu && status == 1 && skin.u_bones >= 0 && skin.u_mvp >= 0 && skin.locs.a_pos >= 0
            && skin.a_bone_indices >= 0 && skin.a_bone_weights >= 0;
        log_line(&format!(
            "npc gpu skin: program link={status} cpuskin_file={forced_cpu} bones={} pos={} idx={} w={} -> {}",
            skin.u_bones, skin.locs.a_pos, skin.a_bone_indices, skin.a_bone_weights,
            if ok { "enabled" } else { "disabled (CPU skinning)" },
        ));
        npc_runtime::set_gpu_skin_enabled(ok);
        ok.then_some(skin)
    };
    let mut palette_scratch: Vec<f32> = Vec::with_capacity(npc_gpu_skin::MAX_PALETTE_BONES * 16);
    let game_ini = fs::read_to_string(Path::new(DATA_DIR).join("Fallout.ini"))
        .or_else(|_| fs::read_to_string(Path::new(DATA_DIR).join("fallout.ini")))
        .unwrap_or_default();
    let game_root = Path::new(DATA_DIR).parent().unwrap_or_else(|| Path::new(DATA_DIR));
    let default_game_ini = fs::read_to_string(game_root.join("Fallout_default.ini")).unwrap_or_default();
    let npc_animation_lod_distance = ini_f32_in_section(&game_ini, "LOD", "fLodDistance")
        .or_else(|| ini_f32_in_section(&default_game_ini, "LOD", "fLodDistance"))
        .filter(|distance| distance.is_finite())
        .unwrap_or(500.0)
        .clamp(0.0, 6000.0);
    log_line(&format!("npc animation LOD: fLodDistance={npc_animation_lod_distance:.1} (far pose tier 30 Hz)"));
    let mut main_menu_background_settings =
        loadscreen::MainMenuBackgroundSettings::from_ini_text(&default_game_ini);
    let baked_loading_ini = fs::read_to_string(Path::new(DATA_DIR).join("ui").join("loading_defaults.ini"))
        .unwrap_or_default();
    main_menu_background_settings.apply_ini_overrides(&baked_loading_ini);
    main_menu_background_settings.apply_ini_overrides(&game_ini);
    let mut loadscreen_settings = loadscreen::LoadScreenSettings::default();
    loadscreen_settings.apply_ini_overrides(&game_ini);
    log_line(&format!("loadscreen: iMaxScreens={} iNumLocationSpecificScreens={} fLoadingBkgdUpdateInterval={}ms", loadscreen_settings.max_screens, loadscreen_settings.location_specific_screens, loadscreen_settings.background_interval_ms));
    let camera_base_fov = ini_f32_in_section(&game_ini, "Display", "fDefaultFOV")
        .unwrap_or(70.0).clamp(30.0, 110.0);
    // FNV has no documented dialogue-world-FOV GMST. Use the shipped first-
    // person FOV as a tunable fallback; fDlgFocus >= 15 is the documented
    // community-reported convention for suppressing the conversation zoom.
    let configured_dialogue_fov = ini_f32_in_section(&game_ini, "Display", "fDefault1stPersonFOV")
        .unwrap_or(55.0).clamp(30.0, camera_base_fov);
    let dialog_focus = ini_f32_in_section(&game_ini, "Interface", "fDlgFocus").unwrap_or(3.2);
    let dialogue_target_fov = if dialog_focus >= 15.0 { camera_base_fov } else { configured_dialogue_fov };
    // 6. Camera start: centre, z = amin.z + 120, looking +X
    let mut cam = Camera {
        pos: [center[0], center[1], amin[2] + 120.0],
        yaw: 0.0, // +X
        pitch: 0.0,
    };
    let mut camera_fov = camera_base_fov;
    let mut dialogue_camera = DialogueCamera::new();
    let mut frustum_cull = true; // v2: on by default (long SELECT toggles)
    let mut opaque_q: Vec<OpaqueDraw> = Vec::with_capacity(1024); // c-070
    let budget_on = std::fs::read_to_string("ux0:data/fnvhouse/budget_off").is_err(); // c-070: file present = budget off
    let mut cull_mode: u32 = 2; // v2: 0 off, 1 CW, 2 CCW (TRIANGLE cycles); c-221: owner found CCW correct (CW = see-through, off = too dark) → default CCW
    let mut prev_buttons: u32 = 0;
    let mut start_held: u32 = 0; // v16: quit = hold START 1 s (PS+START is the system screenshot combo)
    let mut select_held_frames: u32 = 0; // short release = quicksave; long release keeps the old culling toggle
    let mut square_extra: Option<Vec<(String, [f32; 3], f32)>> = None; // c-313
    let mut shot_n: u32 = 0;
    // M-16: collision world + spawn come with the cell; walk mode on by default when both loaded
    log_line(&format!("collision: {} tris, spawn={:?}", cell.world.as_ref().map_or(0, |w| w.tri_count()), cell.spawn));
    let capsule = collide::Capsule { radius: 18.0, height: 128.0 };
    let move_params = collide::MoveParams { step_height: 20.0, max_slope_cos: 0.7, skin: 0.5 };
    let mut walk = cell.world.is_some() && cell.spawn.is_some();
    let mut feet = cell.spawn.unwrap_or([cam.pos[0], cam.pos[1], cam.pos[2] - EYE_HEIGHT]);
    let (mut vz, mut on_ground) = (0.0f32, false);
    if walk {
        cam.pos = [feet[0], feet[1], feet[2] + EYE_HEIGHT];
    }
    // A selected door is queued here and consumed at the start of the next
    // frame, before the existing transition/loading-screen path runs.
    let mut pending_door_travel: Option<(String, Option<([f32; 3], f32)>)> = None;
    let mut last_frame = Instant::now();
    let mut move_us_acc = 0.0f32;
    // v20 (c-036): neighbour exterior cells stream in around the player; one long-lived collision scratch (0 allocs per move)
    let mut stream: Option<cells::stream::ExteriorStreamer> = None;
    let mut stream_prev_feet: Option<[f32; 3]> = None; // c-327 O2 heading
    let mut move_scratch: Vec<collide::Scratch> = Vec::new(); // c-306: one per collided world
    let (mut near_doors, mut near_doors_key): (Vec<cells::Door>, Vec<u32>) = (Vec::new(), Vec::new()); // c-306
    let mut translucent = translucent::TranslucentList::with_capacity_at_cell_load(1024); // v22: grows only at cell loads
    let mut translucent_drawn_acc = 0u32;
    let mut fog_culled_acc = 0u32;
    let mut lod_hidden_acc = 0u32;
    let mut budget_lod1_acc = 0u32;
    let mut class_tris_acc = [0u32; 6];
    sync_stream(&mut gl, &mut stream, &cell.name);
    let mut quests = QuestLog::new();
    // Keep the parsed QPK/CT1 byte buffers alive: Qpack and CommandTable are
    // zero-copy views, and the installed quest-script runner borrows their data.
    let ui_dir = format!("{DATA_DIR}/ui");
    let mut hud = match hud::Hud::load_with_vuis(
        &ui_dir,
        &["start_menu.vui", "hud_main_menu.vui"],
    ) {
        Ok(renderer) => {
            log_line("HUD: StartMenu + gameplay VUI1 bundles loaded");
            Some(renderer)
        }
        Err(error) => {
            log_line(&format!("StartMenu VUI load failed: {error}; trying gameplay HUD VUI1 only"));
            match hud::Hud::load(&ui_dir) {
                Ok(renderer) => Some(renderer),
                Err(fallback_error) => {
                    log_line(&format!("HUD renderer unavailable: {fallback_error}"));
                    None
                }
            }
        }
    };
    // c-307: build the gameplay menus (inventory, container, dialog) on a worker while the main menu runs.
    let menu_worker = hud.as_ref().map(|renderer| {
        let metrics = renderer.font_metrics();
        std::thread::Builder::new().name("menus".into()).stack_size(8 << 20) /* c-310: 1 MiB crashed on the device (deep XML expansion) */.spawn(move || {
            cells::stream::configure_worker_thread(); // c-311: cores 1-2, lower priority (v121: shared core 0, start-up 2x slower)
            let started = Instant::now();
            let inventory = hud_menu::InventoryMenuView::load(DATA_DIR, Some(&metrics as &dyn ::ui::text_layout::TextMeasure));
            let container = hud_menu::ContainerMenuView::load(DATA_DIR);
            let dialog = hud_menu::DialogMenuView::load(DATA_DIR);
            log_line(&format!("menus worker: inventory + container + dialog built in {} ms", started.elapsed().as_millis()));
            (inventory, container, dialog)
        }).ok()
    }).flatten();
    let mut title_view = match hud.as_ref() {
        Some(renderer) => match main_menu::TitleMenuView::load(DATA_DIR, renderer) {
            Ok((view, warnings)) => {
                for warning in warnings {
                    log_line(&format!("StartMenu: {warning}"));
                }
                log_line("StartMenu: loaded menus/options/start_menu.xml");
                view
            }
            Err(error) => {
                log_line(&format!("StartMenu XML unavailable: {error}; menu artwork omitted"));
                main_menu::TitleMenuView::empty()
            }
        },
        None => main_menu::TitleMenuView::empty(),
    };
    let loadscreen_runtime = match loadscreen::LoadScreenRuntime::load(&Path::new(DATA_DIR).join("ui")) {
        Ok(runtime) => { log_line("loadscreen: LSC1 and LST1 indexes loaded"); Some(runtime) }
        Err(error) => { log_line(&format!("loadscreen: {error} (StartMenu/door loading images disabled)")); None }
    };
    let loading_spinner_image = match loadscreen_runtime.as_ref() {
        Some(runtime) => match runtime.prepare_texture_path(LOADING_SPINNER_TEXTURE_PATH) {
            Ok(Some(image)) => {
                log_line(&format!("loadscreen spinner: found {LOADING_SPINNER_TEXTURE_PATH} ({}x{})", image.width, image.height));
                Some(image)
            }
            Ok(None) => {
                log_line(&format!("loadscreen spinner: missing {LOADING_SPINNER_TEXTURE_PATH} in ui/loadscreen_textures.bin"));
                None
            }
            Err(error) => {
                log_line(&format!("loadscreen spinner: lookup failed: {error}"));
                None
            }
        },
        None => {
            log_line(&format!("loadscreen spinner: missing {LOADING_SPINNER_TEXTURE_PATH}; LST1 runtime unavailable"));
            None
        }
    };
    let main_menu_background_path = main_menu_background_settings.main_menu_background_path();
    if let Some(path) = main_menu_background_path.as_deref() {
        log_line(&format!("StartMenu: looking up background {path} in LST1"));
    }
    let main_menu_background = match (loadscreen_runtime.as_ref(), main_menu_background_path) {
        (Some(runtime), Some(path)) => match runtime.prepare_texture_path(&path) {
            Ok(Some(screen)) => {
                log_line(&format!("StartMenu: selected LoadingMenu image {path} ({}x{})", screen.width, screen.height));
                Some(screen)
            }
            Ok(None) => { log_line(&format!("StartMenu: {path} is absent from ui/loadscreen_textures.bin; run fnv-bake loadscreen-textures")); None }
            Err(error) => { log_line(&format!("StartMenu background: {error}")); None }
        },
        (_, None) => { log_line("StartMenu: no configured LoadingMenu main-menu background"); None }
        (None, Some(path)) => {
            log_line(&format!("StartMenu: cannot look up {path}: LST1 runtime unavailable"));
            None
        },
    };
    // Keep the LSCR/menu image and roulette wheel in distinct reusable slots.
    let (loadscreen_texture, spinner_texture_index) = if let Some(renderer) = hud.as_mut() {
        let loadscreen_texture = match renderer.reserve_dynamic_textures::<1>() {
            Ok(indices) => Some(indices[0]),
            Err(error) => { log_line(&format!("loadscreen dynamic texture: {error}")); None }
        };
        let spinner_texture_index = if loading_spinner_image.is_some() {
            match renderer.reserve_dynamic_textures::<1>() {
                Ok(indices) => Some(indices[0]),
                Err(error) => { log_line(&format!("loadscreen spinner dynamic texture: {error}")); None }
            }
        } else {
            None
        };
        (loadscreen_texture, spinner_texture_index)
    } else {
        (None, None)
    };
    let mut loading_spinner = LoadingSpinner {
        texture_index: spinner_texture_index,
        width: 0.0,
        height: 0.0,
        ready: false,
        draw_logged: false,
    };
    if let Some(image) = loading_spinner_image.as_ref() {
        loading_spinner.width = image.width as f32;
        loading_spinner.height = image.height as f32;
        match (hud.as_mut(), spinner_texture_index) {
            (Some(renderer), Some(texture)) => {
                match renderer.update_dynamic_texture(texture, image.width, image.height, &image.rgba) {
                    Ok(()) => {
                        loading_spinner.ready = true;
                        log_line(&format!("loadscreen spinner: uploaded {LOADING_SPINNER_TEXTURE_PATH} into texture slot {texture}"));
                    }
                    Err(error) => log_line(&format!("loadscreen spinner upload: {error}")),
                }
            }
            _ => log_line("loadscreen spinner: texture found but no HUD dynamic slot is available"),
        }
    }
    drop(loading_spinner_image);
    let mut main_menu_background_upload_attempted = false;
    let mut main_menu_background_image_ready = false;
    // Start audio once here and retain the same handle for gameplay.
    let (voice, voice_msg) = audio::Audio::start();
    log_line(&voice_msg);
    let ui_sounds = match ui_sounds::UiSounds::load(Path::new(DATA_DIR).join("ui_sounds")) {
        Some(sounds) => {
            log_line("ui sounds: loaded ui_sounds/index.bin");
            Some(sounds)
        }
        None => {
            log_line("ui sounds: index unavailable; pickup and Pip-Boy sounds disabled");
            None
        }
    };
    voice.set_listener(cam.pos, cam.yaw);
    let title_music_path = format!("{DATA_DIR}/music/title.pcm");
    if voice.play_music(&title_music_path, true) {
        log_line("title music: looping music/title.pcm");
    } else {
        log_line("title music: music/title.pcm missing; run fnv-bake title-music");
    }
    // c-279: show the main-menu background right away (the rest of start-up —
    // quest pack, command table, … — runs behind it instead of a black screen).
    if let (Some(renderer), Some(texture), Some(screen)) = (hud.as_mut(), loadscreen_texture, main_menu_background.as_ref()) {
        if screen.width != 0 && screen.height != 0 && !screen.rgba.is_empty()
            && renderer.update_dynamic_texture(texture, screen.width, screen.height, &screen.rgba).is_ok()
        {
            main_menu_background_upload_attempted = true;
            main_menu_background_image_ready = true;
            unsafe { glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT); }
            renderer.begin();
            queue_main_menu_background(renderer, loadscreen_texture, main_menu_background.as_ref(), true);
            renderer.flush(960.0, 544.0);
            unsafe { vglSwapBuffers(0); }
            log_line("start-up: main-menu background shown before the quest runtime loads");
        }
    }
    let quest_dir = Path::new(DATA_DIR);
    let quest_qpk_bytes = match fs::read(quest_dir.join("quests.qpk")) {
        Ok(bytes) => Some(bytes),
        Err(error) => { log_line(&format!("quest-runtime: quests.qpk read failed: {error}")); None }
    };
    let quest_ct1_bytes = match fs::read(quest_dir.join("cmdtable.ct1")) {
        Ok(bytes) => Some(bytes),
        Err(error) => { log_line(&format!("quest-runtime: cmdtable.ct1 read failed: {error}")); None }
    };
    let quest_pack = match quest_qpk_bytes.as_deref() {
        Some(bytes) => match game::qpack::Qpack::parse(bytes) {
            Ok(pack) => Some(pack),
            Err(error) => { log_line(&format!("quest-runtime: QPK1 parse failed: {error}")); None }
        },
        None => None,
    };
    let gmst_bytes = fs::read(quest_dir.join("gmst.gms1")).unwrap_or_default();
    let gmst_view = ::ui::gmst::GmstView::parse(&gmst_bytes).ok();
    let mut player_name = PlayerNameStore::load(); // c-354 Q5
    let pick_length = gmst_view.as_ref()
        .and_then(|view| view.get_i32("iActivatePickLength"))
        .unwrap_or(150).max(0) as f32;
    let mut pick_cache = pick::PickCache::default();
    let gmst_f32 = |name: &str| {
        quest_pack.as_ref().and_then(|pack| pack.gmst_f32(name))
            .or_else(|| gmst_view.as_ref().and_then(|view| view.get_f32(name)))
    };
    let actor_base_bytes = match fs::read(quest_dir.join("actors.av1")) {
        Ok(bytes) => Some(bytes),
        Err(error) => {
            log_line(&format!("npc actor values: actors.av1 read failed: {error}"));
            None
        }
    };
    let actor_base_table = actor_base_bytes.as_deref().and_then(|bytes| {
        match game::actor_values::ActorBaseTable::parse(bytes) {
            Ok(table) => Some(table),
            Err(error) => {
                log_line(&format!("npc actor values: actors.av1 parse failed: {error}"));
                None
            }
        }
    });
    let actor_value_settings = match game::actor_values::ActorValueSettings::from_lookup(&gmst_f32) {
        Ok(settings) => Some(settings),
        Err(error) => {
            log_line(&format!("npc actor values: GMST settings unavailable: {error}"));
            None
        }
    };
    // Keep the dialogue settings' source visible: QPK values take precedence
    // over the standalone GMS1 table, then the vanilla fallback constants.
    let dialogue_gmst = |name: &str| {
        quest_pack.as_ref().and_then(|pack| pack.gmst_f32(name))
            .map(|value| (value, "QPK"))
            .or_else(|| gmst_view.as_ref().and_then(|view| view.get_f32(name))
                .map(|value| (value, "GMS1")))
    };
    let dialogue_timer_setting = |name: &str, fallback: f32| {
        match dialogue_gmst(name) {
            Some((value, source)) if value.is_finite() && value >= 0.0 => (value, source),
            Some(_) => (fallback, "default (invalid GMST)"),
            None => (fallback, "default"),
        }
    };
    let npc_walk_base_speed = gmst_f32("fMoveBaseSpeed")
        .filter(|value| value.is_finite()).unwrap_or(77.0).max(0.0);
    let npc_turn_rate_degrees = gmst_f32("fCharacterDefaultTurningSpeed")
        .filter(|value| value.is_finite()).unwrap_or(90.0).max(0.0);
    let (dialog_speech_delay_seconds, dialog_speech_delay_source) = dialogue_timer_setting(
        GMST_DIALOG_SPEECH_DELAY_SECONDS,
        game::dialogue_timer::DEFAULT_DIALOG_SPEECH_DELAY_SECONDS,
    );
    let (notice_text_time_per_character, notice_text_time_source) = dialogue_timer_setting(
        GMST_NOTICE_TEXT_TIME_PER_CHARACTER,
        game::dialogue_timer::DEFAULT_NOTICE_TEXT_TIME_PER_CHARACTER,
    );
    log_line(&format!(
        "dialogue timing: fDialogSpeechDelaySeconds={:.3}s [{}]; fNoticeTextTimePerCharacter={:.3}s/char [{}]; voiced=max(clip, delay), unvoiced=max(text, delay)",
        dialog_speech_delay_seconds, dialog_speech_delay_source,
        notice_text_time_per_character, notice_text_time_source,
    ));
    let dialog_zoom_in_seconds = gmst_f32("fDialogZoomInSeconds").unwrap_or(1.5).clamp(0.0, 10.0);
    let dialog_zoom_out_seconds = gmst_f32("fDialogZoomOutSeconds").unwrap_or(0.5).clamp(0.0, 10.0);
    let dialog_focal_depth_strength = gmst_f32("fDialogFocalDepthStrength").unwrap_or(0.65);
    let dialog_focal_depth_range = gmst_f32("fDialogFocalDepthRange").unwrap_or(300.0);
    log_line(&format!(
        "dialogue camera: zoom in {:.2}s out {:.2}s target FOV {:.1} DOF strength {:.2} range {:.1}",
        dialog_zoom_in_seconds, dialog_zoom_out_seconds, dialogue_target_fov,
        dialog_focal_depth_strength, dialog_focal_depth_range,
    ));
    let quest_table = match quest_ct1_bytes.as_deref() {
        Some(bytes) => match game::params::CommandTable::parse(bytes) {
            Ok(table) => Some(table),
            Err(error) => { log_line(&format!("quest-runtime: CT1 parse failed: {error}")); None }
        },
        None => None,
    };
    let mut quest_operand_evaluator = game::operands::ScriptOperandEvaluator;
    let mut quest_game = if let (Some(pack), Some(table)) = (quest_pack.as_ref(), quest_table.as_ref()) {
        let mut state = Box::new(game::host::GameState::with_capacity(
            *table,
            0x14,
            &mut quest_operand_evaluator,
            game::host::GameCapacity::whole_game(),
        ));
        // Load saved quest IDs first so QPK start-enabled flags remain active.
        if let Ok(qb) = fs::read(quest_dir.join("quests.qst")) {
            let _ = state.quests.load_qst1(&qb);
        }
        match game::qpack::install_quest_runtime(&mut state, pack, table) {
            Ok(()) => {
                Some(state)
            }
            Err(error) => {
                log_line(&format!("quest-runtime: QPK install failed: {error}"));
                None
            }
        }
    } else {
        if let Ok(qb) = fs::read(quest_dir.join("quests.qst")) {
            let _ = quests.load_qst1(&qb);
        }
        log_line("quest-runtime: unavailable (quests.qpk or cmdtable.ct1 missing/invalid)");
        None
    };
    let player_actor_values = match quest_pack.as_ref() {
        Some(pack) => match hud_menu::load_player_actor_values(DATA_DIR, pack) {
            Ok(values) => Some(values),
            Err(error) => {
                log_line(&format!("player actor values: {error}"));
                None
            }
        },
        None => {
            log_line("player actor values: quests.qpk unavailable; cannot resolve GMST formulas");
            None
        }
    };
    if let (Some(state), Some(values)) = (quest_game.as_mut(), player_actor_values.as_ref()) {
        let mut base_values = [0.0f32; game::actor_values::ACTOR_VALUE_COUNT];
        for (index, value) in base_values.iter_mut().enumerate() {
            *value = values.base_value(index).unwrap_or(0.0);
        }
        if state.install_actor_base_values(0x0000_0014, 0x0000_0007, &base_values) {
            log_line("player actor values: installed Player NPC_ bases into GameState");
        } else {
            log_line("player actor values: GameState rejected Player base values");
        }
    } else if player_actor_values.is_some() {
        log_line("player actor values: quest runtime unavailable; HUD will use baked Player bases");
    }
    if let Some(state) = quest_game.as_mut() {
        if Path::new(DATA_DIR).join("questprof").exists() {
            state.quest_script_profile = Some(Vec::with_capacity(256));
            log_line("quest-runtime: per-quest script profiling on (questprof)");
        }
    }
    let mut quest_first_tick_logged = false;
    let mut quest_tick_slow_log = Instant::now();
    let quicksave_path = quicksave_file_path(quest_dir);
    let legacy_quicksave_path = legacy_quicksave_file_path(quest_dir);
    let has_quicksave = quest_game.is_some()
        && (quicksave_path.is_file() || legacy_quicksave_path.is_file());
    // Share one HUD renderer between StartMenu and gameplay menus.
    let mut title_state = main_menu::MainMenuState::new(has_quicksave);
    // c-287: ux0:data/fnvhouse/menubench = step the highlight 8 times at start-up (logs "highlight row N (us)").
    let mut menu_bench_moves = if Path::new("ux0:data/fnvhouse/menubench").is_file() { 8u32 } else { 0 };
    let mut title_prev_buttons = 0u32;
    let autopilot_requested = Path::new("ux0:data/fnvhouse/autopilot.txt").is_file();
    // c-298: autosteps.txt (unattended EMU runs) also picks New Game at the title, like the slice runner.
    let autosteps_requested = Path::new("ux0:data/fnvhouse/autosteps.txt").is_file();
    let mut title_autopilot_started = false;
    let title_action = loop {
        let mut pad = SceCtrlData {
            timeStamp: 0,
            buttons: 0,
            lx: 128,
            ly: 128,
            rx: 128,
            ry: 128,
            reserved: [0; 16],
        };
        unsafe {
            sceCtrlPeekBufferPositive(0, &mut pad, 1);
        }
        if (autopilot_requested || autosteps_requested) && !title_autopilot_started {
            if title_state.can_continue() { title_state.move_down(); }
            pad.buttons |= SCE_CTRL_CROSS;
            title_autopilot_started = true;
        }
        if menu_bench_moves > 0 { menu_bench_moves -= 1; title_state.move_down(); }
        let buttons = pad.buttons;
        let pressed_up = buttons & SCE_CTRL_UP != 0 && title_prev_buttons & SCE_CTRL_UP == 0;
        let pressed_down = buttons & SCE_CTRL_DOWN != 0 && title_prev_buttons & SCE_CTRL_DOWN == 0;
        let pressed_cross = buttons & SCE_CTRL_CROSS != 0 && title_prev_buttons & SCE_CTRL_CROSS == 0;
        // c-279: the menu XML's mouseoversound / clicksound (UIMenuFocus / UIMenuOK).
        if pressed_up {
            title_state.move_up();
            let _ = play_ui_sfx(&voice, ui_sounds.as_ref().and_then(|s| s.menu("UIMenuFocus")));
        }
        if pressed_down {
            title_state.move_down();
            let _ = play_ui_sfx(&voice, ui_sounds.as_ref().and_then(|s| s.menu("UIMenuFocus")));
        }
        if pressed_cross {
            if let Some(action) = title_state.activate() {
                let _ = play_ui_sfx(&voice, ui_sounds.as_ref().and_then(|s| s.menu("UIMenuOK")));
                break action;
            }
        }
        if !main_menu_background_upload_attempted {
            main_menu_background_upload_attempted = true;
            if let (Some(renderer), Some(texture), Some(screen)) =
                (hud.as_mut(), loadscreen_texture, main_menu_background.as_ref())
            {
                if screen.width != 0 && screen.height != 0 && !screen.rgba.is_empty() {
                    match renderer.update_dynamic_texture(texture, screen.width, screen.height, &screen.rgba) {
                        Ok(()) => {
                            main_menu_background_image_ready = true;
                            log_line(&format!("StartMenu: uploaded background to dynamic texture slot {texture} ({}x{})", screen.width, screen.height));
                        }
                        Err(error) => log_line(&format!("StartMenu background texture upload: {error}")),
                    }
                } else {
                    log_line("StartMenu: selected background has an empty pixel payload or zero dimensions");
                }
            }
        }
        unsafe {
            glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
        }
        if let Some(renderer) = hud.as_mut() {
            renderer.begin();
            queue_main_menu_background(
                renderer,
                loadscreen_texture,
                main_menu_background.as_ref(),
                main_menu_background_image_ready,
            );
            title_view.draw(renderer, &title_state);
            renderer.flush(960.0, 544.0);
        }
        unsafe {
            vglSwapBuffers(0);
        }
        title_prev_buttons = buttons;
        std::thread::sleep(Duration::from_millis(16));
    };
    drop(main_menu_background);
    voice.stop_music();
    if title_action == main_menu::MenuAction::Quit {
        log_line("main menu: Quit selected; returning from application main");
        return;
    }

    // c-292: New Game starts the chargen quest like StartMenu::ConfirmNewGame (exe 007d32b0):
    // the hex form id of [General] sCharGenQuest (Fallout_default.ini, baked into ui/loading_defaults.ini).
    if title_action == main_menu::MenuAction::New {
        let ini = fs::read_to_string(format!("{DATA_DIR}/ui/loading_defaults.ini")).unwrap_or_default();
        let chargen = ini.lines().find_map(|line| line.split_once('=').filter(|(k, _)| k.trim().eq_ignore_ascii_case("sCharGenQuest")).map(|(_, v)| v.trim().to_owned()));
        match (chargen.as_deref().and_then(|hex| u32::from_str_radix(hex, 16).ok()), quest_game.as_mut()) {
            (Some(quest), Some(state)) => {
                log_line(&format!("new game: start chargen quest {quest:08X} -> {}", state.start_quest(quest)));
                // The loading menu is up after ConfirmNewGame: quest scripts run their MenuMode
                // blocks (VCG00: "if starting at VCG00 ... setstage VCG00 0").
                state.set_menu_mode_open(true);
                // A started quest runs after its processing delay; the original's loading screen spans it.
                let delay = state.quest_script_timing(quest).map_or(0.0, |(_, delay)| delay);
                if let Err(error) = state.tick(delay) { log_line(&format!("new game: menu-mode tick failed: {error:?}")); }
                // One tick runs at most 24 scripts (frame spreading); the loading screen lasts long
                // enough in the original for every due quest to run once.
                for _ in 0..64 { let _ = state.tick(0.0); }
                for (quest, stage) in state.take_stage_changes() { log_line(&format!("quest stage {quest:08X} -> {stage}")); }
                state.set_menu_mode_open(false);
            }
            _ => log_line("QUESTS: Unable to find character generation quest"),
        }
    }
    let mut save_extra = game::save::SaveExtra {
        game_hours: 8.0,
        ..game::save::SaveExtra::default()
    };
    let mut quicksave_loaded = false;
    if title_action == main_menu::MenuAction::Continue {
        if let Some(state) = quest_game.as_mut() {
            let read_path = if quicksave_path.is_file() {
                &quicksave_path
            } else {
                &legacy_quicksave_path
            };
            match fs::read(read_path) {
                Ok(bytes) => {
                    let size = bytes.len();
                    let load_started = Instant::now();
                    match game::save::load(&bytes, state) {
                        Ok(restored_extra) => {
                            save_extra = restored_extra;
                            quicksave_loaded = true;
                            log_line("quicksave: restored GameState tables (quests, globals, script variables, reference inventories, world state)");
                            log_line(&format!(
                                "quicksave: restored save metadata for cell {} (player level {}, {} s play time)",
                                save_extra.current_cell_name,
                                save_extra.player_level,
                                save_extra.play_time_seconds,
                            ));
                            log_line(&format!(
                                "quicksave: loaded {size} bytes in {} ms",
                                load_started.elapsed().as_millis()
                            ));
                        }
                        Err(error) => log_line(&format!("quicksave: rejected {}: {error}", read_path.display())),
                    }
                }
                Err(error) => log_line(&format!("quicksave: Continue selected but read failed at {}: {error}", read_path.display())),
            }
        } else {
            log_line("quicksave: Continue unavailable because the QPK runtime is unavailable");
        }
    } else {
        log_line("main menu: New selected; keeping the baked Doc Mitchell starting state");
        // c-279: the start cell loads now, behind its loading screen.
        let start = CELL_CYCLE[cell_idx].to_owned();
        let mut screen = CellLoadingScreen::for_cell(loadscreen_runtime.as_ref(), &start, 0, &loadscreen_settings);
        let mut present_loading_screen = || {
            screen.present(loadscreen_runtime.as_ref(), &mut hud, loadscreen_texture, &mut loading_spinner);
        };
        let loaded = switch_with_loading_screen(&mut gl, cell, &start, &mut present_loading_screen)
            .map(|(loaded, timings, unload, show)| {
                log_line(&format!("load timing {start}: unload={unload:?} show={show:?} {timings:?}"));
                loaded
            });
        drop(present_loading_screen);
        let Some(loaded) = loaded else {
            log_line(&format!("FATAL: start cell {start} could not be loaded"));
            return;
        };
        cell = loaded;
        physics = match phys::load(&mut gl, DATA_DIR, &cell, &mut |m| log_line(m)) {
            Ok(scene) => scene,
            Err(error) => { log_line(&format!("physics load failed: {error}")); None }
        };
        set_clear_for(&cell.name);
        sync_stream(&mut gl, &mut stream, &cell.name);
        walk = cell.world.is_some() && cell.spawn.is_some();
        if let Some(spawn) = cell.spawn { feet = spawn; }
        if walk { cam.pos = [feet[0], feet[1], feet[2] + EYE_HEIGHT]; }
    }
    // Load the saved scene only after the QPK runtime and its authored world
    // ledger exist. A bad/missing cell pack leaves the current scene intact.
    if quicksave_loaded {
        let saved_cell = save_extra.current_cell_name.clone();
        let mut saved_cell_ready = saved_cell == cell.name;
        let mut selected_loading_screen: Option<CellLoadingScreen> = None;
        if !safe_saved_cell_name(&saved_cell) {
            log_line("quicksave: saved cell name is empty or contains path characters");
        } else if !saved_cell_ready {
            let old_name = cell.name.clone();
            if let Some(mut scene) = physics.take() {
                scene.unload(&mut gl);
                drop(scene);
            }
            log_heap("quicksave transition: physics scene dropped");
            if ext_key(&saved_cell).is_none() {
                sync_stream(&mut gl, &mut stream, &saved_cell);
                log_heap("quicksave transition: exterior streamer dropped");
            }
            selected_loading_screen = Some(CellLoadingScreen::for_cell(
                loadscreen_runtime.as_ref(),
                &saved_cell,
                save_extra.play_time_seconds,
                &loadscreen_settings,
            ));
            let mut present_loading_screen = || {
                if let Some(screen) = selected_loading_screen.as_mut() {
                    screen.present(
                        loadscreen_runtime.as_ref(),
                        &mut hud,
                        loadscreen_texture,
                        &mut loading_spinner,
                    );
                }
            };
            let loaded = switch_with_loading_screen(
                &mut gl,
                cell,
                &saved_cell,
                &mut present_loading_screen,
            )
            .map(|(loaded, timings, unload, show)| {
                log_line(&format!("load timing {saved_cell}: unload={unload:?} show={show:?} {timings:?}"));
                loaded
            })
            .or_else(|| {
                log_line(&format!("quicksave: saved cell {saved_cell} unavailable; falling back to {old_name}"));
                present_loading_screen();
                load(&mut gl, &old_name)
            });
            drop(present_loading_screen);
            let Some(loaded_cell) = loaded else {
                log_line("FATAL: quicksave cell and initial cell could not be loaded");
                return;
            };
            cell = loaded_cell;
            saved_cell_ready = cell.name == saved_cell;
            physics = match phys::load(&mut gl, DATA_DIR, &cell, &mut |message| log_line(message)) {
                Ok(scene) => scene,
                Err(error) => { log_line(&format!("physics load failed after quicksave cell switch: {error}")); None }
            };
            set_clear_for(&cell.name);
            sync_stream(&mut gl, &mut stream, &cell.name);
            if let Some(index) = CELL_CYCLE.iter().position(|name| *name == cell.name) {
                cell_idx = index;
            }
        }

        if saved_cell_ready {
            let position = save_extra.player_position;
            feet = [position.x, position.y, position.z];
            walk = cell.world.is_some();
            cam.yaw = save_extra.player_rotation.z;
            cam.pitch = save_extra.player_rotation.y.clamp(-1.48, 1.48);
            cam.pos = if walk {
                [feet[0], feet[1], feet[2] + EYE_HEIGHT]
            } else {
                feet
            };
            vz = 0.0;
            on_ground = false;
            if let Some(state) = quest_game.as_mut() {
                let cell_id = state.player_cell_id;
                state.set_player_location(cell_id, position);
            }
            if let Some(stream) = stream.as_mut() {
                if selected_loading_screen.is_none() {
                    selected_loading_screen = Some(CellLoadingScreen::for_cell(
                        loadscreen_runtime.as_ref(),
                        &saved_cell,
                        save_extra.play_time_seconds,
                        &loadscreen_settings,
                    ));
                }
                let mut present_hold_loading_screen = || {
                    selected_loading_screen.as_mut().map_or(false, |screen| {
                        screen.present(
                            loadscreen_runtime.as_ref(),
                            &mut hud,
                            loadscreen_texture,
                            &mut loading_spinner,
                        )
                    })
                };
                loading_hold(&mut gl, stream, feet, &cell.name, &mut present_hold_loading_screen);
            }
            last_frame = Instant::now();
            log_line(&format!("quicksave: restored player transform in {} at [{:.1},{:.1},{:.1}] yaw={:.3} pitch={:.3}", cell.name, feet[0], feet[1], feet[2], cam.yaw, cam.pitch));
        } else {
            log_line(&format!("quicksave: kept initial scene {}; saved cell could not be loaded", cell.name));
        }
    }

    let item_catalog_bytes = match fs::read(Path::new(DATA_DIR).join("items.it1")) {
        Ok(bytes) => bytes,
        Err(e) => { log_line(&format!("items.it1: {e}")); Vec::new() }
    };
    let item_catalog = match game::items::ItemTable::parse(&item_catalog_bytes) {
        Ok(table) => { log_line(&format!("items.it1: loaded {} base item forms", table.len())); Some(table) }
        Err(e) => { log_line(&format!("items.it1 unavailable: {e}")); None }
    };
    let mut inventory = Inventory::new();
    // c-276: actor base data for dialogue/package conditions (fnv-bake actor-base).
    let actor_bases = fs::read(Path::new(DATA_DIR).join("actor_base.abt1")).ok()
        .and_then(|bytes| game::actor_base::ActorBaseTable::parse(&bytes).ok());
    log_line(&format!("actor base: {} actors", actor_bases.as_ref().map_or(0, |b| b.actors.len())));
    let creative_mode = creative::enabled(DATA_DIR);
    if creative_mode {
        inventory.add_item(creative::CAPS_FORM_ID, creative::CREATIVE_CAPS, 0.0, 1);
    }
    // The fast-travel list is built on first use (Triangle in the Pip-Boy), not at start.
    let mut fast_travel: Option<creative::FastTravel> = None;
    // c-320: terminals.trm1 (L1/L2), read on the first terminal activation.
    let mut terminal_bytes: Option<Vec<u8>> = None;
    log_line(&format!("creative mode: {creative_mode}"));
    if let Some(state) = quest_game.as_ref() {
        if let Some(saved_inventory) = state.player_inventory() {
            copy_inventory(&mut inventory, saved_inventory);
        }
    }
    if quicksave_loaded {
        log_line(&format!("quicksave: restored player inventory: {} stacks", inventory.slot_count));
        log_line(&format!("check continue-restored cell={} items={}", cell.name, inventory.slot_count));
    }
    let mut session_picked_refs = seed_session_picked_refs(&inventory);
    // The first physics scene is loaded before the save-backed inventory is copied
    // out of GameState. Apply that picked-reference state now as well.
    if let Some(scene) = physics.as_mut() {
        let removed = scene.remove_disabled_refs(&mut gl, |form_id| {
            session_picked_refs.contains(&form_id)
        });
        if removed != 0 {
            log_line(&format!("physics: removed {removed} previously picked references"));
        }
    }
    let mut cell_items = parse_items_sidecar(&cells::cell_dir(DATA_DIR, &cell.name).join(format!("{}.items", cell.name)));
    apply_session_picked_items(&mut cell_items, &session_picked_refs);
    if let Some(state) = quest_game.as_ref() {
        for item in &mut cell_items {
            let disabled = state.world_reference(item.form_id)
                .is_some_and(|reference| reference.is_disabled());
            if disabled {
                item.picked = true;
            }
        }
    }
    if quicksave_loaded {
        let picked_rows = cell_items.iter().filter(|item| item.picked).count();
        log_line(&format!(
            "quicksave: restored taken-item ledger: {} saved refs; {} current-cell rows marked picked",
            session_picked_refs.len(),
            picked_rows,
        ));
    }
    let mut cell_containers = parse_container_sidecar(&cells::cell_dir(DATA_DIR, &cell.name).join(format!("{}.containers", cell.name)));
    cell_containers.apply_saved_rolls(&save_extra.container_rolls);
    cell_containers.apply_saved_takes(&save_extra.container_takes);
    if quicksave_loaded {
        log_line(&format!(
            "quicksave: restored container contents: {} rolled-container records; {} remaining-count records",
            save_extra.container_rolls.entries().len(),
            save_extra.container_takes.entries().len(),
        ));
    }
    if let Some(state) = quest_game.as_ref() {
        for container in &mut cell_containers.containers {
            container.disabled = state.world_reference(container.ref_form_id)
                .is_some_and(|reference| reference.is_disabled());
        }
    }
    let mut cell_npcs: Vec<NpcTarget> = Vec::new();
    // Keep PKG1's backing bytes alive: PackageTable is a validated zero-copy view.
    let packages_bytes = match fs::read(Path::new(DATA_DIR).join("packages.pk1")) {
        Ok(bytes) => bytes,
        Err(error) => { log_line(&format!("packages.pk1: {error}")); Vec::new() }
    };
    let package_table = match PackageTable::parse(&packages_bytes) {
        Ok(table) => { log_line(&format!("packages.pk1: loaded {} NPCs / {} packages", table.npc_count(), table.package_count())); Some(table) }
        Err(error) => { log_line(&format!("packages.pk1 unavailable: {error}")); None }
    };
    let mut actor_set = match npc_runtime::ActorSet::load(&mut gl, &cell, DATA_DIR) {
        Ok(actors) => actors,
        Err(error) => { log_line(&format!("actor runtime: {error}")); npc_runtime::ActorSet::empty() }
    };
    if let Some(state) = quest_game.as_mut() {
        register_loaded_npc_references(
            state, &actor_set, actor_base_table.as_ref(), actor_value_settings.as_ref(),
        );
    }
    actor_set.set_sandbox_idle_timing(
        gmst_f32("fSandboxDurationBase").unwrap_or(10.0),
        gmst_f32("fSandboxDurationMultIdleMarker").unwrap_or(1.5),
        gmst_f32("fSandboxDurationRangeMult").unwrap_or(0.25),
    );
    let mut navmesh = npc_runtime::load_navmesh(DATA_DIR, &cell.name);
    let mut dialogue_cache = DialogueCache::new();
    let mut pending_dialogue_events: [Option<game::host::MessageEvent>; MAX_PENDING_DIALOGUE_EVENTS] = [None; MAX_PENDING_DIALOGUE_EVENTS];
    let mut pending_dialogue_count = 0usize;
    let mut active_dialogue_idx: Option<usize> = None;
    let mut active_container_idx: Option<usize> = None;
    let mut active_corpse_ref: Option<u32> = None;
    let mut dialogue_speaker_ref: Option<u32> = None;
    let mut dlg_session = DialogueSession::new();
    let mut pending_info_end: Option<u32> = None;
    let mut ui_mode = UiMode::None;
    let mut menu_assets_mode = UiMode::None;
    let mut pipboy_hum_slot: Option<usize> = None;
    let mut pipboy_open_started: Option<Instant> = None;
    let mut pipboy_open_stage_us: [Option<u128>; 8] = [None; 8];
    let mut ui_texture_bytes_reported = false;
    let mut menu_cursor: usize = 0;
    let mut start_was_held_long = false;
    let mut save_notice_until: Option<Instant> = None;
    let mut save_notice_text: &'static str = "";
    let mut ui_batch = ui::UiBatch::new();
    let mut hud_menu = if hud.is_some() {
        // c-207 (60-D): the HUD meters are driven by the Player's real actor values
        // c-209: without the Player's values the HUD still loads (empty meters) instead of vanishing
        if player_actor_values.is_none() { log_line("hud menu: Player actor values unavailable; meters start empty"); }
        let values = player_actor_values.unwrap_or_else(game::actor_values::ActorValueLayers::empty);
        if true {
            match hud_menu::HudMenu::load(DATA_DIR, values) {
                Ok((menu, warnings)) => {
                    for warning in warnings { log_line(&format!("hud menu: {warning}")); }
                    log_line("hud menu: loaded with Player actor-value bases");
                    Some(menu)
                }
                Err(error) => {
                    log_line(&format!("hud menu: {error} (original HUD menu disabled)"));
                    None
                }
            }
        } else {
            log_line("hud menu: Player actor values unavailable; placeholder meters disabled");
            None
        }
    } else {
        None
    };
    let mut hud_menu_reported = false;
    // c-208 (58-A3b): the original Pip-Boy inventory menu
    // c-281: Pip-Boy pages STATS(0) ITEMS(1) DATA(2), L/R cycles; page views load on first use.
    let mut pipboy_page: usize = 1;
    let mut pipboy_pages: [Option<hud_menu::PipboyPageView>; 3] = [None, None, None];
    let wait_menus = Instant::now();
    let (worker_inventory, worker_container, worker_dialog) = match menu_worker.map(|worker| worker.join()) {
        Some(Ok(built)) => (Some(built.0), Some(built.1), Some(built.2)),
        _ => (None, None, None),
    };
    log_line(&format!("menus worker: waited {} ms", wait_menus.elapsed().as_millis()));
    let mut inventory_menu_view = match worker_inventory.unwrap_or_else(|| hud_menu::InventoryMenuView::load(DATA_DIR, hud.as_ref().map(|hud| hud as &dyn ::ui::text_layout::TextMeasure))) {
        Ok((menu, warnings)) => {
            for warning in warnings {
                log_line(&format!("inventory menu: {warning}"));
            }
            log_line("inventory menu: loaded menus/main/inventory_menu.xml and gmst.gms1");
            Some(menu)
        }
        Err(error) => {
            log_line(&format!("inventory menu: {error} (original inventory menu disabled)"));
            None
        }
    };
    let mut inventory_menu_reported = false;
    let mut pipboy_check_reported = false;
    // ContainerMenu uses its own XML and VUI1 texture bundle.
    let mut container_menu_view = if hud.is_some() {
        match worker_container.unwrap_or_else(|| hud_menu::ContainerMenuView::load(DATA_DIR)) {
            Ok((menu, warnings)) => {
                for warning in warnings { log_line(&format!("container menu: {warning}")); }
                log_line("container menu: parsed menus/container_menu.xml; VUI1 preloaded before gameplay");
                Some(menu)
            }
            Err(error) => {
                log_line(&format!("container menu: {error} (original container menu disabled)"));
                None
            }
        }
    } else {
        log_line("container menu: HUD renderer unavailable (original container menu disabled)");
        None
    };
    let mut container_menu_reported = container_menu_view.is_none();
    // Parse DialogMenu now; its VUI1 bundle is primed with the other menu assets below.
    let mut dialog_menu_view = if hud.is_some() {
        match worker_dialog.unwrap_or_else(|| hud_menu::DialogMenuView::load(DATA_DIR)) {
            Ok((menu, warnings)) => {
                log_line(&format!(
                    "dialog menu: parsed menus/dialog/dialog_menu.xml; VUI1 preloaded before gameplay ({} warnings)",
                    warnings.len(),
                ));
                Some(menu)
            }
            Err(error) => {
                log_line(&format!(
                    "dialog menu: {error} (original dialog menu disabled; using fallback)"
                ));
                None
            }
        }
    } else {
        log_line("dialog menu: HUD renderer unavailable (original dialog menu disabled; using fallback)");
        None
    };
    // Upload all retained menu bundles before the input loop. The START path
    // can then rebuild retained draw data without file I/O or texture uploads.
    if let Some(renderer) = hud.as_mut() {
        if let Some(menu) = inventory_menu_view.as_mut() {
            if let Err(error) = menu.open(renderer) {
                log_line(&format!("inventory VUI preload: {error}"));
            }
        }
        if let Some(menu) = container_menu_view.as_mut() {
            if let Err(error) = menu.open(renderer) {
                log_line(&format!("container VUI preload: {error}"));
            }
        }
        if let Some(menu) = dialog_menu_view.as_mut() {
            if let Err(error) = menu.open(renderer) {
                log_line(&format!("dialog VUI preload: {error}"));
            }
        }
    }
    let mut dialog_menu_failed_reported = dialog_menu_view.is_none();
    let mut dialog_menu_textures_reported = false;
    voice.set_listener(cam.pos, cam.yaw);
    let sfx_index_path = Path::new(DATA_DIR).join("sfx").join("index.bin");
    let mut sfx_runtime = match sfx_runtime::SfxRuntime::load(&sfx_index_path) {
        Ok(runtime) => {
            log_line(&format!("sfx: loaded SFXI v{} with {} entries", runtime.version(), runtime.entry_count()));
            runtime
        }
        Err(error) => {
            log_line(&format!("sfx: index unavailable: {error}"));
            sfx_runtime::SfxRuntime::empty()
        }
    };
    let music_dir = Path::new(DATA_DIR).join("music");
    let music_index_path = music_dir.join("index.bin");
    let mut music_runtime = match music_runtime::MusicRuntime::load(&music_index_path, &music_dir) {
        Ok(runtime) => {
            log_line("music: loaded MUS1 location marker index");
            runtime
        }
        Err(error) => {
            log_line(&format!("music: {error}; location music disabled"));
            music_runtime::MusicRuntime::empty(&music_dir)
        }
    };
    music_runtime.on_cell_changed(&voice, &cell.name);
    sfx_runtime.begin_frame(&voice);
    if let Some(started) = sfx_runtime.touch_cell(&voice, &cell.name, save_extra.game_hours) {
        log_line(&format!("sfx: {started} placed sounds started in {} (rows={} time_skip={} chance_skip={} start_fail={} {})", cell.name, sfx_runtime.last_start_diag.0, sfx_runtime.last_start_diag.1, sfx_runtime.last_start_diag.2, sfx_runtime.last_start_diag.3, sfx_runtime.last_failed_path));
    }
    if let Some(streamed) = stream.as_ref() {
        for streamed_cell in streamed.cells() {
            if let Some(started) = sfx_runtime.touch_cell(&voice, &streamed_cell.name, save_extra.game_hours) {
                log_line(&format!("sfx: {started} placed sounds started in {}", streamed_cell.name));
            }
        }
    }
    sfx_runtime.end_frame(&voice);
    let mut voice_key: (Option<usize>, usize) = (None, 0);
    let mut say_runtime = say_runtime::SayRuntime::new(dialog_speech_delay_seconds, notice_text_time_per_character);
    let mut say_subtitle = String::new();
    let mut stand_in_menu: Option<(u32, f32)> = None; // c-294 chargen menu stand-in (type, seconds left)
    let mut love_tester: Option<(::ui::love_tester_driver::LoveTester, [i32; 7])> = None; // c-300
    let mut player_name_ime: Option<ime::ImeDialog> = None; // c-354 Q5
    let mut race_menu: Option<hud_menu::RaceSexMenuView> = None; // c-355 RaceSexMenu
    let mut tag_menu: Option<hud_menu::TagSkillsMenuView> = None; // c-363 K1 CharGenMenu tag skills
    // c-359: MessageMenu for message boxes (ShowMessage of a MESG with DNAM bit 0); buttons from msgbuttons.txt (one read, lookup table).
    let mut message_box: Option<hud_menu::MessageMenuView> = None;
    // c-361: furniture holding the player (NVForever PlayerSeat approach): (furniture ref, feet to return to).
    let mut seated: Option<(u32, [f32; 3])> = None;
    let mut seated_eye = SEATED_EYE_HEIGHT;
    // c-361: each button = (its CTDA rows, label); rows that fail hide the button (BGSMessage button conditions).
    let msg_buttons: std::collections::HashMap<u32, Vec<(Vec<[u8; 28]>, String)>> = std::fs::read_to_string(format!("{DATA_DIR}/msgbuttons.txt")).unwrap_or_default()
        .lines().filter(|l| !l.starts_with('#')).filter_map(|l| { let mut f = l.split('\t'); let id = u32::from_str_radix(f.next()?, 16).ok()?; let _flags = f.next()?;
            Some((id, f.map(|b| { let (hex, label) = b.split_once(';').unwrap_or(("", b));
                let rows = hex.as_bytes().chunks(56).filter(|c| c.len() == 56).map(|c| { let mut r = [0u8; 28]; for k in 0..28 { r[k] = u8::from_str_radix(std::str::from_utf8(&c[k * 2..k * 2 + 2]).unwrap_or("00"), 16).unwrap_or(0); } r }).collect();
                (rows, label.to_owned()) }).collect())) }).collect();
    // c-361: visible message-box row → original button index (GetButtonPressed reports the original index).
    let mut message_slots: Vec<i32> = Vec::new();
    // c-296 trigger volumes (logs/bake/triggers.txt on the card) + reference scripts
    let mut triggers = game::triggers::TriggerSet::parse(&fs::read_to_string(format!("{DATA_DIR}/triggers.txt")).unwrap_or_default());
    log_line(&format!("triggers: {} volumes loaded", triggers.len()));
    let mut trigger_cells: Vec<String> = Vec::new();
    let mut trigger_actors: Vec<(u32, [f32; 3], f32)> = Vec::new();
    let mut trigger_events: Vec<game::triggers::TriggerEvent> = Vec::new();
    let mut trigger_errors: Vec<String> = Vec::new();
    let mut ref_scripts = game::object_scripts::ReferenceScripts::new();
    let mut trigger_walk: Option<[f32; 3]> = fs::read_to_string(format!("{DATA_DIR}/trigger_walk.txt")).ok().and_then(|t| { let v: Vec<f32> = t.split_whitespace().filter_map(|x| x.parse().ok()).collect(); (v.len() == 3).then(|| [v[0], v[1], v[2]]) });
    let mut line_timer = DialogueLineTimer::new(
        dialog_speech_delay_seconds, notice_text_time_per_character,
    );
    cell_npcs = load_cell_npcs(&cell.name); // c-076
    let mut npc_pick_cells: Vec<(String, usize)> = vec![(cell.name.clone(), 0)];
    actor_set.bind_talk_targets(&mut cell_npcs);
    let mut npc_key: Option<(i32, i32)> = None; // c-162
    let mut loot_offsets: Vec<(String, usize, usize)> = Vec::new(); // c-314: (cell, item offset, container offset); empty = single cell
    // v7: analog sticks report nothing until analog sampling is enabled (v1–v6 never did this)
    let rc = unsafe { sceCtrlSetSamplingMode(1 /* SCE_CTRL_MODE_ANALOG */) };
    log_line(&format!("sceCtrlSetSamplingMode(ANALOG) -> {rc}"));
    log_line("entering main loop");
    // c-063 autopilot (unattended tests): ux0:data/fnvhouse/autopilot.txt, timed from here; deleted-file = normal play
    let mut auto = load_autopilot(); // c-297: autosteps.txt, independent of the slice runner
    let auto_t0 = Instant::now();
    let mut slice = autopilot_requested.then(autopilot::Autopilot::new);
    let start = Instant::now();
    let play_time_base = save_extra.play_time_seconds;
    let mut frame: u64 = 0;
    let mut fps_frames = 0u32;
    let mut fps_timer = Instant::now();
    let mut last_fps = 0.0f32;
    let mut submit_ms_acc = 0.0f32; // v2: CPU time until vglSwapBuffers, averaged per 60 frames
    let mut skin_us_acc: u64 = 0;
    let mut nav_us_acc: u64 = 0;
    let mut package_us_acc: u64 = 0;
    let mut prof = Prof::new(); // c-216 probe: per-section frame time
    loop {
        debug_snapshot::advance_tick();
        let frame_start = Instant::now();
        reset_frame_gl_counts();
        actor_shadows::reset_frame_draws();
        prof.start();
        // input
        let mut pad = SceCtrlData {
            timeStamp: 0,
            buttons: 0,
            lx: 128,
            ly: 128,
            rx: 128,
            ry: 128,
            reserved: [0; 16],
        };
        unsafe {
            sceCtrlPeekBufferPositive(0, &mut pad, 1);
        }
        let auto_t = auto_t0.elapsed().as_secs_f32();
        let mut auto_goto: Option<(String, Option<([f32; 3], f32)>)> = None;
        let mut auto_quit = false;
        let mut auto_shot = false;
        for a in auto.iter_mut() {
            if auto_t < a.start || (a.done && a.end <= a.start) { continue; }
            match &a.act {
                AutoAct::Stick(l) if auto_t < a.end => { pad.lx = l[0]; pad.ly = l[1]; pad.rx = l[2]; pad.ry = l[3]; }
                AutoAct::Press(m) if auto_t < a.end => { pad.buttons |= *m; }
                AutoAct::Goto(c, at) if !a.done => { auto_goto = Some((c.clone(), *at)); a.done = true; }
                AutoAct::Quit if !a.done => { auto_quit = true; a.done = true; }
                AutoAct::Shot if !a.done => { auto_shot = true; a.done = true; }
                _ => {}
            }
        }
        if let Some(slice) = slice.as_mut() {
            let mut virtual_input = autopilot::VirtualInput {
                buttons: pad.buttons,
                lx: pad.lx,
                ly: pad.ly,
                rx: pad.rx,
                ry: pad.ry,
            };
            if let Some(event) = slice.tick(
                Duration::from_secs_f32(auto_t),
                &cell.name,
                cam.pos,
                cam.yaw,
                cam.pitch,
                feet,
                last_frame.elapsed().as_secs_f32().clamp(0.001, 0.05),
                &mut virtual_input,
                SCE_CTRL_LTRIGGER,
                SCE_CTRL_CROSS,
                SCE_CTRL_START,
            ) {
                let fps = if event.fps_samples > 0 {
                    format!(" fps_min={:.1} fps_avg={:.1}", event.fps_min, event.fps_avg)
                } else {
                    String::new()
                };
                log_line(&format!(
                    "slice {} {} {} ms={} metric={:.2}{}",
                    event.stage,
                    if event.passed { "PASS" } else { "FAIL" },
                    event.reason,
                    event.duration_ms,
                    event.metric,
                    fps,
                ));
            }
            pad.buttons = virtual_input.buttons;
            pad.lx = virtual_input.lx;
            pad.ly = virtual_input.ly;
            pad.rx = virtual_input.rx;
            pad.ry = virtual_input.ry;
        }
        if auto_quit {
            write_scene_snapshot(
                &cell.name, &cam, &actor_set, &voice, hud.as_ref(), if ui_mode == UiMode::None { hud_menu.as_ref() } else { None },
                start.elapsed().as_secs_f32(),
            );
            log_line("autopilot: quit");
            break;
        }
        let raw_buttons = pad.buttons;
        // c-355: RaceSexMenu pad (Up/Down choice, X next/done, O back); the game sees no buttons meanwhile.
        if let Some(view) = race_menu.as_mut() {
            let edge = |mask: u32| raw_buttons & mask != 0 && prev_buttons & mask == 0;
            if view.input(edge(SCE_CTRL_UP), edge(SCE_CTRL_DOWN), edge(SCE_CTRL_CROSS), edge(SCE_CTRL_CIRCLE)) {
                log_line(&format!("race menu: choice {:?} done={}", view.choice(), view.done));
            }
        }
        // c-363: tag-skill sheet pad (Up/Down highlight, X tag/untag, Triangle or Start = Done).
        if let Some(view) = tag_menu.as_mut() {
            let edge = |mask: u32| raw_buttons & mask != 0 && prev_buttons & mask == 0;
            let _ = view.input(edge(SCE_CTRL_UP), edge(SCE_CTRL_DOWN), edge(SCE_CTRL_CROSS), edge(SCE_CTRL_TRIANGLE) || edge(SCE_CTRL_START));
        }
        // c-300: LoveTesterMenu input (DoClick ids: RIGHT 0 next, LEFT 1 back, UP/DOWN raise/lower via
        // DoKey rules, X 4 finish); while it is open the game sees no buttons.
        if let Some((machine, special)) = love_tester.as_mut() {
            let edge = |mask: u32| raw_buttons & mask != 0 && prev_buttons & mask == 0;
            use ::ui::love_tester_driver::LoveTesterEvent;
            let event = if edge(SCE_CTRL_RIGHT) { machine.click(0, special, true) }
                else if edge(SCE_CTRL_LEFT) { machine.click(1, special, true) }
                else if edge(SCE_CTRL_UP) { machine.raise(special) }
                else if edge(SCE_CTRL_DOWN) { machine.lower(special) }
                else if edge(SCE_CTRL_CROSS) { machine.click(4, special, true) }
                else { LoveTesterEvent::Nothing };
            if event != LoveTesterEvent::Nothing {
                log_line(&format!("love-tester {event:?} state={} special={special:?} left={}", machine.state, machine.points_left(special)));
                if matches!(event, LoveTesterEvent::ValueUp | LoveTesterEvent::ValueDown) {
                    if let Some(state) = quest_game.as_mut() { state.set_player_special_base(special); }
                }
            }
        }
        // c-359: MessageMenu pad: Up/Down highlight, X = DoClick → GetButtonPressed; the game sees no buttons meanwhile.
        if let Some(view) = message_box.as_mut() {
            let edge = |mask: u32| raw_buttons & mask != 0 && prev_buttons & mask == 0;
            if let Some(slot) = view.input(edge(SCE_CTRL_UP), edge(SCE_CTRL_DOWN), edge(SCE_CTRL_CROSS)) {
                let slot = message_slots.get(slot as usize).copied().unwrap_or(slot); // c-361: visible row → original button
                log_line(&format!("message box: button {slot}"));
                view.close();
                message_box = None;
                if let Some(state) = quest_game.as_mut() { state.press_message_button(slot); state.set_menu_mode_open(false); }
            }
        }
        let buttons = if love_tester.is_some() || player_name_ime.is_some() || race_menu.is_some() || message_box.is_some() || tag_menu.is_some() { 0 } else { raw_buttons };
        let snapshot_chord = SCE_CTRL_LTRIGGER | SCE_CTRL_RTRIGGER | SCE_CTRL_SELECT;
        let snapshot_active = buttons & snapshot_chord == snapshot_chord;
        if snapshot_active
            && prev_buttons & snapshot_chord != snapshot_chord
        {
            write_scene_snapshot(
                &cell.name, &cam, &actor_set, &voice, hud.as_ref(), if ui_mode == UiMode::None { hud_menu.as_ref() } else { None },
                start.elapsed().as_secs_f32(),
            );
        }
        let pressed = |mask: u32| buttons & mask != 0 && prev_buttons & mask == 0;
        if pressed(SCE_CTRL_START)
            && ui_mode != UiMode::Inventory
            && ui_mode != UiMode::Dialogue
            && ui_mode != UiMode::Container
        {
            pipboy_open_started = Some(Instant::now());
            pipboy_open_stage_us = [None; 8];
            pipboy_open_stage_us[0] = Some(0);
        }
        if buttons & SCE_CTRL_START != 0 {
            start_held += 1;
            if start_held >= 60 { start_was_held_long = true; }
        } else if start_held > 0 {
            if !start_was_held_long && ui_mode != UiMode::Dialogue && ui_mode != UiMode::Container {
                let opening_inventory = ui_mode != UiMode::Inventory;
                ui_mode = if opening_inventory { UiMode::Inventory } else { UiMode::None };
                menu_cursor = 0;
                if opening_inventory {
                    pipboy_check_reported = false;
                    open_pipboy_audio(&voice, ui_sounds.as_ref(), &mut pipboy_hum_slot);
                    record_pipboy_stage(pipboy_open_started, &mut pipboy_open_stage_us, 1);
                    if let Some(menu) = inventory_menu_view.as_mut() {
                        menu.set_inventory(&inventory, item_catalog.as_ref());
                        record_pipboy_stage(pipboy_open_started, &mut pipboy_open_stage_us, 2);
                        let header_actor_values = quest_game
                            .as_ref()
                            .and_then(|state| state.reference(state.player_reference_id))
                            .map(|player| &player.actor_value_layers)
                            .or(player_actor_values.as_ref());
                        menu.set_player_header(&inventory, header_actor_values);
                        record_pipboy_stage(pipboy_open_started, &mut pipboy_open_stage_us, 3);
                    }
                } else {
                    close_pipboy_audio(&voice, ui_sounds.as_ref(), &mut pipboy_hum_slot);
                }
            }
            if ui_mode != UiMode::Inventory {
                pipboy_open_started = None;
                pipboy_open_stage_us = [None; 8];
            }
            start_held = 0;
            start_was_held_long = false;
        }
        if start_held >= 60 {
            log_line("START held 1 s — clean exit");
            break;
        }
        // v16: R (walk mode) = screenshot to ux0:data/fnvhouse/shots/ + camera line in the log (PC can re-render the view)
        let shot_req = auto_shot || (walk && !snapshot_active && pressed(SCE_CTRL_RTRIGGER));
        if pressed(SCE_CTRL_TRIANGLE) && ui_mode == UiMode::Inventory && creative_mode {
            if fast_travel.is_none() {
                let started = Instant::now();
                let list = creative::FastTravel::load(DATA_DIR);
                log_line(&format!("fast travel: {} markers with baked cells ({} ms)", list.markers.len(), started.elapsed().as_millis()));
                fast_travel = Some(list);
            }
            ui_mode = UiMode::FastTravel;
        } else if ui_mode == UiMode::FastTravel {
            if let Some(ft) = fast_travel.as_mut() {
                if pressed(SCE_CTRL_UP) { ft.step(-1); }
                if pressed(SCE_CTRL_DOWN) { ft.step(1); }
                if pressed(SCE_CTRL_LEFT) { ft.step(-10); }
                if pressed(SCE_CTRL_RIGHT) { ft.step(10); }
                if pressed(SCE_CTRL_CIRCLE) || pressed(SCE_CTRL_TRIANGLE) { ui_mode = UiMode::Inventory; }
                if pressed(SCE_CTRL_CROSS) {
                    if let Some(marker) = ft.current() {
                        // c-322 (N4): land on the marker's linked ref (XLKR, TESObjectREFR::GetLinkedRef 0x00569b80), else the marker.
                        let (position, yaw) = creative::fast_travel_destination(&marker.reference);
                        log_line(&format!("fast travel: {} -> {} {:?}", marker.name, marker.travel_cell(), position));
                        pending_door_travel = Some((marker.travel_cell().to_owned(), Some((position, yaw))));
                        close_pipboy_audio(&voice, ui_sounds.as_ref(), &mut pipboy_hum_slot);
                        ui_mode = UiMode::None;
                    }
                }
            }
        } else if pressed(SCE_CTRL_TRIANGLE) && ui_mode == UiMode::None {
            cull_mode = (cull_mode + 1) % 3;
            log_line(&format!("cull_mode={cull_mode} (0 off, 1 front=CW, 2 front=CCW)"));
        }
        if snapshot_active {
            select_held_frames = 0;
        } else if buttons & SCE_CTRL_SELECT != 0 {
            select_held_frames = select_held_frames.saturating_add(1);
        } else if select_held_frames != 0 {
            if select_held_frames < 18 {
                let save_started = Instant::now();
                let position = if walk {
                    game::host::Vec3::new(feet[0], feet[1], feet[2])
                } else {
                    game::host::Vec3::new(cam.pos[0], cam.pos[1], cam.pos[2])
                };
                // Camera stores yaw/pitch; SaveExtra stores the corresponding Z/Y angles.
                let rotation = game::host::Vec3::new(0.0, cam.pitch, cam.yaw);
                // c-313: outdoors save the grid cell under the feet (was: the door-entry cell, so Continue
                // after walking to the next cells loaded the wrong cell = owner's "save didn't work").
                let save_cell_name = match ext_world(&cell.name) {
                    Some((world, _, _)) => format!("{world}_{}_{}", (position.x / 4096.0).floor() as i32, (position.y / 4096.0).floor() as i32),
                    None => cell.name.clone(),
                };
                let result = match quest_game.as_mut() {
                    Some(state) => write_quick_save(
                        state,
                        &inventory,
                        &mut save_extra,
                        &save_cell_name,
                        position,
                        rotation,
                        play_time_base.saturating_add(start.elapsed().as_secs()),
                        &quicksave_path,
                    ),
                    None => Err("quest runtime unavailable".to_owned()),
                };
                match result {
                    Ok(size) => {
                        log_line(&format!("quicksave: wrote {size} bytes in {} ms to {}", save_started.elapsed().as_millis(), quicksave_path.display()));
                        log_line(&format!("check quicksave-written bytes={size}"));
                        save_notice_text = "Saved";
                    }
                    Err(error) => {
                        log_line(&format!("quicksave: failed: {error}"));
                        save_notice_text = "Save failed";
                    }
                }
                save_notice_until = Some(Instant::now() + Duration::from_secs(2));
            } else {
                frustum_cull = !frustum_cull;
                log_line(&format!("frustum_cull={frustum_cull}"));
            }
            select_held_frames = 0;
        }
        // v23 fog tuning: D-pad DOWN on/off, LEFT/RIGHT far −/+ 500 (near = 35 % of far), UP = log the current values
        if pressed(SCE_CTRL_DOWN) { fog.enabled = !fog.enabled; log_line(&format!("fog enabled={}", fog.enabled)); }
        if pressed(SCE_CTRL_LEFT) || pressed(SCE_CTRL_RIGHT) {
            fog.far = (fog.far + if pressed(SCE_CTRL_RIGHT) { 500.0 } else { -500.0 }).clamp(4000.0, 20000.0); // owner: < 4000 unusable
            fog.near = fog.far * 0.35;
            log_line(&format!("fog far={} near={}", fog.far, fog.near));
        }
        if false { log_line(&format!("fog values: near {} far {} enabled {}", fog.near, fog.far, fog.enabled)); }
        // SQUARE remains the cell-cycle stress test. Doors travel only after X activation.
        let mut travel: Option<(String, Option<([f32; 3], f32)>)> = None;
        if let Some((c, at)) = auto_goto.take() { log_line(&format!("autopilot: goto {c} {at:?}")); travel = Some((c, at)); }
        if pressed(SCE_CTRL_SQUARE) {
            // c-313: Goodsprings test cells, then the first marker of each other worldspace (Freeside …)
            let extra = square_extra.get_or_insert_with(|| creative::other_world_entries(DATA_DIR));
            cell_idx = (cell_idx + 1) % (CELL_CYCLE.len() + extra.len());
            travel = Some(match cell_idx.checked_sub(CELL_CYCLE.len()).and_then(|i| extra.get(i)) {
                Some((name, pos, yaw)) => (name.clone(), Some((*pos, *yaw))),
                None => (CELL_CYCLE[cell_idx].to_string(), None),
            });
        }
        if let Some(request) = pending_door_travel.take() {
            travel = Some(request);
        }
        if let Some((dest, place)) = travel {
            let old_name = cell.name.clone();
            debug_snapshot::record(
                debug_snapshot::Category::Load,
                debug_snapshot::Code::CellLoadStart,
                debug_snapshot::hash32(&dest),
                debug_snapshot::hash32(&old_name),
            );
            log_heap("cell transition: before release");
            if let Some(mut scene) = physics.take() {
                scene.unload(&mut gl);
                drop(scene);
            }
            log_heap("cell transition: physics scene dropped");
            actor_set.unload(&mut gl);
            log_heap("cell transition: actor meshes and CPU buffers dropped");
            navmesh = None;
            log_heap("cell transition: active navmesh dropped");
            cell_items = Vec::new();
            cell_containers = game::containers::ContainerTable::default();
            cell_npcs = Vec::new();
            log_heap("cell transition: item and NPC sidecars dropped");
            dialogue_cache.clear();
            active_dialogue_idx = None;
            active_container_idx = None;
            dialogue_speaker_ref = None;
            pending_info_end = None;
            { let old = std::mem::replace(&mut dlg_session, DialogueSession::new()); dlg_session.carry_said_from(&old); } // c-359: say-once persists
            for event in &mut pending_dialogue_events { *event = None; }
            pending_dialogue_count = 0;
            voice_key = (None, 0);
            line_timer.cancel();
            ui_mode = UiMode::None;
            menu_cursor = 0;
            log_heap("cell transition: dialogue cache and pending conversation state dropped");
            if ext_key(&dest).is_none() {
                sfx_runtime.unload_all_cells(&voice);
                log_heap("cell transition: cell SFX loops stopped");
                sync_stream(&mut gl, &mut stream, &dest);
                log_heap("cell transition: streamed cells and worker dropped");
            }
            let mut selected_loading_screen = CellLoadingScreen::for_cell(
                loadscreen_runtime.as_ref(),
                &dest,
                pad.timeStamp,
                &loadscreen_settings,
            );
            let mut present_loading_screen = || {
                selected_loading_screen.present(
                    loadscreen_runtime.as_ref(),
                    &mut hud,
                    loadscreen_texture,
                    &mut loading_spinner,
                );
            };
            let loaded = switch_with_loading_screen(&mut gl, cell, &dest, &mut present_loading_screen)
                .map(|(c, timings, unload, show)| { // c-245: T4 timings logged at the caller
                    log_line(&format!("load timing {dest}: unload={unload:?} show={show:?} {timings:?}"));
                    c
                })
                .or_else(|| {
                log_line(&format!("falling back to {old_name}"));
                // A failed destination load can itself have presented blank GC frames.
                present_loading_screen();
                load(&mut gl, &old_name)
            });
            drop(present_loading_screen);
            let Some(c) = loaded else { log_line("FATAL: cannot reload any cell"); break };
            cell = c;
            debug_snapshot::record(
                debug_snapshot::Category::Load,
                debug_snapshot::Code::CellLoadEnd,
                debug_snapshot::hash32(&cell.name),
                0,
            );
            music_runtime.on_cell_changed(&voice, &cell.name);
            physics = match phys::load(&mut gl, DATA_DIR, &cell, &mut |m| log_line(m)) {
                Ok(scene) => scene,
                Err(error) => { log_line(&format!("physics load failed: {error}")); None }
            };
            if let Some(scene) = physics.as_mut() {
                let removed = scene.remove_disabled_refs(&mut gl, |form_id| {
                    let world_disabled = quest_game.as_ref()
                        .is_some_and(|state| state.world.refs.is_disabled(form_id) == Some(true));
                    should_remove_picked_reference(form_id, world_disabled, &session_picked_refs)
                });
                if removed != 0 {
                    log_line(&format!("physics: removed {removed} disabled/picked references"));
                }
            }
            actor_set = match npc_runtime::ActorSet::load(&mut gl, &cell, DATA_DIR) {
                Ok(actors) => actors,
                Err(error) => { log_line(&format!("actor runtime: {error}")); npc_runtime::ActorSet::empty() }
            };
            if let Some(state) = quest_game.as_mut() {
                register_loaded_npc_references(
                    state, &actor_set, actor_base_table.as_ref(), actor_value_settings.as_ref(),
                );
            }
            actor_set.set_sandbox_idle_timing(
                gmst_f32("fSandboxDurationBase").unwrap_or(10.0),
                gmst_f32("fSandboxDurationMultIdleMarker").unwrap_or(1.5),
                gmst_f32("fSandboxDurationRangeMult").unwrap_or(0.25),
            );
            navmesh = npc_runtime::load_navmesh(DATA_DIR, &cell.name);
            set_clear_for(&cell.name);
            sync_stream(&mut gl, &mut stream, &cell.name);
            cell_items = parse_items_sidecar(&cells::cell_dir(DATA_DIR, &cell.name).join(format!("{}.items", cell.name)));
            apply_session_picked_items(&mut cell_items, &session_picked_refs);
            cell_containers = parse_container_sidecar(&cells::cell_dir(DATA_DIR, &cell.name).join(format!("{}.containers", cell.name)));
            cell_containers.apply_saved_rolls(&save_extra.container_rolls);
            cell_containers.apply_saved_takes(&save_extra.container_takes);
            if let Some(state) = quest_game.as_ref() {
                for container in &mut cell_containers.containers {
                    container.disabled = state.world_reference(container.ref_form_id)
                        .is_some_and(|reference| reference.is_disabled());
                }
            }
            if let Some(state) = quest_game.as_ref() {
                for item in &mut cell_items {
                    let disabled = state.world_reference(item.form_id)
                        .is_some_and(|reference| reference.is_disabled());
                    if disabled {
                        item.picked = true;
                    }
                }
            }
            cell_npcs.clear();
            active_dialogue_idx = None;
            active_container_idx = None;
            ui_mode = UiMode::None;
            cell_npcs = load_cell_npcs(&cell.name); // c-076
            npc_pick_cells.clear();
            npc_pick_cells.push((cell.name.clone(), 0));
            actor_set.bind_talk_targets(&mut cell_npcs);
            npc_key = None; loot_offsets.clear(); // c-162: re-evaluate the outdoor ring after a door (c-314: loot too)
            if let Some(i) = CELL_CYCLE.iter().position(|n| *n == cell.name) { cell_idx = i; }
            feet = match place {
                Some((p, yaw)) => { cam.yaw = yaw; p }
                None => cell.spawn.unwrap_or(feet),
            };
            vz = 0.0;
            on_ground = false;
            walk = cell.world.is_some();
            // v21 (owner): hold a loading screen until the streamed neighbours are on the GPU, then hand control back
            if let Some(s) = stream.as_mut() {
                let mut present_hold_loading_screen = || {
                    selected_loading_screen.present(
                        loadscreen_runtime.as_ref(),
                        &mut hud,
                        loadscreen_texture,
                        &mut loading_spinner,
                    )
                };
                loading_hold(&mut gl, s, feet, &cell.name, &mut present_hold_loading_screen);
            }
            cam.pos = [feet[0], feet[1], feet[2] + EYE_HEIGHT];
            last_frame = Instant::now(); // the load hitch must not become one giant dt step
        }

        // sticks
        let dead = 20i16;
        let lx = pad.lx as i16 - 128;
        let ly = pad.ly as i16 - 128;
        let rx = pad.rx as i16 - 128;
        let ry = pad.ry as i16 - 128;
        // v6: real frame time (v1–v5 used a fixed 1/30 s at 60 fps = double speed), clamped for hitches
        let dt = last_frame.elapsed().as_secs_f32().clamp(0.001, 0.05);
        last_frame = Instant::now();
        prof.mark(0);
        if let Some(scene) = physics.as_mut() {
            let static_collider = cell.world.as_ref().map(|world| world as &dyn physics::StaticCollider);
            let phys_t0 = Instant::now();
            scene.step(dt, static_collider, &mut |m: &str| log_line(m));
            let phys_t1 = Instant::now();
            // c-298: sleeping clutter drawn as per-material batches (opaque, non-blended materials only).
            if use_batches { scene.update_batches(&mut gl, |material| cell.materials.get(material as usize).map_or(false, |mat| mat.flags & (2 | 32) == 0)); }
            // c-339: freeze hunt — say which half of the physics phase stalled
            let (step_ms, batch_ms) = ((phys_t1 - phys_t0).as_secs_f32() * 1000.0, phys_t1.elapsed().as_secs_f32() * 1000.0);
            if step_ms + batch_ms > 100.0 { log_line(&format!("SLOW PHYSICS step={step_ms:.0} ms batches={batch_ms:.0} ms static_world={}", static_collider.is_some())); }
        }
        prof.mark(1);
        if let Some(state) = quest_game.as_mut() {
            if let Some(player_inventory) = state.player_inventory_mut() {
                copy_inventory(player_inventory, &inventory);
            }
            let tick_started = Instant::now();
            if let Err(error) = state.tick(f64::from(dt)) {
                log_line(&format!("quest-runtime: tick failed: {error:?}"));
            }
            for (quest, stage) in state.take_stage_changes() {
                log_line(&format!("quest stage {quest:08X} -> {stage}"));
            }
            // c-294 CHOICE (until the chargen menus K1–K4 are in): a script menu request opens
            // its menu for one MenuMode tick and closes it with the defaults, so `Begin MenuMode
            // <type>` blocks fire as in the original (VCG01 stage 36 ShowRaceMenu → MenuMode 1036 → 40).
            if let Some((menu_type, seconds)) = stand_in_menu.as_mut() {
                *seconds -= dt;
                if *seconds <= 0.0 {
                    log_line(&format!("stand-in menu {menu_type} closed (VCG01 stage {:?})", state.quest(0x0010_4C1C).map(|q| q.current_stage)));
                    stand_in_menu = None;
                    state.set_open_menu_type(0);
                    state.set_menu_mode_open(false);
                }
            }
            // c-355: RaceSexMenu Done → player race/sex (dialogue conditions GetIsRace/GetIsSex), MenuMode 1036 ends.
            if race_menu.as_ref().is_some_and(|view| view.done) {
                if let Some(view) = race_menu.take() {
                    let (race, female, preset) = view.choice();
                    world_targets::PLAYER_RACE.store(race, std::sync::atomic::Ordering::Relaxed);
                    world_targets::PLAYER_FEMALE.store(female, std::sync::atomic::Ordering::Relaxed);
                    log_line(&format!("race menu closed: race {race:08X} female={female} preset={}", preset + 1));
                }
                state.set_open_menu_type(0);
                state.set_menu_mode_open(false);
            }
            // c-363: Done → the player class tag slots (CharGenMenu close: tagged AVs in list order; IsPlayerTagSkill reads them).
            if tag_menu.as_ref().is_some_and(|view| view.commit.is_some()) {
                if let Some(commit) = tag_menu.take().and_then(|view| view.commit) {
                    for slot in 0..4 { state.player_tag_skills[slot] = commit.tagged_at(slot).map_or(-1, i32::from); }
                    log_line(&format!("tag skills closed: {:?}", state.player_tag_skills));
                }
                state.set_open_menu_type(0);
                state.set_menu_mode_open(false);
            }
            // c-300: the machine closed with all points spent → SetActorBaseValue, MenuMode 0x432 ends.
            if love_tester.as_ref().is_some_and(|(machine, _)| machine.closed) {
                if let Some((_, special)) = love_tester.take() {
                    state.set_player_special_base(&special);
                    log_line(&format!("love-tester closed: SPECIAL {special:?}"));
                }
                state.set_open_menu_type(0);
                state.set_menu_mode_open(false);
            }
            if stand_in_menu.is_none() && love_tester.is_none() && player_name_ime.is_none() && race_menu.is_none() && tag_menu.is_none() {
                if let Some(request) = state.pop_menu_request() {
                    let tag_request = match request { game::host::MenuRequest::TagSkills { total, show_initial } if hud.is_some() && auto.is_empty() => Some((total, show_initial)), _ => None };
                    if let Some((total, show_initial)) = tag_request {
                        let initial: Vec<u16> = state.player_tag_skills.iter().filter(|s| **s >= 32).map(|s| *s as u16).collect();
                        match hud_menu::TagSkillsMenuView::load(DATA_DIR, state.player_special_base(), total, &initial, show_initial) {
                            Ok((mut view, warnings)) => {
                                for warning in warnings.iter().take(8) { log_line(&format!("tag menu: {warning}")); }
                                if let Some(renderer) = hud.as_mut() { if let Err(error) = view.open(renderer) { log_line(&format!("tag menu: textures: {error}")); } }
                                log_line(&format!("menu request {request:?}: CharGenMenu tag skills open"));
                                tag_menu = Some(view);
                            }
                            Err(error) => { log_line(&format!("tag menu: {error}; using 1 s stand-in")); stand_in_menu = Some((0, 1.0)); }
                        }
                        state.set_menu_mode_open(true);
                        state.set_open_menu_type(0);
                    } else
                    if request == game::host::MenuRequest::Race && hud.is_some() {
                        let female = world_targets::PLAYER_FEMALE.load(std::sync::atomic::Ordering::Relaxed);
                        let current = match world_targets::PLAYER_RACE.load(std::sync::atomic::Ordering::Relaxed) { 0 => player_name.race, r => r };
                        match hud_menu::RaceSexMenuView::load(DATA_DIR, &player_name.races, current, female) {
                            Ok((mut view, warnings)) => {
                                for warning in warnings { log_line(&format!("race menu: {warning}")); }
                                if let Some(renderer) = hud.as_mut() { if let Err(error) = view.open(renderer) { log_line(&format!("race menu: textures: {error}")); } }
                                log_line(&format!("menu request {request:?}: RaceSexMenu open ({} races)", player_name.races.len()));
                                race_menu = Some(view);
                            }
                            Err(error) => { log_line(&format!("race menu: {error}; using 1 s stand-in")); stand_in_menu = Some((1036, 1.0)); }
                        }
                        state.set_menu_mode_open(true);
                        state.set_open_menu_type(1036);
                    } else if request == game::host::MenuRequest::PlayerName && !auto.is_empty() {
                        // c-355: unattended runs (autosteps.txt) cannot press the system keyboard's Done → keep the 1 s stand-in.
                        log_line("menu request PlayerName: autosteps active, stand-in instead of the IME");
                        state.set_menu_mode_open(true);
                        state.set_open_menu_type(0);
                        stand_in_menu = Some((0, 1.0));
                    } else if request == game::host::MenuRequest::PlayerName {
                        log_line(&format!("menu request {request:?}: PlayerName IME open"));
                        state.set_menu_mode_open(true);
                        state.set_open_menu_type(0);
                        match open_player_name_ime(gmst_view.as_ref(), &player_name) {
                            Ok(dialog) => player_name_ime = Some(dialog),
                            Err(error) => {
                                log_line(&format!("PlayerName IME open failed ({error:#010x}); using 1 s stand-in"));
                                stand_in_menu = Some((0, 1.0));
                            }
                        }
                    } else if let game::host::MenuRequest::LoveTester { points } = request {
                        let special = state.player_special_base();
                        log_line(&format!("menu request {request:?}: LoveTesterMenu open, SPECIAL {special:?}"));
                        love_tester = Some((::ui::love_tester_driver::LoveTester::new(points), special));
                        state.set_menu_mode_open(true);
                        state.set_open_menu_type(game::host::MENU_CLASS_LOVE_TESTER);
                    } else {
                    let menu_type = match request { game::host::MenuRequest::Race => 1036, game::host::MenuRequest::LoveTester { .. } => game::host::MENU_CLASS_LOVE_TESTER, _ => 0 };
                    log_line(&format!("menu request {request:?}: stand-in open 1 s (menu type {menu_type})"));
                    stand_in_menu = Some((menu_type, 1.0));
                    state.set_menu_mode_open(true);
                    state.set_open_menu_type(menu_type);
                    }
                }
            }
            let elapsed = tick_started.elapsed();
            if !quest_first_tick_logged {
                let loaded = quest_pack.as_ref().map_or(0, |pack| pack.quest_count());
                let running = state.quests.quests[..state.quests.count]
                    .iter().filter(|quest| quest.active).count();
                log_line(&format!(
                    "quest-runtime: loaded={} running={} first_tick={}us",
                    loaded, running, elapsed.as_micros()
                ));
                quest_first_tick_logged = true;
            }
            if elapsed > Duration::from_millis(2)
                && quest_tick_slow_log.elapsed() >= Duration::from_secs(1)
            {
                // c-285: with ux0:data/fnvhouse/questprof, name the costliest quest scripts of the last second.
                let top = state.quest_script_profile.as_mut().map(|profile| {
                    profile.sort_by_key(|entry| std::cmp::Reverse(entry.1));
                    let text: Vec<String> = profile.iter().take(3).map(|(id, us, runs)| format!("{id:08X}={us}us/{runs}")).collect();
                    let total: u64 = profile.iter().map(|entry| entry.1).sum();
                    profile.clear();
                    format!(" scripts_1s={total}us top=[{}]", text.join(" "))
                }).unwrap_or_default();
                log_line(&format!("quest-runtime: slow tick {}us{top}", elapsed.as_micros()));
                quest_tick_slow_log = Instant::now();
            }
            if let Some(player_inventory) = state.player_inventory() {
                copy_inventory(&mut inventory, player_inventory);
            }
        }
        prof.mark(2);
        // Script StartConversation requests are retained until their speaker
        // exists in the loaded ACT1 set. Only one is handed to an actor per
        // frame so two requests cannot overwrite the same actor's path/topic.
        if ui_mode == UiMode::None {
            if let Some(state) = quest_game.as_mut() {
                while pending_dialogue_count < pending_dialogue_events.len() {
                    let Some(event) = state.pop_conversation_message() else { break; };
                    pending_dialogue_events[pending_dialogue_count] = Some(event);
                    pending_dialogue_count += 1;
                }
            }
            let mut pending_index = 0usize;
            while pending_index < pending_dialogue_count {
                if let Some(event) = pending_dialogue_events[pending_index] {
                    if actor_set.request_conversation(event.source_ref, event.target_ref, event.form_id) {
                        log_line(&format!(
                            "dialogue request: script speaker={:08X} topic={:08X}",
                            event.source_ref, event.form_id
                        ));
                        pending_dialogue_events.copy_within(
                            pending_index + 1..pending_dialogue_count,
                            pending_index,
                        );
                        pending_dialogue_count -= 1;
                        pending_dialogue_events[pending_dialogue_count] = None;
                        break;
                    }
                }
                pending_index += 1;
            }
        }
        {
            if let Some(state) = quest_game.as_mut() {
                for actor_index in 0..actor_set.actors.len() {
                    let reference_id = actor_set.actors[actor_index].reference_form_id;
                    if reference_id == 0 {
                        continue;
                    }
                    let health_depleted = state.reference(reference_id).is_some_and(|reference| {
                        !reference.dead && combat::health_is_depleted(&reference.actor_value_layers)
                    });
                    if health_depleted {
                        if let Err(error) = state.mark_reference_dead_if_health_depleted(reference_id) {
                            log_line(&format!(
                                "npc-death: {} ({reference_id:08X}) host transition failed: {error:?}",
                                actor_set.actors[actor_index].base_edid,
                            ));
                        }
                    }
                    if state.dead_reference(reference_id).is_some()
                        && actor_set.mark_dead(reference_id)
                    {
                        log_line(&format!(
                            "check npc-death {}",
                            actor_set.actors[actor_index].base_edid,
                        ));
                    }
                }
            }
            let quest_log = quest_game.as_ref().map(|state| &state.quests).unwrap_or(&quests);
            let world = VitaGameWorld { quests: quest_log, inv: &inventory, cell_id: 0, bases: actor_bases.as_ref() };
            actor_set.sync_combat_state(quest_game.as_ref().map(|state| &state.world.effects));
            // SpeedMult is AV code 21. Empty host references have no installed
            // base AVs yet, so zero means "use the documented 100% default".
            let mut speed_mult_for = |reference_id: u32| {
                quest_game.as_ref()
                    .and_then(|state| state.reference(reference_id))
                    .and_then(|reference| {
                        reference.actor_values.get(21).copied()
                            .filter(|value| value.is_finite() && *value > 0.0)
                            .or_else(|| reference.actor_value_layers.current_value(21)
                                .filter(|value| value.is_finite() && *value > 0.0))
                    })
                    .unwrap_or(100.0)
            };
            actor_set.set_walking_tuning(
                npc_walk_base_speed, npc_turn_rate_degrees, &mut speed_mult_for,
            );
            // Month/day are not exposed by this save-state path yet. A PACK with
            // a calendar filter therefore remains ineligible rather than being guessed.
            actor_set.update(
                navmesh.as_ref(), package_table.as_ref(), &world, &cell_items, feet, dt,
                GameTime {
                    month: None,
                    day_of_month: None,
                    day_of_week: (save_extra.game_days % 7) as u8,
                    hour: save_extra.game_hours,
                },
                &mut |_ref_id, edid, selected| match selected {
                    Some(package) => log_line(&format!(
                        "npc {edid}: package {} {:08X}",
                        game::packages::package_type_name(package.package_type),
                        package.form_id,
                    )),
                    None => log_line(&format!(
                        "npc {edid}: package default 00000000"
                    )),
                },
            );
            // c-361: NPC furniture changes → scripts (GetSitting, IsCurrentFurnitureRef).
            for (actor, furniture) in actor_set.furniture_events.drain(..) {
                if let Some(state) = quest_game.as_mut() { state.set_furniture_state(actor, furniture); }
            }
            let (nav_us, package_us) = actor_set.update_times_us();
            nav_us_acc += nav_us;
            package_us_acc += package_us;
        }
        prof.mark(3);
        // A Dialogue package or a queued StartConversation request becomes a
        // UI conversation only after ActorSet has walked the speaker into range.
        if ui_mode == UiMode::None {
            if let Some(request) = actor_set.pop_dialogue_request() {
                if let Some(edid) = actor_set.dialogue_actor_edid(request.speaker_ref) {
                    let started = {
                        let quest_log = quest_game.as_ref().map(|state| &state.quests).unwrap_or(&quests);
                        start_topic_dialogue(
                            &mut dialogue_cache,
                            &mut dlg_session,
                            edid,
                            request.topic_form_id,
                            quest_log,
                            &inventory,
                            actor_bases.as_ref(),
                        )
                    };
                    if let Some((dialogue_index, info_said)) = started {
                        log_line(&format!(
                            "dialogue open: npc={} ref={:08X} package={:08X} topic={:08X}",
                            edid, request.speaker_ref, request.package_form_id, request.topic_form_id
                        ));
                        if let Some(info_id) = info_said {
                            pending_info_end = Some(info_id);
                            if let (Some(pack), Some(state)) = (quest_pack.as_ref(), quest_game.as_mut()) {
                                if let Err(error) = run_qpack_info_result_script(state, pack, info_id, true, Some(request.speaker_ref)) {
                                    log_line(&format!("quest-runtime: INFO Begin failed: {error}"));
                                }
                                if dlg_session.ended || !dlg_session.active {
                                    pending_info_end = None;
                                    if let Err(error) = run_qpack_info_result_script(state, pack, info_id, false, Some(request.speaker_ref)) {
                                        log_line(&format!("quest-runtime: INFO End failed: {error}"));
                                    }
                                }
                            }
                        }
                        active_dialogue_idx = Some(dialogue_index);
                        menu_cursor = 0;
                        voice_key = (None, 0);
                        line_timer.cancel();
                        dialogue_speaker_ref = Some(request.speaker_ref);
                        ui_mode = UiMode::Dialogue;
                    } else {
                        log_line(&format!(
                            "dialogue request: no eligible topic for npc={} ref={:08X} topic={:08X}",
                            edid, request.speaker_ref, request.topic_form_id
                        ));
                    }
                } else {
                    log_line(&format!(
                        "dialogue request: speaker {:08X} is not in the loaded ACT1 set",
                        request.speaker_ref
                    ));
                }
            }
        }
        // c-294: SayTo / Say lines from scripts: no dialogue menu, the game stays in GameMode.
        if !say_runtime.busy() {
            if let Some(request) = quest_game.as_mut().and_then(|state| state.pop_say_request()) {
                let mut started: Option<(usize, usize, u32)> = None;
                if let Some(edid) = actor_set.dialogue_actor_edid(request.speaker_id).map(str::to_owned) {
                    if let Some(dlg_idx) = dialogue_cache.load(&edid) {
                        if let Some(table) = dialogue_cache.entries.get(dlg_idx).map(|e| &e.table) {
                            let quest_log = quest_game.as_ref().map(|state| &state.quests).unwrap_or(&quests);
                            let gw = VitaGameWorld { quests: quest_log, inv: &inventory, cell_id: 0, bases: actor_bases.as_ref() };
                            if let Some(info_idx) = say_runtime.session.pick_say_info(table, &gw, 0x14, table.npc_form_id, request.topic_id) {
                                started = Some((dlg_idx, info_idx, table.infos[info_idx].form_id));
                            }
                        }
                    }
                }
                match started {
                    Some((dlg_idx, info_idx, info_id)) => {
                        log_line(&format!("say: {:08X} topic {:08X} info {info_id:08X}", request.speaker_id, request.topic_id));
                        say_runtime.begin(dlg_idx, info_idx, info_id, request.speaker_id);
                        if let (Some(pack), Some(state)) = (quest_pack.as_ref(), quest_game.as_mut()) {
                            if let Err(error) = run_qpack_info_result_script(state, pack, info_id, true, Some(request.speaker_id)) {
                                log_line(&format!("quest-runtime: SayTo INFO Begin failed: {error}"));
                            }
                        }
                    }
                    None => log_line(&format!("say: no eligible line: speaker {:08X} topic {:08X}", request.speaker_id, request.topic_id)),
                }
            }
        }
        say_subtitle.clear();
        match say_runtime.step(&dialogue_cache, dt, |path| voice.play_voice(path)) {
            say_runtime::SayStep::Idle => {}
            say_runtime::SayStep::Show { voice_path, text } => {
                if let Some(path) = voice_path { log_line(&format!("say voice {path}")); }
                say_subtitle.push_str(text);
            }
            say_runtime::SayStep::Finished { info_id, speaker_ref } => {
                if let (Some(pack), Some(state)) = (quest_pack.as_ref(), quest_game.as_mut()) {
                    if let Err(error) = run_qpack_info_result_script(state, pack, info_id, false, Some(speaker_ref)) {
                        log_line(&format!("quest-runtime: SayTo INFO End failed: {error}"));
                    }
                }
            }
        }
        // c-296: trigger volumes of the loaded cells + their reference scripts (GameMode each frame,
        // OnTriggerEnter / OnTrigger / OnTriggerLeave for the player and the loaded actors).
        let trigger_cells_now: Vec<String> = npc_pick_cells.iter().map(|(name, _)| name.clone()).collect();
        if trigger_cells_now != trigger_cells {
            let names: Vec<&str> = trigger_cells_now.iter().map(String::as_str).collect();
            triggers.set_cell_names(&names);
            log_line(&format!("triggers: {} volumes in {:?}", triggers.active().count(), names));
            trigger_cells = trigger_cells_now;
        }
        if let (Some(pack), Some(state)) = (quest_pack.as_ref(), quest_game.as_mut()) {
            if ui_mode == UiMode::None && stand_in_menu.is_none() && love_tester.is_none() && player_name_ime.is_none() && race_menu.is_none() && message_box.is_none() && tag_menu.is_none() {
                // Test hook (file only on test setups): place the player once at "x y z" when VCG01 reaches 55.
                if let Some(point) = trigger_walk.filter(|_| state.quest(0x0010_4C1C).map_or(false, |q| q.current_stage >= 55)) {
                    trigger_walk = None;
                    log_line(&format!("trigger_walk: player at {point:?}"));
                    feet = point;
                }
                trigger_actors.clear();
                trigger_actors.push((0x14, feet, 128.0));
                actor_set.trigger_actors(&mut trigger_actors);
                trigger_events.clear();
                triggers.update(&trigger_actors, &mut trigger_events);
                for (reference, script_id) in triggers.active().map(|v| (v.reference, v.script_id)).collect::<Vec<_>>() {
                    if let Err(error) = ref_scripts.run_event(state, pack, reference, script_id, game::object_scripts::EVENT_GAME_MODE, None) {
                        log_once_line(&mut trigger_errors, error);
                    }
                }
                // c-359: script `Activate` requests → OnActivate of the reference's script; scripted activators of the
                // cell get their GameMode block each frame like every scripted reference in a loaded cell.
                for (reference, action, _) in std::mem::take(&mut state.activation_requests) {
                    match pick_cache.activators().iter().find(|a| a.reference == reference && a.script_id != 0) {
                        Some(a) => { log_line(&format!("script activate {reference:08X} (script {:08X}) by {action:08X}", a.script_id)); if let Err(error) = ref_scripts.run_event(state, pack, reference, a.script_id, game::object_scripts::EVENT_ON_ACTIVATE, Some(action)) { log_once_line(&mut trigger_errors, error); } }
                        None => log_line(&format!("script activate {reference:08X}: not a scripted activator in this cell")),
                    }
                }
                for (reference, script_id) in pick_cache.activators().iter().filter(|a| a.script_id != 0).map(|a| (a.reference, a.script_id)).collect::<Vec<_>>() {
                    if let Err(error) = ref_scripts.run_event(state, pack, reference, script_id, game::object_scripts::EVENT_GAME_MODE, None) {
                        log_once_line(&mut trigger_errors, error);
                    }
                }
                for event in &trigger_events {
                    if event.event_id != game::object_scripts::EVENT_ON_TRIGGER {
                        log_line(&format!("trigger {:08X} event {:#04x} actor {:08X}", event.reference, event.event_id, event.actor));
                    }
                    if let Err(error) = ref_scripts.run_event(state, pack, event.reference, event.script_id, event.event_id, Some(event.actor)) {
                        log_once_line(&mut trigger_errors, error);
                    }
                }
            }
        }
        let move_speed = 400.0 * dt;
        let look_speed = 2.0 * dt;
        // c-083: time the shown response from its voice clip, or text length if unvoiced.
        if ui_mode == UiMode::Dialogue {
            if let Some(dlg_idx) = active_dialogue_idx {
                if let Some(dlg_table) = dialogue_cache.entries.get(dlg_idx).map(|e| &e.table) {
                    let key = (dlg_session.active_info_idx, dlg_session.response_page);
                    if key != voice_key {
                        voice_key = key;
                        if let Some(i) = key.0 {
                            let p = format!("ux0:data/fnvhouse/voice/{:08X}_{}.pcm", dlg_table.infos[i].form_id, key.1 + 1);
                            let voice_seconds = voice.play_voice(&p);
                            match voice_seconds {
                                Some(seconds) => log_line(&format!("voice {p} {seconds:.1}s")),
                                None => log_line(&format!("voice missing {p}")),
                            };
                            let text_characters = dlg_session
                                .active_response(dlg_table)
                                .map_or(0, |response| dlg_table.response_text(response).chars().count());
                            line_timer.start(voice_seconds, text_characters);
                        } else {
                            line_timer.cancel();
                        }
                    }
                    let has_next_response =
                        dlg_session.response_page + 1 < dlg_session.active_response_count(dlg_table);
                    if let Some(advance) = line_timer.tick(dt, has_next_response) {
                        match advance {
                            DialogueLineAdvance::NextResponse => {
                                let _ = dlg_session.next_page(dlg_table);
                            }
                            DialogueLineAdvance::TopicList => {
                                if let Some(info_id) = pending_info_end.take() {
                                    if let (Some(pack), Some(state)) = (quest_pack.as_ref(), quest_game.as_mut()) {
                                        // c-359: End script, then the TCFU follow-up plays at once (DialogMenu / FindFollowupTopicInfo).
                                        if let Some(follow) = finish_info_and_follow_up(&mut dlg_session, dlg_table, state, pack, info_id, dialogue_speaker_ref, &inventory, actor_bases.as_ref()) {
                                            pending_info_end = Some(follow);
                                            voice_key = (None, 0);
                                            line_timer.cancel();
                                        }
                                        if let Some(source_inventory) = state.player_inventory() {
                                            copy_inventory(&mut inventory, source_inventory);
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else {
                    ui_mode = UiMode::None;
                    active_dialogue_idx = None;
                }
            } else {
                ui_mode = UiMode::None;
            }
        } else {
            if voice_key.0.is_some() {
                voice.stop_voice();
                voice_key = (None, 0);
            }
            line_timer.cancel();
        }
        // c-162: outdoors the talk list follows the player: NPCs of the grid cell under the feet + its 8 neighbours
        // (was: only the door-entry cell, so walking from Doc's house to the saloon street never loaded Easy Pete).
        if ext_key(&cell.name).is_some() && ui_mode == UiMode::None {
            let here = ((feet[0] / 4096.0).floor() as i32, (feet[1] / 4096.0).floor() as i32);
            if npc_key != Some(here) {
                npc_key = Some(here);
                cell_npcs.clear();
                npc_pick_cells.clear();
                for dy in -1..=1 { for dx in -1..=1 {
                    let name = format!("{}_{}_{}", ext_world(&cell.name).map_or("WastelandNV", |(world, _, _)| world), here.0 + dx, here.1 + dy); // c-309: any worldspace (Freeside)
                    let offset = cell_npcs.len();
                    cell_npcs.extend(load_cell_npcs(&name));
                    npc_pick_cells.push((name, offset));
                } }
                actor_set.bind_talk_targets(&mut cell_npcs);
                log_line(&format!("npcs: {} talk targets around cell {},{}", cell_npcs.len(), here.0, here.1));
                // c-314: items + containers of the same ring (taken/disabled/rolled state re-applied)
                let names: Vec<String> = npc_pick_cells.iter().map(|(name, _)| name.clone()).collect();
                let loot = load_ring_loot(&names);
                cell_items = loot.items;
                apply_session_picked_items(&mut cell_items, &session_picked_refs);
                cell_containers = loot.containers;
                cell_containers.apply_saved_rolls(&save_extra.container_rolls);
                cell_containers.apply_saved_takes(&save_extra.container_takes);
                if let Some(state) = quest_game.as_ref() {
                    for item in &mut cell_items {
                        if state.world_reference(item.form_id).is_some_and(|reference| reference.is_disabled()) { item.picked = true; }
                    }
                    for container in &mut cell_containers.containers {
                        container.disabled = state.world_reference(container.ref_form_id).is_some_and(|reference| reference.is_disabled());
                    }
                }
                loot_offsets = loot.offsets;
                log_line(&format!("loot: {} items, {} containers around cell {},{}", cell_items.len(), cell_containers.containers.len(), here.0, here.1));
            }
        } else if ext_key(&cell.name).is_none() {
            npc_key = None;
        }
        actor_set.update_talk_targets(&mut cell_npcs);
        // c-306: outdoors the doors of the resident streamed cells are targetable too (was: only the entry
        // cell's doors, so houses in the next cells had no prompt). Rebuilt when the resident set changes.
        {
            let key: Vec<u32> = std::iter::once(cell.doors.len() as u32).chain(stream.as_ref().into_iter().flat_map(|s| s.cells().map(|c| c.doors.len() as u32 ^ (c.name.len() as u32) << 16))).collect();
            if key != near_doors_key {
                near_doors = cell.doors.clone();
                if let Some(s) = stream.as_ref() {
                    for c in s.cells() { if c.name != cell.name { near_doors.extend(c.doors.iter().cloned()); } }
                }
                near_doors_key = key;
            }
        }
        let look_target = if ui_mode == UiMode::None {
            if let Some(error) = pick_cache.load_for_cells(Path::new(DATA_DIR), &cell.name, &npc_pick_cells, &loot_offsets) {
                log_line(&error);
            }
            actor_set.set_furniture(pick_cache.activators()); // c-361: NPC furniture use (cheap key check)
            actor_set.set_ref_positions(pick_cache.ref_positions()); // c-367
            find_look_target(
                &cam,
                cell.world.as_ref(),
                &cell_items,
                &cell_containers.containers,
                &cell_npcs,
                pick_cache.ring_doors().unwrap_or(&near_doors),
                pick_cache.table(),
                pick_cache.activators(),
                pick_cache.is_present(),
                pick_length,
            )
        } else { None };
        if ui_mode == UiMode::Dialogue {
            if let Some(dlg_idx) = active_dialogue_idx {
                if let Some(dlg_table) = dialogue_cache.entries.get(dlg_idx).map(|e| &e.table) {
                    if pressed(SCE_CTRL_UP) && menu_cursor > 0 { menu_cursor -= 1; }
                    if pressed(SCE_CTRL_DOWN) && menu_cursor + 1 < dlg_session.available_topic_count { menu_cursor += 1; }
                    if pressed(SCE_CTRL_CROSS) {
                        if line_timer.is_active() {
                            // c-166: X while the NPC speaks skips to its next line (or ends the line so the options show)
                            voice.stop_voice();
                            let has_next_response =
                                dlg_session.response_page + 1 < dlg_session.active_response_count(dlg_table);
                            match line_timer.skip(has_next_response) {
                                Some(DialogueLineAdvance::NextResponse) => {
                                    let _ = dlg_session.next_page(dlg_table);
                                }
                                Some(DialogueLineAdvance::TopicList) => {
                                    if let Some(info_id) = pending_info_end.take() {
                                        if let (Some(pack), Some(state)) = (quest_pack.as_ref(), quest_game.as_mut()) {
                                            // c-359: End script, then the TCFU follow-up plays at once (DialogMenu / FindFollowupTopicInfo).
                                            if let Some(follow) = finish_info_and_follow_up(&mut dlg_session, dlg_table, state, pack, info_id, dialogue_speaker_ref, &inventory, actor_bases.as_ref()) {
                                                pending_info_end = Some(follow);
                                                voice_key = (None, 0);
                                                line_timer.cancel();
                                            }
                                            if let Some(source_inventory) = state.player_inventory() {
                                                copy_inventory(&mut inventory, source_inventory);
                                            }
                                        }
                                    }
                                }
                                None => {}
                            }
                        } else if dlg_session.next_page(dlg_table) {
                            // advanced response page
                        } else if dlg_session.available_topic_count > 0 {
                            let info_said = {
                                let quest_log = quest_game.as_ref().map(|state| &state.quests).unwrap_or(&quests);
                                let gw = VitaGameWorld { quests: quest_log, inv: &inventory, cell_id: 0, bases: actor_bases.as_ref() };
                                let mut hooks = VitaHooks::default();
                                let _ = dlg_session.choose_menu_slot(dlg_table, menu_cursor, &gw, &mut hooks, 0x14, dlg_table.npc_form_id);
                                hooks.info_said
                            };
                            if let Some(info_id) = info_said {
                                pending_info_end = Some(info_id);
                                if let (Some(pack), Some(state)) = (quest_pack.as_ref(), quest_game.as_mut()) {
                                    if let Err(error) = run_qpack_info_result_script(state, pack, info_id, true, dialogue_speaker_ref) {
                                        log_line(&format!("quest-runtime: INFO Begin failed: {error}"));
                                    }
                                    if dlg_session.ended || !dlg_session.active {
                                        pending_info_end = None;
                                        if let Err(error) = run_qpack_info_result_script(state, pack, info_id, false, dialogue_speaker_ref) {
                                            log_line(&format!("quest-runtime: INFO End failed: {error}"));
                                        }
                                    }
                                    if let Some(source_inventory) = state.player_inventory() {
                                        copy_inventory(&mut inventory, source_inventory);
                                    }
                                }
                            }
                            menu_cursor = 0;
                            if dlg_session.ended || !dlg_session.active {
                                ui_mode = UiMode::None;
                                active_dialogue_idx = None;
                            }
                        } else {
                            ui_mode = UiMode::None;
                            active_dialogue_idx = None;
                        }
                    }
                    if pressed(SCE_CTRL_CIRCLE) {
                        dlg_session.active = false;
                        ui_mode = UiMode::None;
                        active_dialogue_idx = None;
                    }
                } else {
                    ui_mode = UiMode::None;
                    active_dialogue_idx = None;
                }
            } else {
                ui_mode = UiMode::None;
            }
        } else if ui_mode == UiMode::Inventory {
            if pressed(SCE_CTRL_CIRCLE) {
                close_pipboy_audio(&voice, ui_sounds.as_ref(), &mut pipboy_hum_slot);
                ui_mode = UiMode::None;
            } else if pressed(SCE_CTRL_LTRIGGER) || pressed(SCE_CTRL_RTRIGGER) {
                pipboy_page = if pressed(SCE_CTRL_RTRIGGER) { (pipboy_page + 1) % 3 } else { (pipboy_page + 2) % 3 };
                let _ = play_ui_sfx(&voice, ui_sounds.as_ref().and_then(|s| s.menu("UIPipBoyTab")));
                if pipboy_page != 1 && pipboy_pages[pipboy_page].is_none() {
                    let (xml, vui) = if pipboy_page == 0 { ("menus\\main\\stats_menu.xml", "stats_menu.vui") } else { ("menus\\main\\map_menu.xml", "map_menu.vui") };
                    match hud_menu::PipboyPageView::load(DATA_DIR, xml, vui) {
                        Ok(view) => pipboy_pages[pipboy_page] = Some(view),
                        Err(error) => log_line(&format!("pipboy page {xml}: {error}")),
                    }
                }
                if let (Some(view), Some(renderer)) = (pipboy_pages[pipboy_page].as_mut(), hud.as_mut()) {
                    if let Err(error) = view.open(renderer) { log_line(&format!("pipboy page VUI: {error}")); }
                    if pipboy_page == 0 {
                        let player = quest_game.as_ref().and_then(|state| state.reference(state.player_reference_id).map(|p| (p.actor_value_layers, state.get_level().max(1) as u32)));
                        if let Some((layers, level)) = player.or_else(|| player_actor_values.map(|layers| (layers, 1))) {
                            view.set_stats(renderer, &layers, level);
                        }
                    }
                }
                log_line(&format!("pipboy: page {pipboy_page}"));
            } else if pipboy_page != 1 {
            } else if let Some(menu) = inventory_menu_view.as_mut() {
                menu.navigate(
                    pressed(SCE_CTRL_UP),
                    pressed(SCE_CTRL_DOWN),
                    pressed(SCE_CTRL_LEFT),
                    pressed(SCE_CTRL_RIGHT),
                );
            } else {
                if pressed(SCE_CTRL_UP) && menu_cursor > 0 { menu_cursor -= 1; }
                if pressed(SCE_CTRL_DOWN) && menu_cursor + 1 < inventory.slot_count { menu_cursor += 1; }
            }
        } else if ui_mode == UiMode::Container {
            if active_container_idx.is_none() {
                ui_mode = UiMode::None;
                remove_active_corpse_container(&mut cell_containers, &mut active_corpse_ref);
            } else if pressed(SCE_CTRL_CIRCLE) {
                ui_mode = UiMode::None;
                active_container_idx = None;
                remove_active_corpse_container(&mut cell_containers, &mut active_corpse_ref);
            } else if let Some(menu) = container_menu_view.as_mut() {
                menu.navigate(
                    pressed(SCE_CTRL_UP),
                    pressed(SCE_CTRL_DOWN),
                    pressed(SCE_CTRL_LEFT),
                    pressed(SCE_CTRL_RIGHT),
                );
                if pressed(SCE_CTRL_CROSS)
                    && menu.active_side() == ::ui::container_driver::ContainerListSide::Container
                {
                    if let (Some(container_index), Some(item_index)) =
                        (active_container_idx, menu.selected_container_item())
                    {
                        let reference_id = cell_containers.containers[container_index].ref_form_id;
                        let is_corpse = active_corpse_ref == Some(reference_id);
                        let corpse_is_still_dead = !is_corpse || quest_game.as_ref()
                            .and_then(|state| state.dead_reference(reference_id)).is_some();
                        let taken = if !corpse_is_still_dead {
                            false
                        } else if is_corpse {
                            game::containers::take_one_untracked(
                                &mut cell_containers.containers[container_index], item_index, &mut inventory,
                            )
                        } else {
                            game::containers::take_one(
                                &mut save_extra.container_takes,
                                &mut cell_containers.containers[container_index],
                                item_index,
                                &mut inventory,
                            )
                        };
                        if taken && is_corpse {
                            let write_back = quest_game.as_mut()
                                .and_then(|state| state.dead_reference_mut(reference_id))
                                .map(|reference| cell_containers.containers[container_index].write_back_actor_inventory(reference));
                            match write_back {
                                Some(Ok(())) => {}
                                Some(Err(error)) => log_line(&format!("corpse {reference_id:08X}: inventory write-back failed: {error}")),
                                None => log_line(&format!("corpse {reference_id:08X}: dead reference disappeared before write-back")),
                            }
                        }
                        if taken {
                            menu.refresh(
                                &inventory,
                                &cell_containers.containers[container_index],
                                item_catalog.as_ref(),
                            );
                        }
                    }
                } else if pressed(SCE_CTRL_TRIANGLE) {
                    if let Some(container_index) = active_container_idx {
                        let reference_id = cell_containers.containers[container_index].ref_form_id;
                        let is_corpse = active_corpse_ref == Some(reference_id);
                        let corpse_is_still_dead = !is_corpse || quest_game.as_ref()
                            .and_then(|state| state.dead_reference(reference_id)).is_some();
                        let moved = if !corpse_is_still_dead {
                            0
                        } else if is_corpse {
                            game::containers::take_all_untracked(
                                &mut cell_containers.containers[container_index], &mut inventory,
                            )
                        } else {
                            game::containers::take_all(
                                &mut save_extra.container_takes,
                                &mut cell_containers.containers[container_index],
                                &mut inventory,
                            )
                        };
                        if moved != 0 && is_corpse {
                            let write_back = quest_game.as_mut()
                                .and_then(|state| state.dead_reference_mut(reference_id))
                                .map(|reference| cell_containers.containers[container_index].write_back_actor_inventory(reference));
                            match write_back {
                                Some(Ok(())) => {}
                                Some(Err(error)) => log_line(&format!("corpse {reference_id:08X}: inventory write-back failed: {error}")),
                                None => log_line(&format!("corpse {reference_id:08X}: dead reference disappeared before write-back")),
                            }
                        }
                        if moved != 0 {
                            menu.refresh(
                                &inventory,
                                &cell_containers.containers[container_index],
                                item_catalog.as_ref(),
                            );
                        }
                    }
                }
            }
        } else if pressed(SCE_CTRL_CROSS) {
            match look_target {
                Some(LookTarget::Item(idx)) => {
                    let mut it = cell_items[idx].clone();
                    if !it.picked && inventory.add_item(it.base_fid, 1, it.weight, it.value) {
                        let _ = play_ui_sfx(
                            &voice,
                            ui_sounds.as_ref().and_then(|sounds| sounds.pickup(it.base_fid)),
                        );
                        let dynamic_base = physics.as_ref().and_then(|scene| scene.reference_base_form(it.form_id));
                        let physics_removed = physics.as_mut().map_or(false, |scene| scene.remove_reference(&mut gl, it.form_id));
                        let ledger_disabled = quest_game.as_mut().map_or(false, |state| {
                            state.world.refs.set_disabled(it.form_id, true)
                        });
                        let inventory_recorded = remember_picked_item(
                            &mut inventory,
                            &mut session_picked_refs,
                            it.form_id,
                        );
                        cell_items[idx].picked = true; // c-265: mark, never remove — pick boxes (.pick) index this list
                        log_line(&format!(
                            "pickup ref={:08X} base={:08X} dyn_base={:08X} physics_removed={} ledger_disabled={} inventory_recorded={}",
                            it.form_id, it.base_fid, dynamic_base.unwrap_or(0), physics_removed, ledger_disabled, inventory_recorded
                        ));
                    }
                }
                Some(LookTarget::Npc(idx)) => {
                    let actor = cell_npcs[idx].actor_index
                        .and_then(|actor_index| actor_set.actors.get(actor_index));
                    let speaker_ref = actor.map(|actor| actor.reference_form_id);
                    let actor_position = actor.map(|actor| actor.position);
                    let corpse = speaker_ref.zip(actor_position).and_then(|(reference_id, position)| {
                        quest_game.as_mut()
                            .and_then(|state| state.dead_reference_mut(reference_id))
                            .map(|reference| {
                                reference.position = game::host::Vec3::new(position[0], position[1], position[2]);
                                (
                                    reference_id,
                                    game::containers::ContainerRecord::from_actor_inventory(
                                        reference, &cell_npcs[idx].name, position, item_catalog.as_ref(),
                                    ),
                                )
                            })
                    });
                    active_dialogue_idx = None;
                    match corpse {
                        Some((reference_id, Ok(corpse))) => {
                            if let Some(menu) = container_menu_view.as_mut() {
                                let container_index = cell_containers.containers.len();
                                let item_rows = corpse.items.iter().filter(|item| item.count > 0).count();
                                cell_containers.containers.push(corpse);
                                menu.refresh(&inventory, &cell_containers.containers[container_index], item_catalog.as_ref());
                                active_container_idx = Some(container_index);
                                active_corpse_ref = Some(reference_id);
                                menu_cursor = 0;
                                ui_mode = UiMode::Container;
                                log_line(&format!("check corpse-open {} items={item_rows}", cell_npcs[idx].edid));
                            } else {
                                log_line(&format!("corpse {reference_id:08X}: ContainerMenu unavailable"));
                            }
                        }
                        Some((reference_id, Err(error))) => {
                            log_line(&format!("corpse {reference_id:08X}: cannot build loot view: {error}"));
                        }
                        None => {
                            // c-276: the NPC's own table first, then the shared generic GREETING
                            // lines (chosen by voice type / faction / … conditions), like the original
                            // which evaluates every GREETING INFO for every speaker.
                            let speaker_base = cell_npcs[idx].actor_index
                                .and_then(|i| actor_set.actors.get(i)).map(|a| a.base_form_id);
                            let edid_key = cell_npcs[idx].edid.clone();
                            let mut opened: Option<(usize, Option<u32>, u32)> = None;
                            for key in [edid_key.as_str(), GENERIC_DIALOGUE_KEY] {
                                let Some(dlg_idx) = dialogue_cache.load(key) else { continue };
                                let Some(dlg_table) = dialogue_cache.entries.get(dlg_idx).map(|e| &e.table) else { continue };
                                let speaker = if dlg_table.npc_form_id != 0 { dlg_table.npc_form_id } else { speaker_base.unwrap_or(0) };
                                if speaker == 0 { continue; }
                                let quest_log = quest_game.as_ref().map(|state| &state.quests).unwrap_or(&quests);
                                let gw = VitaGameWorld { quests: quest_log, inv: &inventory, cell_id: 0, bases: actor_bases.as_ref() };
                                let mut hooks = VitaHooks::default();
                                if dlg_session.start_conversation(dlg_table, &gw, &mut hooks, 0x14, speaker) {
                                    opened = Some((dlg_idx, hooks.info_said, speaker));
                                    break;
                                }
                            }
                            if let Some((dlg_idx, info_said, speaker)) = opened {
                                {
                                    cell_npcs[idx].form_id = speaker;
                                    let started = true;
                                    if started {
                                        if let Some(info_id) = info_said {
                                            pending_info_end = Some(info_id);
                                            if let (Some(pack), Some(state)) = (quest_pack.as_ref(), quest_game.as_mut()) {
                                                if let Err(error) = run_qpack_info_result_script(state, pack, info_id, true, speaker_ref) {
                                                    log_line(&format!("quest-runtime: INFO Begin failed: {error}"));
                                                }
                                                if dlg_session.ended || !dlg_session.active {
                                                    pending_info_end = None;
                                                    if let Err(error) = run_qpack_info_result_script(state, pack, info_id, false, speaker_ref) {
                                                        log_line(&format!("quest-runtime: INFO End failed: {error}"));
                                                    }
                                                }
                                                if let Some(source_inventory) = state.player_inventory() {
                                                    copy_inventory(&mut inventory, source_inventory);
                                                }
                                            }
                                        }
                                        active_dialogue_idx = Some(dlg_idx);
                                        menu_cursor = 0;
                                        dialogue_speaker_ref = speaker_ref;
                                        ui_mode = UiMode::Dialogue;
                                        let lines = dlg_session.available_topic_count.min(6);
                                        log_line(&format!("check dialogue-open {} lines={lines}", cell_npcs[idx].edid));
                                    }
                                }
                            }
                        }
                    }
                }
                Some(LookTarget::Container(idx)) => {
                    let lock_level = cell_containers.containers[idx].lock_level;
                    let ref_form_id = cell_containers.containers[idx].ref_form_id;
                    if game::containers::can_open(lock_level) {
                        let mut rng_state = ref_form_id
                            ^ (frame as u32).wrapping_mul(0x9E37_79B9)
                            ^ 0xA341_316C;
                        if rng_state == 0 { rng_state = 1; }
                        let mut roll_rng = || {
                            rng_state ^= rng_state << 13;
                            rng_state ^= rng_state >> 17;
                            rng_state ^= rng_state << 5;
                            rng_state
                        };
                        let global_value = |form_id: u32| {
                            quest_game.as_ref()
                                .and_then(|state| state.globals.iter()
                                    .find(|row| row.used && row.form_id == form_id))
                                .map_or(0.0, |row| row.value as f64)
                        };
                        if cell_containers.roll_container_with_globals(
                            idx, 1, &mut roll_rng, &mut save_extra.container_rolls, &global_value,
                        ) {
                            if let Some(menu) = container_menu_view.as_mut() { // 68-A2: fill both lists before the menu opens
                                menu.refresh(&inventory, &cell_containers.containers[idx], item_catalog.as_ref());
                            }
                            active_container_idx = Some(idx);
                            menu_cursor = 0;
                            ui_mode = UiMode::Container;
                            let items = cell_containers.containers[idx].items.iter().filter(|item| item.count > 0).count();
                            log_line(&format!("check container-open {ref_form_id:08X} items={items}"));
                        } else {
                            log_line(&format!("container {ref_form_id:08X}: roll-state capacity exhausted"));
                        }
                    } else {
                        log_line(&format!("container {ref_form_id:08X} locked (level {lock_level})"));
                    }
                }
                Some(LookTarget::Door(door)) => {
                    let dest = door.dest_cell.clone();
                    if cells::file_exists(&cells::cell_dir(DATA_DIR, &dest).join(format!("{dest}.vpak"))) {
                        if door.form_id != 0 {
                            log_line(&format!("check door-pick {} {:08X} ok", cell.name, door.form_id));
                        } else {
                            log_line(&format!("check door-pick {} 00000000 fail missing-formid", cell.name));
                        }
                        log_line(&format!(
                            "door activated: {} → {dest} at {:?} yaw {:.2}",
                            door.dest_name, door.dest_pos, door.dest_yaw,
                        ));
                        pending_door_travel = Some((dest, Some((door.dest_pos, door.dest_yaw))));
                    } else {
                        log_line(&format!("door → {dest}: pack not on the card (exterior not baked yet)"));
                    }
                }
                Some(LookTarget::Activator(activator)) if activator.seat.is_some() => {
                    // c-361: sit / lie down at the nearest enabled marker; scripts see it (GetSitting, IsCurrentFurnitureRef).
                    if let Some((world, heading, marker_id, seat_point, seat_dz)) = activator.seat.as_deref().and_then(|s| s.nearest_marker(feet)) {
                        seated = Some((activator.reference, feet));
                        // c-365: the body ends where the getting-on clip leaves it; the eye drops by its pelvis change.
                        feet = seat_point;
                        seated_eye = if seat_dz < 0.0 { EYE_HEIGHT + seat_dz } else { SEATED_EYE_HEIGHT };
                        vz = 0.0;
                        on_ground = true;
                        cam.yaw = std::f32::consts::FRAC_PI_2 - heading;
                        cam.pos = [feet[0], feet[1], feet[2] + seated_eye];
                        if let Some(state) = quest_game.as_mut() {
                            state.set_furniture_state(0x14, game::host::FurnitureState { sitting_state: 3, marker_id, furniture_ref_id: activator.reference, furniture_obj_id: activator.base_id });
                        }
                        log_line(&format!("furniture: player on {:08X} (base {:08X}) marker {marker_id} at {world:?}", activator.reference, activator.base_id));
                    } else {
                        log_line(&format!("furniture {:08X}: no enabled marker", activator.reference));
                    }
                }
                Some(LookTarget::Activator(activator)) if activator.terminal => {
                    // c-320: terminal (PCK1 kind 6). ComputersMenu view = request P1; until then log its menu.
                    let bytes = terminal_bytes.get_or_insert_with(|| cells::read_file(std::path::Path::new(&format!("{DATA_DIR}/terminals.trm1"))).unwrap_or_default());
                    match game::terminals::TerminalPack::parse(bytes).ok().and_then(|pack| pack.terminal(activator.base_id).map(|view| (view.header().unwrap_or("").chars().take(60).collect::<String>(), view.difficulty(), view.items().count()))) {
                        Some((header, difficulty, items)) => log_line(&format!("terminal {:08X} base {:08X} \"{}\": difficulty {difficulty}, {items} menu items, header \"{header}\"", activator.reference, activator.base_id, activator.name)),
                        None => log_line(&format!("terminal {:08X} base {:08X}: not in terminals.trm1", activator.reference, activator.base_id)),
                    }
                }
                Some(LookTarget::Activator(activator)) => {
                    // c-298: the reference's script gets OnActivate with the player as action ref (exe Activate path).
                    let (reference, script_id) = (activator.reference, activator.script_id);
                    log_line(&format!("check activate {reference:08X} script {script_id:08X}"));
                    if let (Some(pack), Some(state)) = (quest_pack.as_ref(), quest_game.as_mut()) {
                        if let Err(error) = ref_scripts.run_event(state, pack, reference, script_id, game::object_scripts::EVENT_ON_ACTIVATE, Some(0x14)) {
                            log_once_line(&mut trigger_errors, error);
                        }
                    }
                }
                None => if walk && on_ground { vz = JUMP_V0; on_ground = false; },
            }
        } else if pressed(SCE_CTRL_CIRCLE) && cell.world.is_some() {
            walk = !walk;
            feet = [cam.pos[0], cam.pos[1], cam.pos[2] - EYE_HEIGHT];
            vz = 0.0;
            on_ground = false;
            log_line(&format!("walk={walk}"));
        }
        // G5: feed the runner observations from the same look-target and UI
        // state that the ordinary interaction handlers consume. It acts on
        // these observations on the next frame, before `pressed` is built.
        if let Some(slice) = slice.as_mut() {
            let mut exterior_iter = cell.doors.iter()
                .filter(|door| ext_key(&door.dest_cell).is_some());
            let exterior_door = match (exterior_iter.next(), exterior_iter.next()) {
                (Some(door), None) => Some(autopilot::AimTarget {
                    form_id: door.form_id,
                    pos: [door.pos[0], door.pos[1], door.pos[2] + 90.0],
                }),
                _ => None,
            };
            let mut return_iter = cell.doors.iter()
                .filter(|door| door.dest_cell == "GSDocMitchellHouse");
            let return_door = match (return_iter.next(), return_iter.next()) {
                (Some(door), None) => Some(autopilot::AimTarget {
                    form_id: door.form_id,
                    pos: [door.pos[0], door.pos[1], door.pos[2] + 90.0],
                }),
                _ => None,
            };
            let doc_mitchell = cell_npcs.iter()
                .find(|npc| npc.edid.eq_ignore_ascii_case("DocMitchell"))
                .map(|npc| autopilot::AimTarget {
                    form_id: npc.form_id,
                    // NpcTarget.pos is already feet + TALK_HEIGHT (90).
                    // find_look_target aims 15 units above that point.
                    pos: [npc.pos[0], npc.pos[1], npc.pos[2] + 15.0],
                });
            let look_door_form_id = match look_target {
                Some(LookTarget::Door(door)) => Some(door.form_id),
                _ => None,
            };
            let look_is_doc_mitchell = match look_target {
                Some(LookTarget::Npc(index)) => cell_npcs.get(index)
                    .is_some_and(|npc| npc.edid.eq_ignore_ascii_case("DocMitchell")),
                _ => false,
            };
            slice.observe(
                cell.name == "GSDocMitchellHouse",
                ext_key(&cell.name).is_some(),
                exterior_door,
                return_door,
                doc_mitchell,
                look_door_form_id,
                look_is_doc_mitchell,
                ui_mode == UiMode::Dialogue,
                dlg_session.available_topic_count,
                line_timer.is_active(),
                ui_mode == UiMode::Inventory,
            );
        }
        // Start on the speaker's actual head bounds after the dialogue has
        // selected its actor. On exit, interpolate back to the exact saved pose.
        if ui_mode == UiMode::Dialogue
            && (dialogue_camera.phase == DialogueCameraPhase::Idle || dialogue_camera.restoring())
        {
            if let Some(speaker_ref) = dialogue_speaker_ref {
                if let Some(actor) = actor_set.actors.iter()
                    .find(|actor| actor.reference_form_id == speaker_ref)
                {
                    dialogue_camera.begin(
                        &cam, camera_fov, dialogue_head_target(actor), dialogue_target_fov,
                        dialog_zoom_in_seconds,
                    );
                }
            }
        } else if ui_mode != UiMode::Dialogue && dialogue_camera.running() && !dialogue_camera.restoring() {
            dialogue_camera.begin_restore(&cam, camera_fov, dialog_zoom_out_seconds);
            dialogue_speaker_ref = None;
        }
        dialogue_camera.update(&mut cam, &mut camera_fov, dt);
        if walk && ui_mode == UiMode::None && !dialogue_camera.running() {
            // v20: collide against the cell under the feet: the door-entry cell, or a streamed neighbour once it is ready
            // (not ready yet → hold still this frame instead of falling through missing ground)
            let here = ((feet[0] / 4096.0).floor() as i32, (feet[1] / 4096.0).floor() as i32);
            let w_here = if ext_key(&cell.name).map_or(true, |k| k == here) { cell.world.as_ref() } else {
                stream.as_ref().and_then(|s| s.cells().find(|c| ext_key(&c.name) == Some(here))).and_then(|c| c.world.as_ref())
            };
            // c-306: plus the resident neighbour cells around the feet (objects owned by the next cell block too)
            let mut near_worlds: Vec<&collide::World> = Vec::with_capacity(9);
            if let Some(w) = w_here {
                near_worlds.push(w);
                if let Some(here_world) = ext_key(&cell.name).filter(|k| *k != here && (k.0 - here.0).abs() <= 1 && (k.1 - here.1).abs() <= 1).and(cell.world.as_ref()) { near_worlds.push(here_world); }
                if let Some(s) = stream.as_ref() {
                    for c in s.cells() {
                        let Some(k) = ext_key(&c.name) else { continue };
                        if k == here || (k.0 - here.0).abs() > 1 || (k.1 - here.1).abs() > 1 { continue; }
                        if let Some(cw) = c.world.as_ref() { if !near_worlds.iter().any(|x| std::ptr::eq(*x, cw)) { near_worlds.push(cw); } }
                    }
                }
            }
            if let Some(w) = w_here {
                // c-361: seated: a movement control gets up (NVForever: how the original ends sitting is not captured; moving
                // is what players know) back to where the player stood; otherwise the furniture holds the player.
                let stick = lx.abs() > dead || ly.abs() > dead;
                if let Some((furniture, back)) = seated.filter(|_| stick) {
                    seated = None;
                    feet = back;
                    if let Some(state) = quest_game.as_mut() { state.set_furniture_state(0x14, game::host::FurnitureState { sitting_state: 0, marker_id: 0, furniture_ref_id: 0, furniture_obj_id: 0 }); }
                    log_line(&format!("furniture: player gets up from {furniture:08X}"));
                }
                if seated.is_some() {
                    cam.pos = [feet[0], feet[1], feet[2] + seated_eye];
                } else {
                // flat forward/right from yaw; L held = walk, otherwise run (FNV default)
                let (fx, fy) = (cam.yaw.cos(), cam.yaw.sin());
                let (rxv, ryv) = (fy, -fx);
                let speed = if buttons & SCE_CTRL_LTRIGGER != 0 { WALK_SPEED } else { RUN_SPEED };
                let sx = if lx.abs() > dead { lx as f32 / 128.0 } else { 0.0 };
                let sy = if ly.abs() > dead { -(ly as f32) / 128.0 } else { 0.0 };
                let (dx, dy) = ((fx * sy + rxv * sx) * speed * dt, (fy * sy + ryv * sx) * speed * dt);
                if on_ground {
                    vz = 0.0;
                } else {
                    vz -= GRAVITY * dt;
                }
                let t_move = Instant::now();
                let old_feet = feet;
                let r = collide::World::move_capsule_multi(&near_worlds, &capsule, feet, [dx, dy, vz * dt], on_ground, &move_params, &mut move_scratch); let _ = w;
                move_us_acc += t_move.elapsed().as_secs_f32() * 1.0e6;
                if r.pos.iter().all(|c| c.is_finite()) {
                    feet = r.pos;
                    on_ground = r.on_ground;
                }
                if let Some(scene) = physics.as_mut() {
                    scene.bump_player(old_feet, feet, dt, capsule.radius, capsule.height);
                }
                cam.pos = [feet[0], feet[1], feet[2] + EYE_HEIGHT];
                }
            }
        } else if ui_mode == UiMode::None && !dialogue_camera.running() && (lx.abs() > dead || ly.abs() > dead) {
            let f = cam.forward();
            let r = cam.right();
            let mx = (lx as f32 / 128.0) * move_speed;
            let my = (-(ly as f32) / 128.0) * move_speed; // forward
            cam.pos[0] += f[0] * my + r[0] * mx;
            cam.pos[1] += f[1] * my + r[1] * mx;
            cam.pos[2] += f[2] * my + r[2] * mx;
        }
        if ui_mode == UiMode::None && !dialogue_camera.running() && rx.abs() > dead {
            cam.yaw -= (rx as f32 / 128.0) * look_speed;
        }
        if ui_mode == UiMode::None && !dialogue_camera.running() && ry.abs() > dead {
            cam.pitch -= (ry as f32 / 128.0) * look_speed;
            cam.pitch = cam.pitch.clamp(-1.48, 1.48); // ±85°
        }
        if ui_mode == UiMode::None && !dialogue_camera.running() && !walk && buttons & SCE_CTRL_LTRIGGER != 0 {
            cam.pos[2] -= move_speed;
        }
        if ui_mode == UiMode::None && !dialogue_camera.running() && !walk && buttons & SCE_CTRL_RTRIGGER != 0 {
            cam.pos[2] += move_speed;
        }
        prev_buttons = raw_buttons;
        // Listener state is read by the mixer for the next output grain.
        voice.set_listener(cam.pos, cam.yaw);
        // c-217 (61B2, lost when 64C was applied over it): streamed cells load their ACT1 actors too
        let stream_upload_elapsed = if let Some(s) = stream.as_mut() {
            // c-327 (O2): feed the walking velocity so cells ahead are loaded first (1–2 cells lookahead).
            let velocity = stream_prev_feet.map_or([0.0, 0.0], |p: [f32; 3]| [(feet[0] - p[0]) / dt, (feet[1] - p[1]) / dt]);
            stream_prev_feet = Some(feet);
            s.set_heading(velocity);
            s.update(&mut gl, feet, cells::stream::StreamBudget { max_chunks: 8, max_textures: 4 }, &mut |m: &str| log_line(m))
        } else { Duration::ZERO };
        let actor_cells_changed = actor_set.sync_cells(&mut gl, &cell, stream.as_mut(), DATA_DIR);
        if actor_cells_changed {
            if let Some(state) = quest_game.as_mut() {
                register_loaded_npc_references(
                    state, &actor_set, actor_base_table.as_ref(), actor_value_settings.as_ref(),
                );
            }
            actor_set.bind_talk_targets(&mut cell_npcs);
            actor_set.update_talk_targets(&mut cell_npcs);
        }
        let actor_upload_budget = cells::stream::UPLOAD_BUDGET.saturating_sub(stream_upload_elapsed);
        if let Err(error) = actor_set.upload_pending(&mut gl, actor_upload_budget) {
            log_line(&format!("actor mesh upload: {error}"));
        }
        // Include the current cell and every resident streamed exterior cell.
        // begin/touch/end uses fixed slot state; allocations occur only on cell entry.
        prof.mark(4);
        sfx_runtime.begin_frame(&voice);
        if let Some(started) = sfx_runtime.touch_cell(&voice, &cell.name, save_extra.game_hours) {
            log_line(&format!("sfx: {started} placed sounds started in {} (rows={} time_skip={} chance_skip={} start_fail={} {})", cell.name, sfx_runtime.last_start_diag.0, sfx_runtime.last_start_diag.1, sfx_runtime.last_start_diag.2, sfx_runtime.last_start_diag.3, sfx_runtime.last_failed_path));
        }
        if let Some(streamed) = stream.as_ref() {
            for streamed_cell in streamed.cells() {
                if let Some(started) = sfx_runtime.touch_cell(&voice, &streamed_cell.name, save_extra.game_hours) {
                    log_line(&format!("sfx: {started} placed sounds started in {}", streamed_cell.name));
                }
            }
        }
        sfx_runtime.end_frame(&voice);
        let mut music_loaded_cells = [""; 8];
        let mut music_loaded_count = 0usize;
        music_loaded_cells[music_loaded_count] = cell.name.as_str();
        music_loaded_count += 1;
        if let Some(streamed) = stream.as_ref() {
            for streamed_cell in streamed.cells().take(7) {
                music_loaded_cells[music_loaded_count] = streamed_cell.name.as_str();
                music_loaded_count += 1;
            }
        }
        if let Some(change) = music_runtime.update(
            &voice,
            &cell.name,
            &music_loaded_cells[..music_loaded_count],
            feet,
            save_extra.game_hours,
            dt,
        ) {
            log_line(&format!("music: {change}"));
        }
        prof.mark(5);
        // draw
        let render = render_size();
        unsafe {
            glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
            glUseProgram(program);
            glUniform1i(u_tex, 0);
        }
        let proj = mat4_perspective(camera_fov, render.projection_aspect(), 5.0, 6000.0);
        let view = cam.view_matrix();
        let mvp = mat4_mul(&proj, &view);
        unsafe {
            glUniformMatrix4fv(u_mvp, 1, 0, mvp.as_ptr());
            // v23: fog only outdoors; the clear colour becomes the fog colour so the horizon matches the faded geometry
            let fog_on = fog.enabled && ext_key(&cell.name).is_some();
            glUniform3f(u_cam, cam.pos[0], cam.pos[1], cam.pos[2]);
            glUniform4f(u_fog, fog.near, fog.far, if fog_on { 1.0 } else { 0.0 }, fog.dark_floor);
            glUniform3f(u_fog_col, fog.color[0], fog.color[1], fog.color[2]);
            if fog_on { glClearColor(fog.color[0], fog.color[1], fog.color[2], 1.0); } else { set_clear_for(&cell.name); }
        }

        let mut chunks_drawn = 0u32;
        let mut tris_drawn = 0u32;
        // v22 (c-040, round 16): pass A = solid, cut-out and blend-on-opaque chunks;
        // pass B = translucent chunks (pack flag bit 5) sorted far → near; per-material NIF flags control depth test/write.
        let mut dcells: [Option<&Cell>; 8] = [None; 8];
        let mut resident_chunks = 0usize;
        for (i, c) in std::iter::once(&cell).chain(stream.as_ref().into_iter().flat_map(|s| s.cells())).take(8).enumerate() {
            dcells[i] = Some(c);
            resident_chunks += c.chunks.len();
        }
        translucent.reserve_for_resident_chunks(resident_chunks); // allocates only when residency grows (cell load)
        translucent.clear();
        // These caches cover all world draws in this frame, including dynamic and translucent meshes.
        let bound_texture = std::cell::Cell::new(None::<u32>); // S9: Cells so the blob pass can read them
        let cull_enabled = std::cell::Cell::new(None::<bool>);
        let mut front_face: Option<c_uint> = None;
        let mut cull_face_initialized = false;
        let draw_cache = DrawCache::default(); // c-298: skip redundant GL calls (same output)
        let mut draw = |dc: &Cell, ch: &cells::GpuChunk, mat: &vpak::MaterialEntry, pass_b: bool, range: (i32, i32), locs: &ProgLocs| unsafe {
            let tex_id = if mat.diffuse_tex != u32::MAX { dc.textures.get(mat.diffuse_tex as usize).copied().unwrap_or(0) } else { 0 };
            let alpha_test = (mat.flags & 1) != 0;
            let alpha_blend = (mat.flags & 2) != 0;
            let two_sided = (mat.flags & 4) != 0;
            let depth_test = (mat.flags & (1 << 6)) == 0;
            let depth_write = (mat.flags & (1 << 7)) == 0;
            if !use_draw_cache { draw_cache.invalidate(); }
            draw_cache.use_locs(locs);
            if draw_cache.depth_test.replace(Some(depth_test)) != Some(depth_test) {
                if depth_test { glEnable(GL_DEPTH_TEST); } else { glDisable(GL_DEPTH_TEST); }
            }
            let resist = chunk_resist(ch, &fog);
            if draw_cache.resist.replace(Some(resist.to_bits())) != Some(resist.to_bits()) {
                glUniform1f(locs.u_resist, resist);
            }
            if bound_texture.get() != Some(tex_id) {
                count_gl_bind_texture();
                glBindTexture(GL_TEXTURE_2D, tex_id);
                bound_texture.set(Some(tex_id));
            }
            // v18: blended materials discard nearly transparent texels (ref 8/255) so they do not hide what is behind them
            let (at, aref) = if alpha_blend && !alpha_test { (true, 8.0 / 255.0) } else { (alpha_test, mat.alpha_ref as f32 / 255.0) };
            if draw_cache.alpha_test.replace(Some(at)) != Some(at) {
                glUniform1i(locs.u_alpha_test, if at { 1 } else { 0 });
            }
            let aref: f32 = aref;
            if draw_cache.alpha_ref.replace(Some(aref.to_bits())) != Some(aref.to_bits()) {
                glUniform1f(locs.u_alpha_ref, aref);
            }
            let blend = if pass_b {
                let src = NIF_TO_GL_BLEND.get(((mat.flags >> 8) & 15) as usize).copied().unwrap_or(GL_SRC_ALPHA);
                let dst = NIF_TO_GL_BLEND.get(((mat.flags >> 12) & 15) as usize).copied().unwrap_or(GL_ONE_MINUS_SRC_ALPHA);
                (true, src, dst)
            } else if alpha_blend {
                (true, GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA)
            } else {
                (false, 0, 0)
            };
            let previous_blend = draw_cache.blend.replace(Some(blend));
            if previous_blend.map(|b| b.0) != Some(blend.0) {
                if blend.0 { glEnable(GL_BLEND); } else { glDisable(GL_BLEND); }
            }
            if blend.0 && previous_blend.map(|b| (b.1, b.2)) != Some((blend.1, blend.2)) {
                glBlendFunc(blend.1, blend.2);
            }
            if draw_cache.depth_mask.replace(Some(depth_write)) != Some(depth_write) {
                glDepthMask(if depth_write { 1 } else { 0 });
            }
            // v2: cull_mode 0 = off (default), 1 = front CW (D3D convention), 2 = front CCW; TRIANGLE cycles
            let want_cull = !two_sided && cull_mode != 0;
            if cull_enabled.get() != Some(want_cull) {
                if want_cull { glEnable(GL_CULL_FACE); } else { glDisable(GL_CULL_FACE); }
                cull_enabled.set(Some(want_cull));
            }
            if want_cull {
                if !cull_face_initialized {
                    glCullFace(GL_BACK);
                    cull_face_initialized = true;
                }
                let wanted_front_face = if cull_mode == 1 { GL_CW } else { GL_CCW };
                if front_face != Some(wanted_front_face) {
                    glFrontFace(wanted_front_face);
                    front_face = Some(wanted_front_face);
                }
            }
            // Attribute pointers capture the bound VBO (the skin path already relies on this),
            // so the same chunk buffers + program need no rebind (multi-partition actors, LOD ranges).
            if draw_cache.buffers.replace(Some((ch.vbo, ch.ibo))) != Some((ch.vbo, ch.ibo)) {
            glBindBuffer(GL_ARRAY_BUFFER, ch.vbo);
            glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, ch.ibo);
            if locs.a_pos >= 0 {
                glEnableVertexAttribArray(locs.a_pos as c_uint);
                glVertexAttribPointer(locs.a_pos as c_uint, 3, GL_FLOAT, 0, VSTRIDE, 0 as *const c_void);
            }
            if locs.a_uv >= 0 {
                glEnableVertexAttribArray(locs.a_uv as c_uint);
                glVertexAttribPointer(locs.a_uv as c_uint, 2, GL_FLOAT, 0, VSTRIDE, 12 as *const c_void);
            }
            if locs.a_col >= 0 {
                glEnableVertexAttribArray(locs.a_col as c_uint);
                glVertexAttribPointer(locs.a_col as c_uint, 4, GL_UNSIGNED_BYTE, 1, VSTRIDE, 20 as *const c_void);
            }
            }
            // c-053: draw the chosen LOD range (offset in indices → bytes)
            count_gl_draw_elements();
            glDrawElements(GL_TRIANGLES, range.1, GL_UNSIGNED_SHORT, (range.0 as usize * 2) as *const c_void);
            chunks_drawn += 1;
            tris_drawn += range.1 as u32 / 3;
        };
        let mut fog_culled = 0u32;
        let mut lod_hidden = 0u32;
        let mut class_tris = [0u32; 6]; // S M L XL far unclassed
        let fwd = cam.forward();
        for (slot, dc) in dcells.iter().enumerate() {
            let Some(dc) = *dc else { continue };
            // c-314: this cell's first row in cell_items (ring outdoors); None = its items are not loaded
            let item_base = if loot_offsets.is_empty() {
                (dc.name == cell.name).then_some(0)
            } else {
                loot_offsets.iter().find(|(name, _, _)| *name == dc.name).map(|(_, offset, _)| *offset)
            };
            for (ci, ch) in dc.chunks.iter().enumerate() {
                if (ch.flags & CHUNK_ITEM) != 0 {
                    if let Some(it) = item_base.and_then(|base| cell_items.get(base + ch.far_group as usize)) {
                        if it.picked { continue; }
                    }
                }
                let c = [(ch.aabb_min[0] + ch.aabb_max[0]) * 0.5, (ch.aabb_min[1] + ch.aabb_max[1]) * 0.5, (ch.aabb_min[2] + ch.aabb_max[2]) * 0.5];
                if frustum_cull {
                    // v21: behind-the-camera test with the chunk's bounding radius (centre-only made big chunks vanish at the edges)
                    let (ex, ey, ez) = (ch.aabb_max[0] - ch.aabb_min[0], ch.aabb_max[1] - ch.aabb_min[1], ch.aabb_max[2] - ch.aabb_min[2]);
                    let radius = 0.5 * (ex * ex + ey * ey + ez * ez).sqrt();
                    let (dx, dy, dz) = (c[0] - cam.pos[0], c[1] - cam.pos[1], c[2] - cam.pos[2]);
                    if dx * fwd[0] + dy * fwd[1] + dz * fwd[2] < -(radius + 64.0) { continue; }
                }
                if fog.enabled && ext_key(&cell.name).is_some() && fog_hidden(ch, cam.pos, &fog) { fog_culled += 1; continue; }
                let Some(range) = lod_pick(ch, cam.pos) else { lod_hidden += 1; continue }; // c-053
                class_tris[class_slot(ch)] += range.1 as u32 / 3;
                let Some(mat) = dc.materials.get(ch.material as usize) else { continue };
                if mat.flags & 32 != 0 {
                    let _ = translucent.push_bounded(translucent::DrawItem { cell_slot: slot as u8, chunk_index: ci as u16, center: c, flags: mat.flags, alpha_ref: mat.alpha_ref, sort_distance2: 0.0 });
                    continue;
                }
                let tex_id = if mat.diffuse_tex != u32::MAX { dc.textures.get(mat.diffuse_tex as usize).copied().unwrap_or(0) } else { 0 };
                let dd = (c[0] - cam.pos[0]).powi(2) + (c[1] - cam.pos[1]).powi(2) + (c[2] - cam.pos[2]).powi(2);
                opaque_q.push((dd, tex_id, slot as u8, ci as u16, range.0, range.1)); // c-070: drawn after the triangle budget pass
            }
        }
        // c-070 (round 25, DeepSeek): triangle budget — nearest chunks first; once the frame passes TRI_BUDGET,
        // farther chunks switch to their LOD1 range (if they have a lighter one). Caps the worst views (crate case).
        opaque_q.sort_unstable_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut budget_acc = 0u32;
        let mut budget_lod1 = 0u32;
        for item in opaque_q.iter_mut() {
            let (_, _, slot, ci, off, cnt) = *item;
            let Some(dc) = dcells[slot as usize] else { continue };
            let Some(ch) = dc.chunks.get(ci as usize) else { continue };
            let mut range = (off, cnt);
            if budget_on && budget_acc + cnt as u32 / 3 > TRI_BUDGET && ch.lod1_count > 0 && ch.lod1_count < cnt && off != ch.lod1_offset {
                range = (ch.lod1_offset, ch.lod1_count);
                budget_lod1 += 1;
            }
            budget_acc += range.1 as u32 / 3;
            item.4 = range.0;
            item.5 = range.1;
        }
        sort_opaque_front_to_back(&mut opaque_q);
        for &(_, _, slot, ci, off, cnt) in opaque_q.iter() {
            let Some(dc) = dcells[slot as usize] else { continue };
            let Some(ch) = dc.chunks.get(ci as usize) else { continue };
            let Some(mat) = dc.materials.get(ch.material as usize) else { continue };
            let range = (off, cnt);
            draw(dc, ch, mat, false, range, &main_locs);
        }
        opaque_q.clear();
        // Dynamic meshes share the cell's material/texture table and vertex layout,
        // but their model matrix comes from the physics world every frame.
        if let Some(scene) = physics.as_ref() {
            // c-298: sleeping clutter batches are world space: the frame MVP + world camera are bound here.
            for chunk in scene.batch_drawables() {
                let Some(mat) = cell.materials.get(chunk.material as usize) else { continue };
                draw(&cell, chunk, mat, false, (0, chunk.index_count), &main_locs);
            }
            for (transform, chunk) in scene.drawables() {
                let Some(mat) = cell.materials.get(chunk.material as usize) else { continue };
                if mat.flags & 32 != 0 { continue; }
                let model = phys::model_matrix(transform);
                let dyn_mvp = mat4_mul(&mvp, &model);
                unsafe { glUniformMatrix4fv(u_mvp, 1, 0, dyn_mvp.as_ptr()); let lc = cam_local(&model, cam.pos); glUniform3f(u_cam, lc[0], lc[1], lc[2]); } // c-205: fog in object space
                draw(&cell, chunk, mat, false, (0, chunk.index_count), &main_locs);
            }
        }
        unsafe { glUniformMatrix4fv(u_mvp, 1, 0, mvp.as_ptr()); glUniform3f(u_cam, cam.pos[0], cam.pos[1], cam.pos[2]); } // c-205
        // S9: actor ground blobs after the opaque world, before every transparent pass.
        let blob_draws = if let Some(renderer) = actor_shadow_renderer.as_ref() {
            actor_shadows::draw_actor_blobs(renderer, &actor_set.actors, &cell, stream.as_ref(), cam.pos, cam.forward(), cam.right(),
                camera_fov, render.projection_aspect(), &mvp, actor_shadow_cap, bound_texture.get(), cull_enabled.get())
        } else { 0 };
        if blob_draws != 0 {
            unsafe { glUseProgram(program); glUniformMatrix4fv(u_mvp, 1, 0, mvp.as_ptr()); glUniform3f(u_cam, cam.pos[0], cam.pos[1], cam.pos[2]); }
            draw_cache.invalidate();
        }
        translucent.sort_back_to_front(cam.pos);
        for it in translucent.as_slice() {
            let Some(dc) = dcells[it.cell_slot as usize] else { continue };
            let Some(ch) = dc.chunks.get(it.chunk_index as usize) else { continue };
            let Some(mat) = dc.materials.get(ch.material as usize) else { continue };
            let Some(range) = lod_pick(ch, cam.pos) else { continue };
            draw(dc, ch, mat, true, range, &main_locs);
        }
        // Actor ACT1 vertices are local-space; update only the matrix as each actor walks.
        let skin_started = Instant::now();
        actor_set.skin_frame(
            start.elapsed().as_secs_f32(), cam.pos, cam.forward(), cam.right(),
            camera_fov, render.projection_aspect(), npc_animation_lod_distance,
        );
        let mut skin_frame_us = skin_started.elapsed().as_micros() as u64;
        let act1_debug = std::env::var_os("FNV_ACT1_DEBUG").is_some();
        for actor in &actor_set.actors {
            // c-217 (61B2): draw with the owning (door or streamed) cell's materials
            let owner_cell = if actor.owner_cell.as_str() == cell.name.as_str() {
                Some(&cell)
            } else {
                stream.as_ref().and_then(|s| s.cells().find(|c| c.name.as_str() == actor.owner_cell.as_str()))
            };
            let Some(owner_cell) = owner_cell else { continue };
            let model = actor.model_matrix();
            let actor_mvp = mat4_mul(&mvp, &model);
            let lc = cam_local(&model, cam.pos);
            unsafe { glUniformMatrix4fv(u_mvp, 1, 0, actor_mvp.as_ptr()); glUniform3f(u_cam, lc[0], lc[1], lc[2]); } // c-205: fog in object space
            // c-269 (I4): GPU-skinned meshes first, one program switch per actor;
            // the CPU per-vertex skinning is skipped for them (npc_runtime::skin_frame).
            if let Some(skin) = skin_prog.as_ref().filter(|_| actor.meshes.iter().any(|mesh| mesh.gpu_skin().is_some())) {
                unsafe {
                    glUseProgram(skin.program);
                    glUniform1i(skin.u_tex, 0);
                    glUniform4f(skin.u_fog, fog.near, fog.far, if fog.enabled && ext_key(&cell.name).is_some() { 1.0 } else { 0.0 }, fog.dark_floor);
                    glUniform3f(skin.u_fog_col, fog.color[0], fog.color[1], fog.color[2]);
                    glUniformMatrix4fv(skin.u_mvp, 1, 0, actor_mvp.as_ptr());
                    glUniform3f(skin.u_cam, lc[0], lc[1], lc[2]);
                    glEnableVertexAttribArray(skin.a_bone_indices as c_uint);
                    glEnableVertexAttribArray(skin.a_bone_weights as c_uint);
                }
                for mesh in &actor.meshes {
                    let Some((gpu, matrices)) = mesh.gpu_skin() else { continue };
                    let Some(mat) = owner_cell.materials.get(mesh.gpu.material as usize) else { continue };
                    unsafe {
                        glBindBuffer(GL_ARRAY_BUFFER, gpu.bone_vbo);
                        glVertexAttribPointer(skin.a_bone_indices as c_uint, 4, GL_UNSIGNED_BYTE, 0, 8, ptr::null());
                        glVertexAttribPointer(skin.a_bone_weights as c_uint, 4, GL_UNSIGNED_BYTE, 0, 8, 4 as *const c_void);
                    }
                    draw_cache.buffers.set(None); // ARRAY_BUFFER now = bone_vbo; rebind the mesh buffers once
                    for part in &gpu.partitions {
                        if !npc_gpu_skin::palette_column_major(&part.palette, matrices, &mut palette_scratch) { continue; }
                        unsafe { glUniformMatrix4fv(skin.u_bones, part.palette.len() as c_int, 0, palette_scratch.as_ptr()); }
                        draw(owner_cell, &gpu.chunk, mat, mat.flags & 32 != 0, (part.first_vertex, part.vertex_count), &skin.locs);
                    }
                }
                unsafe {
                    glDisableVertexAttribArray(skin.a_bone_indices as c_uint);
                    glDisableVertexAttribArray(skin.a_bone_weights as c_uint);
                    glUseProgram(program);
                }
            }
            for (mesh_index, mesh) in actor.meshes.iter().enumerate() {
                if skin_prog.is_some() && mesh.gpu_skin().is_some() { continue; }
                let Some(mat) = owner_cell.materials.get(mesh.gpu.material as usize) else { continue };
                if act1_debug && !mesh.bounds_logged.get() {
                    npc_runtime::log_act1_mesh_draw(actor, mesh_index, mesh, &model);
                    mesh.bounds_logged.set(true);
                }
                if let Some(bytes) = mesh.skin_upload_bytes() {
                    let upload_started = Instant::now();
                    unsafe {
                        glBindBuffer(GL_ARRAY_BUFFER, mesh.gpu.vbo);
                        glBufferSubData(GL_ARRAY_BUFFER, 0, bytes.len() as isize, bytes.as_ptr() as *const c_void);
                        glBindBuffer(GL_ARRAY_BUFFER, 0);
                    }
                    skin_frame_us += upload_started.elapsed().as_micros() as u64;
                }
                draw(owner_cell, &mesh.gpu, mat, mat.flags & 32 != 0, (0, mesh.gpu.index_count), &main_locs);
            }
        }
        skin_us_acc += skin_frame_us;
        unsafe { glUniformMatrix4fv(u_mvp, 1, 0, mvp.as_ptr()); glUniform3f(u_cam, cam.pos[0], cam.pos[1], cam.pos[2]); } // c-205
        if let Some(scene) = physics.as_ref() {
            for (transform, chunk) in scene.drawables() {
                let Some(mat) = cell.materials.get(chunk.material as usize) else { continue };
                if mat.flags & 32 == 0 { continue; }
                let model = phys::model_matrix(transform);
                let dyn_mvp = mat4_mul(&mvp, &model);
                unsafe { glUniformMatrix4fv(u_mvp, 1, 0, dyn_mvp.as_ptr()); let lc = cam_local(&model, cam.pos); glUniform3f(u_cam, lc[0], lc[1], lc[2]); } // c-205: fog in object space
                draw(&cell, chunk, mat, true, (0, chunk.index_count), &main_locs);
            }
        }
        unsafe { glUniformMatrix4fv(u_mvp, 1, 0, mvp.as_ptr()); glUniform3f(u_cam, cam.pos[0], cam.pos[1], cam.pos[2]); } // c-205
        unsafe { glDepthMask(1); glDisable(GL_BLEND); }
        translucent_drawn_acc += translucent.len() as u32;
        fog_culled_acc += fog_culled;
        lod_hidden_acc += lod_hidden;
        budget_lod1_acc += budget_lod1;
        for k in 0..6 { class_tris_acc[k] += class_tris[k]; }
        ui_batch.begin();
        if let Some(h) = hud.as_mut() { h.begin(); }
        let hud_inputs = quest_game.as_ref()
            .and_then(|state| state.reference(0x0000_0014))
            .map(|reference| hud_menu::hud_inputs_from_actor_values(&reference.actor_value_layers))
            .or_else(|| hud_menu.as_ref().map(hud_menu::HudMenu::player_inputs));
        if ui_mode == UiMode::None {
            if let Some(menu) = hud_menu.as_mut() {
                while let Some(event) = quest_game.as_mut().filter(|_| message_box.is_none()).and_then(|state| state.pop_hud_message()) {
                match event.kind {
                    game::host::MessageKind::ShowMessage => {
                        let Some(message) = quest_pack.as_ref().and_then(|pack| pack.message(event.form_id)) else {
                            log_line(&format!("HUD message {:08X}: no QPK message entry", event.form_id));
                            continue;
                        };
                        if message.flags & 1 != 0 {
                            // c-359: message box → MessageMenu (one at a time; later ones wait in the queue as in ClearMessageQueueHead).
                            let body = format_hud_message(&message.text, &event.variables, event.variable_count);
                            // c-361 CHOICE: button conditions run with the player as subject (no calling ref is kept with the message event).
                            let (mut labels, mut slots): (Vec<&str>, Vec<i32>) = (Vec::new(), Vec::new());
                            if let (Some(buttons), Some(state)) = (msg_buttons.get(&event.form_id), quest_game.as_ref()) {
                                let world = VitaGameWorld { quests: &state.quests, inv: &inventory, cell_id: 0, bases: actor_bases.as_ref() };
                                for (index, (rows, label)) in buttons.iter().enumerate() {
                                    let mut diag = game::conditions::EvalDiagnostics::default();
                                    if game::conditions::eval_conditions(&world, rows, 0x14, 0x14, 0, &mut diag) { labels.push(label.as_str()); slots.push(index as i32); }
                                }
                            }
                            message_slots = slots;
                            match hud_menu::MessageMenuView::load(DATA_DIR, message.title, &body, &labels) {
                                Ok(mut view) => {
                                    if let Some(renderer) = hud.as_mut() { if let Err(error) = view.open(renderer) { log_line(&format!("message box {:08X}: {error}", event.form_id)); } }
                                    log_line(&format!("message box {:08X}: {} buttons", event.form_id, labels.len()));
                                    message_box = Some(view);
                                    if let Some(state) = quest_game.as_mut() { state.set_menu_mode_open(true); }
                                    break;
                                }
                                Err(error) => log_line(&format!("message box {:08X}: {error}", event.form_id)),
                            }
                            continue;
                        }
                        let text = format_hud_message(&message.text, &event.variables, event.variable_count);
                        menu.queue_message_notification(&text, message.icon_path, message.display_time);
                    }
                    game::host::MessageKind::ObjectiveDisplayed
                    | game::host::MessageKind::ObjectiveCompleted => {
                        let quest_name = hud_menu::quest_added_text(event.quest_id, |quest_id| {
                            quest_pack.as_ref()
                                .and_then(|pack| pack.quest_name(quest_id))
                                .map(str::to_owned)
                        });
                        let objective_text = quest_pack.as_ref()
                            .and_then(|pack| pack.objective_text(event.quest_id, event.objective_id));
                        menu.queue_quest_notification(
                            event.quest_id,
                            quest_name.as_deref(),
                            objective_text,
                            event.kind == game::host::MessageKind::ObjectiveCompleted,
                        );
                    }
                    _ => {}
                    }
                }
            }
        }
        // Door positions are the only current-cell world markers exposed by
        // the baked cell sidecar. Quest-target positions and map-marker
        // discovery state are not yet present in the game data API.
        let mut compass_markers = [hud_menu::HudMarker::default(); 10];
        let mut compass_marker_count = 0usize;
        for door in cell.doors.iter().take(compass_markers.len()) {
            compass_markers[compass_marker_count] = hud_menu::HudMarker {
                position: door.pos,
                kind: hud_menu::HudMarkerKind::Landmark,
                discovered: true,
            };
            compass_marker_count += 1;
        }
        prof.mark(6);
        // c-300 CHOICE (until the 3D machine renders): the LoveTesterMenu page as the prompt line —
        // page 1..7 = actor value 5..11, its value, the points left (summary = page 8).
        let love_tester_prompt = love_tester.as_ref().map(|(machine, special)| {
            let value = machine.page_value_index().map_or(0, |index| special[(index - 5) as usize]);
            format!("{}/8  {}  ({})", machine.state, value, machine.points_left(special))
        });
        let reticle_prompt = if love_tester_prompt.is_some() { love_tester_prompt } else if ui_mode == UiMode::None {
            match look_target {
                Some(LookTarget::Item(index)) => gmst_view.as_ref()
                    .and_then(|view| view.get_string("sTargetTypeTake"))
                    .and_then(|verb| cell_items.get(index).map(|item| hud_menu::reticle_prompt_text(verb, &item.name))),
                Some(LookTarget::Npc(index)) => {
                    let dead = cell_npcs[index].actor_index
                        .and_then(|actor_index| actor_set.actors.get(actor_index))
                        .map(|actor| actor.reference_form_id)
                        .and_then(|reference_id| quest_game.as_ref().and_then(|state| state.dead_reference(reference_id)))
                        .is_some();
                    let target_type = if dead { "sTargetTypeOpen" } else { "sTargetTypeTalk" };
                    gmst_view.as_ref()
                        .and_then(|view| view.get_string(target_type))
                        .map(|verb| hud_menu::reticle_prompt_text(verb, &cell_npcs[index].name))
                }
                Some(LookTarget::Container(index)) => gmst_view.as_ref()
                    .and_then(|view| view.get_string("sTargetTypeOpen"))
                    .map(|verb| hud_menu::reticle_prompt_text(verb, &cell_containers.containers[index].name)),
                Some(LookTarget::Activator(activator)) => gmst_view.as_ref()
                    .and_then(|view| view.get_string("sTargetTypeActivate"))
                    .map(|verb| hud_menu::reticle_prompt_text(verb, &activator.name)),
                Some(LookTarget::Door(door)) => gmst_view.as_ref()
                    .and_then(|view| view.get_string("sTargetTypeOpen")) // c-240: same verb tile as containers (N1)
                    .map(|verb| door_prompt_text(verb, door)),
                None => None,
            }
        } else {
            None
        };
        // Menu assets are acquired once per mode transition, never per frame.
        if menu_assets_mode != ui_mode {
            let old_menu_code = match menu_assets_mode {
                UiMode::None => 0,
                UiMode::Inventory => 1,
                UiMode::Container => 2,
                UiMode::Dialogue => 3,
                UiMode::FastTravel => 4,
            };
            let new_menu_code = match ui_mode {
                UiMode::None => 0,
                UiMode::Inventory => 1,
                UiMode::Container => 2,
                UiMode::Dialogue => 3,
                UiMode::FastTravel => 4,
            };
            if old_menu_code != 0 {
                debug_snapshot::record(
                    debug_snapshot::Category::Hud,
                    debug_snapshot::Code::MenuClose,
                    old_menu_code,
                    0,
                );
            }
            if new_menu_code != 0 {
                debug_snapshot::record(
                    debug_snapshot::Category::Hud,
                    debug_snapshot::Code::MenuOpen,
                    new_menu_code,
                    0,
                );
            }
            if let Some(renderer) = hud.as_mut() {
                match menu_assets_mode {
                    UiMode::Inventory => {
                        if let Some(menu) = inventory_menu_view.as_mut() { menu.close(renderer); }
                    }
                    UiMode::Container => {
                        if let Some(menu) = container_menu_view.as_mut() { menu.close(renderer); }
                    }
                    UiMode::Dialogue => {
                        if let Some(menu) = dialog_menu_view.as_mut() { menu.close(renderer); }
                    }
                    UiMode::None => {}
                    UiMode::FastTravel => {}
                }
                match ui_mode {
                    UiMode::Inventory => {
                        if let Some(menu) = inventory_menu_view.as_mut() {
                            if let Err(error) = menu.open(renderer) { log_line(&format!("inventory VUI: {error}")); }
                            record_pipboy_stage(pipboy_open_started, &mut pipboy_open_stage_us, 4);
                        }
                    }
                    UiMode::Container => {
                        if let Some(menu) = container_menu_view.as_mut() {
                            if let Err(error) = menu.open(renderer) { log_line(&format!("container VUI: {error}")); }
                        }
                    }
                    UiMode::Dialogue => {
                        if let Some(menu) = dialog_menu_view.as_mut() {
                            if let Err(error) = menu.open(renderer) { log_line(&format!("dialog VUI: {error}")); }
                        }
                    }
                    UiMode::None => {}
                    UiMode::FastTravel => {}
                }
            }
            menu_assets_mode = ui_mode;
        }
        let hud_frame = hud_menu::HudFrame {
            camera_yaw: cam.yaw,
            player_pos: feet,
            markers: &compass_markers[..compass_marker_count],
            messages: &[],
            prompt: reticle_prompt.as_deref(),
            landmark_range_squared: None,
            hud_opacity: 1.0,
        };
        if ui_mode != UiMode::Dialogue && ui_mode != UiMode::Inventory && ui_mode != UiMode::Container {
            if let (Some(menu), Some(renderer), Some(inputs)) = (hud_menu.as_mut(), hud.as_mut(), hud_inputs) {
                let stats = menu.frame_with_context(renderer, &inputs, &hud_frame);
                // c-294 SayTo subtitle. CHOICE (until the HUD Subtitles tile from create_info_subtitles
                // is in): centred, ~3/4 down the 960x544 screen, the HUD's font 1.
                if !say_subtitle.is_empty() {
                    renderer.text(&hud::HudText {
                        font: 1, x: 480.0, y: 400.0, text: &say_subtitle, alpha: 1.0,
                        rgb: [255, 255, 255], justify: 2, scale: 1.0,
                    });
                }
                if !hud_menu_reported {
                    log_line(&format!(
                        "hud menu: {} visible tiles drawn, {} image textures missing",
                        stats.tiles_drawn, stats.textures_missing,
                    ));
                    hud_menu_reported = true;
                }
            }
        }
        match ui_mode {
            UiMode::None => {}
            UiMode::Dialogue => {
                let mut dialog_xml_drawn = false;
                if let Some(dlg_table) = active_dialogue_idx.and_then(|i| dialogue_cache.entries.get(i)).map(|e| &e.table) {
                    let mut topic_labels = [""; game::dialogue::MAX_TOPICS];
                    let topic_count = dlg_session.available_topic_count.min(topic_labels.len());
                    for slot in 0..topic_count {
                        topic_labels[slot] = dlg_session.menu_label(dlg_table, slot);
                    }
                    // Keep the text branch active across consecutive response pages.
                    let showing_text = line_timer.is_active()
                        || dlg_session.response_page + 1 < dlg_session.active_response_count(dlg_table);
                    let speaker_text = if showing_text {
                        dlg_session
                            .active_response(dlg_table)
                            .map(|response| dlg_table.response_text(response))
                    } else {
                        None
                    };
                    let actor_name = dialogue_speaker_ref
                        .and_then(|reference| {
                            actor_set.actors.iter().find(|actor| actor.reference_form_id == reference)
                        })
                        .filter(|actor| actor.base_form_id == dlg_table.npc_form_id)
                        .map(|actor| actor.display_name.as_str())
                        .or_else(|| {
                            actor_set
                                .actors
                                .iter()
                                .find(|actor| actor.base_form_id == dlg_table.npc_form_id)
                                .map(|actor| actor.display_name.as_str())
                        })
                        .filter(|name| !name.is_empty());
                    let sidecar_name = cell_npcs
                        .iter()
                        .find(|npc| npc.form_id == dlg_table.npc_form_id)
                        .map(|npc| npc.name.as_str());
                    let view = DialogView {
                        speaker_name: actor_name.or(sidecar_name).unwrap_or(""),
                        speaker_text,
                        topics: &topic_labels[..topic_count],
                        selected: menu_cursor,
                        showing_text,
                    };
                    let frame_result = match (dialog_menu_view.as_mut(), hud.as_mut()) {
                        (Some(menu), Some(renderer)) => Some(menu.frame(renderer, &view)),
                        _ => None,
                    };
                    if let Some(result) = frame_result {
                        match result {
                            Ok(stats) => {
                                dialog_xml_drawn = true;
                                if stats.textures_missing != 0 && !dialog_menu_textures_reported {
                                    log_line(&format!(
                                        "dialog menu: {} image textures missing",
                                        stats.textures_missing,
                                    ));
                                    dialog_menu_textures_reported = true;
                                }
                            }
                            Err(error) => {
                                if !dialog_menu_failed_reported {
                                    log_line(&format!(
                                        "dialog menu: update failed ({error}); using fallback"
                                    ));
                                    dialog_menu_failed_reported = true;
                                }
                                dialog_menu_view = None;
                            }
                        }
                    }
                }
                if !dialog_xml_drawn {
                    ui_batch.push_rect(40.0, 250.0, 880.0, 286.0, [16, 18, 24, 230]);
                    if let Some(dlg_table) = active_dialogue_idx.and_then(|i| dialogue_cache.entries.get(i)).map(|e| &e.table) {
                        let mut opt_y: f32 = 316.0;
                        if let Some(resp) = dlg_session.active_response(dlg_table) {
                            let end = say_wrapped(&mut ui_batch, &mut hud, 1, 56.0, 258.0, 848.0, dlg_table.response_text(resp), [255, 255, 255, 255]);
                            opt_y = opt_y.max(end + 6.0);
                        }
                        // c-166: your options appear only once the NPC has finished speaking (the original hides them meanwhile)
                        // c-167: also "speaking" while more response pages follow (no options flash between lines)
                        let speaking = line_timer.is_active() || dlg_session.response_page + 1 < dlg_session.active_response_count(dlg_table);
                        for slot in 0..if speaking { 0 } else { dlg_session.available_topic_count.min(6) } {
                            let prefix = if slot == menu_cursor { "> " } else { "  " };
                            let col = if slot == menu_cursor { [255, 220, 110, 255] } else { [210, 215, 225, 255] };
                            say(&mut ui_batch, &mut hud, 3, 56.0, opt_y + slot as f32 * 34.0, &format!("{prefix}{}", dlg_session.menu_label(dlg_table, slot)), col); // c-085 prompt (RNAM)
                        }
                    }
                }
            }
            UiMode::Inventory => {
                if pipboy_page != 1 {
                    if let (Some(view), Some(renderer)) = (pipboy_pages[pipboy_page].as_mut(), hud.as_mut()) { view.draw(renderer); }
                } else
                if let (Some(menu), Some(renderer)) = (inventory_menu_view.as_mut(), hud.as_mut()) {
                    let stats = menu.draw(renderer);
                    if pipboy_open_stage_us[5].is_none() {
                        record_pipboy_stage(pipboy_open_started, &mut pipboy_open_stage_us, 5);
                    }
                    if !pipboy_check_reported {
                        log_line(&format!("check pipboy-open tabs={} missing_textures={}", ::ui::inventory_driver::InventoryTab::ALL.len(), stats.textures_missing));
                        pipboy_check_reported = true;
                    }
                    if stats.textures_missing != 0 && !inventory_menu_reported {
                        log_line(&format!("inventory menu: {} image tiles have no loaded texture; icons remain blank", stats.textures_missing));
                        inventory_menu_reported = true;
                    }
                } else {
                    ui_batch.push_rect(120.0, 60.0, 720.0, 120.0, [16, 18, 24, 230]);
                    say(&mut ui_batch, &mut hud, 1, 136.0, 76.0, "INVENTORY MENU UNAVAILABLE", [255, 220, 110, 255]);
                    say(&mut ui_batch, &mut hud, 1, 136.0, 104.0, "Check ui/menus/main/inventory_menu.xml and gmst.gms1", [230, 235, 240, 255]);
                }
            }
            UiMode::FastTravel => {
                if let Some(ft) = fast_travel.as_ref() {
                    const ROWS: usize = 12;
                    ui_batch.push_rect(160.0, 40.0, 640.0, 464.0, [10, 14, 10, 225]);
                    say(&mut ui_batch, &mut hud, 1, 180.0, 50.0, &format!("FAST TRAVEL ({})  X travel  O back  <> page", ft.markers.len()), [255, 220, 110, 255]);
                    let start = ft.window_start(ROWS);
                    for (row, marker) in ft.markers.iter().enumerate().skip(start).take(ROWS) {
                        let selected = row == ft.selected;
                        let col = if selected { [255, 220, 110, 255] } else { [200, 230, 200, 255] };
                        let label = format!("{}{}  [{}]", if selected { "> " } else { "  " }, marker.name, marker.world);
                        say(&mut ui_batch, &mut hud, 1, 180.0, 90.0 + (row - start) as f32 * 34.0, &label, col);
                    }
                }
            }
            UiMode::Container => {
                if let (Some(menu), Some(renderer)) = (container_menu_view.as_mut(), hud.as_mut()) {
                    let stats = menu.draw(renderer);
                    if stats.textures_missing != 0 && !container_menu_reported {
                        log_line(&format!(
                            "container menu: {} image tiles have no loaded texture",
                            stats.textures_missing,
                        ));
                        container_menu_reported = true;
                    }
                } else {
                    ui_batch.push_rect(80.0, 80.0, 800.0, 120.0, [16, 18, 24, 230]);
                    say(&mut ui_batch, &mut hud, 1, 104.0, 96.0, "CONTAINER MENU UNAVAILABLE", [255, 220, 110, 255]);
                    say(&mut ui_batch, &mut hud, 1, 104.0, 124.0, "Check ui/menus/container_menu.xml and ui/container_menu.vui", [230, 235, 240, 255]);
                }
            }
        }
        if let (Some(view), Some(renderer)) = (race_menu.as_mut(), hud.as_mut()) { view.draw(renderer); } // c-355
        if let (Some(view), Some(renderer)) = (tag_menu.as_mut(), hud.as_mut()) { view.draw(renderer); } // c-363
        if let (Some(view), Some(renderer)) = (message_box.as_mut(), hud.as_mut()) { view.draw(renderer); } // c-359
        if let Some(until) = save_notice_until {
            if Instant::now() < until {
                ui_batch.push_rect(390.0, 470.0, 180.0, 44.0, [20, 20, 28, 220]);
                say(&mut ui_batch, &mut hud, 1, 430.0, 474.0, save_notice_text, [240, 240, 245, 255]);
            } else {
                save_notice_until = None;
            }
        }
        ui_batch.flush(960.0, 544.0);
        if let Some(h) = hud.as_mut() { h.flush(960.0, 544.0); }
        if ui_mode == UiMode::Inventory && pipboy_open_stage_us[6].is_none() {
            record_pipboy_stage(pipboy_open_started, &mut pipboy_open_stage_us, 6);
        }

        unsafe {
            submit_ms_acc += frame_start.elapsed().as_secs_f32() * 1000.0;
        }
        if shot_req {
            shot_n += 1;
            let path = format!("ux0:data/fnvhouse/shots/shot_{:03}_{}.bmp", shot_n, cell.name);
            let ok = save_bmp(&path);
            log_line(&format!("SHOT {path} ok={ok} cell={} eye=[{:.1},{:.1},{:.1}] yaw={:.4} pitch={:.4} cull={cull_mode} frustum={frustum_cull} fps={last_fps:.1} mhz={}", cell.name, cam.pos[0], cam.pos[1], cam.pos[2], cam.yaw, cam.pitch, clocks()));
        }
        prof.mark(7);
        unsafe {
            vglSwapBuffers(0);
        }
        if let Some(state) = quest_game.as_mut() {
            let _ = poll_player_name_ime(&mut player_name_ime, &mut player_name, state);
        }
        if ui_mode == UiMode::Inventory {
            if let Some(started) = pipboy_open_started.take() {
                record_pipboy_stage(Some(started), &mut pipboy_open_stage_us, 7);
                let total_ms = started.elapsed().as_secs_f32() * 1000.0;
                log_pipboy_stages(&pipboy_open_stage_us);
                log_line(&format!("pipboy-open ms={total_ms:.1}"));
            }
            if !ui_texture_bytes_reported {
                let bytes = hud.as_ref()
                    .map_or(0, |renderer| renderer.resident_texture_bytes());
                log_line(&format!("ui textures: resident_rgba_bytes={bytes}"));
                ui_texture_bytes_reported = true;
            }
        }
        prof.mark(8);
        frame += 1;
        if frame % 60 == 0 { log_line(&prof.report()); }
        if max_clocks && frame % 300 == 0 && unsafe { scePowerGetArmClockFrequency() } < 444 { set_max_clocks(); } // c-219: re-assert after suspend / governor changes
        fps_frames += 1;
        let frame_ms = frame_start.elapsed().as_secs_f32() * 1000.0;
        if let Some(s) = stream.as_mut() { s.set_last_frame_ms(frame_ms); } // c-340 T4: adaptive upload budget
        if fps_timer.elapsed() >= Duration::from_secs(1) {
            last_fps = fps_frames as f32 / fps_timer.elapsed().as_secs_f32();
            fps_frames = 0;
            fps_timer = Instant::now();
        }
        if frame % 60 == 0 {
            let (draws, tex_binds) = frame_gl_counts();
            let logged_render_size = render_size();
            let res_w = logged_render_size.width;
            let res_h = logged_render_size.height;
            log_line(&format!(
                "frame={frame} fps={last_fps:.1} ms={frame_ms:.1} submit_ms={:.1} chunks={chunks_drawn} tris={tris_drawn} draws={draws} blob_draws={} tex_binds={tex_binds} res={res_w}x{res_h} cull={cull_mode} frustum={frustum_cull} walk={walk} ground={on_ground} move_us={:.0} skin_us={:.0} feet=[{:.0},{:.0},{:.0}] cell={} streamed={} translucent={} fog_culled={} fog_far={} lod_hidden={} budget_lod1={} tris_SMLX_far_none={}/{}/{}/{}/{}/{} vgl_vram={}K mhz={}", submit_ms_acc / 60.0, actor_shadows::frame_draws(), move_us_acc / 60.0, skin_us_acc as f64 / 60.0, feet[0], feet[1], feet[2], cell.name, stream.as_ref().map_or(0, |s| s.cells().count()), translucent_drawn_acc / 60, fog_culled_acc / 60, if fog.enabled { fog.far } else { 0.0 }, lod_hidden_acc / 60, budget_lod1_acc / 60, class_tris_acc[0] / 60, class_tris_acc[1] / 60, class_tris_acc[2] / 60, class_tris_acc[3] / 60, class_tris_acc[4] / 60, class_tris_acc[5] / 60, unsafe { vglMemFree(0) } / 1024, clocks()
            ));
        }
        if frame % 60 == 0 { submit_ms_acc = 0.0; move_us_acc = 0.0; skin_us_acc = 0; translucent_drawn_acc = 0; fog_culled_acc = 0; lod_hidden_acc = 0; budget_lod1_acc = 0; class_tris_acc = [0; 6]; }
    }
    sfx_runtime.stop_all(&voice);
    log_line("=== vita-house exit ===");
}

fn main() {
    // Main-thread stack is tiny — run everything on a large-stack thread.
    let handle = std::thread::Builder::new()
        .stack_size(8 << 20)
        .name("vita-house".into())
        .spawn(real_main)
        .expect("spawn");
    let _ = handle.join();
}


/// c-296: log a repeating per-frame error once (max 32 distinct).
fn log_once_line(seen: &mut Vec<String>, line: String) {
    if seen.len() < 32 && !seen.contains(&line) { log_line(&line); seen.push(line); }
}
