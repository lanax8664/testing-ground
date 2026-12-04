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
mod npc_runtime;
mod nav;
mod skinning;
mod pick;
mod combat;
mod npc_gpu_skin; // H0b part 1: palettes + shader source (not wired yet)
mod autopilot; // G5: input-driven Goodsprings acceptance runner
mod debug_snapshot; // G6: scene snapshot + event ring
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

// c-222 (owner): default stays 960x544 so tests are comparable; lowering it is the owner's choice via resolution.txt
const DEFAULT_RENDER_SIZE: RenderSize = RenderSize {
    width: 960,
    height: 544,
};
const DISPLAY_ASPECT: f32 = 960.0 / 544.0;

static RENDER_WIDTH: AtomicU32 = AtomicU32::new(DEFAULT_RENDER_SIZE.width);
static RENDER_HEIGHT: AtomicU32 = AtomicU32::new(DEFAULT_RENDER_SIZE.height);
static FRAME_GL_DRAWS: AtomicU32 = AtomicU32::new(0);
static FRAME_GL_TEX_BINDS: AtomicU32 = AtomicU32::new(0);
type OpaqueDraw = (f32, u32, u8, u16, i32, i32);
fn sort_opaque_front_to_back(draws: &mut [OpaqueDraw]) {
    draws.sort_unstable_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(&b.3))
    });
}

fn parse_render_size(value: &str) -> RenderSize {
    match value.trim() {
        "960x544" => RenderSize { width: 960, height: 544 },
        "720x408" => RenderSize { width: 720, height: 408 },
        "640x368" => RenderSize { width: 640, height: 368 },
        _ => DEFAULT_RENDER_SIZE,
    }
}

pub(crate) fn render_size() -> RenderSize {
    RenderSize {
        width: RENDER_WIDTH.load(Ordering::Relaxed),
        height: RENDER_HEIGHT.load(Ordering::Relaxed),
    }
}

impl RenderSize {
    pub(crate) fn projection_aspect(self) -> f32 {
        if self.width == 640 && self.height == 368 {
            DISPLAY_ASPECT
        } else {
            self.width as f32 / self.height as f32
        }
    }

    pub(crate) fn map_hud_point(
        self,
        x: f32,
        y: f32,
        logical_w: f32,
        logical_h: f32,
    ) -> [f32; 2] {
        [
            x * self.width as f32 / logical_w,
            y * self.height as f32 / logical_h,
        ]
    }

    pub(crate) fn map_hud_rect(
        self,
        rect: [f32; 4],
        logical_w: f32,
        logical_h: f32,
    ) -> [f32; 4] {
        let top_left = self.map_hud_point(rect[0], rect[1], logical_w, logical_h);
        let bottom_right = self.map_hud_point(
            rect[0] + rect[2],
            rect[1] + rect[3],
            logical_w,
            logical_h,
        );
        [
            top_left[0],
            top_left[1],
            bottom_right[0] - top_left[0],
            bottom_right[1] - top_left[1],
        ]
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
#[cfg(test)]
mod render_size_tests {
    use super::{parse_render_size, sort_opaque_front_to_back, OpaqueDraw, RenderSize, DEFAULT_RENDER_SIZE};
    #[test]
    fn parser_accepts_only_supported_sizes_and_defaults_other_input() {
        assert_eq!(parse_render_size("960x544\n"), RenderSize { width: 960, height: 544 });
        assert_eq!(parse_render_size("720x408"), RenderSize { width: 720, height: 408 });
        assert_eq!(parse_render_size("640x368\r\n"), RenderSize { width: 640, height: 368 });
        assert_eq!(parse_render_size(""), DEFAULT_RENDER_SIZE);
        assert_eq!(parse_render_size("800x450"), DEFAULT_RENDER_SIZE);
        assert_eq!(parse_render_size("720X408"), DEFAULT_RENDER_SIZE);
    }

    #[test]
    fn maps_logical_hud_rectangle_to_720_by_408() {
        let mapped = RenderSize { width: 720, height: 408 }
            .map_hud_rect([120.0, 80.0, 240.0, 160.0], 960.0, 544.0);
        assert_eq!(mapped, [90.0, 60.0, 180.0, 120.0]);
    }
    #[test]
    fn opaque_draws_are_front_to_back_with_texture_ties_and_keep_their_ranges() {
        let mut draws: [OpaqueDraw; 5] = [
            (9.0, 7, 0, 0, 2, 6),
            (2.0, 7, 0, 2, 10, 3),
            (2.0, 3, 0, 1, 4, 9),
            (1.0, 7, 1, 0, 8, 12),
            (4.0, 3, 1, 1, 6, 3),
        ];
        sort_opaque_front_to_back(&mut draws);
        assert_eq!(draws.map(|draw| draw.0), [1.0, 2.0, 2.0, 4.0, 9.0]);
        assert_eq!(draws[1], (2.0, 3, 0, 1, 4, 9));
        assert_eq!(draws[2], (2.0, 7, 0, 2, 10, 3));
        assert_eq!(draws[0], (1.0, 7, 1, 0, 8, 12));
        assert_eq!(draws[3], (4.0, 3, 1, 1, 6, 3));
        assert_eq!(draws[4], (9.0, 7, 0, 0, 2, 6));
    }
}

// ---------------------------------------------------------------------------
// newlib heap — keep modest so vitaGL can claim CDRAM
// ---------------------------------------------------------------------------
// c-219: vita-elf-create needs ~3.5 KiB free between the text and data segments ("Cannot allocate N bytes for SCE data ... segment 1 overlaps"). If it fails again, change this size so the text end lands just past a 4 KiB boundary.
#[used]
static ELF_GAP_PAD: [u8; 6704] = [0; 6704];
// c-220: the export attribute must stay directly on HEAP_SIZE (v74 first build exported the pad array instead → heap 0 → abort before main)
#[used]
#[export_name = "_newlib_heap_size_user"]
static HEAP_SIZE: u32 = 160 << 20; // c-217: 96 → 160 MiB: saloon crashed out of heap (70 MiB in use + physics copy of 92k tris); vitaGL RAM pool had 167 MiB free. Real fix: no duplicate static mesh + free on unload (66B)

// ---------------------------------------------------------------------------
// FFI — vitaGL / GXM / Ctrl / Sysmem
// ---------------------------------------------------------------------------
#[link(name = "vitaGL", kind = "static")]
#[link(name = "SceGxm_stub", kind = "static")]
#[link(name = "SceDisplay_stub", kind = "static")]
#[link(name = "SceCtrl_stub", kind = "static")]
#[link(name = "ScePower_stub", kind = "static")]
#[link(name = "SceSysmem_stub", kind = "static")]
#[link(name = "SceCommonDialog_stub", kind = "static")]
#[link(name = "SceSysmodule_stub", kind = "static")]
#[link(name = "SceLibKernel_stub", kind = "static")]
extern "C" {
    // vitaGL
    fn vglInit(legacy_pool_size: c_int) -> u8;
    fn vglInitExtended(
        legacy_pool_size: c_int,
        width: c_int,
        height: c_int,
        ram_threshold: c_int,
        msaa: c_int,
    ) -> u8;
    fn vglSwapBuffers(has_commondialog: u8);
    fn vglMemFree(kind: c_int) -> usize;

    // GL 1.x / 2.0 subset
    fn glGetError() -> c_uint;
    fn glEnable(cap: c_uint);
    fn glDisable(cap: c_uint);
    fn glClearColor(r: c_float, g: c_float, b: c_float, a: c_float);
    fn glClear(mask: c_uint);
    fn glFinish();
    fn glViewport(x: c_int, y: c_int, w: c_int, h: c_int);
    fn glGenTextures(n: c_int, textures: *mut c_uint);
    fn glBindTexture(target: c_uint, texture: c_uint);
    fn glTexParameteri(target: c_uint, pname: c_uint, param: c_int);
    fn glCompressedTexImage2D(
        target: c_uint,
        level: c_int,
        internalformat: c_uint,
        width: c_int,
        height: c_int,
        border: c_int,
        imageSize: c_int,
        data: *const c_void,
    );
    fn glTexImage2D(
        target: c_uint,
        level: c_int,
        internalformat: c_int,
        width: c_int,
        height: c_int,
        border: c_int,
        format: c_uint,
        type_: c_uint,
        data: *const c_void,
    );
    fn glCreateShader(type_: c_uint) -> c_uint;
    fn glShaderSource(shader: c_uint, count: c_int, string: *const *const c_char, length: *const c_int);
    fn glCompileShader(shader: c_uint);
    fn glGetShaderiv(shader: c_uint, pname: c_uint, params: *mut c_int);
    fn glCreateProgram() -> c_uint;
    fn glAttachShader(program: c_uint, shader: c_uint);
    fn glLinkProgram(program: c_uint);
    fn glProgramBinary(program: c_uint, format: c_uint, binary: *const c_void, length: c_int);
    fn glGetProgramBinary(program: c_uint, buf_size: c_int, length: *mut c_int, format: *mut c_uint, binary: *mut c_void);
    fn glGetProgramiv(program: c_uint, pname: c_uint, params: *mut c_int);
    fn glUseProgram(program: c_uint);
    fn glGetUniformLocation(program: c_uint, name: *const c_char) -> c_int;
    fn glUniformMatrix4fv(location: c_int, count: c_int, transpose: u8, value: *const c_float);
    fn glUniform1i(location: c_int, v0: c_int);
    fn glUniform1f(location: c_int, v0: c_float);
    fn glUniform3f(location: c_int, v0: c_float, v1: c_float, v2: c_float);
    fn glUniform4f(location: c_int, v0: c_float, v1: c_float, v2: c_float, v3: c_float);
    fn glGetAttribLocation(program: c_uint, name: *const c_char) -> c_int;
    fn glEnableVertexAttribArray(index: c_uint);
    fn glVertexAttribPointer(
        index: c_uint,
        size: c_int,
        type_: c_uint,
        normalized: u8,
        stride: c_int,
        pointer: *const c_void,
    );
    fn glDrawElements(mode: c_uint, count: c_int, type_: c_uint, indices: *const c_void);
    fn glReadPixels(x: c_int, y: c_int, w: c_int, h: c_int, format: c_uint, type_: c_uint, data: *mut c_void);
    fn glDepthFunc(func: c_uint);
    fn glDepthMask(flag: u8);
    fn glBlendFunc(sfactor: c_uint, dfactor: c_uint);
    fn glCullFace(mode: c_uint);
    fn glFrontFace(mode: c_uint);
    fn glGenBuffers(n: c_int, buffers: *mut c_uint);
    fn glBindBuffer(target: c_uint, buffer: c_uint);
    fn glBufferData(target: c_uint, size: isize, data: *const c_void, usage: c_uint);
    fn glBufferSubData(target: c_uint, offset: isize, size: isize, data: *const c_void);
    fn glDeleteTextures(n: c_int, textures: *const c_uint);
    fn glDeleteBuffers(n: c_int, buffers: *const c_uint);

    // SceCtrl
    fn sceCtrlPeekBufferPositive(port: c_int, pad_data: *mut SceCtrlData, count: c_int) -> c_int;
    fn scePowerGetArmClockFrequency() -> c_int;
    fn scePowerGetBusClockFrequency() -> c_int;
    fn scePowerGetGpuClockFrequency() -> c_int;
    fn scePowerGetGpuXbarClockFrequency() -> c_int;
    fn scePowerSetArmClockFrequency(freq: c_int) -> c_int; // c-219
    fn scePowerSetBusClockFrequency(freq: c_int) -> c_int;
    fn scePowerSetGpuClockFrequency(freq: c_int) -> c_int;
    fn scePowerSetGpuXbarClockFrequency(freq: c_int) -> c_int;
    fn sceCtrlSetSamplingMode(mode: c_uint) -> c_int;

    // SceSysmem — free memory probe
    fn sceKernelGetFreeMemorySize(info: *mut SceKernelFreeMemorySizeInfo) -> c_int;
}

// GL constants
const GL_DEPTH_TEST: c_uint = 0x0B71;
const GL_BLEND: c_uint = 0x0BE2;
const GL_CULL_FACE: c_uint = 0x0B44;
const GL_TEXTURE_2D: c_uint = 0x0DE1;
const GL_RGBA: c_uint = 0x1908;
const GL_UNSIGNED_BYTE: c_uint = 0x1401;
const GL_UNSIGNED_SHORT: c_uint = 0x1403;
const GL_FLOAT: c_uint = 0x1406;
const GL_ARRAY_BUFFER: c_uint = 0x8892;
const GL_ELEMENT_ARRAY_BUFFER: c_uint = 0x8893;
const GL_STATIC_DRAW: c_uint = 0x88E4;
const GL_CW: c_uint = 0x0900;
const GL_TRIANGLES: c_uint = 0x0004;
const GL_SRC_ALPHA: c_uint = 0x0302;
const GL_ONE_MINUS_SRC_ALPHA: c_uint = 0x0303;
/// c-040: NiAlphaProperty factor enum 0..10 → GL (ONE, ZERO, SRC_COLOR, 1-SRC_COLOR, DST_COLOR, 1-DST_COLOR, SRC_ALPHA,
/// 1-SRC_ALPHA, DST_ALPHA, 1-DST_ALPHA, SRC_ALPHA_SATURATE)
const NIF_TO_GL_BLEND: [c_uint; 11] = [1, 0, 0x0300, 0x0301, 0x0306, 0x0307, 0x0302, 0x0303, 0x0304, 0x0305, 0x0308];
const GL_LESS: c_uint = 0x0201;
const GL_CCW: c_uint = 0x0901;
const GL_BACK: c_uint = 0x0405;
const GL_COLOR_BUFFER_BIT: c_uint = 0x4000;
const GL_DEPTH_BUFFER_BIT: c_uint = 0x0100;
const GL_FRAGMENT_SHADER: c_uint = 0x8B30;
const GL_VERTEX_SHADER: c_uint = 0x8B31;
const GL_COMPILE_STATUS: c_uint = 0x8B81;
const GL_LINK_STATUS: c_uint = 0x8B82;
const GL_TEXTURE_MIN_FILTER: c_uint = 0x2801;
const GL_TEXTURE_MAG_FILTER: c_uint = 0x2800;
const GL_LINEAR: c_int = 0x2601;
const GL_TEXTURE_WRAP_S: c_uint = 0x2802;
const GL_TEXTURE_WRAP_T: c_uint = 0x2803;
const GL_LINEAR_MIPMAP_NEAREST: c_int = 0x2701;
const GL_REPEAT: c_int = 0x2901;
const GL_COMPRESSED_RGBA_S3TC_DXT1_EXT: c_uint = 0x83F1;
const GL_COMPRESSED_RGBA_S3TC_DXT3_EXT: c_uint = 0x83F2;
const GL_COMPRESSED_RGBA_S3TC_DXT5_EXT: c_uint = 0x83F3;
const SCE_GXM_MULTISAMPLE_NONE: c_int = 0;

#[repr(C)]
struct SceCtrlData {
    timeStamp: u64,
    buttons: u32,
    lx: u8,
    ly: u8,
    rx: u8,
    ry: u8,
    reserved: [u8; 16],
}

#[repr(C)]
struct SceKernelFreeMemorySizeInfo {
    size: c_int,         // = 16
    size_user: c_int,    // free USER_RW
    size_cdram: c_int,   // free CDRAM
    size_phycont: c_int, // free PHYCONT
}

// button masks
const SCE_CTRL_SELECT: u32 = 0x00000001;
const SCE_CTRL_TRIANGLE: u32 = 0x00001000;
const SCE_CTRL_START: u32 = 0x00000008;
const SCE_CTRL_LTRIGGER: u32 = 0x00000100;
const SCE_CTRL_RTRIGGER: u32 = 0x00000200;
const SCE_CTRL_CIRCLE: u32 = 0x00002000;
const SCE_CTRL_CROSS: u32 = 0x00004000;
const SCE_CTRL_SQUARE: u32 = 0x00008000;
const SCE_CTRL_UP: u32 = 0x00000010;
const SCE_CTRL_RIGHT: u32 = 0x00000020;
const SCE_CTRL_DOWN: u32 = 0x00000040;
const SCE_CTRL_LEFT: u32 = 0x00000080;
// M-16 walk mode (FNV values: walk 77, run x4 = 308 u/s, jump 64 → v0 = sqrt(2*687*64) ≈ 297; round 10 S-1)
const EYE_HEIGHT: f32 = 112.0;
const RUN_SPEED: f32 = 308.0;
const WALK_SPEED: f32 = 150.0;
const GRAVITY: f32 = 687.0;
const JUMP_V0: f32 = 297.0;

// ---------------------------------------------------------------------------
// Logging
// ---------------------------------------------------------------------------
static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);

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

fn log_init() {
    let dir = Path::new("ux0:data/fnvhouse");
    let _ = fs::create_dir_all(dir);
    let path = dir.join("log.txt");
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(f) => {
            *LOG.lock().unwrap() = Some(f);
            log_line("=== vita-house start (v94: autopilot slice test (autopilot.txt), scene snapshot L+R+Select, Pip-Boy textures resident, dialogue wait diagnostics, idle clips for more NPCs, loading spinner fix, main menu background settings, F2/F5/F7 menus, death + hostility (partial); v93: NPC head + hand meshes placed correctly (anim-check passes), NPC skinning limited to 2 ms/frame with baked-pose fallback (saloon), loading-screen spinner, main menu background fix, quests 426/436; v92: crosshair picking by real object bounds, Pip-Boy tabs + headers, menu textures per menu, container menu, SAV1 quicksave/Continue, NPC packages + sandbox walking on navmesh, NPC CPU skinning (known pose error), quests 421/436, check-lines in the log; v91: HUD tiles placed like the original code, Pip-Boy list + item info positions, dialogue window positions, main menu background, taken items stay taken (saloon), one-read cell loading, 10 more quest commands (questrun 380/436); v90: loading screens + main menu background visible (alpha fix), start menu rows sized, loading screen on Continue, Pip-Boy headers, 15 more quest commands + script fixes (questrun 378/436), NPC skin data (ACT1 v3); v89: doors + containers targetable again (occlusion test stops short of the target), no Button Text placeholder under the prompt, chunks merged per material (Doc house 272 → 119 draws), 9 more quest commands (questrun 372/436), load-step timing log, KF sampler, dialogue line timer; v88: inventory/container menus evaluated with the real settings (S1), remaining HUD placements (S3), dialogue menu layout like DialogMenu (S4), 14 quest commands/functions (S5, S6), fewer texture binds (S7), no targeting through walls (S8); v87: main menu entries + background (R1, R2), load screen kept up during the hold (R3), music streamed from file (R4), outdoor music marker (R5), HUD prompt/subtitles placed like HUDMainMenu::Create (R7), all menu textures resolved, CompleteQuest/RewardKarma/AddItemHealthPercent (questrun 355/436), placed sounds no longer dropped by the random-chance roll unless Play-At-Random; v86: doors targetable again (aim at the door middle, radius reach), NPC talk binding by EditorID again (dialogue camera zoom back), sound start diagnostics per cell, load-screen draw diagnostic; v85: HUD from a retained draw list compiled once from the original XML (P1: ~5 µs per frame on PC instead of ~75); v84: container + door prompts (sTargetTypeOpen), doors open with X instead of walking in, NPC display names, pickup sounds from folders, solid.dds resolved (menu lines/boxes), compass markers fixed, Pip-Boy item buttons per item type; v83: container menu with both lists + leveled-list loot (68A2, 68A3), pickup and Pip-Boy sounds (64F3b), location music with the original closest-marker rule (64E4; music copied only with MUSIC=1), loading screen picked like the original (68B3); v82: main menu loads its real file menus/options/start_menu.xml + baked start_menu.vui (was blank); v81: main menu at start (Continue/New/Quit) + title music (68B2), original loading screens on door transitions (68B1), containers open with X (68A part 1: contents are leveled lists, rolled later), QPK v6 actor levels + 7 script functions (57A3b4), HUD rebuilds draw data only for changed tiles (66C1), Pip-Boy tabs laid out like InitializeTabline (64A5); v80: compass markers on the correct side (clockwise angle), strip back to the game heading; v78: dialogue menu placed by the original safe-zone crop (screen() cropx/cropy = 15, was empty → stuck at the top); v77: HUD notifications + original crosshair prompt (63A2b2), Pip-Boy item stats (64A3), outdoor region ambience (64C3), music baker only (64E part 1, no playback yet); v76: HUD compass ~30x cheaper (tile path index, settings table not re-validated per frame), render default back to 960x544 (resolution.txt opt-in), physics.txt 0 off / 1 on / 2 low, no 10-minute auto-quit, screenshots at the render size; v75: quest tick only touches due quests (67A), sleeping physics ~free + max 2 catch-up steps (67B), 3D at 720x408 by default (ux0:data/fnvhouse/resolution.txt: 960x544|720x408|640x368) + draw counters (67D), CCW backface culling by default (owner), quest pack v5 texts (63A2a), exterior placed sounds (64C2); v74: opt-in full clocks (ux0:data/fnvhouse/maxclocks), HUD re-evaluates only changed tiles (66A), physics borrows the cell collision mesh + old cell released before the next loads (66B), 4 script functions (57A3a), Pip-Boy rows + tabs (64A), original dialog menu (65B2); v73: heap 160 MiB (saloon OOM), quest ticks spread (65A), faces fixed (62A2), Easy Pete streams in, placed sounds baked, compass direction, dialogue camera (65C), item icons (64A2); prof lines = frame times per section; v72: neighbour-cell NPCs stream in with their cell (Easy Pete), placed sounds in interiors, save v2 keeps damaged stats, compass part 1, 14 more script commands, ACT1 v2 + face trace (FNV_ACT1_DEBUG); v71: quest runtime starts on the real QPK (duplicate locals ignored, 64 objectives), HUD stats from gmst.gms1, HUD drawn even without stats; v70 Pip-Boy inventory (hold START), taken items vanish; v69 StartConversation topics; v68 fog in object space; v67 HUD textures + quicksave (SELECT); v62: options stay hidden until the last line ends; v61 dialogue: long lines wrap, options hidden while the NPC speaks (X skips the line), answer choices replace the topic list (branches); v60 prompts + dialogue drawn with the original game fonts (50-C hud.rs, VFN1); v59 outdoor talk list follows the player (3x3 cells); voices baked for every talkable NPC; head parts (eyes/hair/beards) without the 90° bone rotation; v58 every NPC talkable (dialogue tables baked per NPC, loaded on X; 49-C); v57 streaming fills up to 4 nearest existing exterior packs, ready cells no longer count against the 24 MiB budget (49-B); v56 NPC hair/eyebrows/beards/eyes/hats on the head bone (49-A2 parts); v55 interim NPC fix (body raw, head/hands on skeleton, no gore caps); v54 skinned statics (flag) in bind pose; v53 QPK v3 (INFO scripts); v52 streaming worker on cores 1-2, prefetch ring, 3 ms upload budget (42-A); v51 talk spot at shoulder height; v50 NPC heads/hair/eyes (43-A skinned bind pose); v49 no invented far boxes (DUGA fix), cells -18_1 / -19_0 baked; v48 world registry (314k refs, QPK v2); v47 self-test opt-in (ux0:data/fnvhouse/selftest_on); v46 quest-engine self-test; v45 rounds 37-38 compiled in; v44 dialogue responses auto-advance; v43 louder (master 90 %, port 0 dB; v42 was 9 %); v42 mixer 24 kHz BGM port; v41 8-channel mixer; v40 dialogue prompts; v39 NPC voices; v38 UI font; v37 talk/pickup/inventory; v36 PVS removed; 65k triangle budget; v33 shader cache; v30 autopilot; exterior chunks 2048 units (fewer draw calls); v29 far proxies) ===");
        }
        Err(e) => {
            // last resort — nowhere to write
            let _ = e;
        }
    }
}

fn log_line(msg: &str) {
    if let Ok(mut g) = LOG.lock() {
        if let Some(ref mut f) = *g {
            let _ = writeln!(f, "{msg}");
            let _ = f.flush();
        }
    }
}
const PIPBOY_OPEN_STAGES: [&str; 8] = [
    "press", "sound", "inventory", "header", "assets", "first-draw", "flush", "present",
];
fn record_pipboy_stage(
    started: Option<Instant>,
    stages: &mut [Option<u128>; 8],
    index: usize,
) {
    if let Some(started) = started {
        stages[index] = Some(started.elapsed().as_micros());
    }
}
fn log_pipboy_stages(stages: &[Option<u128>; 8]) {
    for (name, elapsed) in PIPBOY_OPEN_STAGES.iter().zip(stages.iter()) {
        if let Some(us) = elapsed {
            log_line(&format!("pipboy-open stage={name} us={us}"));
        }
    }
}
fn play_ui_sfx(audio: &audio::Audio, path: Option<String>) -> Option<usize> {
    let path = path?;
    audio.play_sfx(&path, None, 0.0, 0.0, u8::MAX)
}
fn open_pipboy_audio(
    audio: &audio::Audio,
    sounds: Option<&ui_sounds::UiSounds>,
    hum_slot: &mut Option<usize>,
) {
    if let Some(sounds) = sounds {
        let _ = play_ui_sfx(audio, sounds.pip_boy_access_up());
        if hum_slot.is_none() {
            *hum_slot = sounds.pip_boy_hum().and_then(|path| {
                audio.play_sfx_looping(&path, None, 0.0, 0.0, u8::MAX)
            });
        }
    }
}
fn close_pipboy_audio(
    audio: &audio::Audio,
    sounds: Option<&ui_sounds::UiSounds>,
    hum_slot: &mut Option<usize>,
) {
    if let Some(sounds) = sounds {
        let _ = play_ui_sfx(audio, sounds.pip_boy_access_down());
    }
    if let Some(slot) = hum_slot.take() {
        audio.stop_sfx(slot);
    }
}
fn log_free_mem(tag: &str) {
    let mut info = SceKernelFreeMemorySizeInfo { size: std::mem::size_of::<SceKernelFreeMemorySizeInfo>() as c_int, size_user: 0, size_cdram: 0, size_phycont: 0 };
    let rc = unsafe { sceKernelGetFreeMemorySize(&mut info) };
    // v11: vitaGL takes all CDRAM at init, so the kernel numbers stay flat; vglMemFree shows its own pools (0 VRAM, 1 RAM)
    let (vram, ram) = unsafe { (vglMemFree(0), vglMemFree(1)) };
    log_line(&format!("{tag}: free_mem rc={rc:#x} user={} KiB cdram={} KiB phycont={} KiB | vgl vram={} KiB ram={} KiB", info.size_user / 1024, info.size_cdram / 1024, info.size_phycont / 1024, vram / 1024, ram / 1024));
}

// c-216 probe: newlib heap (96 MiB) usage + per-section frame timing
#[repr(C)]
struct Mallinfo { arena: c_int, ordblks: c_int, smblks: c_int, hblks: c_int, hblkhd: c_int, usmblks: c_int, fsmblks: c_int, uordblks: c_int, fordblks: c_int, keepcost: c_int }
extern "C" { fn mallinfo() -> Mallinfo; }
fn log_heap(tag: &str) {
    let m = unsafe { mallinfo() };
    log_line(&format!("{tag}: heap arena={} KiB in_use={} KiB free_in_arena={} KiB (limit 163840 KiB)", m.arena / 1024, m.uordblks / 1024, m.fordblks / 1024));
}
struct Prof { last: Instant, acc: [u64; 9], frames: u32 }
impl Prof {
    fn new() -> Self { Self { last: Instant::now(), acc: [0; 9], frames: 0 } }
    fn start(&mut self) { self.last = Instant::now(); self.frames += 1; }
    fn mark(&mut self, k: usize) { let now = Instant::now(); self.acc[k] += (now - self.last).as_micros() as u64; self.last = now; }
    fn report(&mut self) -> String {
        const NAMES: [&str; 9] = ["input+stream", "physics", "quests", "npcs", "dialogue+misc", "sfx", "world_draw", "hud+ui", "swap"];
        let n = self.frames.max(1) as u64;
        let mut s = String::from("prof ms/frame:");
        for (i, name) in NAMES.iter().enumerate() { s.push_str(&format!(" {name}={:.1}", self.acc[i] as f64 / n as f64 / 1000.0)); }
        self.acc = [0; 9]; self.frames = 0;
        s
    }
}

// ---------------------------------------------------------------------------
// Math helpers (column-major matrices for GL)
// ---------------------------------------------------------------------------
type Mat4 = [f32; 16];

fn mat4_identity() -> Mat4 {
    [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn mat4_perspective(fovy_deg: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let f = 1.0 / (fovy_deg.to_radians() / 2.0).tan();
    let mut m = [0.0f32; 16];
    m[0] = f / aspect;
    m[5] = f;
    m[10] = (far + near) / (near - far);
    m[11] = -1.0;
    m[14] = (2.0 * far * near) / (near - far);
    m
}

fn mat4_look_at(eye: [f32; 3], center: [f32; 3], up: [f32; 3]) -> Mat4 {
    let mut f = [
        center[0] - eye[0],
        center[1] - eye[1],
        center[2] - eye[2],
    ];
    let len = (f[0] * f[0] + f[1] * f[1] + f[2] * f[2]).sqrt();
    f[0] /= len;
    f[1] /= len;
    f[2] /= len;
    // s = f × up
    let mut s = [
        f[1] * up[2] - f[2] * up[1],
        f[2] * up[0] - f[0] * up[2],
        f[0] * up[1] - f[1] * up[0],
    ];
    let sl = (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt().max(1e-8);
    s[0] /= sl;
    s[1] /= sl;
    s[2] /= sl;
    // u = s × f
    let u = [
        s[1] * f[2] - s[2] * f[1],
        s[2] * f[0] - s[0] * f[2],
        s[0] * f[1] - s[1] * f[0],
    ];
    let mut m = mat4_identity();
    m[0] = s[0];
    m[4] = s[1];
    m[8] = s[2];
    m[1] = u[0];
    m[5] = u[1];
    m[9] = u[2];
    m[2] = -f[0];
    m[6] = -f[1];
    m[10] = -f[2];
    m[12] = -(s[0] * eye[0] + s[1] * eye[1] + s[2] * eye[2]);
    m[13] = -(u[0] * eye[0] + u[1] * eye[1] + u[2] * eye[2]);
    m[14] = f[0] * eye[0] + f[1] * eye[1] + f[2] * eye[2];
    m
}

fn mat4_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut r = [0.0f32; 16];
    for col in 0..4 {
        for row in 0..4 {
            r[col * 4 + row] = a[row] * b[col * 4]
                + a[4 + row] * b[col * 4 + 1]
                + a[8 + row] * b[col * 4 + 2]
                + a[12 + row] * b[col * 4 + 3];
        }
    }
    r
}

// ---------------------------------------------------------------------------
// v10: per-cell GPU resources live in the `cells` crate (round 11); this is its real vitaGL backend
// ---------------------------------------------------------------------------
/// Interleaved vertex in the VBO: pos f32x3 @0, uv f32x2 @12, color u8x4 @20 → 24 bytes (built by cells).
const VSTRIDE: c_int = 24;
const DATA_DIR: &str = "ux0:data/fnvhouse";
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
/// SQUARE cycles through these (all present on the card); doors travel only to packs that exist.
const CELL_CYCLE: [&str; 4] = ["GSDocMitchellHouse", "GSGeneralStore", "GSProspectorSaloonInterior", "WastelandNV_-18_0"];
/// v12: exteriors (pack name "WastelandNV_<gx>_<gy>") get a sky clear colour; interiors a dark one
fn set_clear_for(name: &str) {
    let c = if name.starts_with("WastelandNV") { [0.55, 0.68, 0.85] } else { [0.15, 0.15, 0.2] };
    unsafe { glClearColor(c[0], c[1], c[2], 1.0) }
}

struct VitaGl;
impl VitaGl {
    fn tex_params() {
        unsafe {
            // level 0 only (v5: per-level compressed uploads corrupted vitaGL's heap) → no mip filter
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_REPEAT);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_REPEAT);
        }
    }
    fn err(what: &str) -> Result<(), String> {
        let e = unsafe { glGetError() };
        if e != 0 { Err(format!("{what}: glGetError={e:#x}")) } else { Ok(()) }
    }
}
impl Gl for VitaGl {
    fn gen_texture(&mut self) -> u32 { let mut id = 0; unsafe { glGenTextures(1, &mut id) }; id }
    fn delete_texture(&mut self, id: u32) { unsafe { glDeleteTextures(1, &id) } }
    fn upload_dxt_level0(&mut self, id: u32, fourcc: [u8; 4], w: u32, h: u32, data: &[u8]) -> Result<(), String> {
        let fmt = match &fourcc {
            b"DXT1" => GL_COMPRESSED_RGBA_S3TC_DXT1_EXT,
            b"DXT3" => GL_COMPRESSED_RGBA_S3TC_DXT3_EXT,
            b"DXT5" => GL_COMPRESSED_RGBA_S3TC_DXT5_EXT,
            _ => return Err(format!("texture {id}: unsupported fourcc {fourcc:?}")),
        };
        unsafe {
            count_gl_bind_texture();
            glBindTexture(GL_TEXTURE_2D, id);
            Self::tex_params();
            glCompressedTexImage2D(GL_TEXTURE_2D, 0, fmt, w as c_int, h as c_int, 0, data.len() as c_int, data.as_ptr() as *const c_void);
        }
        Self::err("dxt upload")
    }
    fn upload_rgba(&mut self, id: u32, w: u32, h: u32, data: &[u8]) -> Result<(), String> {
        if data.len() < (w * h * 4) as usize { return Err(format!("texture {id}: short RGBA data")); }
        unsafe {
            count_gl_bind_texture();
            glBindTexture(GL_TEXTURE_2D, id);
            Self::tex_params();
            glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA as c_int, w as c_int, h as c_int, 0, GL_RGBA, GL_UNSIGNED_BYTE, data.as_ptr() as *const c_void);
        }
        Self::err("rgba upload")
    }
    fn gen_buffer(&mut self) -> u32 { let mut id = 0; unsafe { glGenBuffers(1, &mut id) }; id }
    fn delete_buffer(&mut self, id: u32) { unsafe { glDeleteBuffers(1, &id) } }
    fn buffer_data(&mut self, target_is_index: bool, id: u32, bytes: &[u8]) {
        let t = if target_is_index { GL_ELEMENT_ARRAY_BUFFER } else { GL_ARRAY_BUFFER };
        unsafe {
            glBindBuffer(t, id);
            glBufferData(t, bytes.len() as isize, bytes.as_ptr() as *const c_void, GL_STATIC_DRAW);
            glBindBuffer(t, 0);
        }
    }
    fn present_blank_frame(&mut self) {
        unsafe {
            glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
            vglSwapBuffers(0);
        }
    }
}

/// Load a cell, logging timing and free memory around it. None = failed (already rolled back by cells).
fn load_timed(gl: &mut VitaGl, name: &str) -> Option<(Cell, cells::timing::CellLoadTimings, Duration)> {
    load_timed_with_progress(gl, name, &mut || {})
}
fn load_timed_with_progress(
    gl: &mut VitaGl,
    name: &str,
    progress: &mut dyn FnMut(),
) -> Option<(Cell, cells::timing::CellLoadTimings, Duration)> {
    log_free_mem(&format!("before load {name}"));
    let t = cells::timing::StepTimer::start();
    let mut timings = cells::timing::CellLoadTimings::default();
    let r = cells::load_cell_timed(
        gl,
        DATA_DIR,
        name,
        &mut |message: &str| {
            log_line(message);
            progress();
        },
        &mut timings,
    );
    let elapsed = t.elapsed();
    match &r {
        Ok(c) => log_line(&format!("loaded {name}: {} tex, {} chunks in {} ms", c.textures.len(), c.chunks.len(), elapsed.as_millis())),
        Err(e) => log_line(&format!("FAIL load {name}: {e}")),
    }
    log_free_mem(&format!("after load {name}"));
    log_heap(&format!("after load {name}"));
    r.ok().map(|cell| (cell, timings, elapsed))
}
fn load(gl: &mut VitaGl, name: &str) -> Option<Cell> {
    load_timed(gl, name).map(|(cell, _, _)| cell)
}
fn copy_inventory(dst: &mut Inventory, src: &Inventory) {
    dst.slots = src.slots;
    dst.slot_count = src.slot_count;
    dst.picked_refs = src.picked_refs;
    dst.picked_count = src.picked_count;
}

fn safe_saved_cell_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
        })
}
fn quicksave_file_path(quest_dir: &Path) -> std::path::PathBuf {
    quest_dir.join("save").join("quick.sav")
}
fn legacy_quicksave_file_path(quest_dir: &Path) -> std::path::PathBuf {
    quest_dir.join("saves").join("quick.sav")
}
fn current_cell_form_id(cells: &[game::world::WorldCellEntry], cell_name: &str) -> Option<u32> {
    cells.iter()
        .find(|cell| cell.is_interior() && !cell.editor_id().is_empty() && cell.editor_id().eq_ignore_ascii_case(cell_name))
        .map(|cell| cell.form_id())
}
/// Replace the save atomically: a crash while writing `.tmp` leaves the
/// previous `quick.sav` untouched. The temporary file is a sibling so rename
/// stays on the same filesystem.
fn atomic_replace_save(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut temporary_name = path.as_os_str().to_os_string();
    temporary_name.push(".tmp");
    let temporary_path = std::path::PathBuf::from(temporary_name);
    let write_result = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temporary_path)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temporary_path);
        return Err(error);
    }

    if let Err(error) = fs::rename(&temporary_path, path) {
        let _ = fs::remove_file(&temporary_path);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod quicksave_file_tests {
    use super::{atomic_replace_save, current_cell_form_id, quicksave_file_path};
    use game::world::WorldCellEntry;
    use std::fs;
    use std::path::Path;

    #[test]
    fn quicksave_uses_the_requested_single_save_directory() {
        assert_eq!(
            quicksave_file_path(Path::new("ux0:data/fnvhouse")).as_path(),
            Path::new("ux0:data/fnvhouse/save/quick.sav"),
        );
    }

    #[test]
    fn atomic_replace_publishes_the_complete_hand_built_payload() {
        let root = std::env::temp_dir().join(format!("fnv-vita-quicksave-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("quick.sav");
        fs::write(&path, b"SAV1-old").unwrap();
        let payload = b"SAV1\x05\x00\x00\x00hand-built-test-payload";
        atomic_replace_save(&path, payload).unwrap();
        assert_eq!(fs::read(&path).unwrap(), payload);
        assert!(!root.join("quick.sav.tmp").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn current_cell_lookup_matches_editor_ids_without_guessing_exterior_pack_names() {
        let cells = [
            WorldCellEntry::new(0x0000_0123, 0x0000_0100, true, false, "GoodspringsSchoolhouse").unwrap(),
            WorldCellEntry::new(0x0000_0124, 0x0000_0100, false, false, "WastelandNV").unwrap(),
        ];
        assert_eq!(current_cell_form_id(&cells, "GoodspringsSchoolhouse"), Some(0x0000_0123));
        assert_eq!(current_cell_form_id(&cells, "goodspringsschoolhouse"), Some(0x0000_0123));
        assert_eq!(current_cell_form_id(&cells, "WastelandNV"), None);
        assert_eq!(current_cell_form_id(&cells, "WastelandNV_-18_0"), None);
    }
}

fn write_quick_save(
    state: &mut game::host::GameState<'_, '_>,
    inventory: &Inventory,
    extra: &mut game::save::SaveExtra,
    cell_name: &str,
    position: game::host::Vec3,
    rotation: game::host::Vec3,
    play_time_seconds: u64,
    path: &Path,
) -> Result<usize, String> {
    let player_inventory = state
        .player_inventory_mut()
        .ok_or_else(|| "player reference inventory is unavailable".to_owned())?;
    copy_inventory(player_inventory, inventory);
    let previous_cell_id = state.player_cell_id;
    let cell_id = match current_cell_form_id(state.world.refs.cells(), cell_name) {
        Some(cell_id) => cell_id,
        None => {
            log_line(&format!("quicksave: no CELL EditorID match for {cell_name}; retaining player cell FormID {previous_cell_id:#010x}"));
            previous_cell_id
        }
    };
    state.set_player_location(cell_id, position);
    extra.player_position = position;
    extra.player_rotation = rotation;
    extra.current_cell_name.clear();
    extra.current_cell_name.push_str(cell_name);
    extra.play_time_seconds = play_time_seconds;

    let bytes = game::save::save(state, extra);
    let size = bytes.len();
    atomic_replace_save(path, &bytes).map_err(|error| error.to_string())?;
    Ok(size)
}

/// Unload the current cell, show a selected loading screen, then load `name`.
fn switch_with_loading_screen<F: FnMut()>(
    gl: &mut VitaGl,
    cell: Cell,
    name: &str,
    show: &mut F,
) -> Option<(Cell, cells::timing::CellLoadTimings, Duration, Duration)> {
    let t = cells::timing::StepTimer::start();
    let old = cell.name.clone();
    cells::unload_cell(gl, cell);
    let unload_elapsed = t.elapsed();
    log_line(&format!("unloaded {old} in {} ms", unload_elapsed.as_millis()));
    log_free_mem(&format!("after unload {old}"));
    log_heap(&format!("after unload {old}"));
    // unload_cell presents GC_FRAMES blank frames; replace them before the
    // synchronous cell loader starts its texture and geometry uploads.
    show();
    load_timed_with_progress(gl, name, show).map(|(cell, timings, load_elapsed)| {
        (cell, timings, unload_elapsed, load_elapsed)
    })
}

fn wrap_loading_description(renderer: &hud::Hud, text: &str, max_width: f32) -> String {
    let mut output = String::new();
    for source_line in text.lines() {
        let mut line = String::new();
        for word in source_line.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if !line.is_empty() && renderer.text_width(1, &candidate) > max_width {
                if !output.is_empty() { output.push('\n'); }
                output.push_str(&line);
                line.clear();
                line.push_str(word);
            } else {
                line = candidate;
            }
        }
        if !line.is_empty() {
            if !output.is_empty() { output.push('\n'); }
            output.push_str(&line);
        }
    }
    output
}
fn queue_main_menu_background(
    renderer: &mut hud::Hud,
    texture_index: Option<u32>,
    screen: Option<&loadscreen::PreparedLoadScreen>,
    image_ready: bool,
) {
    if !image_ready {
        return;
    }
    let (Some(texture), Some(screen)) = (texture_index, screen) else { return };
    if screen.width == 0 || screen.height == 0 {
        return;
    }
    // The title background covers the complete display; do not letterbox it.
    renderer.quad(&hud::HudQuad {
        texture,
        x: 0.0,
        y: 0.0,
        w: 960.0,
        h: 544.0,
        alpha: 255.0,
        rgb: [255; 3],
    });
}
const LOADING_SPINNER_TEXTURE_PATH: &str = r"Interface\Loading\load_roulette_wheel.dds";
struct LoadingSpinner {
    texture_index: Option<u32>,
    width: f32,
    height: f32,
    ready: bool,
    draw_logged: bool,
}
fn draw_loading_screen(
    hud_renderer: &mut Option<hud::Hud>,
    texture_index: Option<u32>,
    selected: Option<&loadscreen::PreparedLoadScreen>,
    upload_attempted: &mut bool,
    image_ready: &mut bool,
    spinner: &mut LoadingSpinner,
    rotation_radians: f32,
) {
    let Some(renderer) = hud_renderer.as_mut() else { return };
    if selected.is_none() && !spinner.ready {
        return;
    }
    if let Some(screen) = selected {
        if !*upload_attempted {
            *upload_attempted = true;
            if let Some(texture) = texture_index {
                if screen.width != 0 && screen.height != 0 && !screen.rgba.is_empty() {
                    match renderer.update_dynamic_texture(texture, screen.width, screen.height, &screen.rgba) {
                        Ok(()) => { *image_ready = true; log_line(&format!("loadscreen: drawing LSCR {:08X} ({}x{}, texture slot {texture})", screen.form_id, screen.width, screen.height)); } // c-242 diagnostic
                        Err(error) => log_line(&format!("loadscreen texture upload: {error}")),
                    }
                }
            }
        }
    }
    let size = render_size();
    let screen_w = size.width as f32;
    let screen_h = size.height as f32;
    unsafe {
        glClearColor(0.0, 0.0, 0.0, 1.0);
        glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
    }
    renderer.begin();
    if *image_ready {
        if let (Some(texture), Some(screen)) = (texture_index, selected) {
            if screen.width != 0 && screen.height != 0 {
                let scale = (screen_w / screen.width as f32).min(screen_h / screen.height as f32);
                if scale.is_finite() && scale > 0.0 {
                    let width = screen.width as f32 * scale;
                    let height = screen.height as f32 * scale;
                    renderer.quad(&hud::HudQuad {
                        texture,
                        x: (screen_w - width) * 0.5,
                        y: (screen_h - height) * 0.5,
                        w: width,
                        h: height,
                        alpha: 255.0,
                        rgb: [255; 3],
                    });
                }
            }
        }
    }
    // Queue the wheel after the full-screen LSCR image so the image cannot cover it.
    let mut spinner_drawn = false;
    if spinner.ready {
        if let Some(texture) = spinner.texture_index {
            let max_dimension = spinner.width.max(spinner.height).max(1.0);
            let scale = 48.0 / max_dimension;
            let width = spinner.width * scale;
            let height = spinner.height * scale;
            renderer.quad_rotated(&hud::HudQuad {
                texture,
                x: screen_w - 24.0 - width,
                y: 24.0,
                w: width,
                h: height,
                alpha: 255.0,
                rgb: [255; 3],
            }, rotation_radians);
            spinner_drawn = true;
        }
    }
    if let Some(screen) = selected {
        let description = wrap_loading_description(renderer, &screen.text, screen_w - 80.0);
        if !description.is_empty() {
            let line_height = renderer.line_height(1).max(22.0);
            let line_count = description.lines().count() as f32;
            renderer.text(&hud::HudText {
                font: 1,
                x: 40.0,
                y: (screen_h - 24.0 - line_height * line_count).max(16.0),
                text: &description,
                alpha: 255.0,
                rgb: [255; 3],
                justify: 1,
            });
        }
    }
    renderer.flush(screen_w, screen_h);
    if spinner_drawn && !spinner.draw_logged {
        log_line(&format!(
            "loadscreen spinner: drew {}x{} texture slot {}",
            spinner.width as u32,
            spinner.height as u32,
            spinner.texture_index.unwrap_or(0),
        ));
        spinner.draw_logged = true;
    }
    unsafe { vglSwapBuffers(0); }
}
/// Owns the selected screen and its upload state for one cell transition.
/// Both door travel and Continue use this same selection/presentation path.
struct CellLoadingScreen {
    started: Instant,
    selection: Option<loadscreen::LoadScreenSelection>,
    current: Option<loadscreen::PreparedLoadScreen>,
    upload_attempted: bool,
    image_ready: bool,
}

impl CellLoadingScreen {
    fn for_cell(
        runtime: Option<&loadscreen::LoadScreenRuntime>,
        cell_name: &str,
        seed: u64,
        settings: &loadscreen::LoadScreenSettings,
    ) -> Self {
        let started = Instant::now();
        let selection = runtime.map(|runtime| runtime.select_for_cell(cell_name, seed, settings));
        let current = match (runtime, selection.as_ref()) {
            (Some(runtime), Some(selection)) => match runtime.prepare_current(selection) {
                Ok(Some(screen)) => {
                    log_line(&format!(
                        "loadscreen: selected LSCR {:08X} for {cell_name} ({}x{})",
                        screen.form_id, screen.width, screen.height
                    ));
                    Some(screen)
                }
                Ok(None) => {
                    log_line(&format!("loadscreen: no location or generic screen for {cell_name}"));
                    None
                }
                Err(error) => {
                    log_line(&format!("loadscreen: {error}"));
                    None
                }
            },
            _ => None,
        };
        Self {
            started,
            selection,
            current,
            upload_attempted: false,
            image_ready: false,
        }
    }

    fn present(
        &mut self,
        runtime: Option<&loadscreen::LoadScreenRuntime>,
        hud_renderer: &mut Option<hud::Hud>,
        texture_index: Option<u32>,
        spinner: &mut LoadingSpinner,
    ) -> bool {
        if let (Some(runtime), Some(selection)) = (runtime, self.selection.as_mut()) {
            let elapsed_ms = self.started.elapsed().as_millis().min(u64::MAX as u128) as u64;
            if selection.advance_if_due(elapsed_ms) {
                self.current = match runtime.prepare_current(selection) {
                    Ok(screen) => screen,
                    Err(error) => {
                        log_line(&format!("loadscreen: {error}"));
                        None
                    }
                };
                self.upload_attempted = false;
                self.image_ready = false;
            }
        }
        let should_present = (self.current.is_some() || spinner.ready) && hud_renderer.is_some();
        let rotation_radians = self.started.elapsed().as_secs_f32() * 4.0;
        draw_loading_screen(
            hud_renderer,
            texture_index,
            self.current.as_ref(),
            &mut self.upload_attempted,
            &mut self.image_ready,
            spinner,
            rotation_radians,
        );
        should_present
    }
}

/// Unload the current cell (deletes GL objects, presents cells::GC_FRAMES blank frames), then load `name`.
fn switch(gl: &mut VitaGl, cell: Cell, name: &str) -> Option<Cell> {
    let t = Instant::now();
    let old = cell.name.clone();
    cells::unload_cell(gl, cell);
    log_line(&format!("unloaded {old} in {} ms", t.elapsed().as_millis()));
    log_free_mem(&format!("after unload {old}"));
    log_heap(&format!("after unload {old}"));
    load(gl, name)
}

// ---------------------------------------------------------------------------
// Camera
// ---------------------------------------------------------------------------
struct Camera {
    pos: [f32; 3],
    yaw: f32,   // radians, around Z
    pitch: f32, // radians
}

impl Camera {
    fn forward(&self) -> [f32; 3] {
        let cp = self.pitch.cos();
        [
            self.yaw.cos() * cp,
            self.yaw.sin() * cp,
            self.pitch.sin(),
        ]
    }
    fn right(&self) -> [f32; 3] {
        let f = self.forward();
        // Z-up cross
        let len = (f[0] * f[0] + f[1] * f[1]).sqrt().max(1e-8);
        [f[1] / len, -f[0] / len, 0.0]
    }
    fn view_matrix(&self) -> Mat4 {
        let f = self.forward();
        let center = [
            self.pos[0] + f[0],
            self.pos[1] + f[1],
            self.pos[2] + f[2],
        ];
        mat4_look_at(self.pos, center, [0.0, 0.0, 1.0])
    }
}

#[derive(Clone, Copy)]
struct CameraPose {
    pos: [f32; 3],
    yaw: f32,
    pitch: f32,
    fov: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DialogueCameraPhase {
    Idle,
    In,
    Hold,
    Out,
}

/// Fixed-state dialogue camera. The camera position is held during the shot;
/// only yaw, pitch and projection FOV interpolate. `saved` is applied exactly
/// at the end of the zoom-out, avoiding accumulated floating-point drift.
struct DialogueCamera {
    phase: DialogueCameraPhase,
    saved: Option<CameraPose>,
    from: CameraPose,
    to: CameraPose,
    elapsed: f32,
    duration: f32,
}

impl DialogueCamera {
    fn new() -> Self {
        let zero = CameraPose { pos: [0.0; 3], yaw: 0.0, pitch: 0.0, fov: 70.0 };
        Self {
            phase: DialogueCameraPhase::Idle,
            saved: None,
            from: zero,
            to: zero,
            elapsed: 0.0,
            duration: 1.0,
        }
    }

    fn running(&self) -> bool {
        self.phase != DialogueCameraPhase::Idle
    }

    fn restoring(&self) -> bool {
        self.phase == DialogueCameraPhase::Out
    }

    fn pose(camera: &Camera, fov: f32) -> CameraPose {
        CameraPose { pos: camera.pos, yaw: camera.yaw, pitch: camera.pitch, fov }
    }

    fn apply(camera: &mut Camera, fov: &mut f32, pose: CameraPose) {
        camera.pos = pose.pos;
        camera.yaw = pose.yaw;
        camera.pitch = pose.pitch;
        *fov = pose.fov;
    }

    fn begin(&mut self, camera: &Camera, fov: f32, target: [f32; 3], target_fov: f32, seconds: f32) {
        let from = Self::pose(camera, fov);
        let dx = target[0] - camera.pos[0];
        let dy = target[1] - camera.pos[1];
        let dz = target[2] - camera.pos[2];
        let horizontal = (dx * dx + dy * dy).sqrt().max(1.0e-5);
        let to = CameraPose {
            pos: camera.pos,
            yaw: dy.atan2(dx),
            pitch: dz.atan2(horizontal).clamp(-1.48, 1.48),
            fov: target_fov,
        };
        self.saved = Some(from);
        self.from = from;
        self.to = to;
        self.elapsed = 0.0;
        self.duration = seconds.max(0.01);
        self.phase = DialogueCameraPhase::In;
    }

    fn begin_restore(&mut self, camera: &Camera, fov: f32, seconds: f32) {
        if let Some(saved) = self.saved {
            self.from = Self::pose(camera, fov);
            self.to = saved;
            self.elapsed = 0.0;
            self.duration = seconds.max(0.01);
            self.phase = DialogueCameraPhase::Out;
        }
    }

    fn update(&mut self, camera: &mut Camera, fov: &mut f32, dt: f32) {
        if self.phase != DialogueCameraPhase::In && self.phase != DialogueCameraPhase::Out {
            return;
        }
        self.elapsed = (self.elapsed + dt.max(0.0)).min(self.duration);
        let t = (self.elapsed / self.duration).clamp(0.0, 1.0);
        let smooth = t * t * (3.0 - 2.0 * t);
        let angle_delta = |a: f32, b: f32| {
            (b - a + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI
        };
        camera.pos = [
            self.from.pos[0] + (self.to.pos[0] - self.from.pos[0]) * smooth,
            self.from.pos[1] + (self.to.pos[1] - self.from.pos[1]) * smooth,
            self.from.pos[2] + (self.to.pos[2] - self.from.pos[2]) * smooth,
        ];
        camera.yaw = self.from.yaw + angle_delta(self.from.yaw, self.to.yaw) * smooth;
        camera.pitch = self.from.pitch + (self.to.pitch - self.from.pitch) * smooth;
        *fov = self.from.fov + (self.to.fov - self.from.fov) * smooth;
        if t >= 1.0 {
            Self::apply(camera, fov, self.to);
            if self.phase == DialogueCameraPhase::In {
                self.phase = DialogueCameraPhase::Hold;
            } else {
                self.phase = DialogueCameraPhase::Idle;
                self.saved = None;
            }
        }
    }
}

/// Find the actor-local bounds of the head NIF (the head directory), then
/// transform its centre through the actor's current model matrix. No strings
/// or temporary vectors are allocated; this runs only when a conversation
/// starts, not in the frame loop.
fn dialogue_head_target(actor: &npc_runtime::ActorState) -> [f32; 3] {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for mesh in &actor.meshes {
        let is_head_mesh = mesh.source_path
            .split(|c| c == '\\' || c == '/')
            .any(|part| part.eq_ignore_ascii_case("head"));
        if !is_head_mesh { continue; }
        for axis in 0..3 {
            lo[axis] = lo[axis].min(mesh.gpu.aabb_min[axis]);
            hi[axis] = hi[axis].max(mesh.gpu.aabb_max[axis]);
        }
    }
    let local = if lo[0].is_finite() && hi[0].is_finite() {
        [
            (lo[0] + hi[0]) * 0.5,
            (lo[1] + hi[1]) * 0.5,
            (lo[2] + hi[2]) * 0.5,
        ]
    } else {
        // ACT1 has mesh bounds but no distinct head-node point yet.
        [0.0, 0.0, 90.0]
    };
    let model = actor.model_matrix();
    [
        model[0] * local[0] + model[4] * local[1] + model[8] * local[2] + model[12],
        model[1] * local[0] + model[5] * local[1] + model[9] * local[2] + model[13],
        model[2] * local[0] + model[6] * local[1] + model[10] * local[2] + model[14],
    ]
}

fn ini_f32_in_section(text: &str, section: &str, key: &str) -> Option<f32> {
    let mut current_section = "";
    for raw_line in text.lines() {
        let line = raw_line.split(';').next().unwrap_or("").trim();
        if line.is_empty() { continue; }
        if line.starts_with('[') && line.ends_with(']') {
            current_section = &line[1..line.len() - 1];
            continue;
        }
        if !current_section.eq_ignore_ascii_case(section) { continue; }
        let Some((name, value)) = line.split_once('=') else { continue; };
        if name.trim().eq_ignore_ascii_case(key) {
            return value.trim().parse::<f32>().ok();
        }
    }
    None
}
// ---------------------------------------------------------------------------
// Opening sidecars (.items, .dialogue, quests.qst) + look-at + world adapter
// ---------------------------------------------------------------------------
const CHUNK_ITEM: u8 = 4;
const LOOK_MAX_DIST: f32 = 160.0;
const LOOK_COS_20_DEG: f32 = 0.9396926; // cos(20 deg)

#[derive(Clone, Debug)]
struct PlacedItem {
    form_id: u32,
    base_fid: u32,
    kind_code: u8,
    pos: [f32; 3],
    value: i32,
    weight: f32,
    name: String,
    picked: bool,
}

// Inventory's save-backed picked-ref array is deliberately embedded in every
// reference inventory and is capped at 256 entries. Keep a session-wide mirror
// so a full save ledger cannot make a successfully picked world reference respawn
// when its cell's physics/sidecar data is loaded again.
type SessionPickedRefs = std::collections::HashSet<u32>;

fn seed_session_picked_refs(inventory: &Inventory) -> SessionPickedRefs {
    inventory.picked_refs[..inventory.picked_count]
        .iter()
        .copied()
        .collect()
}

/// Record a pick in the session ledger even when the compact save-backed list is full.
/// The return value reports whether the pick also fit in Inventory's save-backed list.
fn remember_picked_item(
    inventory: &mut Inventory,
    session_picked_refs: &mut SessionPickedRefs,
    form_id: u32,
) -> bool {
    if form_id == 0 {
        return false;
    }
    session_picked_refs.insert(form_id);
    inventory.mark_ref_picked_up(form_id)
}

fn apply_session_picked_items(items: &mut [PlacedItem], session_picked_refs: &SessionPickedRefs) {
    for item in items {
        if session_picked_refs.contains(&item.form_id) {
            item.picked = true;
        }
    }
}

fn should_remove_picked_reference(
    form_id: u32,
    world_disabled: bool,
    session_picked_refs: &SessionPickedRefs,
) -> bool {
    world_disabled || session_picked_refs.contains(&form_id)
}

#[cfg(test)]
mod picked_item_reload_tests {
    use super::{
        apply_session_picked_items, remember_picked_item, seed_session_picked_refs,
        should_remove_picked_reference, PlacedItem,
    };
    use game::inventory::{Inventory, MAX_PICKED_REFS};

    fn item(form_id: u32) -> PlacedItem {
        PlacedItem {
            form_id,
            base_fid: 0x0000_1234,
            kind_code: 1,
            pos: [0.0, 0.0, 0.0],
            value: 1,
            weight: 0.1,
            name: "Stimpak".to_owned(),
            picked: false,
        }
    }

    #[test]
    fn picked_item_stays_gone_after_same_cell_reload_when_save_ledger_is_full() {
        let mut inventory = Inventory::new();
        for form_id in 1..=MAX_PICKED_REFS as u32 {
            assert!(inventory.mark_ref_picked_up(form_id));
        }
        let mut session_picked_refs = seed_session_picked_refs(&inventory);
        let picked_form_id = 0x0017_4A8B;
        assert!(!remember_picked_item(
            &mut inventory,
            &mut session_picked_refs,
            picked_form_id,
        ));

        // Recreate the same cell's .items rows exactly as a cell reload does.
        let mut reloaded_items = [item(picked_form_id), item(picked_form_id + 1)];
        apply_session_picked_items(&mut reloaded_items, &session_picked_refs);

        assert!(reloaded_items[0].picked);
        assert!(!reloaded_items[1].picked);
        assert!(should_remove_picked_reference(
            picked_form_id,
            false,
            &session_picked_refs,
        ));
        assert!(!should_remove_picked_reference(
            picked_form_id + 1,
            false,
            &session_picked_refs,
        ));
    }
}

#[derive(Clone, Debug)]
struct NpcTarget {
    form_id: u32,
    pos: [f32; 3],
    edid: String,
    name: String,
    actor_index: Option<usize>,
    pick_initial_position: [f32; 3],
    pick_current_position: [f32; 3],
    pick_initial_rotation: [f32; 3],
    pick_current_rotation: [f32; 3],
    pick_transform_valid: bool,
}
/// Parse one NPC sidecar row. NPCS2 stores `EDID x y z<TAB>display name`;
/// legacy rows contain only `EDID x y z` and use the EDID as the display name.
fn parse_npc_sidecar_line(line: &str, version2: bool) -> Option<(String, String, [f32; 3])> {
    let (coordinates, display_name) = if version2 {
        line.split_once('\t').unwrap_or((line, ""))
    } else {
        (line, "")
    };
    let mut fields = coordinates.split_whitespace();
    let edid = fields.next()?;
    let x = fields.next()?.parse::<f32>().ok()?;
    let y = fields.next()?.parse::<f32>().ok()?;
    let z = fields.next()?.parse::<f32>().ok()?;
    let name = if version2 && !display_name.trim().is_empty() {
        display_name.trim().to_owned()
    } else {
        edid.to_owned()
    };
    Some((edid.to_owned(), name, [x, y, z]))
}
/// c-076: `<cell>.npcs` → current-cell talk targets; accepts NPCS2 and legacy rows.
/// DLG1 is checked for existence here, but parsed only when the player starts talking.
fn load_cell_npcs(cell_name: &str) -> Vec<NpcTarget> {
    let mut out = Vec::new();
    let Ok(txt) = fs::read_to_string(Path::new(DATA_DIR).join(format!("{cell_name}.npcs"))) else { return out };
    let mut lines = txt.lines();
    let version2 = lines.next() == Some("NPCS2");
    if !version2 { lines = txt.lines(); }
    for line in lines {
        let Some((edid, name, [x, y, z])) = parse_npc_sidecar_line(line, version2) else { continue };
        if !Path::new(DATA_DIR).join(format!("{edid}.dialogue")).exists() {
            log_line(&format!("npc {edid}: no dialogue"));
            continue;
        }
        out.push(NpcTarget {
            form_id: 0,
            pos: [x, y, z + 90.0],
            edid,
            name,
            actor_index: None,
            pick_initial_position: [x, y, z],
            pick_current_position: [x, y, z],
            pick_initial_rotation: [0.0; 3],
            pick_current_rotation: [0.0; 3],
            pick_transform_valid: false,
        });
    }
    out
}
#[cfg(test)]
mod npc_sidecar_tests {
    use super::parse_npc_sidecar_line;

    #[test]
    fn npcs2_keeps_dialogue_edid_separate_from_display_name() {
        let (edid, name, pos) = parse_npc_sidecar_line("GSChet 1.0 2.0 3.0\tChet of Goodsprings", true).unwrap();
        assert_eq!(edid, "GSChet");
        assert_eq!(name, "Chet of Goodsprings");
        assert_eq!(pos, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn legacy_npcs_rows_keep_using_the_edid_for_display() {
        let (edid, name, pos) = parse_npc_sidecar_line("GSChet 1.0 2.0 3.0", false).unwrap();
        assert_eq!(edid, "GSChet");
        assert_eq!(name, "GSChet");
        assert_eq!(pos, [1.0, 2.0, 3.0]);
    }
}

const DIALOGUE_CACHE_CAPACITY: usize = 8;
const MAX_PENDING_DIALOGUE_EVENTS: usize = 16;

struct DialogueCacheEntry {
    edid: String,
    table: DialogueTable,
    last_used: u64,
}

/// Fixed-capacity LRU. It is accessed only when a conversation starts, never per frame.
struct DialogueCache {
    entries: Vec<DialogueCacheEntry>,
    clock: u64,
}

impl DialogueCache {
    fn new() -> Self {
        Self { entries: Vec::with_capacity(DIALOGUE_CACHE_CAPACITY), clock: 0 }
    }
    fn clear(&mut self) {
        self.entries.clear();
        self.clock = 0;
    }
    fn load(&mut self, edid: &str) -> Option<usize> {
        self.clock = self.clock.wrapping_add(1);
        let stamp = self.clock;
        if let Some(i) = self.entries.iter().position(|e| e.edid == edid) {
            self.entries[i].last_used = stamp;
            return Some(i);
        }

        let path = Path::new(DATA_DIR).join(format!("{edid}.dialogue"));
        let db = match fs::read(&path) {
            Ok(db) => db,
            Err(e) => { log_line(&format!("npc {edid}: dialogue read failed ({e})")); return None; }
        };
        let mut table = DialogueTable::new();
        if let Err(e) = table.parse_dlg1(&db) {
            log_line(&format!("npc {edid}: bad dialogue ({e})"));
            return None;
        }
        if self.entries.len() == DIALOGUE_CACHE_CAPACITY {
            let oldest = self.entries.iter().enumerate()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(i, _)| i)?;
            self.entries.remove(oldest);
        }
        self.entries.push(DialogueCacheEntry { edid: edid.to_string(), table, last_used: stamp });
        Some(self.entries.len() - 1)
    }
}
/// Load the speaker's DLG1 table and open the supplied topic. The session API
/// performs the engine-style GREETING fallback if the requested topic has no
/// eligible INFO. This runs only when a conversation actually starts.
fn start_topic_dialogue(
    cache: &mut DialogueCache,
    session: &mut DialogueSession,
    edid: &str,
    topic_form_id: u32,
    quests: &QuestLog,
    inventory: &Inventory,
) -> Option<(usize, Option<u32>)> {
    let dialogue_index = cache.load(edid)?;
    let (started, info_said) = {
        let table = &cache.entries.get(dialogue_index)?.table;
        let world = VitaGameWorld { quests, inv: inventory, cell_id: 0 };
        let mut hooks = VitaHooks::default();
        let started = session.start_conversation_with_topic(
            table,
            &world,
            &mut hooks,
            0x14,
            table.npc_form_id,
            topic_form_id,
        );
        (started, hooks.info_said)
    };
    if started { Some((dialogue_index, info_said)) } else { None }
}
#[derive(Clone, Copy, Debug)]
enum LookTarget<'a> {
    Item(usize),
    Container(usize),
    Npc(usize),
    Door(&'a cells::Door),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UiMode {
    None,
    Dialogue,
    Inventory,
    Container,
}
fn format_hud_message(text: &str, variables: &[f64; 9], variable_count: u8) -> String {
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut argument = 0usize;
    let count = usize::from(variable_count).min(variables.len());
    while let Some(character) = chars.next() {
        if character != '%' {
            output.push(character);
            continue;
        }
        if chars.peek() == Some(&'%') {
            chars.next();
            output.push('%');
            continue;
        }
        let mut specifier = String::new();
        while let Some(next) = chars.next() {
            specifier.push(next);
            if matches!(next, 'f' | 'F' | 'g' | 'G' | 'd' | 'i') || specifier.len() >= 8 {
                break;
            }
        }
        if argument < count && matches!(specifier.as_str(), ".0f" | ".0F" | "f" | "F" | "g" | "G" | "d" | "i") {
            let value = variables[argument];
            if specifier == ".0f" || specifier == ".0F" || specifier == "d" || specifier == "i" {
                output.push_str(&format!("{value:.0}"));
            } else {
                output.push_str(&format!("{value}"));
            }
            argument += 1;
        } else {
            output.push('%');
            output.push_str(&specifier);
        }
    }
    output
}

struct VitaGameWorld<'a> {
    quests: &'a QuestLog,
    inv: &'a Inventory,
    cell_id: u32,
}

impl<'a> GameWorld for VitaGameWorld<'a> {
    fn quest_stage(&self, quest_id: u32) -> u8 {
        self.quests.get_stage(quest_id).min(255) as u8
    }
    fn quest_var(&self, quest_id: u32, var_index: u32) -> f32 {
        self.quests
            .get(quest_id)
            .map(|q| q.get_var(var_index as usize))
            .unwrap_or(0.0)
    }
    fn actor_value(&self, _who: u32, _av_code: u32) -> f32 {
        5.0
    }
    fn item_count(&self, _who: u32, item_id: u32) -> i32 {
        self.inv
            .slots[..self.inv.slot_count]
            .iter()
            .find(|s| s.item_id == item_id)
            .map(|s| s.count)
            .unwrap_or(0)
    }
    fn is_sex(&self, _who: u32) -> u8 {
        0
    }
    fn in_cell(&self, _who: u32, cell_id: u32) -> bool {
        self.cell_id == cell_id
    }
    fn is_dead(&self, _who: u32) -> bool {
        false
    }
    fn is_in_faction(&self, _who: u32, _faction_id: u32) -> bool {
        false
    }
    fn random_percent(&self) -> f32 {
        50.0
    }
}
#[derive(Default)]
struct VitaHooks {
    info_said: Option<u32>,
}
impl DialogueHooks for VitaHooks {
    fn on_info_said(&mut self, info_id: u32) {
        self.info_said = Some(info_id);
        log_line(&format!("hook: on_info_said(0x{:08X})", info_id));
    }
    fn on_topic_added(&mut self, topic_id: u32) {
        log_line(&format!("hook: on_topic_added(0x{:08X})", topic_id));
    }
}

/// Execute a QPK INFO Begin/End script against the persistent world state.
/// Locals and references are built only when a dialogue result fires, never per frame.
fn run_qpack_info_result_script(
    state: &mut game::host::GameState<'_, '_>,
    pack: &game::qpack::Qpack<'_>,
    info_id: u32,
    begin: bool,
) -> Result<(), String> {
    let Some(info) = pack.info_scripts(info_id) else { return Ok(()); };
    let script = if begin { info.begin_script() } else { info.end_script() };
    let Some(script) = script else { return Ok(()); };

    let mut references = Vec::with_capacity(script.reference_count());
    for index in 0..script.reference_count() {
        references.push(script.reference_at(index)
            .ok_or_else(|| format!("INFO 0x{info_id:08X}: invalid reference {index}"))?);
    }
    let definitions = script.runtime_locals()
        .map_err(|error| format!("INFO 0x{info_id:08X}: locals: {error:?}"))?;
    let mut locals = game::vm::ScriptLocals::from_definitions(&definitions)
        .map_err(|error| format!("INFO 0x{info_id:08X}: locals: {error:?}"))?;
    let mut commands = game::vm::CommandRegistry::new();
    game::host::register_script_commands(state.command_table(), &mut commands)
        .map_err(|error| format!("INFO 0x{info_id:08X}: command registry: {error:?}"))?;
    let program = game::vm::ScriptProgram {
        form_id: script.form_id,
        code: script.code(),
        references: &references,
    };
    let mut vm = game::vm::ScriptVm::new();
    state.set_active_event(0, None);
    vm.run(&program, &mut locals, state, &mut commands)
        .map(|_| ())
        .map_err(|error| format!("INFO 0x{info_id:08X}: VM: {error:?}"))
}

fn parse_items_sidecar(path: &Path) -> Vec<PlacedItem> {
    let Ok(bytes) = fs::read(path) else { return Vec::new() };
    if bytes.len() < 16 || &bytes[0..4] != b"ITM1" {
        return Vec::new();
    }
    let body_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if 12 + body_len > bytes.len() {
        return Vec::new();
    }
    let body = &bytes[12..12 + body_len];
    let n = u32::from_le_bytes([body[0], body[1], body[2], body[3]]) as usize;
    let entries_start = 4usize;
    let entries_bytes = n.saturating_mul(48);
    if entries_start + entries_bytes + 8 > body.len() {
        return Vec::new();
    }
    let cont_count = u32::from_le_bytes([
        body[entries_start + entries_bytes],
        body[entries_start + entries_bytes + 1],
        body[entries_start + entries_bytes + 2],
        body[entries_start + entries_bytes + 3],
    ]) as usize;
    let str_len_off = entries_start + entries_bytes + 4 + cont_count.saturating_mul(12);
    if str_len_off + 4 > body.len() {
        return Vec::new();
    }
    let str_len = u32::from_le_bytes([
        body[str_len_off],
        body[str_len_off + 1],
        body[str_len_off + 2],
        body[str_len_off + 3],
    ]) as usize;
    let str_off = str_len_off + 4;
    if str_off + str_len > body.len() {
        return Vec::new();
    }
    let strings = &body[str_off..str_off + str_len];
    let mut out = Vec::with_capacity(n.min(256));
    for i in 0..n.min(256) {
        let o = entries_start + i * 48;
        let form_id = u32::from_le_bytes([body[o], body[o + 1], body[o + 2], body[o + 3]]);
        let base_fid = u32::from_le_bytes([body[o + 4], body[o + 5], body[o + 6], body[o + 7]]);
        let kind_code = body[o + 8];
        let px = f32::from_le_bytes([body[o + 12], body[o + 13], body[o + 14], body[o + 15]]);
        let py = f32::from_le_bytes([body[o + 16], body[o + 17], body[o + 18], body[o + 19]]);
        let pz = f32::from_le_bytes([body[o + 20], body[o + 21], body[o + 22], body[o + 23]]);
        let value = i32::from_le_bytes([body[o + 24], body[o + 25], body[o + 26], body[o + 27]]);
        let weight = f32::from_le_bytes([body[o + 28], body[o + 29], body[o + 30], body[o + 31]]);
        let noff = u32::from_le_bytes([body[o + 32], body[o + 33], body[o + 34], body[o + 35]]) as usize;
        let nlen = u32::from_le_bytes([body[o + 36], body[o + 37], body[o + 38], body[o + 39]]) as usize;
        let name = strings.get(noff..noff.saturating_add(nlen)).and_then(|s| std::str::from_utf8(s).ok()).unwrap_or("ITEM").to_string();
        out.push(PlacedItem { form_id, base_fid, kind_code, pos: [px, py, pz], value, weight, name, picked: false });
    }
    out
}
fn parse_container_sidecar(path: &Path) -> game::containers::ContainerTable {
    let Ok(bytes) = fs::read(path) else { return game::containers::ContainerTable::default() };
    match game::containers::ContainerTable::parse(&bytes) {
        Ok(table) => table,
        Err(error) => { log_line(&format!("containers sidecar {}: {error}", path.display())); game::containers::ContainerTable::default() }
    }
}
fn remove_active_corpse_container(
    table: &mut game::containers::ContainerTable,
    active_corpse_ref: &mut Option<u32>,
) {
    let Some(reference_id) = active_corpse_ref.take() else { return; };
    if let Some(index) = table.containers.iter().position(|row| row.ref_form_id == reference_id) {
        table.containers.remove(index);
    }
}
const LOOK_OCCLUSION_CANDIDATES: usize = 4;
fn push_look_candidate<'a>(
    candidates: &mut [Option<(f32, LookTarget<'a>)>; LOOK_OCCLUSION_CANDIDATES],
    dist: f32,
    target: LookTarget<'a>,
) {
    let insert_at = candidates
        .iter()
        .position(|entry| (*entry).map_or(true, |(existing, _)| dist < existing));
    let Some(insert_at) = insert_at else { return; };
    for index in (insert_at + 1..LOOK_OCCLUSION_CANDIDATES).rev() {
        candidates[index] = candidates[index - 1];
    }
    candidates[insert_at] = Some((dist, target));
}

fn find_look_target<'a>(
    cam: &Camera,
    world: Option<&collide::World>,
    items: &[PlacedItem],
    containers: &[game::containers::ContainerRecord],
    npcs: &[NpcTarget],
    doors: &'a [cells::Door],
    pick_table: Option<&pick::PickTable>,
    pick_present: bool,
    pick_length: f32,
) -> Option<LookTarget<'a>> {
    if pick_present {
        let table = pick_table?;
        let direction = cam.forward();
        let hit = table.raycast_map_where(cam.pos, direction, pick_length, |bounds| {
            let index = bounds.index as usize;
            match bounds.kind {
                pick::PICK_KIND_ITEM => items.get(index)
                    .filter(|item| !item.picked && item.kind_code != 9).map(|_| *bounds),
                pick::PICK_KIND_CONTAINER => containers.get(index)
                    .filter(|container| !container.disabled).map(|_| *bounds),
                pick::PICK_KIND_ACTOR => npcs.get(index).map(|target| {
                    if target.pick_transform_valid {
                        pick::transform_actor_box(
                            *bounds,
                            target.pick_initial_position,
                            target.pick_current_position,
                            target.pick_initial_rotation,
                            target.pick_current_rotation,
                        ).unwrap_or(*bounds)
                    } else {
                        *bounds
                    }
                }),
                pick::PICK_KIND_DOOR => doors.get(index).map(|_| *bounds),
                _ => None,
            }
        })?;
        let index = hit.index as usize;
        let target = match hit.kind {
            pick::PICK_KIND_ITEM => Some(LookTarget::Item(index)),
            pick::PICK_KIND_CONTAINER => Some(LookTarget::Container(index)),
            pick::PICK_KIND_ACTOR => Some(LookTarget::Npc(index)),
            pick::PICK_KIND_DOOR => doors.get(index).map(LookTarget::Door),
            _ => None,
        }?;
        let endpoint = [
            hit.point[0] - direction[0] * 2.0,
            hit.point[1] - direction[1] * 2.0,
            hit.point[2] - direction[2] * 2.0,
        ];
        if hit.distance <= 2.0 || world.map_or(true, |collision| !collision.segment_occluded(cam.pos, endpoint)) {
            return Some(target);
        }
        return None;
    }
    let fwd = cam.forward();
    let mut candidates: [Option<(f32, LookTarget<'a>)>; LOOK_OCCLUSION_CANDIDATES] =
        [None; LOOK_OCCLUSION_CANDIDATES];
    for (i, it) in items.iter().enumerate() {
        if it.picked || it.kind_code == 9 { continue; }
        let dx = it.pos[0] - cam.pos[0];
        let dy = it.pos[1] - cam.pos[1];
        let dz = it.pos[2] - cam.pos[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        if dist > 1.0 && dist <= LOOK_MAX_DIST {
            let cos_a = (dx * fwd[0] + dy * fwd[1] + dz * fwd[2]) / dist;
            if cos_a >= LOOK_COS_20_DEG {
                push_look_candidate(&mut candidates, dist, LookTarget::Item(i));
            }
        }
    }
    for (i, container) in containers.iter().enumerate() {
        if container.disabled { continue; }
        let dx = container.pos[0] - cam.pos[0];
        let dy = container.pos[1] - cam.pos[1];
        let dz = container.pos[2] - cam.pos[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        if dist > 1.0 && dist <= LOOK_MAX_DIST {
            let cos_a = (dx * fwd[0] + dy * fwd[1] + dz * fwd[2]) / dist;
            if cos_a >= LOOK_COS_20_DEG {
                push_look_candidate(&mut candidates, dist, LookTarget::Container(i));
            }
        }
    }
    for (i, npc) in npcs.iter().enumerate() {
        let dx = npc.pos[0] - cam.pos[0];
        let dy = npc.pos[1] - cam.pos[1];
        let dz = (npc.pos[2] + 15.0) - cam.pos[2]; // c-134: feet + 90 + 15 = shoulder (~105 u; was +64 = above the head)
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        if dist > 1.0 && dist <= LOOK_MAX_DIST {
            let cos_a = (dx * fwd[0] + dy * fwd[1] + dz * fwd[2]) / dist;
            if cos_a >= LOOK_COS_20_DEG {
                push_look_candidate(&mut candidates, dist, LookTarget::Npc(i));
            }
        }
    }
    for door in doors {
        // c-242: the door marker sits at floor level; aim at the door's middle (≈ chest height) and allow its radius
        // as extra reach, otherwise it was never inside the 20° cone (v84/v85: doors could not be used at all).
        let dx = door.pos[0] - cam.pos[0];
        let dy = door.pos[1] - cam.pos[1];
        let dz = (door.pos[2] + 90.0) - cam.pos[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        if dist > 1.0 && dist <= LOOK_MAX_DIST + door.radius.max(0.0) {
            let cos_a = (dx * fwd[0] + dy * fwd[1] + dz * fwd[2]) / dist;
            if cos_a >= LOOK_COS_20_DEG {
                push_look_candidate(&mut candidates, dist, LookTarget::Door(door));
            }
        }
    }
    for (_, target) in candidates.into_iter().flatten() {
        let endpoint = match target {
            LookTarget::Item(i) => items[i].pos,
            LookTarget::Container(i) => containers[i].pos,
            LookTarget::Npc(i) => [npcs[i].pos[0], npcs[i].pos[1], npcs[i].pos[2] + 15.0],
            LookTarget::Door(door) => [door.pos[0], door.pos[1], door.pos[2] + 90.0],
        };
        // c-245: stop short of the target so its own collision (box lid, door panel, counter) does not hide it (v88: doors and
        // containers stopped working after the occlusion test was added). Margin by kind: doors 70, containers 45, NPCs 30, items 12.
        let margin = match target { LookTarget::Door(_) => 70.0, LookTarget::Container(_) => 45.0, LookTarget::Npc(_) => 30.0, LookTarget::Item(_) => 12.0 };
        let d = [endpoint[0] - cam.pos[0], endpoint[1] - cam.pos[1], endpoint[2] - cam.pos[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let keep = if len > margin { (len - margin) / len } else { 0.0 };
        let endpoint = [cam.pos[0] + d[0] * keep, cam.pos[1] + d[1] * keep, cam.pos[2] + d[2] * keep];
        if keep == 0.0 || world.map_or(true, |collision| !collision.segment_occluded(cam.pos, endpoint)) {
            return Some(target);
        }
    }
    None
}
fn door_prompt_text(verb: &str, door: &cells::Door) -> String {
    hud_menu::reticle_prompt_text(verb, &door.dest_name)
}
/// Ensure every loaded ACT1 NPC has a record-derived GameState reference.
/// Existing references are updated in place, preserving inventory, actor-value
/// damage, and the dead flag across streaming/cell reloads.
fn register_loaded_npc_references(
    state: &mut game::host::GameState<'_, '_>,
    actors: &npc_runtime::ActorSet,
    actor_base_table: Option<&game::actor_values::ActorBaseTable<'_>>,
    actor_value_settings: Option<&game::actor_values::ActorValueSettings>,
) {
    for actor in &actors.actors {
        let reference_id = actor.reference_form_id;
        if reference_id == 0 || actor.base_form_id == 0 {
            continue;
        }
        let cell_id = current_cell_form_id(state.world.refs.cells(), actor.owner_cell.as_str())
            .unwrap_or(state.player_cell_id);
        let position = game::host::Vec3::new(
            actor.position[0], actor.position[1], actor.position[2],
        );
        if !state.register_reference(reference_id, actor.base_form_id, cell_id, position) {
            log_line(&format!(
                "npc reference: GameState capacity rejected {} ({reference_id:08X})",
                actor.base_edid,
            ));
            continue;
        }
        if state.dead_reference(reference_id).is_some()
            || state.reference(reference_id)
                .and_then(|reference| reference.actor_value_layers.base_value(game::actor_values::AV_HEALTH))
                .is_some_and(|health| health.is_finite() && health > 0.0)
        {
            continue;
        }
        let Some(record) = actor_base_table.and_then(|table| table.get(actor.base_form_id)) else {
            log_line(&format!(
                "npc actor values: {} ({reference_id:08X}) missing actors.av1 base {:08X}",
                actor.base_edid, actor.base_form_id,
            ));
            continue;
        };
        let Some(settings) = actor_value_settings else {
            log_line(&format!(
                "npc actor values: {} ({reference_id:08X}) GMST settings unavailable",
                actor.base_edid,
            ));
            continue;
        };
        let values = game::actor_values::derive_base_values(&record, settings);
        if !state.install_actor_base_values(reference_id, actor.base_form_id, &values) {
            log_line(&format!(
                "npc actor values: GameState rejected {} ({reference_id:08X})",
                actor.base_edid,
            ));
        }
    }
}
#[cfg(test)]
mod door_prompt_tests {
    use super::door_prompt_text;

    #[test]
    fn door_prompt_uses_the_destination_full_name() {
        let door = cells::Door {
            form_id: 0x0000_1234,
            pos: [0.0, 0.0, 0.0],
            radius: 80.0,
            dest_cell: "GoodspringsSaloon".to_owned(),
            dest_name: "Goodsprings Saloon".to_owned(),
            dest_pos: [1.0, 2.0, 3.0],
            dest_yaw: 0.0,
        };
        assert_eq!(door_prompt_text("Open", &door), "Open Goodsprings Saloon");
    }
}
// ---------------------------------------------------------------------------
// Main (runs on a large-stack thread)
// ---------------------------------------------------------------------------
fn real_main() {
    log_init();
    run_quest_engine_selftest(); // c-114
    std::panic::set_hook(Box::new(|info| {
        log_line(&format!("PANIC: {info}"));
    }));


    // c-219: the owner tests at the lowest profile 166/83/83/83 on purpose (c-042 target); full clocks only when ux0:data/fnvhouse/maxclocks exists
    let max_clocks = std::path::Path::new("ux0:data/fnvhouse/maxclocks").exists();
    if max_clocks { set_max_clocks(); } else { log_line(&format!("clocks: left as set by the system ({}); create ux0:data/fnvhouse/maxclocks for 444/222", clocks())); }
    let render = fs::read_to_string("ux0:data/fnvhouse/resolution.txt")
        .map(|contents| parse_render_size(&contents))
        .unwrap_or(DEFAULT_RENDER_SIZE);
    RENDER_WIDTH.store(render.width, Ordering::Relaxed);
    RENDER_HEIGHT.store(render.height, Ordering::Relaxed);
    log_line(&format!("render resolution: {}x{}", render.width, render.height));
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
    let Some(mut cell) = load(&mut gl, CELL_CYCLE[cell_idx]) else { return };
    debug_snapshot::record(debug_snapshot::Category::Load, debug_snapshot::Code::CellLoadEnd, debug_snapshot::hash32(&cell.name), 0);
    let mut physics = match phys::load(&mut gl, DATA_DIR, &cell, &mut |m| log_line(m)) {
        Ok(scene) => scene,
        Err(error) => { log_line(&format!("physics load failed: {error}")); None }
    };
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

    let program = unsafe {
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
        prog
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
    let mut scratch = collide::Scratch::new();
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
    let mut quest_first_tick_logged = false;
    let mut quest_tick_slow_log = Instant::now();
    let quicksave_path = quicksave_file_path(quest_dir);
    let legacy_quicksave_path = legacy_quicksave_file_path(quest_dir);
    let has_quicksave = quest_game.is_some()
        && (quicksave_path.is_file() || legacy_quicksave_path.is_file());
    // Share one HUD renderer between StartMenu and gameplay menus.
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
    let title_view = match hud.as_ref() {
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
    let mut title_state = main_menu::MainMenuState::new(has_quicksave);
    let mut title_prev_buttons = 0u32;
    let autopilot_requested = Path::new("ux0:data/fnvhouse/autopilot.txt").is_file();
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
        if autopilot_requested && !title_autopilot_started {
            if title_state.can_continue() { title_state.move_down(); }
            pad.buttons |= SCE_CTRL_CROSS;
            title_autopilot_started = true;
        }
        let buttons = pad.buttons;
        let pressed_up = buttons & SCE_CTRL_UP != 0 && title_prev_buttons & SCE_CTRL_UP == 0;
        let pressed_down = buttons & SCE_CTRL_DOWN != 0 && title_prev_buttons & SCE_CTRL_DOWN == 0;
        let pressed_cross = buttons & SCE_CTRL_CROSS != 0 && title_prev_buttons & SCE_CTRL_CROSS == 0;
        if pressed_up {
            title_state.move_up();
        }
        if pressed_down {
            title_state.move_down();
        }
        if pressed_cross {
            if let Some(action) = title_state.activate() {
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
    let mut cell_items = parse_items_sidecar(&Path::new(DATA_DIR).join(format!("{}.items", cell.name)));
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
    let mut cell_containers = parse_container_sidecar(&Path::new(DATA_DIR).join(format!("{}.containers", cell.name)));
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
    let mut inventory_menu_view = match hud_menu::InventoryMenuView::load(DATA_DIR) {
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
        match hud_menu::ContainerMenuView::load(DATA_DIR) {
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
        match hud_menu::DialogMenuView::load(DATA_DIR) {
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
    let mut line_timer = DialogueLineTimer::new(
        dialog_speech_delay_seconds, notice_text_time_per_character,
    );
    cell_npcs = load_cell_npcs(&cell.name); // c-076
    let mut npc_pick_cells: Vec<(String, usize)> = vec![(cell.name.clone(), 0)];
    actor_set.bind_talk_targets(&mut cell_npcs);
    let mut npc_key: Option<(i32, i32)> = None; // c-162
    // v7: analog sticks report nothing until analog sampling is enabled (v1–v6 never did this)
    let rc = unsafe { sceCtrlSetSamplingMode(1 /* SCE_CTRL_MODE_ANALOG */) };
    log_line(&format!("sceCtrlSetSamplingMode(ANALOG) -> {rc}"));
    log_line("entering main loop");
    // c-063 autopilot (unattended tests): ux0:data/fnvhouse/autopilot.txt, timed from here; deleted-file = normal play
    let mut auto = if autopilot_requested { Vec::new() } else { load_autopilot() };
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
        let mut auto_goto: Option<String> = None;
        let mut auto_quit = false;
        for a in auto.iter_mut() {
            if auto_t < a.start || (a.done && a.end <= a.start) { continue; }
            match &a.act {
                AutoAct::Stick(l) if auto_t < a.end => { pad.lx = l[0]; pad.ly = l[1]; pad.rx = l[2]; pad.ry = l[3]; }
                AutoAct::Goto(c) if !a.done => { auto_goto = Some(c.clone()); a.done = true; }
                AutoAct::Quit if !a.done => { auto_quit = true; a.done = true; }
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
        let buttons = pad.buttons;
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
        let shot_req = walk && !snapshot_active && pressed(SCE_CTRL_RTRIGGER);
        if pressed(SCE_CTRL_TRIANGLE) && ui_mode != UiMode::Container {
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
                let result = match quest_game.as_mut() {
                    Some(state) => write_quick_save(
                        state,
                        &inventory,
                        &mut save_extra,
                        &cell.name,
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
        if let Some(c) = auto_goto.take() { log_line(&format!("autopilot: goto {c}")); travel = Some((c, None)); }
        if pressed(SCE_CTRL_SQUARE) {
            cell_idx = (cell_idx + 1) % CELL_CYCLE.len();
            travel = Some((CELL_CYCLE[cell_idx].to_string(), None));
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
            dlg_session = DialogueSession::new();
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
            cell_items = parse_items_sidecar(&Path::new(DATA_DIR).join(format!("{}.items", cell.name)));
            apply_session_picked_items(&mut cell_items, &session_picked_refs);
            cell_containers = parse_container_sidecar(&Path::new(DATA_DIR).join(format!("{}.containers", cell.name)));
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
            npc_key = None; // c-162: re-evaluate the outdoor ring after a door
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
            scene.step(dt, static_collider, &mut |m: &str| log_line(m));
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
                log_line(&format!("quest-runtime: slow tick {}us", elapsed.as_micros()));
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
            let world = VitaGameWorld { quests: quest_log, inv: &inventory, cell_id: 0 };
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
                                if let Err(error) = run_qpack_info_result_script(state, pack, info_id, true) {
                                    log_line(&format!("quest-runtime: INFO Begin failed: {error}"));
                                }
                                if dlg_session.ended || !dlg_session.active {
                                    pending_info_end = None;
                                    if let Err(error) = run_qpack_info_result_script(state, pack, info_id, false) {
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
                                        if let Err(error) = run_qpack_info_result_script(state, pack, info_id, false) {
                                            log_line(&format!("quest-runtime: INFO End failed: {error}"));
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
                    let name = format!("WastelandNV_{}_{}", here.0 + dx, here.1 + dy);
                    let offset = cell_npcs.len();
                    cell_npcs.extend(load_cell_npcs(&name));
                    npc_pick_cells.push((name, offset));
                } }
                actor_set.bind_talk_targets(&mut cell_npcs);
                log_line(&format!("npcs: {} talk targets around cell {},{}", cell_npcs.len(), here.0, here.1));
            }
        } else if ext_key(&cell.name).is_none() {
            npc_key = None;
        }
        actor_set.update_talk_targets(&mut cell_npcs);
        let look_target = if ui_mode == UiMode::None {
            if let Some(error) = pick_cache.load_for_cells(Path::new(DATA_DIR), &cell.name, &npc_pick_cells) {
                log_line(&error);
            }
            find_look_target(
                &cam,
                cell.world.as_ref(),
                &cell_items,
                &cell_containers.containers,
                &cell_npcs,
                &cell.doors,
                pick_cache.table(),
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
                                            if let Err(error) = run_qpack_info_result_script(state, pack, info_id, false) {
                                                log_line(&format!("quest-runtime: INFO End failed: {error}"));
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
                                let gw = VitaGameWorld { quests: quest_log, inv: &inventory, cell_id: 0 };
                                let mut hooks = VitaHooks::default();
                                let _ = dlg_session.choose_menu_slot(dlg_table, menu_cursor, &gw, &mut hooks, 0x14, dlg_table.npc_form_id);
                                hooks.info_said
                            };
                            if let Some(info_id) = info_said {
                                pending_info_end = Some(info_id);
                                if let (Some(pack), Some(state)) = (quest_pack.as_ref(), quest_game.as_mut()) {
                                    if let Err(error) = run_qpack_info_result_script(state, pack, info_id, true) {
                                        log_line(&format!("quest-runtime: INFO Begin failed: {error}"));
                                    }
                                    if dlg_session.ended || !dlg_session.active {
                                        pending_info_end = None;
                                        if let Err(error) = run_qpack_info_result_script(state, pack, info_id, false) {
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
                            if let Some(dlg_idx) = dialogue_cache.load(&cell_npcs[idx].edid) {
                                if let Some(dlg_table) = dialogue_cache.entries.get(dlg_idx).map(|e| &e.table) {
                                    let npc_form_id = dlg_table.npc_form_id;
                                    cell_npcs[idx].form_id = npc_form_id;
                                    let (started, info_said) = {
                                        let quest_log = quest_game.as_ref().map(|state| &state.quests).unwrap_or(&quests);
                                        let gw = VitaGameWorld { quests: quest_log, inv: &inventory, cell_id: 0 };
                                        let mut hooks = VitaHooks::default();
                                        let started = dlg_session.start_conversation(dlg_table, &gw, &mut hooks, 0x14, cell_npcs[idx].form_id);
                                        (started, hooks.info_said)
                                    };
                                    if started {
                                        if let Some(info_id) = info_said {
                                            pending_info_end = Some(info_id);
                                            if let (Some(pack), Some(state)) = (quest_pack.as_ref(), quest_game.as_mut()) {
                                                if let Err(error) = run_qpack_info_result_script(state, pack, info_id, true) {
                                                    log_line(&format!("quest-runtime: INFO Begin failed: {error}"));
                                                }
                                                if dlg_session.ended || !dlg_session.active {
                                                    pending_info_end = None;
                                                    if let Err(error) = run_qpack_info_result_script(state, pack, info_id, false) {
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
                    if Path::new(DATA_DIR).join(format!("{dest}.vpak")).exists() {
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
            if let Some(w) = w_here {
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
                let r = w.move_capsule_scratch(&capsule, feet, [dx, dy, vz * dt], on_ground, &move_params, &mut scratch);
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
        prev_buttons = buttons;
        // Listener state is read by the mixer for the next output grain.
        voice.set_listener(cam.pos, cam.yaw);
        // c-217 (61B2, lost when 64C was applied over it): streamed cells load their ACT1 actors too
        let stream_upload_elapsed = if let Some(s) = stream.as_mut() {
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
        let mut bound_texture: Option<u32> = None;
        let mut cull_enabled: Option<bool> = None;
        let mut front_face: Option<c_uint> = None;
        let mut cull_face_initialized = false;
        let mut draw = |dc: &Cell, ch: &cells::GpuChunk, mat: &vpak::MaterialEntry, pass_b: bool, range: (i32, i32)| unsafe {
            let tex_id = if mat.diffuse_tex != u32::MAX { dc.textures.get(mat.diffuse_tex as usize).copied().unwrap_or(0) } else { 0 };
            let alpha_test = (mat.flags & 1) != 0;
            let alpha_blend = (mat.flags & 2) != 0;
            let two_sided = (mat.flags & 4) != 0;
            let depth_test = (mat.flags & (1 << 6)) == 0;
            let depth_write = (mat.flags & (1 << 7)) == 0;
            if depth_test { glEnable(GL_DEPTH_TEST); } else { glDisable(GL_DEPTH_TEST); }
            glUniform1f(u_resist, chunk_resist(ch, &fog));
            if bound_texture != Some(tex_id) {
                count_gl_bind_texture();
                glBindTexture(GL_TEXTURE_2D, tex_id);
                bound_texture = Some(tex_id);
            }
            // v18: blended materials discard nearly transparent texels (ref 8/255) so they do not hide what is behind them
            let (at, aref) = if alpha_blend && !alpha_test { (true, 8.0 / 255.0) } else { (alpha_test, mat.alpha_ref as f32 / 255.0) };
            glUniform1i(u_alpha_test, if at { 1 } else { 0 });
            glUniform1f(u_alpha_ref, aref);
            if pass_b {
                glEnable(GL_BLEND);
                let src = NIF_TO_GL_BLEND.get(((mat.flags >> 8) & 15) as usize).copied().unwrap_or(GL_SRC_ALPHA);
                let dst = NIF_TO_GL_BLEND.get(((mat.flags >> 12) & 15) as usize).copied().unwrap_or(GL_ONE_MINUS_SRC_ALPHA);
                glBlendFunc(src, dst);
                glDepthMask(if depth_write { 1 } else { 0 });
            } else if alpha_blend {
                glEnable(GL_BLEND);
                glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);
                glDepthMask(if depth_write { 1 } else { 0 });
            } else {
                glDisable(GL_BLEND);
                glDepthMask(if depth_write { 1 } else { 0 });
            }
            // v2: cull_mode 0 = off (default), 1 = front CW (D3D convention), 2 = front CCW; TRIANGLE cycles
            let want_cull = !two_sided && cull_mode != 0;
            if cull_enabled != Some(want_cull) {
                if want_cull { glEnable(GL_CULL_FACE); } else { glDisable(GL_CULL_FACE); }
                cull_enabled = Some(want_cull);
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
            glBindBuffer(GL_ARRAY_BUFFER, ch.vbo);
            glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, ch.ibo);
            if a_pos >= 0 {
                glEnableVertexAttribArray(a_pos as c_uint);
                glVertexAttribPointer(a_pos as c_uint, 3, GL_FLOAT, 0, VSTRIDE, 0 as *const c_void);
            }
            if a_uv >= 0 {
                glEnableVertexAttribArray(a_uv as c_uint);
                glVertexAttribPointer(a_uv as c_uint, 2, GL_FLOAT, 0, VSTRIDE, 12 as *const c_void);
            }
            if a_col >= 0 {
                glEnableVertexAttribArray(a_col as c_uint);
                glVertexAttribPointer(a_col as c_uint, 4, GL_UNSIGNED_BYTE, 1, VSTRIDE, 20 as *const c_void);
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
            for (ci, ch) in dc.chunks.iter().enumerate() {
                if (ch.flags & CHUNK_ITEM) != 0 {
                    if let Some(it) = cell_items.get(ch.far_group as usize) {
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
            draw(dc, ch, mat, false, range);
        }
        opaque_q.clear();
        // Dynamic meshes share the cell's material/texture table and vertex layout,
        // but their model matrix comes from the physics world every frame.
        if let Some(scene) = physics.as_ref() {
            for (transform, chunk) in scene.drawables() {
                let Some(mat) = cell.materials.get(chunk.material as usize) else { continue };
                if mat.flags & 32 != 0 { continue; }
                let model = phys::model_matrix(transform);
                let dyn_mvp = mat4_mul(&mvp, &model);
                unsafe { glUniformMatrix4fv(u_mvp, 1, 0, dyn_mvp.as_ptr()); let lc = cam_local(&model, cam.pos); glUniform3f(u_cam, lc[0], lc[1], lc[2]); } // c-205: fog in object space
                draw(&cell, chunk, mat, false, (0, chunk.index_count));
            }
        }
        unsafe { glUniformMatrix4fv(u_mvp, 1, 0, mvp.as_ptr()); glUniform3f(u_cam, cam.pos[0], cam.pos[1], cam.pos[2]); } // c-205
        translucent.sort_back_to_front(cam.pos);
        for it in translucent.as_slice() {
            let Some(dc) = dcells[it.cell_slot as usize] else { continue };
            let Some(ch) = dc.chunks.get(it.chunk_index as usize) else { continue };
            let Some(mat) = dc.materials.get(ch.material as usize) else { continue };
            let Some(range) = lod_pick(ch, cam.pos) else { continue };
            draw(dc, ch, mat, true, range);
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
            unsafe { glUniformMatrix4fv(u_mvp, 1, 0, actor_mvp.as_ptr()); let lc = cam_local(&model, cam.pos); glUniform3f(u_cam, lc[0], lc[1], lc[2]); } // c-205: fog in object space
            for (mesh_index, mesh) in actor.meshes.iter().enumerate() {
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
                draw(owner_cell, &mesh.gpu, mat, mat.flags & 32 != 0, (0, mesh.gpu.index_count));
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
                draw(&cell, chunk, mat, true, (0, chunk.index_count));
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
                while let Some(event) = quest_game.as_mut().and_then(|state| state.pop_hud_message()) {
                match event.kind {
                    game::host::MessageKind::ShowMessage => {
                        let Some(message) = quest_pack.as_ref().and_then(|pack| pack.message(event.form_id)) else {
                            log_line(&format!("HUD message {:08X}: no QPK message entry", event.form_id));
                            continue;
                        };
                        if message.flags & 1 != 0 {
                            log_line(&format!("HUD message {:08X}: message-box flag set; skipped", event.form_id));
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
        let reticle_prompt = if ui_mode == UiMode::None {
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
            };
            let new_menu_code = match ui_mode {
                UiMode::None => 0,
                UiMode::Inventory => 1,
                UiMode::Container => 2,
                UiMode::Dialogue => 3,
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
                "frame={frame} fps={last_fps:.1} ms={frame_ms:.1} submit_ms={:.1} chunks={chunks_drawn} tris={tris_drawn} draws={draws} tex_binds={tex_binds} res={res_w}x{res_h} cull={cull_mode} frustum={frustum_cull} walk={walk} ground={on_ground} move_us={:.0} skin_us={:.0} feet=[{:.0},{:.0},{:.0}] cell={} streamed={} translucent={} fog_culled={} fog_far={} lod_hidden={} budget_lod1={} tris_SMLX_far_none={}/{}/{}/{}/{}/{} vgl_vram={}K mhz={}", submit_ms_acc / 60.0, move_us_acc / 60.0, skin_us_acc as f64 / 60.0, feet[0], feet[1], feet[2], cell.name, stream.as_ref().map_or(0, |s| s.cells().count()), translucent_drawn_acc / 60, fog_culled_acc / 60, if fog.enabled { fog.far } else { 0.0 }, lod_hidden_acc / 60, budget_lod1_acc / 60, class_tris_acc[0] / 60, class_tris_acc[1] / 60, class_tris_acc[2] / 60, class_tris_acc[3] / 60, class_tris_acc[4] / 60, class_tris_acc[5] / 60, unsafe { vglMemFree(0) } / 1024, clocks()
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

/// v16: read the back buffer (before swap) and write a 24-bit BMP. Allocates 2 MB once per shot (debug only; owner-triggered).
#[allow(non_snake_case)]
fn save_bmp(path: &str) -> bool {
    let size = render_size(); // c-222: shots were scrambled at 720x408
    let (W, H) = (size.width as usize, size.height as usize);
    let mut rgba = vec![0u8; W * H * 4];
    unsafe { glReadPixels(0, 0, W as c_int, H as c_int, GL_RGBA, GL_UNSIGNED_BYTE, rgba.as_mut_ptr() as *mut c_void) };
    let img = W * H * 3; // 960*3 is a multiple of 4: no row padding
    let mut out = Vec::with_capacity(54 + img);
    out.extend_from_slice(b"BM");
    for v in [(54 + img) as u32, 0, 54, 40, W as u32, H as u32] { out.extend_from_slice(&v.to_le_bytes()); }
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    for v in [0u32, img as u32, 2835, 2835, 0, 0] { out.extend_from_slice(&v.to_le_bytes()); }
    // GL rows start at the bottom, as BMP rows do
    for p in rgba.chunks_exact(4) { out.extend_from_slice(&[p[2], p[1], p[0]]); }
    let _ = std::fs::create_dir_all("ux0:data/fnvhouse/shots");
    std::fs::write(path, &out).is_ok()
}

/// v19: current clocks in MHz as "cpu/gpu/bus/xbar" (owner's clock plugin changes them; thunder: log clocks next to fps).
fn set_max_clocks() {
    let rc = unsafe { [scePowerSetArmClockFrequency(444), scePowerSetBusClockFrequency(222), scePowerSetGpuClockFrequency(222), scePowerSetGpuXbarClockFrequency(166)] };
    log_line(&format!("clocks: set 444/222/222/166 rc={rc:?} now={}", clocks()));
}
fn clocks() -> String {
    let (a, g, b, x) = unsafe { (scePowerGetArmClockFrequency(), scePowerGetGpuClockFrequency(), scePowerGetBusClockFrequency(), scePowerGetGpuXbarClockFrequency()) };
    format!("{a}/{g}/{b}/{x}")
}

/// v20: "WastelandNV_<gx>_<gy>" → (gx, gy); no allocation (called per frame).
fn ext_key(name: &str) -> Option<(i32, i32)> {
    let (a, b) = name.strip_prefix("WastelandNV_")?.split_once('_')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

/// v20: outdoors → keep a streamer for the neighbours (excluding the door-entry cell we already hold); indoors → drop it.
fn sync_stream(gl: &mut VitaGl, stream: &mut Option<cells::stream::ExteriorStreamer>, name: &str) {
    match ext_key(name) {
        Some(k) => {
            let s = stream.get_or_insert_with(|| {
                log_line("stream: start (predictive neighbour ring, worker thread)");
                cells::stream::ExteriorStreamer::new(DATA_DIR, "WastelandNV", 4, Box::new(cells::VpakDecoder))
            });
            s.set_exclude(Some(k));
        }
        None => {
            if let Some(mut s) = stream.take() {
                s.unload_all(gl);
                log_line("stream: stopped (indoors), all streamed cells unloaded");
            }
            log_heap("stream: after streamed CPU/GPU cells and worker dropped");
        }
    }
}

/// v21: load-screen-aware hold after a door into an exterior. Feed the streamer
/// its upload budget and let `present` draw the selected loading screen each frame.
fn loading_hold<F>(
    gl: &mut VitaGl,
    s: &mut cells::stream::ExteriorStreamer,
    feet: [f32; 3],
    name: &str,
    present: &mut F,
)
where
    F: FnMut() -> bool,
{
    let t0 = Instant::now();
    let mut frames = 0u32;
    unsafe { glClearColor(0.05, 0.05, 0.05, 1.0); }
    loop {
        if t0.elapsed().as_secs() >= 20 { break; }
        s.update(gl, feet, cells::stream::StreamBudget { max_chunks: 64, max_textures: 32 }, &mut |m: &str| log_line(m));
        // `update` rebuilds the wanted ring for `feet`; only now is `settled`
        // meaningful for the destination rather than the previous cell.
        let settled = s.settled();
        if !present() {
            unsafe {
                glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
                vglSwapBuffers(0);
            }
        }
        frames += 1;
        // Present at least one frame after refreshing the wanted ring, even
        // when the new ring was already ready or contains no existing packs.
        if settled { break; }
    }
    set_clear_for(name);
    log_line(&format!("loading hold: {} ms, {frames} frames, settled={}, streamed={}", t0.elapsed().as_millis(), s.settled(), s.cells().count()));
}

/// v23 fog settings, read from `<DATA_DIR>/WastelandNV.fog` (baked by `fnv-bake fog`, editable on the card).
/// The game's clear weather has far = 200 000 (no real fog on PC), so the Vita distances are our own: `vita_far`.
struct FogCfg { near: f32, far: f32, color: [f32; 3], big_radius: f32, big_resist: f32, dark_floor: f32, enabled: bool }

fn load_fog(path: &str) -> FogCfg {
    let mut f = FogCfg { near: 2450.0, far: 7000.0, color: [0.59, 0.66, 0.75], big_radius: 1200.0, big_resist: 0.6, dark_floor: 0.45, enabled: true };
    let Ok(text) = fs::read_to_string(path) else { log_line(&format!("fog: no {path}, defaults")); return f };
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (Some(k), Some(v)) = (it.next(), it.next()) else { continue };
        let x: f32 = v.parse().unwrap_or(f32::NAN);
        if !x.is_finite() { continue; }
        match k {
            "vita_far" => { f.far = x.clamp(1500.0, 20000.0); f.near = f.far * 0.35; }
            "vita_near" => f.near = x.max(0.0),
            "color" => {
                let g: Vec<f32> = line.split_whitespace().skip(1).filter_map(|s| s.parse().ok()).collect();
                if g.len() == 3 { f.color = [g[0], g[1], g[2]]; }
            }
            "big_chunk_radius" => f.big_radius = x,
            "big_chunk_resist" => f.big_resist = x.clamp(0.1, 1.0),
            "dark_floor" => f.dark_floor = x.clamp(0.0, 1.0),
            "enabled" => f.enabled = x != 0.0,
            _ => {}
        }
    }
    f
}

/// Big chunks (radius ≥ big_radius) fade slower, so building silhouettes stay faintly visible (owner wish (a)).
fn chunk_resist(ch: &cells::GpuChunk, fog: &FogCfg) -> f32 {
    let (ex, ey, ez) = (ch.aabb_max[0] - ch.aabb_min[0], ch.aabb_max[1] - ch.aabb_min[1], ch.aabb_max[2] - ch.aabb_min[2]);
    let r = 0.5 * (ex * ex + ey * ey + ez * ez).sqrt();
    if r >= fog.big_radius { fog.big_resist } else { 1.0 - (1.0 - fog.big_resist) * (r / fog.big_radius) * (r / fog.big_radius) }
}

/// A chunk whose nearest point is beyond the distance where the fog is ≥ 98 % opaque for it is not drawn (performance).
fn fog_hidden(ch: &cells::GpuChunk, cam: [f32; 3], fog: &FogCfg) -> bool {
    let c = [(ch.aabb_min[0] + ch.aabb_max[0]) * 0.5, (ch.aabb_min[1] + ch.aabb_max[1]) * 0.5, (ch.aabb_min[2] + ch.aabb_max[2]) * 0.5];
    let (ex, ey, ez) = (ch.aabb_max[0] - ch.aabb_min[0], ch.aabb_max[1] - ch.aabb_min[1], ch.aabb_max[2] - ch.aabb_min[2]);
    let r = 0.5 * (ex * ex + ey * ey + ez * ez).sqrt();
    let d = ((c[0] - cam[0]).powi(2) + (c[1] - cam[1]).powi(2) + (c[2] - cam[2]).powi(2)).sqrt() - r;
    let reach = fog.near + (fog.far - fog.near) / chunk_resist(ch, fog);
    d > reach * 1.05
}

/// c-053 (round 18 design): distance thresholds per size class (units): (LOD0 → LOD1, LOD1 → hidden / far tier).
const LOD_T: [(f32, f32); 4] = [(700.0, 1600.0), (1200.0, 2800.0), (2000.0, 4500.0), (2500.0, 4000.0)];

/// Tier with ±5 % hysteresis: 0 LOD0, 1 LOD1, 2 hidden. Can move several steps in one call (teleports, doors).
fn lod_tier(state: u8, d: f32, t1: f32, t2: f32) -> u8 {
    let mut s = state;
    if s == 0 && d > t1 * 1.05 { s = 1; }
    if s == 1 && d > t2 * 1.05 { s = 2; }
    if s == 2 && d < t2 * 0.95 { s = 1; }
    if s == 1 && d < t1 * 0.95 { s = 0; }
    s
}

/// Index range (offset, count) to draw for a chunk this frame, or None when it is hidden. Updates the chunk's state.
/// Buildings (XL with a far group) decide on the group centre, so all their chunks switch together.
fn lod_pick(ch: &cells::GpuChunk, cam: [f32; 3]) -> Option<(i32, i32)> {
    if ch.size_class == vpak::CLASS_NONE { return Some((0, ch.index_count)); }
    let dist_to = |p: [f32; 3]| ((p[0] - cam[0]).powi(2) + (p[1] - cam[1]).powi(2) + (p[2] - cam[2]).powi(2)).sqrt();
    let box_dist = {
        let q = [cam[0].clamp(ch.aabb_min[0], ch.aabb_max[0]), cam[1].clamp(ch.aabb_min[1], ch.aabb_max[1]), cam[2].clamp(ch.aabb_min[2], ch.aabb_max[2])];
        dist_to(q)
    };
    let (t1, t2) = LOD_T[(ch.size_class as usize).min(3)];
    let lod1 = if ch.lod1_count > 0 { (ch.lod1_offset, ch.lod1_count) } else { (0, ch.index_count) };
    if ch.flags & vpak::CHUNK_FAR != 0 {
        // far tier (the game's _lod.nif): visible only where the near building is hidden
        let s = lod_tier(ch.lod_state.get(), dist_to(ch.group_center), t2, f32::INFINITY);
        ch.lod_state.set(s);
        return if s >= 1 { Some((0, ch.index_count)) } else { None };
    }
    let (d, t2) = if ch.flags & vpak::CHUNK_XL_NEAR != 0 { (dist_to(ch.group_center), t2) }
                  else if ch.size_class == 3 { (box_dist, f32::INFINITY) } // XL without far model: never hidden
                  else { (box_dist, t2) };
    let s = lod_tier(ch.lod_state.get(), d, t1, t2);
    ch.lod_state.set(s);
    match s { 0 => Some((0, ch.index_count)), 1 => Some(lod1), _ => None }
}

/// Slot in the per-class triangle counters: 0 S, 1 M, 2 L, 3 XL near, 4 far tier, 5 unclassed.
fn class_slot(ch: &cells::GpuChunk) -> usize {
    if ch.flags & vpak::CHUNK_FAR != 0 { 4 } else if ch.size_class <= 3 { ch.size_class as usize } else { 5 }
}


/// c-070: triangles per frame before farther chunks drop to LOD1
const TRI_BUDGET: u32 = 65_000;

/// c-066: read `<cell>.occ` ("OCC1", u32 n, n × 9 f32); missing or bad file → no occluders (never fatal).
mod lod_tests {
    #[test]
    fn hysteresis_stable_back_and_forth() {
        // walking back and forth ±3 % around a threshold must not flip the tier every step
        let mut s = 0u8;
        let mut flips = 0;
        for i in 0..1000 {
            let d = 700.0 * (1.0 + 0.03 * if i % 2 == 0 { 1.0 } else { -1.0 });
            let n = super::lod_tier(s, d, 700.0, 1600.0);
            if n != s { flips += 1; }
            s = n;
        }
        assert_eq!(flips, 0);
        assert_eq!(super::lod_tier(0, 5000.0, 700.0, 1600.0), 2); // teleport far: straight to hidden
        assert_eq!(super::lod_tier(2, 10.0, 700.0, 1600.0), 0); // and straight back
    }
}

/// c-063 autopilot line format (seconds from main-loop start):
///   `<start> goto <CellName>` · `<start> <end> stick <lx> <ly> <rx> <ry>` (0..255, 128 = centre) · `<start> quit`
enum AutoAct { Goto(String), Stick([u8; 4]), Quit }
struct AutoStep { start: f32, end: f32, act: AutoAct, done: bool }

fn load_autopilot() -> Vec<AutoStep> {
    let Ok(t) = fs::read_to_string(format!("{DATA_DIR}/autopilot.txt")) else { return Vec::new() };
    let mut v = Vec::new();
    for line in t.lines() {
        let w: Vec<&str> = line.split('#').next().unwrap_or("").split_whitespace().collect();
        let f = |i: usize| w.get(i).and_then(|s| s.parse::<f32>().ok());
        let step = match (w.get(1).copied(), w.get(2).copied()) {
            (Some("goto"), _) => w.get(2).map(|c| AutoStep { start: f(0).unwrap_or(0.0), end: 0.0, act: AutoAct::Goto(c.to_string()), done: false }),
            (Some("quit"), _) => Some(AutoStep { start: f(0).unwrap_or(0.0), end: 0.0, act: AutoAct::Quit, done: false }),
            (_, Some("stick")) => {
                let b = |i: usize| w.get(i).and_then(|s| s.parse::<u8>().ok()).unwrap_or(128);
                Some(AutoStep { start: f(0).unwrap_or(0.0), end: f(1).unwrap_or(0.0), act: AutoAct::Stick([b(3), b(4), b(5), b(6)]), done: false })
            }
            _ => None,
        };
        if let Some(s) = step { v.push(s); }
    }
    log_line(&format!("autopilot: {} steps", v.len()));
    v
}

/// c-164: draw text with the original game font when the baked fonts are on the card, else with the procedural font.
fn say(ui_batch: &mut ui::UiBatch, hud: &mut Option<hud::Hud>, font: u8, x: f32, y: f32, text: &str, rgba: [u8; 4]) {
    match hud.as_mut() {
        Some(h) => h.text(&hud::HudText { font, x, y, text, alpha: rgba[3] as f32, rgb: [rgba[0], rgba[1], rgba[2]], justify: 1 }),
        None => ui_batch.push_text(x, y + 10.0, 1.0, text, rgba),
    }
}

/// c-166: word-wrap `text` into lines no wider than `max_w` (game font metrics, or 8 px per character for the
/// procedural font), draw them from `y` down, and return the y below the last line.
fn say_wrapped(ui_batch: &mut ui::UiBatch, hud: &mut Option<hud::Hud>, font: u8, x: f32, y: f32, max_w: f32, text: &str, rgba: [u8; 4]) -> f32 {
    let mut lines: [(usize, usize); 12] = [(0, 0); 12];
    let mut n = 0usize;
    let line_h;
    {
    let (lh, width) = match hud.as_ref() {
        Some(h) if h.line_height(font) > 0.0 => (h.line_height(font), Some(h)),
        _ => (20.0, None),
    };
    line_h = lh;
    let measure = |s: &str| -> f32 { match width { Some(h) => h.text_width(font, s), None => s.len() as f32 * 8.0 } };
    let mut start = 0usize;
    let mut last_fit = 0usize;
    let mut i = 0usize;
    let b = text.as_bytes();
    while i <= b.len() && n < lines.len() {
        let at_end = i == b.len();
        if at_end || b[i] == b' ' || b[i] == b'\n' {
            if measure(&text[start..i]) > max_w && last_fit > start {
                lines[n] = (start, last_fit); n += 1;
                start = last_fit + 1; last_fit = start;
                continue; // re-check the same break point against the new line
            }
            last_fit = i;
            if at_end || b[i] == b'\n' { lines[n] = (start, i); n += 1; start = i + 1; last_fit = start; }
        }
        i += 1;
    }
    let _ = width;
    }
    for (k, &(s, e)) in lines[..n].iter().enumerate() {
        say(ui_batch, hud, font, x, y + k as f32 * line_h, &text[s..e.min(text.len())], rgba);
    }
    y + n as f32 * line_h
}

/// c-205: camera position in an object's local space (inverse of a column-major model matrix with
/// rotation + optional uniform scale + translation). The fog shader measures distance from local vertices,
/// so NPCs and physics objects (drawn with a model matrix) need the camera in their space too — otherwise
/// they are "infinitely far" and fully fog-coloured (Easy Pete as a sky-blue silhouette).
fn cam_local(model: &[f32; 16], cam: [f32; 3]) -> [f32; 3] {
    let d = [cam[0] - model[12], cam[1] - model[13], cam[2] - model[14]];
    let mut out = [0.0f32; 3];
    for i in 0..3 {
        let c = [model[i * 4], model[i * 4 + 1], model[i * 4 + 2]];
        let len2 = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).max(1e-12);
        out[i] = (c[0] * d[0] + c[1] * d[1] + c[2] * d[2]) / len2;
    }
    out
}
