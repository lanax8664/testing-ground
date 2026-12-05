//! c-267: moved from main.rs in the cleanup pass (no behaviour change).
#![allow(unused_imports)]
use super::*;

// ---------------------------------------------------------------------------
// Logging
// ---------------------------------------------------------------------------
pub(crate) static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);

pub(crate) fn log_init() {
    let dir = Path::new("ux0:data/fnvhouse");
    let _ = fs::create_dir_all(dir);
    let path = dir.join("log.txt");
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(f) => {
            *LOG.lock().unwrap() = Some(f);
            log_line("=== vita-house start (v113: GL state cache + clutter batching only with ux0:data/fnvhouse/drawcache / batches; v112: Vigor Tester OnActivate + LoveTesterMenu logic; v111: opening quest VCG00 runs (UnequipItem, optional Equip flags), GetDistance like the exe (other space = FLT_MAX), quest stage changes logged; v108: main-menu highlight ~10x faster, quest scripts run their GameMode blocks, Pip-Boy STATS page values (header, limbs, S.P.E.C.I.A.L., skills) like native StatsMenu; v107: optional per-quest script profiling (ux0:data/fnvhouse/questprof) named in slow-tick lines; v106: exterior cells read from per-worldspace VCA1 archives (LZ4, index in memory, no folder scans); v105: generic greetings file renamed _generic_.dialogue (exFAT forbids the star); v104: Pip-Boy L/R pages STATS / ITEMS / DATA from the original XML (page shells; values next), UIPipBoyTab sound; v103: exterior cells read from per-worldspace folders (ux0:data/fnvhouse/<World>/), fast travel lists them; v102: exterior streaming no longer freezes (pack scan without per-file stat), main-menu background shown early at start-up, 1 px menu borders; v101: menu up before any cell loads (cell loads after the menu behind the loading screen, New and Continue), menu sounds (UIMenuFocus/UIMenuOK), menu highlight re-evaluates only its tiles; v100: Continue no longer hangs (fast-travel list built on first use, one directory read), main menu selection = original list-box highlight box; v99: INFO result scripts run on the speaker (opening dialogue scripts no longer fail); v98: Freeside (3 worldspaces + 7 interiors) streamable, any worldspace, creative mode (ux0:data/fnvhouse/creative: 10000 caps, Pip-Boy Triangle = fast travel to map markers), generic NPC greetings (generic.dialogue), real condition functions (exe ids) + actor base data (actor_base.abt1), actor memory budget; v97: head parts (eyes, mouth, hair) follow the head bone, dialogue text wraps in its band, menu text at original proportion, 1.5 px menu lines, Pip-Boy page fills the screen height, GPU skinning without CPU buffers; v96: dialogue band darker, Pip-Boy page centred; v95: GPU NPC skinning, menu truth rules (no stray lines), dialogue art, Pip-Boy prompts; v94: autopilot slice test (autopilot.txt), scene snapshot L+R+Select, Pip-Boy textures resident, dialogue wait diagnostics, idle clips for more NPCs, loading spinner fix, main menu background settings, F2/F5/F7 menus, death + hostility (partial); v93: NPC head + hand meshes placed correctly (anim-check passes), NPC skinning limited to 2 ms/frame with baked-pose fallback (saloon), loading-screen spinner, main menu background fix, quests 426/436; v92: crosshair picking by real object bounds, Pip-Boy tabs + headers, menu textures per menu, container menu, SAV1 quicksave/Continue, NPC packages + sandbox walking on navmesh, NPC CPU skinning (known pose error), quests 421/436, check-lines in the log; v91: HUD tiles placed like the original code, Pip-Boy list + item info positions, dialogue window positions, main menu background, taken items stay taken (saloon), one-read cell loading, 10 more quest commands (questrun 380/436); v90: loading screens + main menu background visible (alpha fix), start menu rows sized, loading screen on Continue, Pip-Boy headers, 15 more quest commands + script fixes (questrun 378/436), NPC skin data (ACT1 v3); v89: doors + containers targetable again (occlusion test stops short of the target), no Button Text placeholder under the prompt, chunks merged per material (Doc house 272 → 119 draws), 9 more quest commands (questrun 372/436), load-step timing log, KF sampler, dialogue line timer; v88: inventory/container menus evaluated with the real settings (S1), remaining HUD placements (S3), dialogue menu layout like DialogMenu (S4), 14 quest commands/functions (S5, S6), fewer texture binds (S7), no targeting through walls (S8); v87: main menu entries + background (R1, R2), load screen kept up during the hold (R3), music streamed from file (R4), outdoor music marker (R5), HUD prompt/subtitles placed like HUDMainMenu::Create (R7), all menu textures resolved, CompleteQuest/RewardKarma/AddItemHealthPercent (questrun 355/436), placed sounds no longer dropped by the random-chance roll unless Play-At-Random; v86: doors targetable again (aim at the door middle, radius reach), NPC talk binding by EditorID again (dialogue camera zoom back), sound start diagnostics per cell, load-screen draw diagnostic; v85: HUD from a retained draw list compiled once from the original XML (P1: ~5 µs per frame on PC instead of ~75); v84: container + door prompts (sTargetTypeOpen), doors open with X instead of walking in, NPC display names, pickup sounds from folders, solid.dds resolved (menu lines/boxes), compass markers fixed, Pip-Boy item buttons per item type; v83: container menu with both lists + leveled-list loot (68A2, 68A3), pickup and Pip-Boy sounds (64F3b), location music with the original closest-marker rule (64E4; music copied only with MUSIC=1), loading screen picked like the original (68B3); v82: main menu loads its real file menus/options/start_menu.xml + baked start_menu.vui (was blank); v81: main menu at start (Continue/New/Quit) + title music (68B2), original loading screens on door transitions (68B1), containers open with X (68A part 1: contents are leveled lists, rolled later), QPK v6 actor levels + 7 script functions (57A3b4), HUD rebuilds draw data only for changed tiles (66C1), Pip-Boy tabs laid out like InitializeTabline (64A5); v80: compass markers on the correct side (clockwise angle), strip back to the game heading; v78: dialogue menu placed by the original safe-zone crop (screen() cropx/cropy = 15, was empty → stuck at the top); v77: HUD notifications + original crosshair prompt (63A2b2), Pip-Boy item stats (64A3), outdoor region ambience (64C3), music baker only (64E part 1, no playback yet); v76: HUD compass ~30x cheaper (tile path index, settings table not re-validated per frame), render default back to 960x544 (resolution.txt opt-in), physics.txt 0 off / 1 on / 2 low, no 10-minute auto-quit, screenshots at the render size; v75: quest tick only touches due quests (67A), sleeping physics ~free + max 2 catch-up steps (67B), 3D at 720x408 by default (ux0:data/fnvhouse/resolution.txt: 960x544|720x408|640x368) + draw counters (67D), CCW backface culling by default (owner), quest pack v5 texts (63A2a), exterior placed sounds (64C2); v74: opt-in full clocks (ux0:data/fnvhouse/maxclocks), HUD re-evaluates only changed tiles (66A), physics borrows the cell collision mesh + old cell released before the next loads (66B), 4 script functions (57A3a), Pip-Boy rows + tabs (64A), original dialog menu (65B2); v73: heap 160 MiB (saloon OOM), quest ticks spread (65A), faces fixed (62A2), Easy Pete streams in, placed sounds baked, compass direction, dialogue camera (65C), item icons (64A2); prof lines = frame times per section; v72: neighbour-cell NPCs stream in with their cell (Easy Pete), placed sounds in interiors, save v2 keeps damaged stats, compass part 1, 14 more script commands, ACT1 v2 + face trace (FNV_ACT1_DEBUG); v71: quest runtime starts on the real QPK (duplicate locals ignored, 64 objectives), HUD stats from gmst.gms1, HUD drawn even without stats; v70 Pip-Boy inventory (hold START), taken items vanish; v69 StartConversation topics; v68 fog in object space; v67 HUD textures + quicksave (SELECT); v62: options stay hidden until the last line ends; v61 dialogue: long lines wrap, options hidden while the NPC speaks (X skips the line), answer choices replace the topic list (branches); v60 prompts + dialogue drawn with the original game fonts (50-C hud.rs, VFN1); v59 outdoor talk list follows the player (3x3 cells); voices baked for every talkable NPC; head parts (eyes/hair/beards) without the 90° bone rotation; v58 every NPC talkable (dialogue tables baked per NPC, loaded on X; 49-C); v57 streaming fills up to 4 nearest existing exterior packs, ready cells no longer count against the 24 MiB budget (49-B); v56 NPC hair/eyebrows/beards/eyes/hats on the head bone (49-A2 parts); v55 interim NPC fix (body raw, head/hands on skeleton, no gore caps); v54 skinned statics (flag) in bind pose; v53 QPK v3 (INFO scripts); v52 streaming worker on cores 1-2, prefetch ring, 3 ms upload budget (42-A); v51 talk spot at shoulder height; v50 NPC heads/hair/eyes (43-A skinned bind pose); v49 no invented far boxes (DUGA fix), cells -18_1 / -19_0 baked; v48 world registry (314k refs, QPK v2); v47 self-test opt-in (ux0:data/fnvhouse/selftest_on); v46 quest-engine self-test; v45 rounds 37-38 compiled in; v44 dialogue responses auto-advance; v43 louder (master 90 %, port 0 dB; v42 was 9 %); v42 mixer 24 kHz BGM port; v41 8-channel mixer; v40 dialogue prompts; v39 NPC voices; v38 UI font; v37 talk/pickup/inventory; v36 PVS removed; 65k triangle budget; v33 shader cache; v30 autopilot; exterior chunks 2048 units (fewer draw calls); v29 far proxies) ===");
        }
        Err(e) => {
            // last resort — nowhere to write
            let _ = e;
        }
    }
}

pub(crate) fn log_line(msg: &str) {
    if let Ok(mut g) = LOG.lock() {
        if let Some(ref mut f) = *g {
            let _ = writeln!(f, "{msg}");
            let _ = f.flush();
        }
    }
}
pub(crate) const PIPBOY_OPEN_STAGES: [&str; 8] = [
    "press", "sound", "inventory", "header", "assets", "first-draw", "flush", "present",
];
pub(crate) fn record_pipboy_stage(
    started: Option<Instant>,
    stages: &mut [Option<u128>; 8],
    index: usize,
) {
    if let Some(started) = started {
        stages[index] = Some(started.elapsed().as_micros());
    }
}
pub(crate) fn log_pipboy_stages(stages: &[Option<u128>; 8]) {
    for (name, elapsed) in PIPBOY_OPEN_STAGES.iter().zip(stages.iter()) {
        if let Some(us) = elapsed {
            log_line(&format!("pipboy-open stage={name} us={us}"));
        }
    }
}
pub(crate) fn play_ui_sfx(audio: &audio::Audio, path: Option<String>) -> Option<usize> {
    let path = path?;
    audio.play_sfx(&path, None, 0.0, 0.0, u8::MAX)
}
pub(crate) fn open_pipboy_audio(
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
pub(crate) fn close_pipboy_audio(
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
pub(crate) fn log_free_mem(tag: &str) {
    let mut info = SceKernelFreeMemorySizeInfo { size: std::mem::size_of::<SceKernelFreeMemorySizeInfo>() as c_int, size_user: 0, size_cdram: 0, size_phycont: 0 };
    let rc = unsafe { sceKernelGetFreeMemorySize(&mut info) };
    // v11: vitaGL takes all CDRAM at init, so the kernel numbers stay flat; vglMemFree shows its own pools (0 VRAM, 1 RAM)
    let (vram, ram) = unsafe { (vglMemFree(0), vglMemFree(1)) };
    log_line(&format!("{tag}: free_mem rc={rc:#x} user={} KiB cdram={} KiB phycont={} KiB | vgl vram={} KiB ram={} KiB", info.size_user / 1024, info.size_cdram / 1024, info.size_phycont / 1024, vram / 1024, ram / 1024));
}

// c-216 probe: newlib heap (96 MiB) usage + per-section frame timing
#[repr(C)]
pub(crate) struct Mallinfo { pub(crate) arena: c_int, pub(crate) ordblks: c_int, pub(crate) smblks: c_int, pub(crate) hblks: c_int, pub(crate) hblkhd: c_int, pub(crate) usmblks: c_int, pub(crate) fsmblks: c_int, pub(crate) uordblks: c_int, pub(crate) fordblks: c_int, pub(crate) keepcost: c_int }
pub(crate) fn log_heap(tag: &str) {
    let m = unsafe { mallinfo() };
    log_line(&format!("{tag}: heap arena={} KiB in_use={} KiB free_in_arena={} KiB (limit 163840 KiB)", m.arena / 1024, m.uordblks / 1024, m.fordblks / 1024));
}
pub(crate) struct Prof { pub(crate) last: Instant, pub(crate) acc: [u64; 9], pub(crate) frames: u32 }
impl Prof {
    pub(crate) fn new() -> Self { Self { last: Instant::now(), acc: [0; 9], frames: 0 } }
    pub(crate) fn start(&mut self) { self.last = Instant::now(); self.frames += 1; }
    pub(crate) fn mark(&mut self, k: usize) { let now = Instant::now(); self.acc[k] += (now - self.last).as_micros() as u64; self.last = now; }
    pub(crate) fn report(&mut self) -> String {
        const NAMES: [&str; 9] = ["input+stream", "physics", "quests", "npcs", "dialogue+misc", "sfx", "world_draw", "hud+ui", "swap"];
        let n = self.frames.max(1) as u64;
        let mut s = String::from("prof ms/frame:");
        for (i, name) in NAMES.iter().enumerate() { s.push_str(&format!(" {name}={:.1}", self.acc[i] as f64 / n as f64 / 1000.0)); }
        self.acc = [0; 9]; self.frames = 0;
        s
    }
}

