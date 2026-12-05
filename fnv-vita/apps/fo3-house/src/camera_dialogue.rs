//! c-267: moved from main.rs in the cleanup pass (no behaviour change).
#![allow(unused_imports)]
use super::*;

// ---------------------------------------------------------------------------
// Camera
// ---------------------------------------------------------------------------
pub(crate) struct Camera {
    pub(crate) pos: [f32; 3],
    pub(crate) yaw: f32,   // radians, around Z
    pub(crate) pitch: f32, // radians
}

impl Camera {
    pub(crate) fn forward(&self) -> [f32; 3] {
        let cp = self.pitch.cos();
        [
            self.yaw.cos() * cp,
            self.yaw.sin() * cp,
            self.pitch.sin(),
        ]
    }
    pub(crate) fn right(&self) -> [f32; 3] {
        let f = self.forward();
        // Z-up cross
        let len = (f[0] * f[0] + f[1] * f[1]).sqrt().max(1e-8);
        [f[1] / len, -f[0] / len, 0.0]
    }
    pub(crate) fn view_matrix(&self) -> Mat4 {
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
pub(crate) struct CameraPose {
    pub(crate) pos: [f32; 3],
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
    pub(crate) fov: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DialogueCameraPhase {
    Idle,
    In,
    Hold,
    Out,
}

/// Fixed-state dialogue camera. The camera position is held during the shot;
/// only yaw, pitch and projection FOV interpolate. `saved` is applied exactly
/// at the end of the zoom-out, avoiding accumulated floating-point drift.
pub(crate) struct DialogueCamera {
    pub(crate) phase: DialogueCameraPhase,
    pub(crate) saved: Option<CameraPose>,
    pub(crate) from: CameraPose,
    pub(crate) to: CameraPose,
    pub(crate) elapsed: f32,
    pub(crate) duration: f32,
}

impl DialogueCamera {
    pub(crate) fn new() -> Self {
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

    pub(crate) fn running(&self) -> bool {
        self.phase != DialogueCameraPhase::Idle
    }

    pub(crate) fn restoring(&self) -> bool {
        self.phase == DialogueCameraPhase::Out
    }

    pub(crate) fn pose(camera: &Camera, fov: f32) -> CameraPose {
        CameraPose { pos: camera.pos, yaw: camera.yaw, pitch: camera.pitch, fov }
    }

    pub(crate) fn apply(camera: &mut Camera, fov: &mut f32, pose: CameraPose) {
        camera.pos = pose.pos;
        camera.yaw = pose.yaw;
        camera.pitch = pose.pitch;
        *fov = pose.fov;
    }

    pub(crate) fn begin(&mut self, camera: &Camera, fov: f32, target: [f32; 3], target_fov: f32, seconds: f32) {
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

    pub(crate) fn begin_restore(&mut self, camera: &Camera, fov: f32, seconds: f32) {
        if let Some(saved) = self.saved {
            self.from = Self::pose(camera, fov);
            self.to = saved;
            self.elapsed = 0.0;
            self.duration = seconds.max(0.01);
            self.phase = DialogueCameraPhase::Out;
        }
    }

    pub(crate) fn update(&mut self, camera: &mut Camera, fov: &mut f32, dt: f32) {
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
pub(crate) fn dialogue_head_target(actor: &npc_runtime::ActorState) -> [f32; 3] {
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

pub(crate) const DIALOGUE_CACHE_CAPACITY: usize = 8;
pub(crate) const MAX_PENDING_DIALOGUE_EVENTS: usize = 16;

pub(crate) struct DialogueCacheEntry {
    pub(crate) edid: String,
    pub(crate) table: DialogueTable,
    pub(crate) last_used: u64,
}

/// c-276: cache key of the shared generic GREETING table (generic.dialogue).
pub(crate) const GENERIC_DIALOGUE_KEY: &str = "_generic_";
/// Fixed-capacity LRU. It is accessed only when a conversation starts, never per frame.
pub(crate) struct DialogueCache {
    pub(crate) entries: Vec<DialogueCacheEntry>,
    pub(crate) clock: u64,
}

impl DialogueCache {
    pub(crate) fn new() -> Self {
        Self { entries: Vec::with_capacity(DIALOGUE_CACHE_CAPACITY), clock: 0 }
    }
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.clock = 0;
    }
    pub(crate) fn load(&mut self, edid: &str) -> Option<usize> {
        self.clock = self.clock.wrapping_add(1);
        let stamp = self.clock;
        if let Some(i) = self.entries.iter().position(|e| e.edid == edid) {
            self.entries[i].last_used = stamp;
            return Some(i);
        }

        let path = if edid == GENERIC_DIALOGUE_KEY {
            Path::new(DATA_DIR).join("generic.dialogue")
        } else {
            Path::new(DATA_DIR).join(format!("{edid}.dialogue"))
        };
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
pub(crate) fn start_topic_dialogue(
    cache: &mut DialogueCache,
    session: &mut DialogueSession,
    edid: &str,
    topic_form_id: u32,
    quests: &QuestLog,
    inventory: &Inventory,
    bases: Option<&game::actor_base::ActorBaseTable>,
) -> Option<(usize, Option<u32>)> {
    let dialogue_index = cache.load(edid)?;
    let (started, info_said) = {
        let table = &cache.entries.get(dialogue_index)?.table;
        let world = VitaGameWorld { quests, inv: inventory, cell_id: 0, bases };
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
pub(crate) fn format_hud_message(text: &str, variables: &[f64; 9], variable_count: u8) -> String {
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

#[derive(Default)]
pub(crate) struct VitaHooks {
    pub(crate) info_said: Option<u32>,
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
pub(crate) fn run_qpack_info_result_script(
    state: &mut game::host::GameState<'_, '_>,
    pack: &game::qpack::Qpack<'_>,
    info_id: u32,
    begin: bool,
    speaker_ref: Option<u32>,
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
    // c-276: an INFO result script runs on the speaker (its implicit reference),
    // as in the original; without it every unqualified actor command failed.
    let context = game::vm::ScriptRunContext {
        default_reference: speaker_ref.map(game::vm::ScriptReference::from_scro),
    };
    vm.run_with_context(&program, &mut locals, state, &mut commands, context)
        .map(|_| ())
        .map_err(|error| format!("INFO 0x{info_id:08X}: VM: {error:?}"))
}

/// c-164: draw text with the original game font when the baked fonts are on the card, else with the procedural font.
pub(crate) fn say(ui_batch: &mut ui::UiBatch, hud: &mut Option<hud::Hud>, font: u8, x: f32, y: f32, text: &str, rgba: [u8; 4]) {
    match hud.as_mut() {
        Some(h) => h.text(&hud::HudText { font, x, y, text, alpha: rgba[3] as f32, rgb: [rgba[0], rgba[1], rgba[2]], justify: 1, scale: 1.0 }),
        None => ui_batch.push_text(x, y + 10.0, 1.0, text, rgba),
    }
}

/// c-166: word-wrap `text` into lines no wider than `max_w` (game font metrics, or 8 px per character for the
/// procedural font), draw them from `y` down, and return the y below the last line.
pub(crate) fn say_wrapped(ui_batch: &mut ui::UiBatch, hud: &mut Option<hud::Hud>, font: u8, x: f32, y: f32, max_w: f32, text: &str, rgba: [u8; 4]) -> f32 {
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

