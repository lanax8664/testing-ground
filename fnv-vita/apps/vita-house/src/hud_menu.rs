//! Live HUDMainMenu reader and renderer for the Vita app.
//!
//! XML is loaded from the files mirrored by `ui-bake` under
//! `ux0:data/fnvhouse/ui/menus`. GMST strings are resolved from the baked
//! GMS1 table. The retained menu is evaluated only when HP/AP inputs change;
//! texture indices and text strings are cached at that point so the ordinary
//! frame draw pass does not allocate.
use std::fs;
use std::fmt::Write as FmtWrite;
use std::path::{Component, Path, PathBuf};
use std::time::Instant;
use game::actor_values::{
    ActorBaseTable, ActorValueLayers,
    AV_ACTION_POINTS, AV_CARRY_WEIGHT, AV_HEALTH,
};
use game::qpack::Qpack;
use ui::gmst::{GmstMenuEnvironment, GmstView};
pub use ui::hud_driver::{reticle_prompt_text, HudFrame, HudMarker, HudMarkerKind};
use ui::hud_driver::{create_hud, update_hud, update_hud_frame, update_hud_notifications, update_hud_prompt, HudEnv, HudInputs, HudNotification, HudNotificationQueue};
use ui::menu_eval::{EvaluatedTile, MenuInstance, MenuValue};
use ui::menu_retained::{DrawKind, RetainedMenu}; // c-P1
use ui::dialog_driver::{self, DialogView};
use ui::inventory_driver::{self, InventoryEntry, InventoryMenuBuild, InventoryTab}; // c-208 (58-A3b)
use ui::container_driver::{self, ContainerListSide, ContainerMenuBuild};
use ui::inventory_driver::ListRowData;
use ui::icons::{IconCache, IconFile, ICON_HEIGHT, ICON_WIDTH};
use game::inventory::Inventory;
use game::items::{ItemTable, ItemType};
use crate::hud::{Hud, HudQuad, HudText};

const SCREEN_W: f32 = 960.0;
const SCREEN_H: f32 = 544.0;
const VIRTUAL_H: f32 = 960.0;
const VIRTUAL_W: f32 = VIRTUAL_H * SCREEN_W / SCREEN_H;
const VIRTUAL_TO_SCREEN: f32 = SCREEN_H / VIRTUAL_H;
pub(crate) use ::ui::text_layout::UI_TEXT_DPI;
const MENU_FILE: &str = "menus\\main\\hud_main_menu.xml";
const GMST_FILE: &str = "gmst.gms1";
const ACTOR_VALUES_FILE: &str = "actors.av1";
const DIALOG_VUI_HEADER_SIZE: usize = 44;
const DIALOG_VUI_TILE_SIZE: usize = 72;
const DIALOG_VUI_TEXTURE_SIZE: usize = 24;
const PLAYER_NPC_FORM_ID: u32 = 0x0000_0007;
const ICON_GPU_SLOTS: usize = 32;
const NO_ICON_INDEX: usize = usize::MAX;
const AV_DAMAGE_RESISTANCE: usize = 18;
const AV_DAMAGE_THRESHOLD: usize = 76;
const BOTTLE_CAP_FORM_ID: u32 = 0x0000_000F;
#[derive(Clone, Copy)]
struct GpuIconSlot {
    icon_index: usize,
    used: u64,
}

impl GpuIconSlot {
    const EMPTY: Self = Self { icon_index: NO_ICON_INDEX, used: 0 };
}

/// Return an existing slot on a hit, otherwise the first empty or LRU slot.
/// This selector is pure so its eviction behavior is testable on a PC.
fn select_gpu_icon_slot<const N: usize>(
    slots: &[GpuIconSlot; N],
    icon_index: usize,
) -> Option<(usize, bool)> {
    if let Some(index) = slots.iter().position(|slot| slot.icon_index == icon_index) {
        return Some((index, true));
    }
    slots.iter()
        .position(|slot| slot.icon_index == NO_ICON_INDEX)
        .or_else(|| slots.iter().enumerate().min_by_key(|(_, slot)| slot.used).map(|(index, _)| index))
        .map(|index| (index, false))
}

fn resolve_icon_texture(
    renderer: &mut Hud,
    file: &IconFile<'_>,
    icon_index: usize,
    cache: &mut IconCache<ICON_GPU_SLOTS>,
    slots: &mut [GpuIconSlot; ICON_GPU_SLOTS],
    clock: &mut u64,
    texture_indices: &[u32; ICON_GPU_SLOTS],
) -> Option<u32> {
    *clock = (*clock).wrapping_add(1);
    if *clock == 0 {
        *clock = 1;
        for slot in slots.iter_mut() {
            slot.used = 0;
        }
    }
    let (slot_index, hit) = select_gpu_icon_slot(slots, icon_index)?;
    let texture_index = *texture_indices.get(slot_index)?;
    if hit {
        slots[slot_index].used = *clock;
        return Some(texture_index);
    }

    let rgba = cache.get(file, icon_index).ok()?;
    if let Err(error) = renderer.update_dynamic_texture(
        texture_index,
        ICON_WIDTH as u32,
        ICON_HEIGHT as u32,
        rgba,
    ) {
        eprintln!("inventory icon {icon_index}: GL upload failed: {error}");
        return None;
    }
    slots[slot_index] = GpuIconSlot { icon_index, used: *clock };
    Some(texture_index)
}
/// Refresh one changed image tile from the retained menu's draw item.
/// The caller refreshes all images once, then only image indices reported by
/// RetainedMenu::changed_items().
fn refresh_inventory_texture(
    index: usize,
    item: &ui::menu_retained::DrawItem,
    renderer: &mut Hud,
    icon_file: &IconFile<'_>,
    gpu_textures: Option<[u32; ICON_GPU_SLOTS]>,
    icon_cache: &mut IconCache<ICON_GPU_SLOTS>,
    gpu_icon_slots: &mut [GpuIconSlot; ICON_GPU_SLOTS],
    gpu_icon_clock: &mut u64,
    texture_indices: &mut [Option<u32>],
    missing_texture_names: &mut Vec<String>,
) {
    let filename = item.filename.as_deref();
    let texture = if item.kind == DrawKind::Image && item.visible {
        filename
            .filter(|path| !path.is_empty())
            .and_then(|path| {
                renderer.texture_index(path).or_else(|| {
                    let icon_index = icon_file.find_path(path)?;
                    let texture_slots = gpu_textures.as_ref()?;
                    resolve_icon_texture(
                        renderer,
                        icon_file,
                        icon_index,
                        icon_cache,
                        gpu_icon_slots,
                        gpu_icon_clock,
                        texture_slots,
                    )
                })
            })
    } else {
        None
    };
    if item.kind == DrawKind::Image
        && item.visible
        && filename.is_some_and(|path| !path.is_empty())
        && texture.is_none()
    {
        let shown = filename.unwrap_or("<unset filename>");
        if missing_texture_names.len() < 3
            && !missing_texture_names.iter().any(|name| name == shown)
        {
            missing_texture_names.push(shown.to_owned());
            eprintln!("inventory menu: missing image texture '{shown}'");
        }
    }
    texture_indices[index] = texture;
}
/// Read the Player NPC_ record and derive its initial actor values from QPK GMSTs.
pub fn load_player_actor_values(
    data_dir: &str,
    pack: &Qpack<'_>,
) -> Result<ActorValueLayers, String> {
    let path = Path::new(data_dir).join(ACTOR_VALUES_FILE);
    let bytes = fs::read(&path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let table = ActorBaseTable::parse(&bytes)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let record = table.get(PLAYER_NPC_FORM_ID)
        .ok_or_else(|| "actors.av1 does not contain Player NPC_ FormID 00000007".to_owned())?;
    // c-209: the QPK carries only the float GMSTs the ESM overrides; the rest are defaults in gmst.gms1
    let gms_bytes = fs::read(Path::new(data_dir).join("gmst.gms1")).unwrap_or_default();
    let gms = ui::gmst::GmstView::parse(&gms_bytes).ok();
    let lookup = |name: &str| pack.gmst_f32(name).or_else(|| gms.as_ref().and_then(|g| g.get_f32(name)));
    let settings = game::actor_values::ActorValueSettings::from_lookup(&lookup)
        .map_err(|error| format!("Player actor values: {error}"))?;
    let base_values = game::actor_values::derive_base_values(&record, &settings);
    Ok(ActorValueLayers::from_base_values(&base_values))
}

/// Translate the actor-value pools to the HUD driver's live HP/AP inputs.
pub fn hud_inputs_from_actor_values(values: &ActorValueLayers) -> HudInputs {
    HudInputs {
        health: values.current_value(AV_HEALTH).unwrap_or(0.0),
        health_max: values.undamaged_value(AV_HEALTH).unwrap_or(0.0),
        action_points: values.current_value(AV_ACTION_POINTS).unwrap_or(0.0),
        action_points_max: values.undamaged_value(AV_ACTION_POINTS).unwrap_or(0.0),
        // The original actor vcall's 0x22C result is not yet represented by
        // GameState; retain zero rather than fabricating a gameplay predicate.
        action_points_player_vcall_22c: 0,
    }
}
/// Resolve the quest name through a caller-supplied lookup (QPK in the game).
/// Keeping the lookup injectable makes the mapping testable without ESM data.
pub fn quest_added_text<F>(quest_id: u32, lookup: F) -> Option<String>
where
    F: FnOnce(u32) -> Option<String>,
{
    lookup(quest_id)
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HudDrawStats {
    pub tiles_drawn: usize,
    pub textures_missing: usize,
}
struct HudCompassCache {
    camera_yaw: f32,
    player_pos: [f32; 3],
    markers: Vec<HudMarker>,
    landmark_range_squared: Option<f32>,
    hud_opacity: f32,
}
impl HudCompassCache {
    fn matches(&self, frame: &HudFrame<'_>) -> bool {
        let markers = &frame.markers[..frame.markers.len().min(MAX_COMPASS_INPUTS)];
        let markers_match = self.markers.len() == markers.len()
            && self.markers.iter().zip(markers.iter()).all(|(cached, current)| {
                cached.kind == current.kind
                    && cached.discovered == current.discovered
                    && (0..3).all(|axis| same_quantized_bucket(
                        cached.position[axis], current.position[axis], HUD_POSITION_QUANTUM,
                    ))
            });
        self.camera_yaw.to_bits() == ui::hud_driver::quantize_compass_yaw(frame.camera_yaw).to_bits()
            && (0..3).all(|axis| same_quantized_bucket(self.player_pos[axis], frame.player_pos[axis], HUD_POSITION_QUANTUM))
            && markers_match
            && same_optional_bucket(self.landmark_range_squared, frame.landmark_range_squared, HUD_RANGE_QUANTUM)
            && same_quantized_bucket(self.hud_opacity, frame.hud_opacity, HUD_OPACITY_QUANTUM)
    }
    fn update(&mut self, frame: &HudFrame<'_>) {
        self.camera_yaw = ui::hud_driver::quantize_compass_yaw(frame.camera_yaw);
        for axis in 0..3 {
            self.player_pos[axis] = quantize_scalar(frame.player_pos[axis], HUD_POSITION_QUANTUM);
        }
        self.markers.clear();
        for marker in frame.markers.iter().copied().take(MAX_COMPASS_INPUTS) {
            let mut cached = marker;
            for axis in 0..3 {
                cached.position[axis] = quantize_scalar(cached.position[axis], HUD_POSITION_QUANTUM);
            }
            self.markers.push(cached);
        }
        self.landmark_range_squared = frame.landmark_range_squared.map(|v| quantize_scalar(v, HUD_RANGE_QUANTUM));
        self.hud_opacity = quantize_scalar(frame.hud_opacity, HUD_OPACITY_QUANTUM);
    }
}
const MAX_COMPASS_INPUTS: usize = ui::hud_driver::COMPASS_MARKER_SLOTS * 2;
const HUD_POSITION_QUANTUM: f32 = 1.0 / 16.0;
const HUD_RANGE_QUANTUM: f32 = 0.25;
const HUD_OPACITY_QUANTUM: f32 = 1.0 / 255.0;
fn quantize_scalar(value: f32, quantum: f32) -> f32 {
    if !value.is_finite() { return value; }
    let bucket = (value / quantum).round();
    if bucket == 0.0 { 0.0 } else { bucket * quantum }
}
fn same_quantized_bucket(cached: f32, current: f32, quantum: f32) -> bool {
    cached.to_bits() == quantize_scalar(current, quantum).to_bits()
}
fn same_optional_bucket(cached: Option<f32>, current: Option<f32>, quantum: f32) -> bool {
    match (cached, current) {
        (Some(cached), Some(current)) => same_quantized_bucket(cached, current, quantum),
        (None, None) => true,
        _ => false,
    }
}
#[derive(Default)]
struct HudPerf {
    frames: u32,
    update_hud_calls: u32,
    update_hud_frame_calls: u32,
    reevaluations: u32,
    update_hud_us: u64,
    update_hud_frame_us: u64,
    reevaluate_us: u64,
    draw_us: u64,
    evaluated_tiles: u64,
    rebuilt_tiles: u64,
}
pub struct HudMenu {
    // c-P1: compiled retained draw list over the original HUD XML (falls back to MenuInstance internally).
    menu: RetainedMenu,
    gmst_bytes: Vec<u8>,
    texture_indices: Vec<Option<u32>>,
    texture_filenames: Vec<Option<String>>,
    texture_resolved: Vec<bool>,
    draw_visible: Vec<bool>,
    affected_tiles: Vec<usize>,
    last_inputs: Option<HudInputs>,
    last_compass: Option<HudCompassCache>,
    message_notifications: HudNotificationQueue,
    quest_notifications: HudNotificationQueue,
    seen_quests: Vec<u32>,
    notification_clock: Instant,
    last_prompt: Option<String>,
    textures_missing: usize,
    player_actor_values: ActorValueLayers, // c-207 (60-D)
    /// First five distinct missing names, retained so later input changes do
    /// not print the same missing resource repeatedly.
    missing_texture_names: Vec<String>,
    perf: HudPerf,
}

impl HudMenu {
    /// Load the baked XML + GMST inputs and create the engine's HP/AP tile tree.
    /// The caller must have initialized the GL context; this function itself
    /// does not touch GL resources.
    pub fn load(data_dir: &str, player_actor_values: ActorValueLayers) -> Result<(Self, Vec<String>), String> {
        let root = Path::new(data_dir);
        let gmst_path = root.join(GMST_FILE);
        let gmst_bytes = fs::read(&gmst_path)
            .map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let gmst = GmstView::parse(&gmst_bytes)
            .map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let environment = GmstMenuEnvironment { gmst };

        let menu_root = root.join("ui").join("menus");
        let mut menu = MenuInstance::load(
            MENU_FILE,
            f64::from(VIRTUAL_W),
            f64::from(VIRTUAL_H),
            |requested| read_menu_file(&menu_root, requested),
            &environment,
        )?;

        // HudEnv takes the renderer target dimensions (960x544). The
        // create_hud screen getters convert that aspect ratio to the same
        // 960-high virtual space used by MenuInstance above. Bracket values
        // retain the vanilla Interface.ini baseline until that INI is ported.
        let hud_env = HudEnv {
            screen_w: SCREEN_W,
            screen_h: SCREEN_H,
            bracket_w: 15,
            bracket_h: 15,
        };
        let mut warnings = create_hud(&mut menu, &hud_env);
        let initial_inputs = hud_inputs_from_actor_values(&player_actor_values);
        // Seed the two actor-meter runtime slots before entering the frame loop.
        // The per-frame update then replaces existing numeric values in place.
        update_hud(&mut menu, &initial_inputs);
        menu.evaluate(&environment);
        warnings.extend(menu.warnings().iter().cloned());
        let menu = RetainedMenu::new(menu, &environment);
        let tile_count = menu.items().len();
        crate::log_line(&format!("hud retained: {:?}", menu.stats()));
        Ok((
            Self {
                menu,
                gmst_bytes,
                texture_indices: Vec::with_capacity(tile_count),
                texture_filenames: Vec::with_capacity(tile_count),
                texture_resolved: Vec::with_capacity(tile_count),
                draw_visible: Vec::with_capacity(tile_count),
                affected_tiles: Vec::with_capacity(tile_count),
                last_inputs: Some(initial_inputs),
                last_compass: None,
                message_notifications: HudNotificationQueue::default(),
                quest_notifications: HudNotificationQueue::default(),
                seen_quests: Vec::with_capacity(64),
                notification_clock: Instant::now(),
                last_prompt: None,
                textures_missing: 0,
                player_actor_values, // c-207
                missing_texture_names: Vec::with_capacity(5),
                perf: HudPerf::default(),
            },
            warnings,
        ))
    }

    /// Apply only changed HUD inputs; draw from retained evaluated data otherwise.
    pub fn frame(&mut self, renderer: &mut Hud, inputs: &HudInputs) -> HudDrawStats {
        let frame = HudFrame {
            camera_yaw: 0.0,
            player_pos: [0.0; 3],
            markers: &[],
            messages: &[],
            prompt: None,
            landmark_range_squared: None,
            hud_opacity: 1.0,
        };
        self.frame_with_context(renderer, inputs, &frame)
    }
    pub fn frame_with_context(
        &mut self,
        renderer: &mut Hud,
        inputs: &HudInputs,
        frame: &HudFrame<'_>,
    ) -> HudDrawStats {
        let inputs_changed = self.last_inputs != Some(*inputs);
        let compass_changed = self.last_compass.as_ref().map_or(true, |last| !last.matches(frame));
        let prompt_changed = self.last_prompt.as_deref() != frame.prompt;
        if prompt_changed {
            update_hud_prompt(&mut self.menu, frame.prompt);
            self.last_prompt = frame.prompt.map(str::to_owned);
        }
        let now_ms = self.notification_clock.elapsed().as_millis() as u64;
        let message_changed = self.message_notifications.advance(now_ms);
        let quest_changed = self.quest_notifications.advance(now_ms);
        if message_changed || quest_changed {
            update_hud_notifications(
                &mut self.menu,
                self.message_notifications.current(),
                self.quest_notifications.current(),
            );
        }
        let notifications_changed = message_changed || quest_changed;
        if inputs_changed {
            let started = Instant::now();
            update_hud(&mut self.menu, inputs);
            self.perf.update_hud_us += started.elapsed().as_micros() as u64;
            self.perf.update_hud_calls += 1;
        }
        if compass_changed {
            let started = Instant::now();
            update_hud_frame(&mut self.menu, frame);
            self.perf.update_hud_frame_us += started.elapsed().as_micros() as u64;
            self.perf.update_hud_frame_calls += 1;
        }
        if inputs_changed || compass_changed || prompt_changed || notifications_changed {
            let started = Instant::now();
            self.re_evaluate(renderer, *inputs);
            self.perf.reevaluate_us += started.elapsed().as_micros() as u64;
            self.perf.reevaluations += 1;
            self.perf.evaluated_tiles += self.menu.stats().last_evaluated_slots as u64;
            match self.last_compass.as_mut() {
                Some(last) => last.update(frame),
                None => {
                    let mut cache = HudCompassCache {
                        camera_yaw: frame.camera_yaw,
                        player_pos: frame.player_pos,
                        markers: Vec::with_capacity(MAX_COMPASS_INPUTS),
                        landmark_range_squared: frame.landmark_range_squared,
                        hud_opacity: frame.hud_opacity,
                    };
                    cache.update(frame);
                    self.last_compass = Some(cache);
                }
            }
        }
        let started = Instant::now();
        let stats = self.draw(renderer);
        self.perf.draw_us += started.elapsed().as_micros() as u64;
        self.perf.frames += 1;
        if self.perf.frames == 60 {
            let frames = f64::from(self.perf.frames);
            crate::log_line(&format!(
                "hud/60f ms/frame: update_hud={:.3}({}) update_hud_frame={:.3}({}) re_evaluate={:.3}({}) draw={:.3} eval_slots/frame={:.1} rebuilt={:.1}",
                self.perf.update_hud_us as f64 / (frames * 1000.0), self.perf.update_hud_calls,
                self.perf.update_hud_frame_us as f64 / (frames * 1000.0), self.perf.update_hud_frame_calls,
                self.perf.reevaluate_us as f64 / (frames * 1000.0), self.perf.reevaluations,
                self.perf.draw_us as f64 / (frames * 1000.0),
                self.perf.evaluated_tiles as f64 / frames,
                self.perf.rebuilt_tiles as f64 / frames,
            ));
            self.perf = HudPerf::default();
        }
        stats
    }
    pub fn player_inputs(&self) -> HudInputs {
        hud_inputs_from_actor_values(&self.player_actor_values)
    }
    pub(crate) fn write_debug_snapshot(&self, out: &mut String) {
        let items = self.menu.items();
        let mut visible = 0usize;
        for (index, item) in items.iter().enumerate() {
            if !item.visible { continue; }
            visible += 1;
            let tile_path = self.menu.menu().tile_path(index).unwrap_or("<unknown-tile>");
            let texture = self.texture_filenames.get(index)
                .and_then(|path| path.as_deref())
                .or(item.filename.as_deref())
                .unwrap_or("");
            let text = item.text.as_deref().unwrap_or("");
            let _ = writeln!(
                out,
                "retained_hud tile_path={:?} x={} y={} w={} h={} alpha={} texture={:?} string={:?}",
                tile_path, item.x, item.y, item.width.unwrap_or(0.0), item.height.unwrap_or(0.0),
                item.alpha, texture, text,
            );
        }
        let _ = writeln!(out, "retained_hud_visible_items={visible}");
    }
    pub fn queue_message_notification(&mut self, text: &str, icon_path: &str, display_time_seconds: u32) {
        self.message_notifications.push(HudNotification::message(
            text,
            icon_path,
            u64::from(display_time_seconds).saturating_mul(1_000),
        ));
    }
    pub fn queue_quest_notification(
        &mut self,
        quest_id: u32,
        quest_name: Option<&str>,
        objective_text: Option<&str>,
        completed: bool,
    ) {
        if !self.seen_quests.contains(&quest_id) {
            self.seen_quests.push(quest_id);
            if let Some(name) = quest_name {
                self.quest_notifications.push(HudNotification::quest_added(name));
            }
        }
        if let Some(text) = objective_text {
            self.quest_notifications.push(HudNotification::objective(text, completed));
        }
    }
    fn re_evaluate(&mut self, renderer: &Hud, inputs: HudInputs) {
        // The GMS1 bytes were fully validated in load(); parsing a borrowed view
        // here avoids a self-referential struct while keeping the table zero-copy.
        let gmst = GmstView::parse_prevalidated(&self.gmst_bytes)
            .expect("GMS1 bytes changed after successful HUD load");
        let environment = GmstMenuEnvironment { gmst };
        // c-P1: compiled slot propagation; only changed draw items are reported.
        self.menu.update(&environment);
        let items = self.menu.items();
        let full_rebuild = self.draw_visible.len() != items.len()
            || self.texture_indices.len() != items.len()
            || self.texture_filenames.len() != items.len()
            || self.texture_resolved.len() != items.len();
        if !full_rebuild && self.menu.changed_items().is_empty() {
            self.last_inputs = Some(inputs);
            return;
        }

        self.draw_visible.resize(items.len(), false);
        self.texture_indices.resize(items.len(), None);
        self.texture_filenames.resize(items.len(), None);
        self.texture_resolved.resize(items.len(), false);
        self.affected_tiles.clear();
        if full_rebuild {
            self.draw_visible.fill(false);
            self.texture_indices.fill(None);
            self.texture_filenames.fill(None);
            self.texture_resolved.fill(false);
            self.textures_missing = 0;
            self.affected_tiles.extend(0..items.len());
        } else {
            self.affected_tiles.extend(self.menu.changed_items().iter().map(|&index| index as usize));
        }

        self.perf.rebuilt_tiles += self.affected_tiles.len() as u64;
        for &index in &self.affected_tiles {
            let item = &items[index];
            let was_visible = self.draw_visible[index];
            let is_image = item.kind == DrawKind::Image;
            let was_missing = was_visible
                && is_image
                && self.texture_resolved[index]
                && self.texture_indices[index].is_none();

            self.draw_visible[index] = item.visible;

            let current_filename = item.filename.as_deref();
            if self.texture_filenames[index].as_deref() != current_filename {
                self.texture_filenames[index] = current_filename.map(str::to_owned);
                self.texture_indices[index] = None;
                self.texture_resolved[index] = false;
            }

            if !is_image {
                self.texture_indices[index] = None;
                self.texture_resolved[index] = true;
            } else if self.draw_visible[index] && !self.texture_resolved[index] {
                let filename = self.texture_filenames[index].as_deref();
                let found = filename
                    .filter(|path| !path.is_empty())
                    .and_then(|path| renderer.texture_index(path));
                self.texture_indices[index] = found;
                self.texture_resolved[index] = true;
                if found.is_none() {
                    let shown = filename.unwrap_or("<unset filename>");
                    if self.missing_texture_names.len() < 5
                        && !self.missing_texture_names.iter().any(|name| name.as_str() == shown)
                    {
                        self.missing_texture_names.push(shown.to_owned());
                        eprintln!("hud menu: missing image texture '{shown}'");
                    }
                }
            }

            let is_missing = self.draw_visible[index]
                && is_image
                && self.texture_resolved[index]
                && self.texture_indices[index].is_none();
            match (was_missing, is_missing) {
                (true, false) => self.textures_missing = self.textures_missing.saturating_sub(1),
                (false, true) => self.textures_missing += 1,
                _ => {}
            }
        }
        self.last_inputs = Some(inputs);
    }


    fn draw(&self, renderer: &mut Hud) -> HudDrawStats {
        let mut stats = HudDrawStats {
            tiles_drawn: 0,
            textures_missing: self.textures_missing,
        };
        // c-P1: flat retained items; every field was folded when the item last changed.
        for (index, item) in self.menu.items().iter().enumerate() {
            if !self.draw_visible.get(index).copied().unwrap_or(false) {
                continue;
            }
            // An image without a VUI1 texture row is never a drawable white
            // quad; keep the resource requirement explicit before geometry.
            if item.kind == DrawKind::Image
                && self.texture_indices.get(index).copied().flatten().is_none()
            {
                continue;
            }
            let x = virtual_x_to_screen(item.x);
            let y = item.y * VIRTUAL_TO_SCREEN;
            match item.kind {
                DrawKind::Image => {
                    let Some(texture) = self.texture_indices.get(index).copied().flatten() else {
                        continue;
                    };
                    let natural_size = renderer.texture_size(texture).unwrap_or((0.0, 0.0));
                    let (width, height) = ui::menu_retained::image_draw_size(item.width, item.height, item.zoom, natural_size);
                    if width <= 0.0 || height <= 0.0 {
                        continue;
                    }
                    renderer.quad(&HudQuad {
                        texture,
                        x,
                        y,
                        w: width * VIRTUAL_TO_SCREEN,
                        h: height * VIRTUAL_TO_SCREEN,
                        alpha: item.alpha,
                        rgb: item.rgb,
                    });
                    stats.tiles_drawn += 1;
                }
                DrawKind::Text => {
                    let Some(text) = item.text.as_deref() else {
                        continue;
                    };
                    if text.is_empty() || renderer.line_height(item.font) <= 0.0 {
                        continue;
                    }
                    // c-269: wrap like Font::PrepText at the tile's wrapwidth.
                    let wrapped = item.wrap_width.and_then(|wrap| ::ui::text_layout::wrap_text(&*renderer, item.font, text, wrap));
                    let text = wrapped.as_deref().unwrap_or(text);
                    renderer.text(&HudText {
                        font: item.font,
                        x,
                        y,
                        text,
                        alpha: item.alpha,
                        rgb: item.rgb,
                        justify: item.justify,
                        scale: VIRTUAL_TO_SCREEN * UI_TEXT_DPI,
                    });
                    stats.tiles_drawn += 1;
                }
                DrawKind::Other => {}
            }
        }
        stats
    }
}
fn update_cached_text(slot: &mut Option<String>, value: Option<&MenuValue>) {
    match value {
        Some(MenuValue::Text(source)) => match slot {
            Some(cached) => cached.clone_from(source),
            None => *slot = Some(source.clone()),
        },
        Some(source @ MenuValue::Number(_)) => {
            let formatted = source.as_text();
            match slot {
                Some(cached) => cached.clone_from(&formatted),
                None => *slot = Some(formatted),
            }
        }
        None => *slot = None,
    }
}
/// Retained renderer for the vanilla InventoryMenu XML and its generated rows.
/// Item strings and evaluated tile data are rebuilt only on open/navigation;
/// the ordinary draw path reuses the cached vectors.
fn player_header_number(value: Option<f32>) -> String {
    value
        .filter(|value| value.is_finite())
        .map(|value| format!("{value:.0}"))
        .unwrap_or_default()
}
fn player_header_pair(current: Option<f32>, maximum: Option<f32>) -> String {
    match (
        current.filter(|value| value.is_finite()),
        maximum.filter(|value| value.is_finite()),
    ) {
        (Some(current), Some(maximum)) => format!("{current:.0}/{maximum:.0}"),
        _ => String::new(),
    }
}
fn player_inventory_weight(inventory: &Inventory) -> Option<f32> {
    let weight = inventory.total_weight();
    weight.is_finite().then_some(weight)
}
fn build_player_header_values(
    inventory: &Inventory,
    actor_values: Option<&ActorValueLayers>,
    gmst: GmstView<'_>,
) -> inventory_driver::PlayerHeaderValues {
    let caps = inventory.count_of(BOTTLE_CAP_FORM_ID).max(0);
    let caps = gmst.get_i32("iCapsLimit").map_or(caps, |limit| caps.min(limit));
    let dr_limit = gmst.get_f32("fMaxArmorRating").unwrap_or(85.0);
    let dr = actor_values
        .and_then(|values| values.current_value(AV_DAMAGE_RESISTANCE))
        .map(|value| value.min(dr_limit));
    let dt = actor_values.and_then(|values| values.current_value(AV_DAMAGE_THRESHOLD));
    let hp = actor_values.and_then(|values| values.current_value(AV_HEALTH));
    let hp_base = actor_values.and_then(|values| values.base_value(AV_HEALTH));
    let max_weight = actor_values.and_then(|values| values.current_value(AV_CARRY_WEIGHT));
    inventory_driver::PlayerHeaderValues {
        hp: player_header_pair(hp, hp_base),
        dr: player_header_number(dr),
        dt: player_header_number(dt),
        weight: player_header_pair(player_inventory_weight(inventory), max_weight),
        caps: caps.to_string(),
    }
}
fn selected_inventory_form_id(
    entries: &[InventoryEntry],
    form_ids: &[u32],
    tab: InventoryTab,
    selected: usize,
) -> Option<u32> {
    entries.iter().zip(form_ids.iter())
        .filter(|(entry, _)| entry.category == tab)
        .nth(selected)
        .map(|(_, form_id)| *form_id)
}
pub struct InventoryMenuView {
    menu: RetainedMenu,
    gmst_bytes: Vec<u8>,
    icon_bytes: Vec<u8>,
    vui_path: PathBuf,
    texture_lease: Vec<u32>,
    vui_loaded: bool,
    icon_cache: Box<IconCache<ICON_GPU_SLOTS>>,
    gpu_icon_slots: [GpuIconSlot; ICON_GPU_SLOTS],
    gpu_icon_clock: u64,
    gpu_icon_textures: Option<[u32; ICON_GPU_SLOTS]>,
    build: InventoryMenuBuild,
    player_header: inventory_driver::PlayerHeaderValues,
    entries: Vec<InventoryEntry>,
    entry_form_ids: Vec<u32>,
    texture_indices: Vec<Option<u32>>,
    texture_cache_ready: bool,
    tab_font: u8,
    tabline_laid_out: bool,
    tab: InventoryTab,
    selected: usize,
    dirty: bool,
    textures_missing: usize,
    missing_texture_names: Vec<String>,
}

impl InventoryMenuView {
    pub fn load(data_dir: &str, measure: Option<&dyn ui::text_layout::TextMeasure>) -> Result<(Self, Vec<String>), String> {
        let root = Path::new(data_dir);
        let gmst_path = root.join(GMST_FILE);
        let gmst_bytes = fs::read(&gmst_path)
            .map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let gmst = GmstView::parse(&gmst_bytes)
            .map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let icon_path = root.join("ui").join("item_icons.iic");
        let icon_bytes = fs::read(&icon_path)
            .map_err(|error| format!("{}: {error}", icon_path.display()))?;
        IconFile::parse(&icon_bytes)
            .map_err(|error| format!("{}: {error}", icon_path.display()))?;
        let environment = GmstMenuEnvironment { gmst };
        let menu_root = root.join("ui").join("menus");
        let mut menu = MenuInstance::load(
            inventory_driver::INVENTORY_MENU_FILE,
            f64::from(VIRTUAL_W),
            f64::from(VIRTUAL_H),
            |requested| read_menu_file(&menu_root, requested),
            &environment,
        )?;
        let (build, mut warnings) = inventory_driver::create_inventory_menu(&mut menu, &environment)?;
        inventory_driver::update_inventory_menu(
            &mut menu,
            &[],
            &build,
            0,
            InventoryTab::Weapons,
        );
        warnings.extend(menu.warnings().iter().cloned());
        // Build the compiled evaluator and renderer-independent draw list once,
        // after the row templates and their initial hidden state are installed.
        // c-269: compile with the font measure so text tiles get engine sizes.
        let measured;
        let compile_env: &dyn ui::menu_eval::MenuEnvironment = match measure {
            Some(measure) => { measured = ui::text_layout::MeasuredEnvironment { base: &environment, measure }; &measured }
            None => &environment,
        };
        let menu = RetainedMenu::new(menu, compile_env);
        let item_count = menu.items().len();
        let tab_font = build.tab_label_tile_index(0)
            .and_then(|index| menu.items().get(index))
            .map_or(1, |item| item.font);
        Ok((
            Self {
                menu,
                gmst_bytes,
                icon_bytes,
                vui_path: root.join("ui").join("inventory_menu.vui"),
                texture_lease: Vec::new(),
                vui_loaded: false,
                icon_cache: Box::new(IconCache::new()),
                gpu_icon_slots: [GpuIconSlot::EMPTY; ICON_GPU_SLOTS],
                gpu_icon_clock: 0,
                gpu_icon_textures: None,
                build,
                player_header: inventory_driver::PlayerHeaderValues::default(),
                entries: Vec::with_capacity(64),
                entry_form_ids: Vec::with_capacity(64),
                texture_indices: vec![None; item_count],
                texture_cache_ready: false,
                tab_font,
                tabline_laid_out: false,
                tab: InventoryTab::Weapons,
                selected: 0,
                dirty: true,
                textures_missing: 0,
                missing_texture_names: Vec::with_capacity(3),
            },
            warnings,
        ))
    }
    /// Ensure the inventory menu's VUI1 rows are resident; later opens are cache hits.
    pub fn open(&mut self, renderer: &mut Hud) -> Result<(), String> {
        if !self.vui_loaded {
            self.texture_lease = renderer.load_vui1_file(&self.vui_path)?;
            self.vui_loaded = true;
        }
        // The startup preload calls open() before input is enabled. Rebuild
        // there so the first START press only applies the changed inventory.
        if self.dirty {
            self.rebuild(renderer);
        }
        Ok(())
    }
    /// Keep the VUI1 lease, retained draw list, and texture-index cache alive.
    pub fn close(&mut self, _renderer: &mut Hud) {}
    /// Snapshot the current player inventory when the menu opens. Unknown
    /// FormIDs remain visible in Misc. rather than being silently discarded.
    pub fn set_inventory(&mut self, inventory: &Inventory, catalog: Option<&ItemTable<'_>>) {
        self.entries.clear();
        self.entry_form_ids.clear();
        let count = inventory.slot_count.min(inventory.slots.len());
        if count > self.entries.capacity() {
            self.entries.reserve(count - self.entries.capacity());
        }
        if count > self.entry_form_ids.capacity() {
            self.entry_form_ids.reserve(count - self.entry_form_ids.capacity());
        }
        let mut rows = Vec::with_capacity(count);
        for slot in &inventory.slots[..count] {
            if slot.count <= 0 {
                continue;
            }
            let info = catalog.and_then(|table| table.get(slot.item_id));
            let stats = info.map(item_stats_from_catalog_item).unwrap_or_default();
            let (name, weight, value, icon_path, category) = match info {
                Some(item) => (
                    item.name.to_owned(),
                    item.weight,
                    item.value,
                    item.icon.to_owned(),
                    item_type_tab(item.kind),
                ),
                None => (
                    format!("ITEM {:08X}", slot.item_id),
                    slot.unit_weight,
                    slot.unit_value,
                    String::new(),
                    InventoryTab::Misc,
                ),
            };
            rows.push((InventoryEntry {
                name,
                count: slot.count,
                weight,
                value,
                icon_path,
                category,
                stats,
            }, slot.item_id));
        }
        rows.sort_by(|(left, _), (right, _)| {
            inventory_tab_rank(left.category)
                .cmp(&inventory_tab_rank(right.category))
                .then_with(|| left.name.to_ascii_lowercase().cmp(&right.name.to_ascii_lowercase()))
        });
        for (entry, form_id) in rows {
            self.entries.push(entry);
            self.entry_form_ids.push(form_id);
        }
        self.tab = InventoryTab::Weapons;
        self.selected = 0;
        self.dirty = true;
    }
    /// Snapshot the player's native status-line values with the inventory.
    pub fn set_player_header(
        &mut self,
        inventory: &Inventory,
        actor_values: Option<&ActorValueLayers>,
    ) {
        let gmst = GmstView::parse_prevalidated(&self.gmst_bytes)
            .expect("GMS1 bytes changed after successful InventoryMenu load");
        self.player_header = build_player_header_values(inventory, actor_values, gmst);
        self.dirty = true;
    }
    /// D-pad up/down selects rows; left/right selects the vanilla category tabs.
    pub fn navigate(&mut self, up: bool, down: bool, left: bool, right: bool) {
        let old_tab = self.tab;
        let old_selected = self.selected;
        if left {
            self.tab = self.tab.previous();
            self.selected = 0;
        } else if right {
            self.tab = self.tab.next();
            self.selected = 0;
        }
        let count = self.entries.iter().filter(|entry| entry.category == self.tab).count();
        if up && self.selected > 0 {
            self.selected -= 1;
        }
        if down && self.selected + 1 < count {
            self.selected += 1;
        }
        if old_tab != self.tab || old_selected != self.selected {
            self.dirty = true;
        }
    }
    /// FormID behind the selected Weapons-tab row, preserving the menu's sort order.
    pub fn selected_weapon_form_id(&self) -> Option<u32> {
        if self.tab != InventoryTab::Weapons {
            return None;
        }
        selected_inventory_form_id(
            &self.entries,
            &self.entry_form_ids,
            InventoryTab::Weapons,
            self.selected,
        )
    }
    pub fn draw(&mut self, renderer: &mut Hud) -> HudDrawStats {
        if self.dirty {
            self.rebuild(renderer);
        }
        let mut stats = HudDrawStats {
            tiles_drawn: 0,
            textures_missing: self.textures_missing,
        };
        for (index, item) in self.menu.items().iter().enumerate() {
            if !item.visible {
                continue;
            }
            if item.kind == DrawKind::Image
                && self.texture_indices.get(index).copied().flatten().is_none()
            {
                // No icon-cache entry yet: leave the vanilla tile empty.
                continue;
            }
            let (x, y) = pipboy_to_screen(item.x, item.y);
            match item.kind {
                DrawKind::Image => {
                    let Some(texture) = self.texture_indices.get(index).copied().flatten() else {
                        continue;
                    };
                    let natural_size = renderer.texture_size(texture).unwrap_or((0.0, 0.0));
                    let (width, height) = ui::menu_retained::image_draw_size(item.width, item.height, item.zoom, natural_size);
                    if width <= 0.0 || height <= 0.0 {
                        continue;
                    }
                    renderer.quad(&HudQuad {
                        texture,
                        x,
                        y,
                        w: width * PIPBOY_TO_SCREEN,
                        h: height * PIPBOY_TO_SCREEN,
                        alpha: item.alpha,
                        rgb: item.rgb,
                    });
                    stats.tiles_drawn += 1;
                }
                DrawKind::Text => {
                    let Some(text) = item.text.as_deref() else {
                        continue;
                    };
                    if text.is_empty() || renderer.line_height(item.font) <= 0.0 {
                        continue;
                    }
                    // c-269: wrap like Font::PrepText at the tile's wrapwidth.
                    let wrapped = item.wrap_width.and_then(|wrap| ::ui::text_layout::wrap_text(&*renderer, item.font, text, wrap));
                    let text = wrapped.as_deref().unwrap_or(text);
                    renderer.text(&HudText {
                        font: item.font,
                        x,
                        y,
                        text,
                        alpha: item.alpha,
                        rgb: item.rgb,
                        justify: item.justify,
                        scale: PIPBOY_TO_SCREEN * UI_TEXT_DPI,
                    });
                    stats.tiles_drawn += 1;
                }
                DrawKind::Other => {}
            }
        }
        stats
    }
    fn rebuild(&mut self, renderer: &mut Hud) {
        let gmst = GmstView::parse_prevalidated(&self.gmst_bytes)
            .expect("GMS1 bytes changed after successful InventoryMenu load");
        let environment = GmstMenuEnvironment { gmst };
        let environment = ui::text_layout::MeasuredEnvironment { base: &environment, measure: &*renderer };
        self.selected = inventory_driver::update_inventory_menu(
            &mut self.menu,
            &self.entries,
            &self.build,
            self.selected,
            self.tab,
        );
        inventory_driver::update_item_stats_menu(
            &mut self.menu,
            &self.entries,
            &self.build,
            self.selected,
            self.tab,
            gmst.get_string("sWeight"),
            gmst.get_string("sValue"),
        );
        inventory_driver::update_player_header_menu(&mut self.menu, &self.build, &self.player_header);
        if !self.tabline_laid_out {
            if let Err(error) = inventory_driver::layout_tabline(
                &mut self.menu,
                inventory_driver::INVENTORY_TABLINE_PATH,
                &inventory_driver::INVENTORY_TAB_LABELS,
                &|text| renderer.text_width(self.tab_font, text),
            ) {
                eprintln!("inventory tabline layout failed: {error}");
            } else {
                self.tabline_laid_out = true;
            }
        }
        self.menu.update(&environment);
        if self.gpu_icon_textures.is_none() {
            match renderer.reserve_dynamic_textures::<ICON_GPU_SLOTS>() {
                Ok(textures) => {
                    self.gpu_icon_textures = Some(textures);
                    self.texture_cache_ready = false;
                }
                Err(error) => eprintln!("inventory icon texture reserve failed: {error}"),
            }
        }
        let item_count = self.menu.items().len();
        if self.texture_indices.len() != item_count {
            self.texture_indices.resize(item_count, None);
            self.texture_cache_ready = false;
        }
        let items = self.menu.items();
        let changed_items = self.menu.changed_items();
        let refresh_all = !self.texture_cache_ready;
        let refresh_images = refresh_all || changed_items.iter().any(|index| {
            items.get(*index as usize)
                .is_some_and(|item| item.kind == DrawKind::Image)
        });
        if refresh_images {
            let icon_file = IconFile::parse(&self.icon_bytes)
                .expect("IIC1 bytes changed after successful InventoryMenu load");
            let gpu_textures = self.gpu_icon_textures;
            let texture_indices = &mut self.texture_indices;
            let icon_cache = &mut self.icon_cache;
            let gpu_icon_slots = &mut self.gpu_icon_slots;
            let gpu_icon_clock = &mut self.gpu_icon_clock;
            let missing_texture_names = &mut self.missing_texture_names;
            if refresh_all {
                for (index, item) in items.iter().enumerate() {
                    if item.kind == DrawKind::Image {
                        refresh_inventory_texture(
                            index, item, renderer, &icon_file, gpu_textures, icon_cache,
                            gpu_icon_slots, gpu_icon_clock, texture_indices,
                            missing_texture_names,
                        );
                    }
                }
            } else {
                for &changed_index in changed_items {
                    let index = changed_index as usize;
                    if let Some(item) = items.get(index) {
                        if item.kind == DrawKind::Image {
                            refresh_inventory_texture(
                                index, item, renderer, &icon_file, gpu_textures, icon_cache,
                                gpu_icon_slots, gpu_icon_clock, texture_indices,
                                missing_texture_names,
                            );
                        }
                    }
                }
            }
            let mut missing = 0;
            for (index, item) in items.iter().enumerate() {
                if item.kind == DrawKind::Image
                    && item.visible
                    && item.filename.as_deref().is_some_and(|path| !path.is_empty())
                    && texture_indices[index].is_none()
                {
                    missing += 1;
                }
            }
            self.textures_missing = missing;
            self.texture_cache_ready = true;
        }
        self.dirty = false;
    }
}
#[derive(Debug, Clone)]
struct ContainerMenuEntry {
    name: String,
    count: i32,
    /// Index in ContainerRecord::items; filtered zero-count rows must not
    /// change the index passed to game::containers::take_one.
    source_index: usize,
}
/// Retained renderer for the vanilla ContainerMenu and its two native list
/// boxes. XML/GMST parsing happens at load; VUI1 textures are leased on entry.
/// The ordinary draw path reuses cached evaluated tiles and text strings.
pub struct ContainerMenuView {
    menu: MenuInstance,
    gmst_bytes: Vec<u8>,
    build: ContainerMenuBuild,
    vui_path: PathBuf,
    texture_lease: Vec<u32>,
    vui_loaded: bool,
    player_items: Vec<ContainerMenuEntry>,
    container_items: Vec<ContainerMenuEntry>,
    title: String,
    side: ContainerListSide,
    selected: usize,
    evaluated: Vec<EvaluatedTile>,
    texture_indices: Vec<Option<u32>>,
    text_values: Vec<Option<String>>,
    textures_missing: usize,
    dirty: bool,
}

impl ContainerMenuView {
    pub fn load(data_dir: &str) -> Result<(Self, Vec<String>), String> {
        let root = Path::new(data_dir);
        let gmst_path = root.join(GMST_FILE);
        let gmst_bytes = fs::read(&gmst_path)
            .map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let gmst = GmstView::parse(&gmst_bytes)
            .map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let environment = GmstMenuEnvironment { gmst };
        let menu_root = root.join("ui").join("menus");
        let mut menu = MenuInstance::load(
            container_driver::CONTAINER_MENU_FILE,
            f64::from(VIRTUAL_W),
            f64::from(VIRTUAL_H),
            |requested| read_menu_file(&menu_root, requested),
            &environment,
        )?;

        // The translated native code identifies ITEM_TEMPLATE_NAME by an
        // address but does not publish the string. Prefer the stock UI
        // community-documented list_item_template only when it is actually
        // present in this menu's expanded XML; never instantiate a missing
        // or similarly named template as a silent fallback.
        let item_template_name = container_driver::resolve_container_item_template(&menu, &environment)?; // c-257: C2 resolver
        let (build, mut warnings) =
            container_driver::create_container_menu(&mut menu, &item_template_name, &environment)?;
        warnings.extend(menu.warnings().iter().cloned());
        Ok((Self {
            menu,
            gmst_bytes,
            build,
            vui_path: root.join("ui").join("container_menu.vui"),
            texture_lease: Vec::new(),
            vui_loaded: false,
            player_items: Vec::with_capacity(64),
            container_items: Vec::new(),
            title: String::new(),
            side: ContainerListSide::Container,
            selected: 0,
            evaluated: Vec::new(),
            texture_indices: Vec::new(),
            text_values: Vec::new(),
            textures_missing: 0,
            dirty: true,
        }, warnings))
    }
    /// Ensure the container menu's VUI1 rows are resident; later opens are cache hits.
    pub fn open(&mut self, renderer: &mut Hud) -> Result<(), String> {
        if !self.vui_loaded {
            self.texture_lease = renderer.load_vui1_file(&self.vui_path)?;
            self.vui_loaded = true;
        }
        self.dirty = true;
        Ok(())
    }
    /// Keep VUI1 textures resident; invalidate only the per-open draw cache.
    pub fn close(&mut self, _renderer: &mut Hud) {
        self.texture_indices.clear();
        self.dirty = true;
    }
    /// Snapshot both sides on open and after a successful transfer.
    pub fn refresh(
        &mut self,
        inventory: &Inventory,
        container: &game::containers::ContainerRecord,
        catalog: Option<&ItemTable<'_>>,
    ) {
        self.player_items.clear();
        let slot_count = inventory.slot_count.min(inventory.slots.len());
        for (source_index, slot) in inventory.slots[..slot_count].iter().enumerate() {
            if slot.count <= 0 { continue; }
            let name = catalog
                .and_then(|table| table.get(slot.item_id))
                .map(|item| item.name.to_owned())
                .unwrap_or_else(|| format!("ITEM {:08X}", slot.item_id));
            self.player_items.push(ContainerMenuEntry {
                name,
                count: slot.count,
                source_index,
            });
        }
        self.container_items.clear();
        for (source_index, item) in container.items.iter().enumerate() {
            if item.count <= 0 { continue; }
            let name = if item.name.is_empty() {
                format!("ITEM {:08X}", item.item_id)
            } else {
                item.name.clone()
            };
            self.container_items.push(ContainerMenuEntry {
                name,
                count: item.count,
                source_index,
            });
        }
        self.title.clone_from(&container.name);
        let count = match self.side {
            ContainerListSide::Player => self.player_items.len(),
            ContainerListSide::Container => self.container_items.len(),
        };
        self.selected = self.selected.min(count.saturating_sub(1));
        self.dirty = true;
    }

    /// D-pad left/right switches the focused list; up/down moves within it.
    pub fn navigate(&mut self, up: bool, down: bool, left: bool, right: bool) {
        let old_side = self.side;
        let old_selected = self.selected;
        if left {
            self.side = ContainerListSide::Player;
        } else if right {
            self.side = ContainerListSide::Container;
        }
        if old_side != self.side { self.selected = 0; }
        let count = match self.side {
            ContainerListSide::Player => self.player_items.len(),
            ContainerListSide::Container => self.container_items.len(),
        };
        if up && self.selected > 0 { self.selected -= 1; }
        if down && self.selected + 1 < count { self.selected += 1; }
        if old_side != self.side || old_selected != self.selected { self.dirty = true; }
    }

    pub fn active_side(&self) -> ContainerListSide { self.side }

    /// Return the underlying ContainerRecord::items index of the selected
    /// visible row. This remains correct when zero-count rows are filtered.
    pub fn selected_container_item(&self) -> Option<usize> {
        if self.side != ContainerListSide::Container { return None; }
        self.container_items.get(self.selected).map(|entry| entry.source_index)
    }

    pub fn draw(&mut self, renderer: &mut Hud) -> HudDrawStats {
        if self.dirty { self.rebuild(renderer); }
        let mut stats = HudDrawStats {
            tiles_drawn: 0,
            textures_missing: self.textures_missing,
        };
        for (index, tile) in self.evaluated.iter().enumerate() {
            if !tile_is_visible(&self.evaluated, index) { continue; }
            if tile.kind.eq_ignore_ascii_case("image")
                && self.texture_indices.get(index).copied().flatten().is_none()
            {
                continue;
            }
            let (virtual_x, virtual_y) = tile_position(&self.evaluated, index);
            let x = virtual_x_to_screen(virtual_x);
            let y = virtual_y * VIRTUAL_TO_SCREEN;
            let alpha = trait_number(tile, "alpha").unwrap_or(255.0);
            let rgb = [
                trait_channel(tile, "red"),
                trait_channel(tile, "green"),
                trait_channel(tile, "blue"),
            ];
            if tile.kind.eq_ignore_ascii_case("image") {
                let Some(texture) = self.texture_indices.get(index).copied().flatten() else { continue; };
                let natural_size = renderer.texture_size(texture).unwrap_or((0.0, 0.0));
                let (width, height) = ui::menu_retained::image_draw_size(trait_number(tile, "width"), trait_number(tile, "height"), trait_number(tile, "zoom"), natural_size);
                if width <= 0.0 || height <= 0.0 { continue; }
                renderer.quad(&HudQuad {
                    texture,
                    x,
                    y,
                    w: width * VIRTUAL_TO_SCREEN,
                    h: height * VIRTUAL_TO_SCREEN,
                    alpha,
                    rgb,
                });
                stats.tiles_drawn += 1;
            } else if tile.kind.eq_ignore_ascii_case("text") {
                let Some(text) = self.text_values.get(index).and_then(Option::as_deref) else { continue; };
                if text.is_empty() { continue; }
                let font = trait_number(tile, "font").unwrap_or(1.0).trunc().clamp(1.0, 9.0) as u8;
                if renderer.line_height(font) <= 0.0 { continue; }
                let justify = trait_number(tile, "justify").unwrap_or(1.0).trunc() as u8;
                let wrapped = trait_number(tile, "wrapwidth").and_then(|wrap| ::ui::text_layout::wrap_text(&*renderer, font, text, wrap));
                let text = wrapped.as_deref().unwrap_or(text);
                renderer.text(&HudText { font, x, y, text, alpha, rgb, justify, scale: VIRTUAL_TO_SCREEN * UI_TEXT_DPI });
                stats.tiles_drawn += 1;
            }
        }
        stats
    }

    fn rebuild(&mut self, renderer: &Hud) {
        let player_rows: Vec<ListRowData<'_>> = self.player_items.iter()
            .map(|entry| ListRowData { name: &entry.name, count: entry.count })
            .collect();
        let container_rows: Vec<ListRowData<'_>> = self.container_items.iter()
            .map(|entry| ListRowData { name: &entry.name, count: entry.count })
            .collect();
        container_driver::set_container_title(&mut self.menu, &self.build, &self.title);
        container_driver::update_container_menu(
            &mut self.menu,
            &self.build,
            &player_rows,
            &container_rows,
            self.side,
            self.selected,
        );
        let gmst = GmstView::parse_prevalidated(&self.gmst_bytes)
            .expect("GMS1 bytes changed after successful ContainerMenu load");
        let environment = GmstMenuEnvironment { gmst };
        let environment = ui::text_layout::MeasuredEnvironment { base: &environment, measure: renderer };
        let next = self.menu.evaluate(&environment).to_vec();
        self.texture_indices.clear();
        self.texture_indices.reserve(next.len());
        self.text_values.clear();
        self.text_values.reserve(next.len());
        self.textures_missing = 0;
        for (index, tile) in next.iter().enumerate() {
            let texture = if tile.kind.eq_ignore_ascii_case("image") && tile_is_visible(&next, index) {
                let filename = tile.filename.as_ref().and_then(value_as_str);
                let found = filename.filter(|path| !path.is_empty())
                    .and_then(|path| renderer.texture_index(path));
                if filename.is_some_and(|path| !path.is_empty()) && found.is_none() {
                    self.textures_missing += 1;
                }
                found
            } else { None };
            self.texture_indices.push(texture);
            self.text_values.push(tile.string.as_ref().map(MenuValue::as_text));
        }
        self.evaluated = next;
        self.dirty = false;
    }
}

#[cfg(test)]
mod container_menu_tests {
    use super::*;
    use game::containers::{ContainerItem, ContainerRecord, ContainerTakeState};
    use ui::menu_eval::EmptyMenuEnvironment;

    const XML: &str = r#"
<menu name="ContainerMenu">
  <rect name="NOGLOW_BRANCH">
    <rect name="CM_ItemsRect">
      <hotrect name="CM_Items_InventoryList"><_scroll_delta>24</_scroll_delta></hotrect>
    </rect>
    <rect name="CM_ContainerRect">
      <text name="CM_ContainerTitle"><string>Old title</string></text>
      <hotrect name="CM_Container_InventoryList"><_scroll_delta>24</_scroll_delta></hotrect>
    </rect>
  </rect>
  <template name="SyntheticContainerRow">
    <image name="ContainerRow"><height>20</height>
      <image name="ContainerRowMarker"><visible>0</visible></image>
      <text name="ListItemText"><string><copy src="parent()" trait="string"/></string></text>
    </image>
  </template>
</menu>
"#;

    fn fixture() -> ContainerMenuView {
        let mut menu = MenuInstance::load(
            container_driver::CONTAINER_MENU_FILE,
            f64::from(VIRTUAL_W),
            f64::from(VIRTUAL_H),
            |path| {
                path.eq_ignore_ascii_case(container_driver::CONTAINER_MENU_FILE)
                    .then(|| (XML.as_bytes().to_vec(), "hand-built ContainerMenu fixture".to_owned()))
            },
            &EmptyMenuEnvironment,
        ).unwrap();
        let (build, warnings) = container_driver::create_container_menu(
            &mut menu,
            "SyntheticContainerRow",
            &EmptyMenuEnvironment,
        ).unwrap();
        assert!(warnings.is_empty(), "unexpected row warnings: {warnings:?}");
        ContainerMenuView {
            menu,
            gmst_bytes: Vec::new(),
            build,
            vui_path: PathBuf::new(),
            texture_lease: Vec::new(),
            vui_loaded: false,
            player_items: Vec::new(),
            container_items: Vec::new(),
            title: String::new(),
            side: ContainerListSide::Container,
            selected: 0,
            evaluated: Vec::new(),
            texture_indices: Vec::new(),
            text_values: Vec::new(),
            textures_missing: 0,
            dirty: true,
        }
    }

    #[test]
    fn navigation_and_take_operations_refresh_both_sides() {
        let mut view = fixture();
        let mut inventory = Inventory::new();
        assert!(inventory.add_item(0x10, 1, 0.5, 2));
        let mut container = ContainerRecord {
            ref_form_id: 0x100,
            base_form_id: 0x200,
            pos: [0.0, 0.0, 0.0],
            lock_level: 0,
            respawns: false,
            name: "Abandoned Shack Safe".to_owned(),
            items: vec![
                ContainerItem { item_id: 0x20, count: 2, unit_weight: 1.0, unit_value: 10, kind_code: 0, flags: 0, name: "Stimpak".to_owned() },
                ContainerItem { item_id: 0x30, count: 3, unit_weight: 0.0, unit_value: 0, kind_code: 0, flags: game::containers::CONTAINER_ITEM_UNRESOLVED, name: "Unresolved leveled item".to_owned() },
                ContainerItem { item_id: 0x40, count: 0, unit_weight: 0.0, unit_value: 0, kind_code: 0, flags: 0, name: "Empty row".to_owned() },
            ],
            disabled: false,
        };
        let mut takes = ContainerTakeState::new();
        view.refresh(&inventory, &container, None);
        assert_eq!(view.title, "Abandoned Shack Safe");
        assert_eq!(view.player_items.len(), 1);
        assert_eq!(view.container_items.len(), 2);
        assert_eq!(view.selected_container_item(), Some(0));

        // The D-pad switches to the player list and back without conflating
        // visible row positions with the source CNTO index.
        view.navigate(false, false, true, false);
        assert_eq!(view.active_side(), ContainerListSide::Player);
        assert_eq!(view.selected_container_item(), None);
        view.navigate(false, false, false, true);
        assert_eq!(view.active_side(), ContainerListSide::Container);

        assert!(game::containers::take_one(&mut takes, &mut container, 0, &mut inventory));
        view.refresh(&inventory, &container, None);
        assert_eq!(view.player_items.len(), 2);
        assert_eq!(view.container_items[0].count, 1);

        // Take-all moves the remaining resolved unit but keeps the unresolved
        // row visible and mapped to its original item index (1).
        assert_eq!(game::containers::take_all(&mut takes, &mut container, &mut inventory), 1);
        view.refresh(&inventory, &container, None);
        assert_eq!(view.player_items.iter().find(|row| row.name == "ITEM 00000020").map(|row| row.count), Some(2));
        assert_eq!(view.container_items.len(), 1);
        assert_eq!(view.container_items[0].source_index, 1);
        assert_eq!(view.selected_container_item(), Some(1));
    }
}

struct DialogVuiTexture {
    width: u32,
    height: u32,
    source_path: String,
    rgba: Vec<u8>,
}

fn dialog_vui_u16(bytes: &[u8], offset: usize, field: &str) -> Result<u16, String> {
    let end = offset
        .checked_add(2)
        .ok_or_else(|| format!("VUI1 {field}: offset overflow"))?;
    let value = bytes
        .get(offset..end)
        .ok_or_else(|| format!("VUI1 {field}: truncated"))?;
    Ok(u16::from_le_bytes([value[0], value[1]]))
}

fn dialog_vui_u32(bytes: &[u8], offset: usize, field: &str) -> Result<u32, String> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| format!("VUI1 {field}: offset overflow"))?;
    let value = bytes
        .get(offset..end)
        .ok_or_else(|| format!("VUI1 {field}: truncated"))?;
    Ok(u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}

fn dialog_vui_range(
    total_len: usize,
    offset: u32,
    byte_len: usize,
    field: &str,
) -> Result<std::ops::Range<usize>, String> {
    let start = usize::try_from(offset)
        .map_err(|_| format!("VUI1 {field}: offset exceeds usize"))?;
    let end = start
        .checked_add(byte_len)
        .ok_or_else(|| format!("VUI1 {field}: range overflow"))?;
    if end > total_len {
        return Err(format!("VUI1 {field}: range {start}..{end} exceeds {total_len} bytes"));
    }
    Ok(start..end)
}

/// Read the texture payloads from the dedicated DialogMenu VUI1 file. Hud's
/// initial load owns hud_main_menu.vui, so these rows are uploaded as dynamic
/// textures and bound by their normalized source paths below.
fn parse_dialog_vui_textures(bytes: &[u8]) -> Result<Vec<DialogVuiTexture>, String> {
    if bytes.len() < DIALOG_VUI_HEADER_SIZE {
        return Err("VUI1: header is truncated".to_owned());
    }
    if bytes.get(..4) != Some(&b"VUI1"[..]) {
        return Err("VUI1: bad magic".to_owned());
    }
    let version = dialog_vui_u16(bytes, 4, "version")?;
    let header_size = dialog_vui_u16(bytes, 6, "header size")?;
    if version != 1 {
        return Err(format!("VUI1: unsupported version {version}"));
    }
    if usize::from(header_size) != DIALOG_VUI_HEADER_SIZE {
        return Err(format!("VUI1: unexpected header size {header_size}"));
    }
    let tile_count = usize::try_from(dialog_vui_u32(bytes, 16, "tile count")?)
        .map_err(|_| "VUI1: tile count exceeds usize".to_owned())?;
    let texture_count = usize::try_from(dialog_vui_u32(bytes, 20, "texture count")?)
        .map_err(|_| "VUI1: texture count exceeds usize".to_owned())?;
    let tile_table_offset = dialog_vui_u32(bytes, 24, "tile table offset")?;
    let texture_table_offset = dialog_vui_u32(bytes, 28, "texture table offset")?;
    let strings_offset = dialog_vui_u32(bytes, 32, "strings offset")?;
    let pixel_data_offset = dialog_vui_u32(bytes, 36, "pixel-data offset")?;
    let total_len = usize::try_from(dialog_vui_u32(bytes, 40, "total length")?)
        .map_err(|_| "VUI1: total length exceeds usize".to_owned())?;
    if total_len != bytes.len() {
        return Err(format!(
            "VUI1: total_len {total_len} does not match file length {}",
            bytes.len()
        ));
    }
    if usize::try_from(strings_offset).unwrap_or(usize::MAX) > total_len
        || usize::try_from(pixel_data_offset).unwrap_or(usize::MAX) > total_len
    {
        return Err("VUI1: strings or pixel-data offset is outside the file".to_owned());
    }
    if tile_count != 0 {
        let tile_bytes = tile_count
            .checked_mul(DIALOG_VUI_TILE_SIZE)
            .ok_or_else(|| "VUI1: tile table size overflow".to_owned())?;
        let tile_range = dialog_vui_range(total_len, tile_table_offset, tile_bytes, "tile table")?;
        if tile_range.start < DIALOG_VUI_HEADER_SIZE {
            return Err("VUI1: tile table overlaps header".to_owned());
        }
    }
    let texture_bytes = texture_count
        .checked_mul(DIALOG_VUI_TEXTURE_SIZE)
        .ok_or_else(|| "VUI1: texture table size overflow".to_owned())?;
    let texture_range = dialog_vui_range(
        total_len,
        texture_table_offset,
        texture_bytes,
        "texture table",
    )?;
    if texture_count != 0 && texture_range.start < DIALOG_VUI_HEADER_SIZE {
        return Err("VUI1: texture table overlaps header".to_owned());
    }
    let mut textures = Vec::with_capacity(texture_count);
    for index in 0..texture_count {
        let row = texture_range.start + index * DIALOG_VUI_TEXTURE_SIZE;
        let width = dialog_vui_u32(bytes, row, "texture width")?;
        let height = dialog_vui_u32(bytes, row + 4, "texture height")?;
        let pixel_offset = dialog_vui_u32(bytes, row + 8, "texture pixel offset")?;
        let pixel_len = dialog_vui_u32(bytes, row + 12, "texture pixel length")?;
        let path_offset = dialog_vui_u32(bytes, row + 16, "texture path offset")?;
        let path_len = dialog_vui_u32(bytes, row + 20, "texture path length")?;
        let width_usize = usize::try_from(width)
            .map_err(|_| format!("VUI1 texture {index}: width exceeds usize"))?;
        let height_usize = usize::try_from(height)
            .map_err(|_| format!("VUI1 texture {index}: height exceeds usize"))?;
        if width_usize == 0 || height_usize == 0 {
            return Err(format!("VUI1 texture {index}: zero dimensions"));
        }
        let expected_len = width_usize
            .checked_mul(height_usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| format!("VUI1 texture {index}: pixel size overflow"))?;
        if usize::try_from(pixel_len).ok() != Some(expected_len) {
            return Err(format!(
                "VUI1 texture {index}: pixel_len {pixel_len} does not equal {expected_len}"
            ));
        }
        if pixel_offset < pixel_data_offset {
            return Err(format!("VUI1 texture {index}: pixel payload precedes pixel_data_offset"));
        }
        let pixel_range = dialog_vui_range(total_len, pixel_offset, expected_len, "texture pixels")?;
        let source_path = if path_len != 0 {
            if path_offset < strings_offset {
                return Err(format!("VUI1 texture {index}: path precedes strings_offset"));
            }
            let path_range = dialog_vui_range(
                total_len,
                path_offset,
                usize::try_from(path_len)
                    .map_err(|_| format!("VUI1 texture {index}: path length exceeds usize"))?,
                "texture path",
            )?;
            std::str::from_utf8(&bytes[path_range])
                .map_err(|_| format!("VUI1 texture {index}: path is not UTF-8"))?
                .trim_end_matches('\0')
                .to_owned()
        } else {
            String::new()
        };
        textures.push(DialogVuiTexture {
            width,
            height,
            source_path,
            rgba: bytes[pixel_range].to_vec(),
        });
    }
    Ok(textures)
}

fn normalize_dialog_texture_path(path: &str) -> String {
    let raw = path.trim().trim_matches('"').replace('/', "\\");
    let mut components = Vec::new();
    for component in raw.split('\\') {
        match component {
            "" | "." => {}
            ".." => {
                components.pop();
            }
            value => components.push(value.to_ascii_lowercase()),
        }
    }
    let mut normalized = components.join("\\");
    loop {
        if let Some(rest) = normalized.strip_prefix("data\\textures\\") {
            normalized = rest.to_owned();
        } else if let Some(rest) = normalized.strip_prefix("textures\\") {
            normalized = rest.to_owned();
        } else if let Some(rest) = normalized.strip_prefix("data\\") {
            normalized = rest.to_owned();
        } else {
            break;
        }
    }
    normalized.trim_start_matches('\\').to_owned()
}

#[derive(Debug)]
struct DialogMenuSnapshot {
    speaker_name: String,
    speaker_text: Option<String>,
    topics: Vec<String>,
    selected: usize,
    showing_text: bool,
}

impl DialogMenuSnapshot {
    fn from_view(view: &DialogView<'_>) -> Self {
        Self {
            speaker_name: view.speaker_name.to_owned(),
            speaker_text: view.speaker_text.map(str::to_owned),
            topics: view.topics.iter().map(|topic| (*topic).to_owned()).collect(),
            selected: view.selected,
            showing_text: view.showing_text,
        }
    }

    fn matches(&self, view: &DialogView<'_>) -> bool {
        self.speaker_name.as_str() == view.speaker_name
            && self.speaker_text.as_deref() == view.speaker_text
            && self.topics.len() == view.topics.len()
            && self
                .topics
                .iter()
                .zip(view.topics.iter())
                .all(|(left, right)| left.as_str() == *right)
            && self.selected == view.selected
            && self.showing_text == view.showing_text
    }
}
/// Retained renderer for the vanilla DialogMenu XML and its dedicated VUI1
/// textures, acquired on entry. Evaluated tiles and text values are rebuilt
/// only when the visible dialogue view changes.
pub struct DialogMenuView {
    menu: MenuInstance,
    gmst_bytes: Vec<u8>,
    build: dialog_driver::DialogMenuBuild,
    vui_path: PathBuf,
    texture_lease: Vec<u32>,
    vui_loaded: bool,
    last_view: Option<DialogMenuSnapshot>,
    evaluated: Vec<EvaluatedTile>,
    texture_indices: Vec<Option<u32>>,
    text_values: Vec<Option<String>>,
    textures_missing: usize,
}
impl DialogMenuView {
    pub fn load(data_dir: &str) -> Result<(Self, Vec<String>), String> {
        let root = Path::new(data_dir);
        let gmst_path = root.join(GMST_FILE);
        let gmst_bytes = fs::read(&gmst_path)
            .map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let gmst = GmstView::parse(&gmst_bytes)
            .map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let environment = GmstMenuEnvironment { gmst };
        let menu_root = root.join("ui").join("menus");
        let mut menu = MenuInstance::load(
            dialog_driver::DIALOG_MENU_FILE,
            f64::from(VIRTUAL_W),
            f64::from(VIRTUAL_H),
            |requested| read_menu_file(&menu_root, requested),
            &environment,
        )?;
        let (build, mut warnings) = dialog_driver::create_dialog_menu(&mut menu)?;
        warnings.extend(menu.warnings().iter().cloned());
        Ok((
            Self {
                menu,
                gmst_bytes,
                build,
                vui_path: root.join("ui").join("dialog_menu.vui"),
                texture_lease: Vec::new(),
                vui_loaded: false,
                last_view: None,
                evaluated: Vec::new(),
                texture_indices: Vec::new(),
                text_values: Vec::new(),
                textures_missing: 0,
            },
            warnings,
        ))
    }
    /// Ensure the dialog menu's VUI1 rows are resident; later opens are cache hits.
    pub fn open(&mut self, renderer: &mut Hud) -> Result<(), String> {
        if !self.vui_loaded {
            self.texture_lease = renderer.load_vui1_file(&self.vui_path)?;
            self.vui_loaded = true;
        }
        self.last_view = None;
        Ok(())
    }
    /// Keep VUI1 textures resident; invalidate only the per-open draw cache.
    pub fn close(&mut self, _renderer: &mut Hud) {
        self.last_view = None;
        self.texture_indices.clear();
        self.text_values.clear();
        self.textures_missing = 0;
    }
    pub fn frame(
        &mut self,
        renderer: &mut Hud,
        view: &DialogView<'_>,
    ) -> Result<HudDrawStats, String> {
        let changed = self
            .last_view
            .as_ref()
            .map_or(true, |last| !last.matches(view));
        if changed {
            let gmst = GmstView::parse_prevalidated(&self.gmst_bytes)
                .expect("GMS1 bytes changed after successful DialogMenu load");
            let base_environment = GmstMenuEnvironment { gmst };
            let base_environment = ui::text_layout::MeasuredEnvironment { base: &base_environment, measure: &*renderer };
            dialog_driver::update_dialog_menu_with(&mut self.menu, &mut self.build, view, &base_environment)?;
            let environment = dialog_driver::DialogMenuEnvironment::new(&base_environment, &self.menu);
            let next = self.menu.evaluate(&environment).to_vec();
            self.rebuild(renderer, next);
            self.last_view = Some(DialogMenuSnapshot::from_view(view));
        }
        Ok(self.draw(renderer))
    }

    fn rebuild(&mut self, renderer: &Hud, next: Vec<EvaluatedTile>) {
        self.texture_indices.clear();
        self.texture_indices.reserve(next.len());
        self.text_values.clear();
        self.text_values.reserve(next.len());
        self.textures_missing = 0;
        for (index, tile) in next.iter().enumerate() {
            let texture = if tile.kind.eq_ignore_ascii_case("image")
                && tile_is_visible(&next, index)
            {
                let filename = tile.filename.as_ref().and_then(value_as_str);
                let found = filename
                    .filter(|path| !path.is_empty())
                    .and_then(|path| renderer.texture_index(path));
                if filename.is_some_and(|path| !path.is_empty()) && found.is_none() {
                    self.textures_missing += 1;
                }
                found
            } else {
                None
            };
            self.texture_indices.push(texture);
            self.text_values.push(tile.string.as_ref().map(MenuValue::as_text));
        }
        self.evaluated = next;
    }

    fn draw(&self, renderer: &mut Hud) -> HudDrawStats {
        let mut stats = HudDrawStats {
            tiles_drawn: 0,
            textures_missing: self.textures_missing,
        };
        for (index, tile) in self.evaluated.iter().enumerate() {
            if !tile_is_visible(&self.evaluated, index) {
                continue;
            }
            if tile.kind.eq_ignore_ascii_case("image")
                && self.texture_indices.get(index).copied().flatten().is_none()
            {
                continue;
            }
            let (virtual_x, virtual_y) = tile_position(&self.evaluated, index);
            let x = virtual_x_to_screen(virtual_x);
            let y = virtual_y * VIRTUAL_TO_SCREEN;
            let alpha = trait_number(tile, "alpha").unwrap_or(255.0);
            let rgb = [
                trait_channel(tile, "red"),
                trait_channel(tile, "green"),
                trait_channel(tile, "blue"),
            ];
            if tile.kind.eq_ignore_ascii_case("image") {
                let Some(texture) = self.texture_indices.get(index).copied().flatten() else {
                    continue;
                };
                let natural_size = renderer.texture_size(texture).unwrap_or((0.0, 0.0));
                let (width, height) = ui::menu_retained::image_draw_size(
                    trait_number(tile, "width"), trait_number(tile, "height"), trait_number(tile, "zoom"), natural_size,
                );
                if width <= 0.0 || height <= 0.0 {
                    continue;
                }
                renderer.quad(&HudQuad {
                    texture,
                    x,
                    y,
                    w: width * VIRTUAL_TO_SCREEN,
                    h: height * VIRTUAL_TO_SCREEN,
                    alpha,
                    rgb,
                });
                stats.tiles_drawn += 1;
            } else if tile.kind.eq_ignore_ascii_case("text") {
                let Some(text) = self.text_values.get(index).and_then(Option::as_deref) else {
                    continue;
                };
                if text.is_empty() {
                    continue;
                }
                let font = trait_number(tile, "font")
                    .unwrap_or(1.0)
                    .trunc()
                    .clamp(1.0, 9.0) as u8;
                if renderer.line_height(font) <= 0.0 {
                    continue;
                }
                let justify = trait_number(tile, "justify")
                    .unwrap_or(1.0)
                    .trunc() as u8;
                let wrapped = trait_number(tile, "wrapwidth").and_then(|wrap| ::ui::text_layout::wrap_text(&*renderer, font, text, wrap));
                let text = wrapped.as_deref().unwrap_or(text);
                renderer.text(&HudText {
                    font,
                    x,
                    y,
                    text,
                    alpha,
                    rgb,
                    justify,
                    scale: VIRTUAL_TO_SCREEN * UI_TEXT_DPI,
                });
                stats.tiles_drawn += 1;
            }
        }
        stats
    }
}

fn item_type_tab(kind: ItemType) -> InventoryTab {
    match kind {
        ItemType::Weap => InventoryTab::Weapons,
        ItemType::Armo => InventoryTab::Apparel,
        ItemType::Alch => InventoryTab::Aid,
        ItemType::Ammo => InventoryTab::Ammo,
        ItemType::Book
        | ItemType::Ccrd
        | ItemType::Chip
        | ItemType::Imod
        | ItemType::Keym
        | ItemType::Misc
        | ItemType::Note => InventoryTab::Misc,
    }
}
fn item_stats_from_catalog_item(item: game::items::ItemInfo<'_>) -> inventory_driver::InventoryItemStats {
    if item.kind != ItemType::Weap {
        return inventory_driver::InventoryItemStats::default();
    }
    inventory_driver::InventoryItemStats {
        base_damage: Some(item.weapon.base_damage),
        attack_shots_per_sec: Some(item.weapon.attack_shots_per_sec),
        ..inventory_driver::InventoryItemStats::default()
    }
}
fn inventory_tab_rank(tab: InventoryTab) -> u8 {
    match tab {
        InventoryTab::Weapons => 0,
        InventoryTab::Apparel => 1,
        InventoryTab::Aid => 2,
        InventoryTab::Misc => 3,
        InventoryTab::Ammo => 4,
    }
}

fn read_menu_file(menu_root: &Path, requested: &str) -> Option<(Vec<u8>, String)> {
    let relative = menu_relative_path(requested)?;
    let path = menu_root.join(relative);
    let bytes = fs::read(&path).ok()?;
    Some((bytes, path.display().to_string()))
}

fn menu_relative_path(requested: &str) -> Option<String> {
    let normalized = requested.replace('/', "\\");
    let relative = normalized.get(..6)
        .filter(|prefix| prefix.eq_ignore_ascii_case("menus\\"))
        .and_then(|_| normalized.get(6..))?;
    if relative.is_empty() {
        return None;
    }
    let portable = relative.replace('\\', "/");
    let path = Path::new(&portable);
    if path.components().any(|component| !matches!(component, Component::Normal(_))) {
        return None;
    }
    Some(portable)
}

fn value_as_str(value: &MenuValue) -> Option<&str> {
    match value {
        MenuValue::Text(text) => Some(text.as_str()),
        MenuValue::Number(_) => None,
    }
}

fn trait_number(tile: &EvaluatedTile, name: &str) -> Option<f32> {
    let value = tile.traits.get(name)?.as_number()?;
    value.is_finite().then_some(value as f32)
}

fn trait_channel(tile: &EvaluatedTile, name: &str) -> u8 {
    trait_number(tile, name)
        .unwrap_or(255.0)
        .clamp(0.0, 255.0) as u8
}

fn tile_is_visible(tiles: &[EvaluatedTile], index: usize) -> bool {
    let mut current = Some(index);
    let mut remaining = tiles.len();
    while let Some(at) = current {
        if at >= tiles.len() || remaining == 0 {
            return false;
        }
        let tile = &tiles[at];
        if trait_number(tile, "visible").map_or(false, |visible| visible == 0.0) {
            return false;
        }
        current = tile.parent_index;
        remaining -= 1;
    }
    true
}
#[cfg_attr(not(test), allow(dead_code))] // c-P1: HudMenu now uses RetainedMenu's own dirty propagation
/// Return changed tiles and all descendants whose inherited draw state can change.
/// `out` doubles as the traversal queue, keeping the frame path allocation-free
/// after `HudMenu::load` has reserved it for the menu's tile count.
fn affected_with_descendants(tiles: &[EvaluatedTile], changed: &[usize], out: &mut Vec<usize>) {
    out.clear();
    for &index in changed {
        if index < tiles.len() && !out.contains(&index) {
            out.push(index);
        }
    }
    let mut cursor = 0;
    while cursor < out.len() {
        let parent = out[cursor];
        for (index, tile) in tiles.iter().enumerate() {
            if tile.parent_index == Some(parent) && !out.contains(&index) {
                out.push(index);
            }
        }
        cursor += 1;
    }
}
/// Tile x/y is local to its parent unless that parent has `locus != 0`.
fn tile_position(tiles: &[EvaluatedTile], index: usize) -> (f32, f32) {
    let Some(tile) = tiles.get(index) else { return (0.0, 0.0) };
    let mut x = trait_number(tile, "x").unwrap_or(0.0);
    let mut y = trait_number(tile, "y").unwrap_or(0.0);
    let mut parent = tile.parent_index;
    let mut remaining = tiles.len();
    while let Some(at) = parent {
        if at >= tiles.len() || remaining == 0 {
            break;
        }
        let ancestor = &tiles[at];
        if trait_number(ancestor, "locus").unwrap_or(0.0) != 0.0 {
            x += trait_number(ancestor, "x").unwrap_or(0.0);
            y += trait_number(ancestor, "y").unwrap_or(0.0);
        }
        parent = ancestor.parent_index;
        remaining -= 1;
    }
    (x, y)
}

fn virtual_x_to_screen(x: f32) -> f32 {
    (x - VIRTUAL_W * 0.5) * VIRTUAL_TO_SCREEN + SCREEN_W * 0.5
}
/// c-269 CHOICE (not proven by the original, owner checks on the Vita): the Pip-Boy
/// page (globals.xml _pipboy_width x _pipboy_height = 1024 x 768 interface units,
/// shown on the Pip-Boy's screen in the original) fills the screen height, centred.
const PIPBOY_W: f32 = 1024.0;
const PIPBOY_H: f32 = 768.0;
const PIPBOY_TO_SCREEN: f32 = SCREEN_H / PIPBOY_H;
fn pipboy_to_screen(x: f32, y: f32) -> (f32, f32) {
    ((SCREEN_W - PIPBOY_W * PIPBOY_TO_SCREEN) * 0.5 + x * PIPBOY_TO_SCREEN, y * PIPBOY_TO_SCREEN)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn push_u16(bytes: &mut Vec<u8>, value: u16) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn push_u32(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn synthetic_iic1() -> Vec<u8> {
        let paths = [
            "textures\\icons\\one.dds",
            "textures\\icons\\two.dds",
            "textures\\icons\\three.dds",
        ];
        let strings_offset = 32 + paths.len() * 16;
        let strings_len: usize = paths.iter().map(|path| path.len()).sum();
        let pixels_offset = strings_offset + strings_len;
        let mut bytes = Vec::with_capacity(
            pixels_offset + paths.len() * ui::icons::ICON_PACKED_BYTES,
        );
        bytes.extend_from_slice(b"IIC1");
        push_u16(&mut bytes, 1);
        push_u16(&mut bytes, 64);
        push_u16(&mut bytes, 64);
        push_u16(&mut bytes, 1);
        push_u32(&mut bytes, paths.len() as u32);
        push_u32(&mut bytes, 16);
        push_u32(&mut bytes, 32);
        push_u32(&mut bytes, strings_offset as u32);
        push_u32(&mut bytes, pixels_offset as u32);
        let mut path_offset = strings_offset;
        for index in 0..paths.len() {
            push_u32(&mut bytes, path_offset as u32);
            push_u32(&mut bytes, paths[index].len() as u32);
            push_u32(
                &mut bytes,
                (pixels_offset + index * ui::icons::ICON_PACKED_BYTES) as u32,
            );
            push_u32(&mut bytes, ui::icons::ICON_PACKED_BYTES as u32);
            path_offset += paths[index].len();
        }
        for path in paths {
            bytes.extend_from_slice(path.as_bytes());
        }
        bytes.resize(
            pixels_offset + paths.len() * ui::icons::ICON_PACKED_BYTES,
            0,
        );
        bytes
    }

    #[test]
    fn item_icon_path_normalization_and_gpu_lru_reuse() {
        let bytes = synthetic_iic1();
        let file = IconFile::parse(&bytes).unwrap();
        assert_eq!(file.find_path("TEXTURES/ICONS/ONE.DDS"), Some(0));
        assert_eq!(file.find_path("textures/icons/THREE.dds"), Some(2));

        let mut slots = [GpuIconSlot::EMPTY; 2];
        let (first, hit) = select_gpu_icon_slot(&slots, 0).unwrap();
        assert!(!hit);
        slots[first] = GpuIconSlot { icon_index: 0, used: 1 };
        let (second, hit) = select_gpu_icon_slot(&slots, 1).unwrap();
        assert!(!hit);
        slots[second] = GpuIconSlot { icon_index: 1, used: 2 };

        // Touch icon 0, then requesting icon 2 must reuse icon 1's older slot.
        let (hit_slot, hit) = select_gpu_icon_slot(&slots, 0).unwrap();
        assert!(hit);
        slots[hit_slot].used = 3;
        let (victim, hit) = select_gpu_icon_slot(&slots, 2).unwrap();
        assert!(!hit);
        assert_eq!(victim, second);
        slots[victim] = GpuIconSlot { icon_index: 2, used: 4 };
        assert_eq!(select_gpu_icon_slot(&slots, 2), Some((victim, true)));
    }

    #[test]
    fn inventory_item_types_follow_vanilla_tabs() {
        assert_eq!(item_type_tab(ItemType::Weap), InventoryTab::Weapons);
        assert_eq!(item_type_tab(ItemType::Armo), InventoryTab::Apparel);
        assert_eq!(item_type_tab(ItemType::Alch), InventoryTab::Aid);
        assert_eq!(item_type_tab(ItemType::Ammo), InventoryTab::Ammo);
        assert_eq!(item_type_tab(ItemType::Note), InventoryTab::Misc);
        assert_eq!(item_type_tab(ItemType::Book), InventoryTab::Misc);
    }

    fn tile(name: &str, parent_index: Option<usize>, traits: &[(&str, f64)]) -> EvaluatedTile {
        let mut values = BTreeMap::new();
        for (key, value) in traits {
            values.insert((*key).to_owned(), MenuValue::Number(*value));
        }
        EvaluatedTile {
            path: name.to_owned(),
            name: Some(name.to_owned()),
            kind: "image".to_owned(),
            x: None,
            y: None,
            width: None,
            height: None,
            visible: None,
            alpha: None,
            depth: None,
            filename: None,
            string: None,
            parent_index,
            traits: values,
        }
    }

    #[test]
    fn menu_paths_are_relative_to_menus_and_reject_traversal() {
        assert_eq!(menu_relative_path("menus\\main\\hud_main_menu.xml"), Some("main/hud_main_menu.xml".to_owned()));
        assert_eq!(menu_relative_path("menus\\globals.xml"), Some("globals.xml".to_owned()));
        assert_eq!(menu_relative_path("MENUS/main/globals.xml"), Some("main/globals.xml".to_owned()));
        assert_eq!(menu_relative_path("menus\\..\\outside.xml"), None);
        assert_eq!(menu_relative_path("other\\hud.xml"), None);
    }

    #[test]
    fn virtual_viewport_maps_edges_and_center_to_the_960_by_544_screen() {
        assert!((virtual_x_to_screen(0.0)).abs() < 0.01);
        assert!((virtual_x_to_screen(VIRTUAL_W * 0.5) - 480.0).abs() < 0.01);
        assert!((virtual_x_to_screen(VIRTUAL_W) - SCREEN_W).abs() < 0.01);
        assert!((VIRTUAL_H * VIRTUAL_TO_SCREEN - SCREEN_H).abs() < 0.01);
    }

    #[test]
    fn positions_inherit_only_through_locus_parents_and_visibility_inherits() {
        let parent = tile("root/parent", None, &[("x", 100.0), ("y", 200.0), ("locus", 1.0), ("visible", 1.0)]);
        let child = tile("root/parent/child", Some(0), &[("x", 10.0), ("y", 20.0), ("visible", 1.0)]);
        let mut tiles = vec![parent, child];
        assert_eq!(tile_position(&tiles, 1), (110.0, 220.0));
        assert!(tile_is_visible(&tiles, 1));
        tiles[0].traits.insert("visible".to_owned(), MenuValue::Number(0.0));
        assert!(!tile_is_visible(&tiles, 1));
        tiles[0].traits.insert("locus".to_owned(), MenuValue::Number(0.0));
        tiles[0].traits.insert("visible".to_owned(), MenuValue::Number(1.0));
        assert_eq!(tile_position(&tiles, 1), (10.0, 20.0));
    }
    #[test]
    fn changed_tiles_include_descendants_but_a_leaf_only_affects_itself() {
        let tiles = vec![
            tile("root", None, &[]),
            tile("root/branch", Some(0), &[]),
            tile("root/branch/leaf", Some(1), &[]),
            tile("root/sibling", Some(0), &[]),
        ];
        let mut affected = Vec::new();
        affected_with_descendants(&tiles, &[0], &mut affected);
        assert_eq!(affected, vec![0, 1, 3, 2]);
        affected_with_descendants(&tiles, &[2], &mut affected);
        assert_eq!(affected, vec![2]);
    }
}

#[cfg(test)]
mod actor_value_hud_tests {
    use super::*;
    use game::actor_values::ACTOR_VALUE_COUNT;

    #[test]
    fn hud_inputs_read_current_and_undamaged_health_and_ap() {
        let mut base = [0.0f32; ACTOR_VALUE_COUNT];
        base[AV_HEALTH] = 125.0;
        base[AV_ACTION_POINTS] = 86.0;
        let mut values = ActorValueLayers::from_base_values(&base);
        assert!(values.damage_actor_value(AV_HEALTH, 25.0));
        assert!(values.damage_actor_value(AV_ACTION_POINTS, 16.0));
        let inputs = hud_inputs_from_actor_values(&values);
        assert_eq!(inputs.health, 100.0);
        assert_eq!(inputs.health_max, 125.0);
        assert_eq!(inputs.action_points, 70.0);
        assert_eq!(inputs.action_points_max, 86.0);
        assert_eq!(inputs.action_points_player_vcall_22c, 0);
    }
}
#[cfg(test)]
mod dialog_menu_view_tests {
    use super::*;

    fn push_u16(bytes: &mut Vec<u8>, value: u16) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn push_u32(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn synthetic_dialog_vui() -> Vec<u8> {
        let path = b"textures\\interface\\dialog\\frame.dds";
        let tile_offset = DIALOG_VUI_HEADER_SIZE;
        let texture_offset = tile_offset + DIALOG_VUI_TILE_SIZE;
        let strings_offset = texture_offset + 2 * DIALOG_VUI_TEXTURE_SIZE;
        let pixel_offset = strings_offset + path.len();
        let total_len = pixel_offset + 16 + 4;
        let mut bytes = Vec::with_capacity(total_len);
        bytes.extend_from_slice(b"VUI1");
        push_u16(&mut bytes, 1);
        push_u16(&mut bytes, DIALOG_VUI_HEADER_SIZE as u16);
        push_u32(&mut bytes, 960);
        push_u32(&mut bytes, 544);
        push_u32(&mut bytes, 1);
        push_u32(&mut bytes, 2);
        push_u32(&mut bytes, tile_offset as u32);
        push_u32(&mut bytes, texture_offset as u32);
        push_u32(&mut bytes, strings_offset as u32);
        push_u32(&mut bytes, pixel_offset as u32);
        push_u32(&mut bytes, total_len as u32);
        bytes.resize(texture_offset, 0);
        push_u32(&mut bytes, 2);
        push_u32(&mut bytes, 2);
        push_u32(&mut bytes, pixel_offset as u32);
        push_u32(&mut bytes, 16);
        push_u32(&mut bytes, strings_offset as u32);
        push_u32(&mut bytes, path.len() as u32);
        push_u32(&mut bytes, 1);
        push_u32(&mut bytes, 1);
        push_u32(&mut bytes, (pixel_offset + 16) as u32);
        push_u32(&mut bytes, 4);
        push_u32(&mut bytes, 0);
        push_u32(&mut bytes, 0);
        bytes.extend_from_slice(path);
        bytes.extend_from_slice(&[255; 16]);
        bytes.extend_from_slice(&[128; 4]);
        bytes
    }

    fn synthetic_empty_dialog_vui() -> Vec<u8> {
        let mut bytes = Vec::with_capacity(DIALOG_VUI_HEADER_SIZE);
        bytes.extend_from_slice(b"VUI1");
        push_u16(&mut bytes, 1);
        push_u16(&mut bytes, DIALOG_VUI_HEADER_SIZE as u16);
        push_u32(&mut bytes, 960);
        push_u32(&mut bytes, 544);
        push_u32(&mut bytes, 0);
        push_u32(&mut bytes, 0);
        push_u32(&mut bytes, DIALOG_VUI_HEADER_SIZE as u32);
        push_u32(&mut bytes, DIALOG_VUI_HEADER_SIZE as u32);
        push_u32(&mut bytes, DIALOG_VUI_HEADER_SIZE as u32);
        push_u32(&mut bytes, DIALOG_VUI_HEADER_SIZE as u32);
        push_u32(&mut bytes, DIALOG_VUI_HEADER_SIZE as u32);
        bytes
    }

    #[test]
    fn dialog_vui_reads_tile_section_paths_and_optional_empty_path_rows() {
        let bytes = synthetic_dialog_vui();
        let textures = parse_dialog_vui_textures(&bytes).unwrap();
        assert_eq!(textures.len(), 2);
        assert_eq!((textures[0].width, textures[0].height), (2, 2));
        assert_eq!(textures[0].source_path, "textures\\interface\\dialog\\frame.dds");
        assert_eq!(textures[0].rgba, vec![255; 16]);
        assert_eq!((textures[1].width, textures[1].height), (1, 1));
        assert!(textures[1].source_path.is_empty());
        assert_eq!(textures[1].rgba, vec![128; 4]);
    }

    #[test]
    fn dialog_vui_accepts_empty_tile_and_texture_tables() {
        let bytes = synthetic_empty_dialog_vui();
        assert!(parse_dialog_vui_textures(&bytes).unwrap().is_empty());
    }

    #[test]
    fn dialog_snapshot_only_changes_when_visible_menu_state_changes() {
        let topics = ["Trade", "Goodbye"];
        let view = DialogView {
            speaker_name: "Doc Mitchell",
            speaker_text: Some("Howdy."),
            topics: &topics,
            selected: 0,
            showing_text: true,
        };
        let snapshot = DialogMenuSnapshot::from_view(&view);
        assert!(snapshot.matches(&view));

        let selected = DialogView { selected: 1, ..view };
        assert!(!snapshot.matches(&selected));
        let finished = DialogView {
            speaker_text: None,
            showing_text: false,
            ..view
        };
        assert!(!snapshot.matches(&finished));
        let renamed_topic = ["Trade", "Farewell"];
        let changed_topics = DialogView {
            topics: &renamed_topic,
            ..view
        };
        assert!(!snapshot.matches(&changed_topics));
    }
}
#[cfg(test)]
mod hud_notice_tests {
    use super::quest_added_text;
    #[test]
    fn quest_added_text_uses_the_supplied_lookup() {
        let text = quest_added_text(0x0100_1234, |quest_id| {
            (quest_id == 0x0100_1234).then(|| "Back in the Saddle".to_owned())
        });
        assert_eq!(text.as_deref(), Some("Back in the Saddle"));
    }
}
#[cfg(test)]
mod selected_weapon_identity_tests {
    use super::*;

    #[test]
    fn selected_form_id_tracks_sorted_rows_and_filters_by_tab() {
        let entries = vec![
            InventoryEntry {
                name: "Laser Rifle".to_owned(), count: 1, weight: 8.0, value: 120,
                icon_path: String::new(), category: InventoryTab::Weapons,
                stats: inventory_driver::InventoryItemStats::default(),
            },
            InventoryEntry {
                name: "Bottle Cap".to_owned(), count: 20, weight: 0.01, value: 1,
                icon_path: String::new(), category: InventoryTab::Misc,
                stats: inventory_driver::InventoryItemStats::default(),
            },
            InventoryEntry {
                name: "9mm Pistol".to_owned(), count: 1, weight: 3.0, value: 50,
                icon_path: String::new(), category: InventoryTab::Weapons,
                stats: inventory_driver::InventoryItemStats::default(),
            },
        ];
        let form_ids = [0x0100_0001, 0x0100_0002, 0x0100_0003];
        assert_eq!(selected_inventory_form_id(&entries, &form_ids, InventoryTab::Weapons, 0), Some(0x0100_0001));
        assert_eq!(selected_inventory_form_id(&entries, &form_ids, InventoryTab::Weapons, 1), Some(0x0100_0003));
        assert_eq!(selected_inventory_form_id(&entries, &form_ids, InventoryTab::Misc, 0), Some(0x0100_0002));
        assert_eq!(selected_inventory_form_id(&entries, &form_ids, InventoryTab::Weapons, 2), None);
    }
}

#[cfg(test)]
mod inventory_item_stats_tests {
    use super::*;

    fn synthetic_items_v3(kind: u8) -> Vec<u8> {
        let name = b"Test Weapon";
        let icon = b"textures\\icons\\test.dds";
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"IT1\0");
        bytes.extend_from_slice(&3u32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&((name.len() + icon.len()) as u32).to_le_bytes());
        let mut entry = [0u8; game::items::ITEMS_ENTRY_BYTES];
        entry[0..4].copy_from_slice(&0x0100_0001u32.to_le_bytes());
        entry[4] = kind;
        entry[8..12].copy_from_slice(&50i32.to_le_bytes());
        entry[12..16].copy_from_slice(&3.5f32.to_le_bytes());
        entry[16..20].copy_from_slice(&0u32.to_le_bytes());
        entry[20..24].copy_from_slice(&(name.len() as u32).to_le_bytes());
        entry[24..28].copy_from_slice(&(name.len() as u32).to_le_bytes());
        entry[28..32].copy_from_slice(&(icon.len() as u32).to_le_bytes());
        entry[32..34].copy_from_slice(&17i16.to_le_bytes());
        entry[44..48].copy_from_slice(&0.0f32.to_le_bytes());
        entry[48..52].copy_from_slice(&1000.0f32.to_le_bytes());
        entry[52..56].copy_from_slice(&1.5f32.to_le_bytes());
        entry[56..60].copy_from_slice(&1.75f32.to_le_bytes());
        bytes.extend_from_slice(&entry);
        bytes.extend_from_slice(name);
        bytes.extend_from_slice(icon);
        bytes
    }

    #[test]
    fn item_table_v3_weapon_stats_reach_inventory_entry_without_fabricated_armor_data() {
        let weapon_bytes = synthetic_items_v3(ItemType::Weap as u8);
        let weapon_table = ItemTable::parse(&weapon_bytes).unwrap();
        let weapon = weapon_table.get(0x0100_0001).unwrap();
        let stats = item_stats_from_catalog_item(weapon);
        assert_eq!(stats.base_damage, Some(17));
        assert_eq!(stats.attack_shots_per_sec, Some(1.75));
        assert_eq!(stats.damage_resistance, None);
        assert_eq!(stats.condition, None);
        assert_eq!(stats.effects, None);

        let armor_bytes = synthetic_items_v3(ItemType::Armo as u8);
        let armor_table = ItemTable::parse(&armor_bytes).unwrap();
        let armor = armor_table.get(0x0100_0001).unwrap();
        let armor_stats = item_stats_from_catalog_item(armor);
        assert_eq!(armor_stats.base_damage, None);
        assert_eq!(armor_stats.attack_shots_per_sec, None);
    }
}

/// c-281: Pip-Boy STATS / DATA pages, evaluated from the original XML
/// (stats_menu.xml / map_menu.xml) and drawn like the other menu views.
/// Live values (S.P.E.C.I.A.L., skills, map) are J6/J7; this is the page shell.
pub struct PipboyPageView {
    menu: MenuInstance,
    gmst_bytes: Vec<u8>,
    vui_path: PathBuf,
    texture_lease: Vec<u32>,
    vui_loaded: bool,
    evaluated: Vec<EvaluatedTile>,
    texture_indices: Vec<Option<u32>>,
    text_values: Vec<Option<String>>,
    textures_missing: usize,
    dirty: bool,
    // c-289: STATS page driver state (stats_menu.xml only).
    stats: Option<ui::stats_driver::StatsMenuBindings>,
    av_names: Vec<String>,
}

impl PipboyPageView {
    /// c-289: fill the STATS page like native StatsMenu (header, limbs, S.P.E.C.I.A.L., skills).
    pub fn set_stats(&mut self, renderer: &Hud, layers: &game::actor_values::ActorValueLayers, level: u32) {
        let count = game::actor_values::ACTOR_VALUE_COUNT;
        let base: Vec<f32> = (0..count).map(|i| layers.base_value(i).unwrap_or(0.0)).collect();
        let mut current: Vec<f32> = (0..count).map(|i| layers.current_value(i).unwrap_or(0.0)).collect();
        let gmst = GmstView::parse_prevalidated(&self.gmst_bytes).expect("GMS1 bytes changed after load");
        // c-298: skills show the AV_DERIVE_SKILL term of buffed SPECIAL (derived(modified) - derived(base)),
        // e.g. a Charisma buff raises Speech; the base layer already holds the unmodified derivation.
        let settings = |name: &str| gmst.get_f32(name);
        for skill in 0x20..=0x2dusize {
            if let Some(value) = current.get_mut(skill) {
                *value += game::actor_values::derive_skill(layers, skill, true, &settings)
                    - game::actor_values::derive_skill(layers, skill, false, &settings);
            }
        }
        // GetRequiredExperiencePoints (exe 00648b50): iXPBase, then +iXPBumpBase per level; cap iMaxCharacterLevel.
        let cap = gmst.get_i32("iMaxCharacterLevel").unwrap_or(i32::MAX);
        let xp_required = ((level as i32) < cap).then(|| {
            let (xp_base, bump) = (gmst.get_i32("iXPBase").unwrap_or(0), gmst.get_i32("iXPBumpBase").unwrap_or(0));
            let next = level as i32 + 1;
            let (mut total, mut step) = (xp_base, xp_base);
            for _ in 1..next.saturating_sub(1) { step = step.wrapping_add(bump); total = total.wrapping_add(step); }
            if next <= 1 { 0 } else { total.max(0) as u32 }
        });
        let inputs = ui::stats_driver::StatsInputs { base: &base, current: &current, level, xp_required, av_names: &self.av_names, face_effect_active: false };
        match self.stats.as_mut() {
            Some(bindings) => ui::stats_driver::update_stats_menu(&mut self.menu, bindings, &inputs),
            None => {
                let environment = GmstMenuEnvironment { gmst };
                let environment = ui::text_layout::MeasuredEnvironment { base: &environment, measure: renderer };
                match ui::stats_driver::create_stats_menu(&mut self.menu, &environment, &inputs) {
                    Ok((bindings, _warnings)) => self.stats = Some(bindings),
                    Err(error) => crate::log_line(&format!("stats page: {error}")),
                }
            }
        }
        self.dirty = true;
    }
    pub fn load(data_dir: &str, xml: &str, vui: &str) -> Result<Self, String> {
        let root = Path::new(data_dir);
        let gmst_path = root.join(GMST_FILE);
        let gmst_bytes = fs::read(&gmst_path).map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let gmst = GmstView::parse(&gmst_bytes).map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let environment = GmstMenuEnvironment { gmst };
        let menu_root = root.join("ui").join("menus");
        let menu = MenuInstance::load(xml, f64::from(VIRTUAL_W), f64::from(VIRTUAL_H),
            |requested| read_menu_file(&menu_root, requested), &environment)?;
        Ok(Self {
            menu, gmst_bytes, vui_path: root.join("ui").join(vui), texture_lease: Vec::new(), vui_loaded: false,
            evaluated: Vec::new(), texture_indices: Vec::new(), text_values: Vec::new(), textures_missing: 0, dirty: true,
            stats: None,
            av_names: fs::read_to_string(root.join("avnames.txt")).unwrap_or_default().lines().map(|line| line.split('\t').next().unwrap_or("").to_owned()).collect(),
        })
    }
    pub fn open(&mut self, renderer: &mut Hud) -> Result<(), String> {
        if !self.vui_loaded {
            self.texture_lease = renderer.load_vui1_file(&self.vui_path)?;
            self.vui_loaded = true;
        }
        self.dirty = true;
        Ok(())
    }
    pub fn draw(&mut self, renderer: &mut Hud) -> HudDrawStats {
        if self.dirty { self.rebuild(renderer); }
        let mut stats = HudDrawStats { tiles_drawn: 0, textures_missing: self.textures_missing };
        for (index, tile) in self.evaluated.iter().enumerate() {
            if !tile_is_visible(&self.evaluated, index) { continue; }
            let (virtual_x, virtual_y) = tile_position(&self.evaluated, index);
            let x = virtual_x_to_screen(virtual_x);
            let y = virtual_y * VIRTUAL_TO_SCREEN;
            let alpha = trait_number(tile, "alpha").unwrap_or(255.0);
            let rgb = [trait_channel(tile, "red"), trait_channel(tile, "green"), trait_channel(tile, "blue")];
            if tile.kind.eq_ignore_ascii_case("image") {
                let Some(texture) = self.texture_indices.get(index).copied().flatten() else { continue; };
                let natural_size = renderer.texture_size(texture).unwrap_or((0.0, 0.0));
                let (width, height) = ui::menu_retained::image_draw_size(trait_number(tile, "width"), trait_number(tile, "height"), trait_number(tile, "zoom"), natural_size);
                if width <= 0.0 || height <= 0.0 { continue; }
                renderer.quad(&HudQuad { texture, x, y, w: width * VIRTUAL_TO_SCREEN, h: height * VIRTUAL_TO_SCREEN, alpha, rgb });
                stats.tiles_drawn += 1;
            } else if tile.kind.eq_ignore_ascii_case("text") {
                let Some(text) = self.text_values.get(index).and_then(Option::as_deref) else { continue; };
                if text.is_empty() { continue; }
                let font = trait_number(tile, "font").unwrap_or(1.0).trunc().clamp(1.0, 9.0) as u8;
                if renderer.line_height(font) <= 0.0 { continue; }
                let justify = trait_number(tile, "justify").unwrap_or(1.0).trunc() as u8;
                let wrapped = trait_number(tile, "wrapwidth").and_then(|wrap| ::ui::text_layout::wrap_text(&*renderer, font, text, wrap));
                let text = wrapped.as_deref().unwrap_or(text);
                renderer.text(&HudText { font, x, y, text, alpha, rgb, justify, scale: VIRTUAL_TO_SCREEN * UI_TEXT_DPI });
                stats.tiles_drawn += 1;
            }
        }
        stats
    }
    fn rebuild(&mut self, renderer: &Hud) {
        let gmst = GmstView::parse_prevalidated(&self.gmst_bytes).expect("GMS1 bytes changed after load");
        let environment = GmstMenuEnvironment { gmst };
        let environment = ui::text_layout::MeasuredEnvironment { base: &environment, measure: renderer };
        let next = self.menu.evaluate(&environment).to_vec();
        self.texture_indices.clear();
        self.text_values.clear();
        self.textures_missing = 0;
        for (index, tile) in next.iter().enumerate() {
            let texture = if tile.kind.eq_ignore_ascii_case("image") && tile_is_visible(&next, index) {
                let filename = tile.filename.as_ref().and_then(value_as_str).filter(|path| !path.is_empty());
                let found = filename.and_then(|path| renderer.texture_index(path));
                if filename.is_some() && found.is_none() { self.textures_missing += 1; }
                found
            } else { None };
            self.texture_indices.push(texture);
            self.text_values.push(tile.string.as_ref().map(MenuValue::as_text));
        }
        self.evaluated = next;
        self.dirty = false;
    }
}

/// c-355: evaluated-tile cache + draw shared by simple XML menus (same path as ContainerMenuView::draw).
#[derive(Default)]
pub struct XmlMenuDraw {
    evaluated: Vec<EvaluatedTile>,
    texture_indices: Vec<Option<u32>>,
    text_values: Vec<Option<String>>,
    textures_missing: usize,
}

impl XmlMenuDraw {
    pub fn rebuild(&mut self, menu: &mut MenuInstance, gmst_bytes: &[u8], renderer: &Hud) {
        let Ok(gmst) = GmstView::parse(gmst_bytes) else { return; };
        let environment = GmstMenuEnvironment { gmst };
        let environment = ui::text_layout::MeasuredEnvironment { base: &environment, measure: renderer };
        let next = menu.evaluate(&environment).to_vec();
        self.texture_indices.clear();
        self.text_values.clear();
        self.textures_missing = 0;
        for (index, tile) in next.iter().enumerate() {
            let texture = if tile.kind.eq_ignore_ascii_case("image") && tile_is_visible(&next, index) {
                let filename = tile.filename.as_ref().and_then(value_as_str);
                let found = filename.filter(|path| !path.is_empty()).and_then(|path| renderer.texture_index(path));
                if filename.is_some_and(|path| !path.is_empty()) && found.is_none() { self.textures_missing += 1; }
                found
            } else { None };
            self.texture_indices.push(texture);
            self.text_values.push(tile.string.as_ref().map(MenuValue::as_text));
        }
        self.evaluated = next;
    }

    pub fn draw(&self, renderer: &mut Hud) -> HudDrawStats {
        let mut stats = HudDrawStats { tiles_drawn: 0, textures_missing: self.textures_missing };
        for (index, tile) in self.evaluated.iter().enumerate() {
            if !tile_is_visible(&self.evaluated, index) { continue; }
            let (virtual_x, virtual_y) = tile_position(&self.evaluated, index);
            let x = virtual_x_to_screen(virtual_x);
            let y = virtual_y * VIRTUAL_TO_SCREEN;
            let alpha = trait_number(tile, "alpha").unwrap_or(255.0);
            let rgb = [trait_channel(tile, "red"), trait_channel(tile, "green"), trait_channel(tile, "blue")];
            if tile.kind.eq_ignore_ascii_case("image") {
                let Some(texture) = self.texture_indices.get(index).copied().flatten() else { continue; };
                let natural_size = renderer.texture_size(texture).unwrap_or((0.0, 0.0));
                let (width, height) = ui::menu_retained::image_draw_size(trait_number(tile, "width"), trait_number(tile, "height"), trait_number(tile, "zoom"), natural_size);
                if width <= 0.0 || height <= 0.0 { continue; }
                renderer.quad(&HudQuad { texture, x, y, w: width * VIRTUAL_TO_SCREEN, h: height * VIRTUAL_TO_SCREEN, alpha, rgb });
                stats.tiles_drawn += 1;
            } else if tile.kind.eq_ignore_ascii_case("text") {
                let Some(text) = self.text_values.get(index).and_then(Option::as_deref) else { continue; };
                if text.is_empty() { continue; }
                let font = trait_number(tile, "font").unwrap_or(1.0).trunc().clamp(1.0, 9.0) as u8;
                if renderer.line_height(font) <= 0.0 { continue; }
                let justify = trait_number(tile, "justify").unwrap_or(1.0).trunc() as u8;
                let wrapped = trait_number(tile, "wrapwidth").and_then(|wrap| ::ui::text_layout::wrap_text(&*renderer, font, text, wrap));
                let text = wrapped.as_deref().unwrap_or(text);
                renderer.text(&HudText { font, x, y, text, alpha, rgb, justify, scale: VIRTUAL_TO_SCREEN * UI_TEXT_DPI });
                stats.tiles_drawn += 1;
            }
        }
        stats
    }
}

/// c-355: RaceSexMenu (menus\chargen\race_sex_menu.xml) over ui::race_sex_driver.
/// Lists: 0 sex, 1 race, 2 preset head. Face sliders (list 3) are part 2 → last list = 2 for now (CHOICE).
/// Pad: Up/Down change the active list's choice, X = Next / Done on the last list, O = Back.
pub struct RaceSexMenuView {
    menu: MenuInstance,
    gmst_bytes: Vec<u8>,
    bindings: ui::race_sex_driver::RaceSexBindings,
    race_ids: Vec<u32>,
    vui_path: PathBuf,
    vui_loaded: bool,
    texture_lease: Vec<u32>,
    draw: XmlMenuDraw,
    list: usize,
    dirty: bool,
    pub done: bool,
}

pub const RACE_SEX_MENU_FILE: &str = "menus\\chargen\\race_sex_menu.xml";
/// Native preset-head slider range 1..=20 (race_sex_driver docs, nv-rs RaceSexMenu::CreateContents).
const RACE_PRESET_COUNT: usize = 20;

impl RaceSexMenuView {
    pub fn load(data_dir: &str, races: &[(u32, String)], current_race: u32, female: bool) -> Result<(Self, Vec<String>), String> {
        let root = Path::new(data_dir);
        let gmst_path = root.join(GMST_FILE);
        let gmst_bytes = fs::read(&gmst_path).map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let gmst = GmstView::parse(&gmst_bytes).map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let environment = GmstMenuEnvironment { gmst };
        let menu_root = root.join("ui").join("menus");
        let mut menu = MenuInstance::load(RACE_SEX_MENU_FILE, f64::from(VIRTUAL_W), f64::from(VIRTUAL_H),
            |requested| read_menu_file(&menu_root, requested), &environment)?;
        let names: Vec<String> = races.iter().map(|(_, name)| name.clone()).collect();
        let presets: Vec<String> = (1..=RACE_PRESET_COUNT).map(|n| n.to_string()).collect();
        let mut bindings = ui::race_sex_driver::create_race_sex_menu(&mut menu, &environment, &names, &presets)?;
        ui::race_sex_driver::set_last_list(&mut menu, &mut bindings, 2);
        ui::race_sex_driver::fit_panel(&mut menu, &environment, f64::from(VIRTUAL_W), f64::from(VIRTUAL_H));
        if let Some(index) = races.iter().position(|(id, _)| *id == current_race) {
            ui::race_sex_driver::select_race(&mut menu, &mut bindings, index);
        }
        if female { ui::race_sex_driver::toggle_sex(&mut menu, &mut bindings); }
        let warnings = menu.warnings().to_vec();
        Ok((Self {
            menu, gmst_bytes, bindings,
            race_ids: races.iter().map(|(id, _)| *id).collect(),
            vui_path: root.join("ui").join("race_sex_menu.vui"),
            vui_loaded: false, texture_lease: Vec::new(),
            draw: XmlMenuDraw::default(), dirty: true, done: false, list: 0,
        }, warnings))
    }

    pub fn open(&mut self, renderer: &mut Hud) -> Result<(), String> {
        if !self.vui_loaded {
            self.texture_lease = renderer.load_vui1_file(&self.vui_path)?;
            self.vui_loaded = true;
        }
        self.dirty = true;
        Ok(())
    }

    /// One pad edge per call. Returns true when the menu changed.
    pub fn input(&mut self, up: bool, down: bool, next: bool, back: bool) -> bool {
        use ui::race_sex_driver as rs;
        let (race, _female, preset) = rs::selection(&self.bindings);
        let list = self.list;
        let changed = if up || down {
            match list {
                0 => rs::toggle_sex(&mut self.menu, &mut self.bindings),
                1 => {
                    let n = self.race_ids.len().max(1);
                    let index = if down { (race + 1) % n } else { (race + n - 1) % n };
                    rs::select_race(&mut self.menu, &mut self.bindings, index)
                }
                _ => {
                    let index = if down { (preset + 1).min(RACE_PRESET_COUNT - 1) } else { preset.saturating_sub(1) };
                    rs::select_preset(&mut self.menu, &mut self.bindings, index)
                }
            }
        } else if next {
            if rs::done_enabled(&self.bindings) { self.done = true; true }
            else if rs::set_active_list(&mut self.menu, &mut self.bindings, list + 1) { self.list = list + 1; true } else { false }
        } else if back && list > 0 {
            { let ok = rs::set_active_list(&mut self.menu, &mut self.bindings, list - 1); if ok { self.list = list - 1; } ok }
        } else { false };
        if changed { self.dirty = true; }
        changed
    }

    /// (race form id, female, preset index).
    pub fn choice(&self) -> (u32, bool, usize) {
        let (race, female, preset) = ui::race_sex_driver::selection(&self.bindings);
        (self.race_ids.get(race).copied().unwrap_or(0), female, preset)
    }

    pub fn draw(&mut self, renderer: &mut Hud) -> HudDrawStats {
        if self.dirty {
            self.draw.rebuild(&mut self.menu, &self.gmst_bytes, renderer);
            self.dirty = false;
        }
        self.draw.draw(renderer)
    }
}

/// c-359: MessageMenu (menus\message_menu.xml) over ui::message_driver (MessageMenu::LoadNextMessage 0x007A92E0).
/// Message boxes from ShowMessage (MESG DNAM bit 0): Up/Down move the list-box highlight, X picks the button →
/// the caller queues it for GetButtonPressed (MessageMenu::DoClick 0x007AA070). Buttons from msgbuttons.txt (fnv-bake msg-buttons).
pub struct MessageMenuView {
    menu: MenuInstance,
    gmst_bytes: Vec<u8>,
    bindings: ui::message_driver::MessageBindings,
    list_tile: Option<usize>,
    buttons: Vec<(usize, usize)>,
    cursor: usize,
    vui_path: PathBuf,
    vui_loaded: bool,
    texture_lease: Vec<u32>,
    draw: XmlMenuDraw,
    dirty: bool,
    highlight_dirty: bool,
}

impl MessageMenuView {
    pub fn load(data_dir: &str, title: &str, body: &str, buttons: &[&str]) -> Result<Self, String> {
        let root = Path::new(data_dir);
        let gmst_path = root.join(GMST_FILE);
        let gmst_bytes = fs::read(&gmst_path).map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let gmst = GmstView::parse(&gmst_bytes).map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let environment = GmstMenuEnvironment { gmst };
        let menu_root = root.join("ui").join("menus");
        let mut menu = MenuInstance::load(ui::message_driver::MESSAGE_MENU_FILE, f64::from(VIRTUAL_W), f64::from(VIRTUAL_H),
            |requested| read_menu_file(&menu_root, requested), &environment)?;
        let mut bindings = ui::message_driver::create_message_menu(&mut menu, &environment, title, body, buttons)?;
        let buttons = ui::message_driver::button_tiles(&bindings);
        if let Some(&(slot, _)) = buttons.first() { ui::message_driver::set_highlight(&mut menu, &mut bindings, slot); }
        let list_tile = menu.tile_index(ui::message_driver::BUTTON_LIST_PATH);
        Ok(Self {
            menu, gmst_bytes, bindings, list_tile, buttons, cursor: 0,
            vui_path: root.join("ui").join("message_menu.vui"),
            vui_loaded: false, texture_lease: Vec::new(),
            draw: XmlMenuDraw::default(), dirty: true, highlight_dirty: true,
        })
    }

    pub fn open(&mut self, renderer: &mut Hud) -> Result<(), String> {
        if !self.vui_loaded {
            self.texture_lease = renderer.load_vui1_file(&self.vui_path)?;
            self.vui_loaded = true;
        }
        self.dirty = true;
        Ok(())
    }

    /// One pad edge per call. Returns the chosen original MESG button slot when X is pressed.
    pub fn input(&mut self, up: bool, down: bool, choose: bool) -> Option<i32> {
        let n = self.buttons.len();
        if n > 0 && (up || down) {
            self.cursor = if down { (self.cursor + 1).min(n - 1) } else { self.cursor.saturating_sub(1) };
            let slot = self.buttons[self.cursor].0;
            ui::message_driver::set_highlight(&mut self.menu, &mut self.bindings, slot);
            self.highlight_dirty = true;
        }
        if choose {
            let pick = ui::message_driver::choose(&self.bindings);
            // A box without explicit buttons shows the default sOk row: its result is 0.
            return Some(if pick < 0 { 0 } else { pick });
        }
        None
    }

    pub fn close(&mut self) { ui::message_driver::close(&mut self.menu, &self.bindings); }

    pub fn draw(&mut self, renderer: &mut Hud) -> HudDrawStats {
        if self.dirty || self.highlight_dirty {
            self.draw.rebuild(&mut self.menu, &self.gmst_bytes, renderer);
            // ListBox highlight (as StartMenu: list_box.xml reads _enabled/_highlight_y/_selected_height on the list).
            if let (Some(list), Some(&(_, tile))) = (self.list_tile, self.buttons.get(self.cursor)) {
                let tiles = self.menu.evaluated_tiles();
                let y = tiles.get(tile).and_then(|t| trait_number(t, "_y").or_else(|| trait_number(t, "y"))).unwrap_or(0.0);
                let h = tiles.get(tile).and_then(|t| trait_number(t, "height")).filter(|h| *h > 0.0).unwrap_or(renderer.line_height(2) + 20.0);
                let _ = self.menu.set_trait_index(list, "_enabled", MenuValue::Number(1.0));
                let _ = self.menu.set_trait_index(list, "_highlight_y", MenuValue::Number(f64::from(y)));
                let _ = self.menu.set_trait_index(list, "_selected_height", MenuValue::Number(f64::from(h)));
                self.draw.rebuild(&mut self.menu, &self.gmst_bytes, renderer);
            }
            self.dirty = false;
            self.highlight_dirty = false;
        }
        self.draw.draw(renderer)
    }
}

/// c-363 (K1): CharGenMenu tag-skill sheet (menus\chargen\char_gen_menu.xml) over ui::tag_skills_driver.
/// Catalog = skill AVs 32..=45 minus flag-0x2000 Big Guns (33), names from avnames.txt (row = AV code),
/// sorted by name like CompareActorValueNames. Up/Down move the highlight, X tags/untags,
/// Triangle/Start = Done (close option 6) once every point is spent (CHOICE: the Done tile stays
/// disabled until then, as players know it).
pub struct TagSkillsMenuView {
    menu: MenuInstance,
    gmst_bytes: Vec<u8>,
    bindings: ui::tag_skills_driver::TagSkillsBindings<'static>,
    driver: ui::tag_skills_driver::TagSkillsDriver,
    actor_values: [u16; ui::tag_skills_driver::TAG_SKILL_COUNT],
    base_values: [f64; ui::tag_skills_driver::TAG_SKILL_COUNT],
    cursor: usize,
    vui_path: PathBuf,
    vui_loaded: bool,
    texture_lease: Vec<u32>,
    draw: XmlMenuDraw,
    dirty: bool,
    pub commit: Option<ui::tag_skills_driver::TagSkillsCommit>,
}

pub const CHAR_GEN_MENU_FILE: &str = "menus\\chargen\\char_gen_menu.xml";

impl TagSkillsMenuView {
    pub fn load(data_dir: &str, special: [i32; 7], max_points: i32, initial: &[u16], show_initial: bool) -> Result<(Self, Vec<String>), String> {
        use ui::tag_skills_driver as tg;
        let root = Path::new(data_dir);
        let gmst_path = root.join(GMST_FILE);
        let gmst_bytes = fs::read(&gmst_path).map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let gmst = GmstView::parse(&gmst_bytes).map_err(|error| format!("{}: {error}", gmst_path.display()))?;
        let names_text = fs::read_to_string(root.join("avnames.txt")).map_err(|error| format!("avnames.txt: {error}"))?;
        let names: Vec<&str> = names_text.lines().map(|line| line.split('\t').next().unwrap_or("")).collect();
        let mut skills: Vec<(u16, &'static str)> = (32u16..=45).filter(|av| *av != 33)
            .map(|av| (av, &*Box::leak(names.get(av as usize).copied().unwrap_or("").to_owned().into_boxed_str())))
            .collect();
        skills.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
        if skills.len() != tg::TAG_SKILL_COUNT { return Err(format!("{} tag skills, expected {}", skills.len(), tg::TAG_SKILL_COUNT)); }
        let catalog: tg::TagSkillCatalog<'static> = std::array::from_fn(|i| tg::TagSkillDefinition { actor_value: skills[i].0, name: skills[i].1 });
        let bonus = gmst.get_f32("fAVDTagSkillBonus").map_or(tg::DEFAULT_TAG_BONUS, f64::from);
        // Permanent skill values from the player's base SPECIAL (derived skill formula, no class bonus).
        let mut base = [0.0f32; game::actor_values::ACTOR_VALUE_COUNT];
        for (i, value) in special.iter().enumerate() { base[5 + i] = *value as f32; }
        let layers = ActorValueLayers::from_base_values(&base);
        let setting = |name: &str| gmst.get_f32(name);
        let base_values: [f64; tg::TAG_SKILL_COUNT] = std::array::from_fn(|i| f64::from(game::actor_values::derive_skill(&layers, catalog[i].actor_value as usize, false, &setting)));
        let environment = GmstMenuEnvironment { gmst };
        let menu_root = root.join("ui").join("menus");
        let mut menu = MenuInstance::load(CHAR_GEN_MENU_FILE, f64::from(VIRTUAL_W), f64::from(VIRTUAL_H),
            |requested| read_menu_file(&menu_root, requested), &environment)?;
        let (bindings, mut warnings) = tg::TagSkillsBindings::create(&mut menu, &environment, &catalog)?;
        let points_used = if show_initial { initial.len() as i32 } else { 0 };
        let driver = tg::TagSkillsDriver::with_options(&catalog, initial, &[], show_initial, max_points.clamp(1, tg::MAX_TAG_SLOTS as i32), points_used, bonus)?;
        warnings.extend(menu.warnings().iter().cloned());
        let mut view = Self {
            menu, gmst_bytes, bindings, driver,
            actor_values: std::array::from_fn(|i| catalog[i].actor_value), base_values, cursor: 0,
            vui_path: root.join("ui").join("char_gen_menu.vui"),
            vui_loaded: false, texture_lease: Vec::new(), draw: XmlMenuDraw::default(), dirty: true, commit: None,
        };
        view.sync()?;
        Ok((view, warnings))
    }

    fn sync(&mut self) -> Result<(), String> {
        let zero = [0.0; ui::tag_skills_driver::TAG_SKILL_COUNT];
        self.driver.sync_tiles(&mut self.menu, &self.bindings, &self.base_values, &zero)?;
        // TODO c-363: io() _CurrPoints/_MaxPoints (points line) need a runtime io environment in XmlMenuDraw.
        self.bindings.update_highlight(&mut self.menu, Some(self.cursor));
        self.dirty = true;
        Ok(())
    }

    pub fn open(&mut self, renderer: &mut Hud) -> Result<(), String> {
        if !self.vui_loaded {
            self.texture_lease = renderer.load_vui1_file(&self.vui_path)?;
            self.vui_loaded = true;
        }
        self.dirty = true;
        Ok(())
    }

    /// One pad edge per call; true when something changed. `commit` is set once Done closes the sheet.
    pub fn input(&mut self, up: bool, down: bool, choose: bool, done: bool) -> bool {
        use ui::tag_skills_driver::TagSkillsEvent;
        let n = ui::tag_skills_driver::TAG_SKILL_COUNT;
        let mut changed = false;
        if up || down {
            self.cursor = if down { (self.cursor + 1).min(n - 1) } else { self.cursor.saturating_sub(1) };
            changed = true;
        }
        if choose {
            let event = self.driver.click_skill(self.actor_values[self.cursor]);
            changed |= matches!(event, TagSkillsEvent::Picked { .. } | TagSkillsEvent::Unpicked { .. });
        }
        if done && self.driver.points_remaining() == 0 {
            if let TagSkillsEvent::Closed { commit, .. } = self.driver.confirm() { self.commit = Some(commit); changed = true; }
        }
        if changed { let _ = self.sync(); }
        changed
    }

    pub fn draw(&mut self, renderer: &mut Hud) -> HudDrawStats {
        if self.dirty {
            self.draw.rebuild(&mut self.menu, &self.gmst_bytes, renderer);
            self.dirty = false;
        }
        self.draw.draw(renderer)
    }
}
