//! Renderer-free LockPickMenu model and tile driver.
//!
//! The model mirrors the state and arithmetic in nv-rs' translation of
//! FalloutNV.exe 1.4.0.525. It writes menu traits through MenuInstance but
//! does not render the lock model, mutate lock records, consume inventory
//! items, or award XP. Those are caller/world responsibilities signalled by
//! LockpickEvent.
//!
//! `pick_angle` is the lockpick tile's local X coordinate, not degrees and
//! not a raw stick value. The input bridge should map the left stick to this
//! coordinate and map R to `turning`.
//!
//! The four sweet-spot/concentric arrays are the original INI setting tables
//! (`iSweetSpotLengthMin/Max{VeryEasy,Easy,Average,Hard,VeryHard}` and
//! `iConcentricLengthMin/Max{...}`), not GMSTs. Defaults below are the
//! published vanilla INI values. Pass the owner's actual INI values through
//! LockpickTuning when they differ.

use crate::menu_eval::{MenuEnvironment, MenuInstance, MenuValue};

pub const LOCKPICK_MENU_FILE: &str = "menus\\lockpickmenu.xml";
const MENU_ROOT: &str = "LockPickMenu";
const MAIN: &str = "LockPickMenu/NOGLOW_BRANCH/LPM_MainRect";
const INFO: &str = "LockPickMenu/NOGLOW_BRANCH/LPM_MainRect/LPM_InfoRect";
const BUTTONS: &str = "LockPickMenu/NOGLOW_BRANCH/LPM_MainRect/LPM_ButtonRect";
const DETECT_METER: &str = "LockPickMenu/NOGLOW_BRANCH/LPM_MainRect/LPM_DetectMeter";
const SWEET_SPOT_TEMPLATE: &str = "LPM_SweetSpotTemplate";

const OPEN_ANGLE: f64 = 90.0;
const RING_COUNT: usize = 6;
const SWEET_SPOT_STEP: i32 = 5;
const REINSERT_SECONDS: f32 = 1.0;

/// Stable XML tiles used by the native menu's visible UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockpickMenuBindings {
    pub root: usize,
    pub skill_title: usize,
    pub skill_value: usize,
    pub pick_count_title: usize,
    pub pick_count_value: usize,
    pub level_title: usize,
    pub level_value: usize,
    pub sweet_spot_value: usize,
    pub concentric_value: usize,
    pub force_lock_button: usize,
    pub exit_button: usize,
    pub status_text: usize,
    pub pick_health_text: usize,
    pub detect_area: usize,
    pub detect_meter: usize,
    pub detect_arrow: usize,
}

fn required_tile(menu: &MenuInstance, path: &str) -> Result<usize, String> {
    menu.tile_index(path)
        .ok_or_else(|| format!("LockPickMenu tile not found: {path}"))
}

/// Resolve the stable, concrete tile paths used by LockPickMenu.
///
/// Sweet-spot rings are created dynamically with AddTileFromTemplate; their
/// instances are deliberately not fabricated or bound here.
pub fn bind_lockpick_menu(menu: &MenuInstance) -> Result<LockpickMenuBindings, String> {
    let root = required_tile(menu, MENU_ROOT)?;
    Ok(LockpickMenuBindings {
        root,
        skill_title: required_tile(menu, &format!("{INFO}/LPM_SkillDisplay/LPM_SkillTitle"))?,
        // Native pTiles[0] is the display rect carrying the custom `_Value`;
        // its LPM_SkillValue child is only the text/copy presentation.
        skill_value: required_tile(menu, &format!("{INFO}/LPM_SkillDisplay"))?,
        pick_count_title: required_tile(
            menu,
            &format!("{INFO}/LPM_PickCountDisplay/LPM_PickCountTitle"),
        )?,
        pick_count_value: required_tile(
            menu,
            &format!("{INFO}/LPM_PickCountDisplay"),
        )?,
        level_title: required_tile(menu, &format!("{INFO}/LPM_LevelDisplay/LPM_LevelTitle"))?,
        level_value: required_tile(menu, &format!("{INFO}/LPM_LevelDisplay"))?,
        sweet_spot_value: required_tile(
            menu,
            &format!("{MAIN}/LPM_TweakRect/LPM_Tweak_SweetSpotValue"),
        )?,
        concentric_value: required_tile(
            menu,
            &format!("{MAIN}/LPM_TweakRect/LPM_Tweak_ConcentricValue"),
        )?,
        force_lock_button: required_tile(menu, &format!("{BUTTONS}/LPM_ForceLockButton"))?,
        exit_button: required_tile(menu, &format!("{BUTTONS}/LPM_ExitButton"))?,
        status_text: required_tile(menu, &format!("{MAIN}/LPM_StatusText"))?,
        pick_health_text: required_tile(menu, &format!("{MAIN}/LPM_PickHealthText"))?,
        detect_area: required_tile(menu, &format!("{MAIN}/LPM_DetectArea"))?,
        detect_meter: required_tile(menu, &format!("{MAIN}/LPM_DetectMeter"))?,
        detect_arrow: required_tile(menu, &format!("{MAIN}/LPM_DetectArrow"))?,
    })
}

/// Localized text passed by the game-string adapter. These strings are set
/// only on the language branch where the executable writes the captions.
#[derive(Debug, Clone, Copy)]
pub struct LockpickMenuCaptions<'a> {
    pub skill: &'a str,
    pub pick_count: &'a str,
    pub lock_level: &'a str,
    pub exit: &'a str,
}

/// Values which native `LockPickMenu::Create` obtains from the live game.
/// The adapter supplies the already-formatted strings; no setting EDID or
/// localization text is guessed in this renderer-free layer.
#[derive(Debug, Clone, Copy)]
pub struct LockpickMenuInitialValues<'a> {
    pub skill_value: &'a str,
    pub pick_count: f64,
    pub level_value: &'a str,
    pub force_lock_label: &'a str,
    pub pick_health_text: &'a str,
    pub captions: Option<LockpickMenuCaptions<'a>>,
    /// Runtime globals `SPOT_COLOR_SCALE` and `SPOT_STEPS` from the native exe.
    pub spot_color_scale: f64,
    pub spot_steps: f64,
}

/// Bindings for the six repeated template children and their native geometry.
/// `MenuInstance::add_template_instance` returns distinct flattened indices
/// even though the six children share the same XML name.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LockpickMenuUiBindings {
    pub tiles: LockpickMenuBindings,
    pub sweet_spot_rings: [usize; RING_COUNT],
    ring_x: [f32; RING_COUNT],
    ring_width: [f32; RING_COUNT],
    ring_colour: [[f64; 3]; RING_COUNT],
    parent_colour: [f64; 3],
    axis_width: f32,
    spot_color_scale: f64,
    spot_steps: f64,
}

/// Setting deltas from a native tuning-button click. The caller applies these
/// to the corresponding live `GameSetting` entries (the A or B min/max tables)
/// so the process-global settings and this menu's private tuning copy agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LockpickSettingsDelta {
    pub lock_level: usize,
    pub sweet_spot_min_delta: i32,
    pub sweet_spot_max_delta: i32,
    pub concentric_min_delta: i32,
    pub concentric_max_delta: i32,
}

/// Per-frame text/value writes supplied by the game layer. `None` means the
/// native menu did not write that trait on this update.
#[derive(Debug, Clone, Copy, Default)]
pub struct LockpickMenuFrame<'a> {
    pub pick_health_text: Option<&'a str>,
    pub pick_health_visible: Option<bool>,
    pub status_text: Option<&'a str>,
    pub status_visible: Option<bool>,
    pub pick_count: Option<f64>,
}

fn set_menu_number(
    menu: &mut MenuInstance,
    tile: usize,
    trait_name: &str,
    value: f64,
) -> Result<(), String> {
    if menu.set_trait_index(tile, trait_name, MenuValue::Number(value)) {
        Ok(())
    } else {
        Err(format!("LockPickMenu tile index is invalid: {tile}"))
    }
}

fn set_menu_text(
    menu: &mut MenuInstance,
    tile: usize,
    trait_name: &str,
    value: &str,
) -> Result<(), String> {
    if menu.set_trait_text_index(tile, trait_name, value) {
        Ok(())
    } else {
        Err(format!("LockPickMenu tile index is invalid: {tile}"))
    }
}

fn evaluated_colour(tile: &crate::menu_eval::EvaluatedTile, name: &str) -> Option<f64> {
    tile.traits
        .get(name)
        .and_then(MenuValue::as_number)
        .map(|value| value as f32 as f64)
}

/// Perform the native `Create`/`CreateSweetSpot` tile writes on a fresh menu.
///
/// This evaluates the source menu once to obtain the real `LPM_DetectMeter`
/// width, creates six instances of the XML template under that meter, and
/// writes only the values set by native addresses `0x0078DB00` and
/// `0x00791000`. It is a construction-time function, not a frame callback.
/// Native `CreateSweetSpot` deletes the meter's existing children before
/// rebuilding; this evaluator has no delete-children API. The reinsertion
/// path therefore refreshes the same six template instances in place, which
/// preserves all traits visible to this renderer without duplicating children.
pub fn create_lockpick_menu_tiles<R: LockpickRng>(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    game: &mut LockpickGame<R>,
    initial: LockpickMenuInitialValues<'_>,
) -> Result<LockpickMenuUiBindings, String> {
    let tiles = bind_lockpick_menu(menu)?;
    let (axis_width, parent_colour) = {
        let evaluated = menu.evaluate(environment);
        let meter = evaluated
            .get(tiles.detect_meter)
            .ok_or_else(|| "LockPickMenu detect-meter index is outside evaluated tiles".to_owned())?;
        if evaluated
            .iter()
            .any(|tile| tile.parent_index == Some(tiles.detect_meter))
        {
            return Err(
                "LPM_DetectMeter already has children; native TileDeleteChildren is not yet exposed by MenuInstance".to_owned(),
            );
        }
        let axis_width = meter
            .width
            .as_ref()
            .and_then(MenuValue::as_number)
            .ok_or_else(|| "LPM_DetectMeter.width did not evaluate to a number".to_owned())?
            as f32;
        // The native copy_colour helper calls Tile::GetFloat for all three
        // channels. The XML evaluator has no materialized entry for an absent
        // trait; use the engine's usual zero-valued float fallback here. Verify
        // this default on the vanilla menu before treating it as final.
        let colour = [
            evaluated_colour(meter, "red").unwrap_or(0.0),
            evaluated_colour(meter, "green").unwrap_or(0.0),
            evaluated_colour(meter, "blue").unwrap_or(0.0),
        ];
        (axis_width, colour)
    };

    game.set_sweet_spot_axis_width(axis_width);

    // Create writes the three custom `_Value` traits, the force-lock label,
    // the pick-health prompt, and the localized captions on its language path.
    set_menu_text(menu, tiles.skill_value, "_value", initial.skill_value)?;
    set_menu_number(menu, tiles.pick_count_value, "_value", initial.pick_count)?;
    set_menu_text(menu, tiles.level_value, "_value", initial.level_value)?;
    set_menu_text(menu, tiles.force_lock_button, "string", initial.force_lock_label)?;
    set_menu_text(menu, tiles.pick_health_text, "string", initial.pick_health_text)?;
    if let Some(captions) = initial.captions {
        set_menu_text(menu, tiles.skill_title, "string", captions.skill)?;
        set_menu_text(menu, tiles.pick_count_title, "string", captions.pick_count)?;
        set_menu_text(menu, tiles.level_title, "string", captions.lock_level)?;
        set_menu_text(menu, tiles.exit_button, "string", captions.exit)?;
    }
    set_menu_text(
        menu,
        tiles.sweet_spot_value,
        "string",
        &game.sweet_spot_width().to_string(),
    )?;
    set_menu_text(
        menu,
        tiles.concentric_value,
        "string",
        &game.concentric_width().to_string(),
    )?;

    let centre = game
        .sweet_spot_center()
        .ok_or_else(|| "native sweet-spot centre has not been computed".to_owned())?;
    let mut start_value = (centre as f64 - (game.sweet_spot_width() / 2) as f64) as i32;
    let mut depth = 6i32;
    let start_colour = [0.0f32, 1.0f32, 0.0f32];
    let end_colour = [1.0f32, 0.0f32, 0.0f32];
    let mut sweet_spot_rings = [0usize; RING_COUNT];
    let mut ring_x = [0.0f32; RING_COUNT];
    let mut ring_width = [0.0f32; RING_COUNT];
    let mut ring_colour = [[0.0f64; 3]; RING_COUNT];

    for ring in 0..RING_COUNT {
        let tile = menu.add_template_instance(DETECT_METER, SWEET_SPOT_TEMPLATE, None)?;
        sweet_spot_rings[ring] = tile;
        let offset = centre as f64 - start_value as f64;
        let width = (offset + offset) as f32;
        let colour_fraction = (ring as f64 / initial.spot_steps) as f32;
        let colour = [
            start_colour[0] + (end_colour[0] - start_colour[0]) * colour_fraction,
            start_colour[1] + (end_colour[1] - start_colour[1]) * colour_fraction,
            start_colour[2] + (end_colour[2] - start_colour[2]) * colour_fraction,
        ];
        let scaled_colour = [
            (colour[0] as f64 * initial.spot_color_scale) as f32 as f64,
            (colour[1] as f64 * initial.spot_color_scale) as f32 as f64,
            (colour[2] as f64 * initial.spot_color_scale) as f32 as f64,
        ];

        // Native Tile::eTileValue 0xFAA/0xFA1/0xFAD/0xFB1/0xFB2..0xFB4:
        // id, x, depth, width and RGB. No `disablefade` trait is written.
        set_menu_number(menu, tile, "id", (ring + 0x11) as f64)?;
        set_menu_number(menu, tile, "width", width as f64)?;
        set_menu_number(menu, tile, "x", start_value as f64)?;
        set_menu_number(menu, tile, "depth", depth as f64)?;
        set_menu_number(menu, tile, "red", scaled_colour[0])?;
        set_menu_number(menu, tile, "green", scaled_colour[1])?;
        set_menu_number(menu, tile, "blue", scaled_colour[2])?;

        ring_x[ring] = start_value as f32;
        ring_width[ring] = width;
        ring_colour[ring] = scaled_colour;

        start_value = start_value.wrapping_sub(game.concentric_width() / 5);
        depth -= 1;
    }
    game.set_native_ring_widths(ring_width);

    Ok(LockpickMenuUiBindings {
        tiles,
        sweet_spot_rings,
        ring_x,
        ring_width,
        ring_colour,
        parent_colour,
        axis_width,
        spot_color_scale: initial.spot_color_scale,
        spot_steps: initial.spot_steps,
    })
}

/// RNG adapter for the two native random calls used by this model.
///
/// `random_float` must match the executable's `RANDOM_FLOAT` result;
/// `random_unsigned(n)` must return the native `RANDOM_UNSIGNED` result in
/// `0..n`. Keeping these as separate methods avoids substituting `% n` for the
/// executable's bounded-integer routine.
pub trait LockpickRng {
    fn random_float(&mut self) -> f64;
    fn random_unsigned(&mut self, upper_exclusive: u32) -> u32;
}

/// Values read from the game's INI/settings and the running executable.
///
/// `None` means the value was not recovered from nv-rs and must be provided
/// by the game-data/executable adapter. It is never silently replaced with a
/// guessed value.
#[derive(Debug, Clone)]
pub struct LockpickTuning {
    /// `SKILL_FOR_LEVEL` at `0x011DA28C`, indexed by lock level and level + 1.
    /// The public thresholds 0..=100 are documented; the final 125 sentinel
    /// is an extrapolation and should be replaced by the value read from the
    /// executable before claiming exact Very Hard interpolation.
    pub skill_for_level: [i32; 6],
    /// `iSweetSpotLengthMin{difficulty}` values, ordered VeryEasy..VeryHard.
    pub sweet_spot_min: [i32; 5],
    /// `iSweetSpotLengthMax{difficulty}` values, ordered VeryEasy..VeryHard.
    pub sweet_spot_max: [i32; 5],
    /// `iConcentricLengthMin{difficulty}` values, ordered VeryEasy..VeryHard.
    pub concentric_min: [i32; 5],
    /// `iConcentricLengthMax{difficulty}` values, ordered VeryEasy..VeryHard.
    pub concentric_max: [i32; 5],
    /// Runtime width of generated tile +0x64 (`LPM_SweetSpot`).
    pub sweet_spot_axis_width: Option<f32>,
    /// Executable global `OUTSIDE_SCALE` at `0x01015A38`.
    pub outside_scale: Option<f64>,
    /// Executable global `FORCE_LOCK_ANGLE` at `0x010249D8`, documented as 90.0 degrees.
    pub force_lock_angle: Option<f32>,
    /// Value returned by `SETTING_FLOAT(HEALTH_SETTING)` (`0x011D41C8`).
    pub health_setting: Option<f32>,
    /// Value returned by `SETTING_FLOAT(SKILL_SCALE_SETTING)` in state 6.
    pub skill_scale_setting: Option<f32>,
    /// Native `LOCKPICK_SKILL_FLOAT` used to initialise a fresh pick.
    pub lockpick_skill_float: Option<f32>,
    /// End-key time of the native pick-break sequence (`PICK_BREAK_ANIM`).
    pub break_animation_seconds: Option<f32>,
    /// `SPOT_SCALE` at `0x01011590`. Ring construction uses doubled offsets;
    /// 2.0 is the geometrically consistent native scale, but is overridable.
    pub spot_scale: f64,
}

impl Default for LockpickTuning {
    fn default() -> Self {
        Self {
            skill_for_level: [0, 25, 50, 75, 100, 125],
            sweet_spot_min: [400, 200, 100, 50, 25],
            sweet_spot_max: [400, 200, 100, 50, 25],
            concentric_min: [200; 5],
            concentric_max: [200; 5],
            sweet_spot_axis_width: None,
            outside_scale: None,
            force_lock_angle: Some(90.0),
            health_setting: None,
            skill_scale_setting: None,
            lockpick_skill_float: None,
            break_animation_seconds: None,
            spot_scale: 2.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockpickState {
    Ready,
    Turning,
    Bending,
    BreakAnimation,
    Reinserting,
    Opened,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockpickNativeValue {
    SweetSpotAxisWidth,
    OutsideScale,
    ForceLockAngle,
    LockpickSkillFloat,
    HealthSetting,
    SkillScaleSetting,
    BreakAnimationSeconds,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LockpickEvent {
    None,
    TurnStarted,
    TurnStopped,
    Turning { lock_angle: f32, max_lock_angle: f32 },
    PickBending,
    PickDamaged { health: f32 },
    PickBroken,
    BreakAnimationFinished,
    PickReinserted,
    ForceLockStarted,
    ForceLockFailed,
    Unlocked,
    NeedsNativeValue(LockpickNativeValue),
    InvalidDeltaTime,
}

#[derive(Debug)]
pub struct LockpickGame<R: LockpickRng> {
    lock_level: usize,
    skill: i32,
    tuning: LockpickTuning,
    rng: R,
    skill_share: f32,
    sweet_spot_width: i32,
    concentric_width: i32,
    sweet_spot_radius: f32,
    sweet_spot_roll: f64,
    sweet_spot_center: Option<f32>,
    /// Actual generated tile widths, including fractional post-click adjustments.
    /// `None` uses the construction formula until the XML tiles are instantiated.
    native_ring_widths: Option<[f32; RING_COUNT]>,
    pick_position: Option<f32>,
    max_lock_angle: f32,
    lock_angle: f32,
    pick_health: Option<f32>,
    state: LockpickState,
    state_elapsed: f32,
    state_just_entered: bool,
    force_lock_success: bool,
}

impl<R: LockpickRng> LockpickGame<R> {
    /// Create a model using the published vanilla INI sweet-spot defaults.
    ///
    /// Supply executable-only values through the `set_*` methods below before
    /// the first update that needs them. Use `with_tuning` when the owner's
    /// INI differs from the published vanilla defaults.
    pub fn new(lock_level: i32, skill: i32, rng: R) -> Self {
        Self::with_tuning(lock_level, skill, rng, LockpickTuning::default())
    }

    pub fn with_tuning(
        lock_level: i32,
        skill: i32,
        rng: R,
        tuning: LockpickTuning,
    ) -> Self {
        let level = lock_level.max(0).min(4) as usize;
        let required = tuning.skill_for_level[level];
        let next = tuning.skill_for_level[level + 1];
        let span = next.wrapping_sub(required);
        let into = skill.wrapping_sub(required);
        let doubled_span = span.wrapping_add(span);
        let raw_share = into as f32 / doubled_span as f32;
        let skill_share = raw_share.min(1.0).max(0.0);
        let sweet_spot_width = interpolate_width(
            tuning.sweet_spot_min[level],
            tuning.sweet_spot_max[level],
            skill_share,
        );
        let concentric_width = interpolate_width(
            tuning.concentric_min[level],
            tuning.concentric_max[level],
            skill_share,
        );
        let sweet_spot_radius = (sweet_spot_width / 2).wrapping_add(concentric_width) as f32;
        let mut rng = rng;
        let sweet_spot_roll = rng.random_float();
        Self::from_parts(
            level,
            skill,
            tuning,
            rng,
            skill_share,
            sweet_spot_width,
            concentric_width,
            sweet_spot_radius,
            sweet_spot_roll,
        )
    }

    fn from_parts(
        lock_level: usize,
        skill: i32,
        tuning: LockpickTuning,
        rng: R,
        skill_share: f32,
        sweet_spot_width: i32,
        concentric_width: i32,
        sweet_spot_radius: f32,
        sweet_spot_roll: f64,
    ) -> Self {
        let mut game = Self {
            lock_level,
            skill,
            tuning,
            rng,
            skill_share,
            sweet_spot_width,
            concentric_width,
            sweet_spot_radius,
            sweet_spot_roll,
            sweet_spot_center: None,
            native_ring_widths: None,
            pick_position: None,
            max_lock_angle: 0.0,
            lock_angle: 0.0,
            pick_health: None,
            state: LockpickState::Ready,
            state_elapsed: 0.0,
            state_just_entered: true,
            force_lock_success: false,
        };
        game.recompute_sweet_spot_center();
        game.reset_pick_health();
        game
    }

    fn recompute_sweet_spot_center(&mut self) {
        let Some(width) = self.tuning.sweet_spot_axis_width else {
            self.sweet_spot_center = None;
            return;
        };
        let place = (self.sweet_spot_roll * width as f64) as f32;
        let low = self.sweet_spot_radius;
        let high = width - self.sweet_spot_radius;
        // Preserve the native FLOAT_MAX then FLOAT_MIN ordering, including
        // the result when the available width is narrower than the radius.
        self.sweet_spot_center = Some(place.max(low).min(high));
    }

    fn reroll_sweet_spot(&mut self) {
        self.sweet_spot_roll = self.rng.random_float();
        self.recompute_sweet_spot_center();
    }

    fn reset_pick_health(&mut self) {
        self.pick_health = match (
            self.tuning.lockpick_skill_float,
            self.tuning.skill_scale_setting,
        ) {
            (Some(skill_float), Some(scale)) => Some(skill_float * scale + 1.0),
            _ => None,
        };
    }

    fn enter_state(&mut self, state: LockpickState) {
        self.state = state;
        self.state_elapsed = 0.0;
        self.state_just_entered = true;
    }

    /// Native state seconds reset on the first frame after a state change.
    fn advance_state_seconds(&mut self, dt: f32) -> f32 {
        if self.state_just_entered {
            self.state_just_entered = false;
            self.state_elapsed = 0.0;
        } else {
            self.state_elapsed += dt;
        }
        self.state_elapsed
    }

    fn maximum_angle_for_position(
        &self,
        position: f32,
    ) -> Result<Option<f32>, LockpickNativeValue> {
        let axis_width = self
            .tuning
            .sweet_spot_axis_width
            .ok_or(LockpickNativeValue::SweetSpotAxisWidth)?;
        let center = self
            .sweet_spot_center
            .ok_or(LockpickNativeValue::SweetSpotAxisWidth)?;
        let distance = (position - center).abs();

        if distance < self.sweet_spot_radius {
            let scale = self.tuning.spot_scale;
            let mut best = axis_width;
            let mut best_ring: Option<usize> = None;
            let half_a = self.sweet_spot_width / 2;
            let mut start = (center as f64 - half_a as f64) as i32;
            let step = self.concentric_width / 5;
            for ring in 0..RING_COUNT {
                let full_width = if let Some(widths) = self.native_ring_widths {
                    widths[ring]
                } else {
                    let offset = center as f64 - start as f64;
                    (offset + offset) as f32
                };
                let half_width = (full_width as f64 / scale) as f32;
                if best > half_width && half_width > distance {
                    best = half_width;
                    best_ring = Some(ring);
                }
                start = start.wrapping_sub(step);
            }
            let Some(ring) = best_ring else {
                // The native helper leaves MAX_LOCK_ANGLE unchanged when no
                // generated ring contains the distance.
                return Ok(None);
            };
            let share = ring as f64 / (RING_COUNT - 1) as f64;
            return Ok(Some(((1.0 - share) * OPEN_ANGLE) as f32));
        }

        let outside_scale = self
            .tuning
            .outside_scale
            .ok_or(LockpickNativeValue::OutsideScale)?;
        let reach = self.sweet_spot_radius as f64 + distance as f64;
        let over = reach - axis_width as f64;
        let span = self.sweet_spot_radius as f64 * self.tuning.spot_scale;
        let share = over / (span - axis_width as f64);
        Ok(Some((share as f32 as f64 * outside_scale) as f32))
    }

    /// Set the runtime width of generated tile +0x64 (`LPM_SweetSpot`).
    pub fn set_sweet_spot_axis_width(&mut self, width: f32) {
        self.tuning.sweet_spot_axis_width = Some(width);
        self.native_ring_widths = None;
        self.recompute_sweet_spot_center();
    }

    /// Keep the pure angle model aligned with the actual template tile widths.
    /// This matters because native concentric-button writes can leave fractional
    /// widths that differ from re-running the integer construction formula.
    fn set_native_ring_widths(&mut self, widths: [f32; RING_COUNT]) {
        self.native_ring_widths = Some(widths);
    }

    /// Set the executable global used by `outside_sweet_spot`.
    pub fn set_outside_scale(&mut self, value: f64) {
        self.tuning.outside_scale = Some(value);
    }

    /// Override the documented 90-degree executable angle used after a successful force-lock roll.
    pub fn set_force_lock_angle(&mut self, value: f32) {
        self.tuning.force_lock_angle = Some(value);
    }

    /// Provide the three native inputs used by the pick-health code.
    ///
    /// Initial/replacement pick health is `LOCKPICK_SKILL_FLOAT *
    /// SKILL_SCALE_SETTING + 1`. While bending, native wear per update is
    /// `frame_delta_seconds / HEALTH_SETTING`.
    pub fn set_pick_health_inputs(
        &mut self,
        lockpick_skill_float: f32,
        skill_scale_setting: f32,
        health_setting: f32,
    ) {
        self.tuning.lockpick_skill_float = Some(lockpick_skill_float);
        self.tuning.skill_scale_setting = Some(skill_scale_setting);
        self.tuning.health_setting = Some(health_setting);
        self.reset_pick_health();
    }

    /// Set the end-key time of the original pick-break animation sequence.
    pub fn set_break_animation_seconds(&mut self, seconds: f32) {
        self.tuning.break_animation_seconds = Some(seconds);
    }

    /// Override the skill threshold table read from `SKILL_FOR_LEVEL`.
    pub fn set_skill_thresholds(&mut self, thresholds: [i32; 6]) {
        self.tuning.skill_for_level = thresholds;
        let required = thresholds[self.lock_level];
        let next = thresholds[self.lock_level + 1];
        let span = next.wrapping_sub(required);
        let into = self.skill.wrapping_sub(required);
        let raw_share = into as f32 / span.wrapping_add(span) as f32;
        self.skill_share = raw_share.min(1.0).max(0.0);
        self.recompute_widths();
    }

    /// Override the four five-level INI tables (VeryEasy..VeryHard).
    pub fn set_sweet_spot_ini_values(
        &mut self,
        sweet_min: [i32; 5],
        sweet_max: [i32; 5],
        concentric_min: [i32; 5],
        concentric_max: [i32; 5],
    ) {
        self.tuning.sweet_spot_min = sweet_min;
        self.tuning.sweet_spot_max = sweet_max;
        self.tuning.concentric_min = concentric_min;
        self.tuning.concentric_max = concentric_max;
        self.recompute_widths();
    }

    /// Apply native `DoClick` buttons 3/5 to the sweet-spot width and A table.
    /// The returned deltas must also be written to the live GameSettings table.
    pub fn apply_sweet_spot_tweak(&mut self, step: i32) -> LockpickSettingsDelta {
        let share = self.skill_share as f64;
        let low_delta = (step as f64 * (1.0 - share)) as i32;
        let high_delta = (step as f64 * share) as i32;
        let level = self.lock_level;
        self.tuning.sweet_spot_min[level] = self.tuning.sweet_spot_min[level].wrapping_add(low_delta);
        self.tuning.sweet_spot_max[level] = self.tuning.sweet_spot_max[level].wrapping_add(high_delta);
        self.sweet_spot_width = self.sweet_spot_width.wrapping_add(step);
        self.sweet_spot_radius = (self.sweet_spot_radius as i32).wrapping_add(step / 2) as f32;
        LockpickSettingsDelta {
            lock_level: self.lock_level,
            sweet_spot_min_delta: low_delta,
            sweet_spot_max_delta: high_delta,
            ..LockpickSettingsDelta::default()
        }
    }

    /// Apply native `DoClick` buttons 6/8 to the concentric width and B table.
    /// The returned deltas must also be written to the live GameSettings table.
    pub fn apply_concentric_tweak(&mut self, step: i32) -> LockpickSettingsDelta {
        let share = self.skill_share as f64;
        let low_delta = (step as f64 * (1.0 - share)) as i32;
        let high_delta = (step as f64 * share) as i32;
        let level = self.lock_level;
        self.tuning.concentric_min[level] = self.tuning.concentric_min[level].wrapping_add(low_delta);
        self.tuning.concentric_max[level] = self.tuning.concentric_max[level].wrapping_add(high_delta);
        self.concentric_width = self.concentric_width.wrapping_add(step);
        self.sweet_spot_radius = (self.sweet_spot_radius as i32).wrapping_add(step) as f32;
        LockpickSettingsDelta {
            lock_level: self.lock_level,
            concentric_min_delta: low_delta,
            concentric_max_delta: high_delta,
            ..LockpickSettingsDelta::default()
        }
    }

    fn recompute_widths(&mut self) {
        self.native_ring_widths = None;
        self.sweet_spot_width = interpolate_width(
            self.tuning.sweet_spot_min[self.lock_level],
            self.tuning.sweet_spot_max[self.lock_level],
            self.skill_share,
        );
        self.concentric_width = interpolate_width(
            self.tuning.concentric_min[self.lock_level],
            self.tuning.concentric_max[self.lock_level],
            self.skill_share,
        );
        self.sweet_spot_radius = (self.sweet_spot_width / 2)
            .wrapping_add(self.concentric_width) as f32;
        self.recompute_sweet_spot_center();
    }

    /// Attempt the native force-lock roll using the caller-computed effective
    /// chance (0..100). nv-rs calls `GET_FORCE_LOCK_CHANCE(0x00648D30)` after
    /// Entry Point 0x20, but that function body is not translated.
    pub fn force_lock(&mut self, effective_chance: u32) -> LockpickEvent {
        if self.state != LockpickState::Ready {
            return LockpickEvent::None;
        }
        let roll = self.rng.random_unsigned(100).min(99);
        if roll >= effective_chance {
            return LockpickEvent::ForceLockFailed;
        }
        let Some(limit) = self.tuning.force_lock_angle else {
            return LockpickEvent::NeedsNativeValue(LockpickNativeValue::ForceLockAngle);
        };
        self.force_lock_success = true;
        self.max_lock_angle = limit;
        self.enter_state(LockpickState::Turning);
        LockpickEvent::ForceLockStarted
    }

    /// Advance the native lockpick state machine by `dt` seconds.
    ///
    /// In Ready, `pick_angle` is clamped to `[0, LPM_SweetSpot.width]` and the
    /// native inside/outside angle limit is recalculated. Once turning starts,
    /// the pick position is held just as in the original state 3.
    pub fn update(&mut self, dt: f32, pick_angle: f32, turning: bool) -> LockpickEvent {
        if !dt.is_finite() || dt < 0.0 {
            return LockpickEvent::InvalidDeltaTime;
        }

        match self.state {
            LockpickState::Ready => {
                let Some(axis_width) = self.tuning.sweet_spot_axis_width else {
                    return LockpickEvent::NeedsNativeValue(
                        LockpickNativeValue::SweetSpotAxisWidth,
                    );
                };
                self.pick_position = Some(pick_angle.max(0.0).min(axis_width));
                match self.maximum_angle_for_position(self.pick_position.unwrap()) {
                    Ok(Some(limit)) => self.max_lock_angle = limit,
                    Ok(None) => {}
                    Err(value) => return LockpickEvent::NeedsNativeValue(value),
                }

                if turning {
                    self.enter_state(LockpickState::Turning);
                    // State 2 starts state 3 and still returns the lock cylinder
                    // toward zero in that same native tick.
                    self.lock_angle = (self.lock_angle as f64 - 90.0 * dt as f64).max(0.0) as f32;
                    LockpickEvent::TurnStarted
                } else {
                    self.lock_angle = (self.lock_angle as f64 - 90.0 * dt as f64).max(0.0) as f32;
                    LockpickEvent::None
                }
            }
            LockpickState::Turning => {
                if !turning && !self.force_lock_success {
                    self.enter_state(LockpickState::Ready);
                    return LockpickEvent::TurnStopped;
                }
                if self.max_lock_angle >= self.lock_angle {
                    self.lock_angle = (self.lock_angle as f64 + 90.0 * dt as f64).min(self.max_lock_angle as f64) as f32;
                }
                if self.max_lock_angle <= self.lock_angle {
                    if self.lock_angle as f64 >= OPEN_ANGLE {
                        self.enter_state(LockpickState::Opened);
                        self.force_lock_success = false;
                        return LockpickEvent::Unlocked;
                    }
                    self.enter_state(LockpickState::Bending);
                    return LockpickEvent::PickBending;
                }
                LockpickEvent::Turning {
                    lock_angle: self.lock_angle,
                    max_lock_angle: self.max_lock_angle,
                }
            }
            LockpickState::Bending => {
                if !turning {
                    self.enter_state(LockpickState::Ready);
                    return LockpickEvent::TurnStopped;
                }
                if self.tuning.lockpick_skill_float.is_none() {
                    return LockpickEvent::NeedsNativeValue(LockpickNativeValue::LockpickSkillFloat);
                }
                if self.tuning.skill_scale_setting.is_none() {
                    return LockpickEvent::NeedsNativeValue(LockpickNativeValue::SkillScaleSetting);
                }
                let health = self.pick_health.unwrap_or(0.0);
                let Some(health_setting) = self.tuning.health_setting else {
                    return LockpickEvent::NeedsNativeValue(LockpickNativeValue::HealthSetting);
                };
                let next_health = if health_setting != 0.0 {
                    (health as f64 - dt as f64 / health_setting as f64).max(0.0) as f32
                } else {
                    health.max(0.0)
                };
                self.pick_health = Some(next_health);
                if next_health <= 0.0 {
                    self.enter_state(LockpickState::BreakAnimation);
                    return LockpickEvent::PickBroken;
                }
                LockpickEvent::PickDamaged { health: next_health }
            }
            LockpickState::BreakAnimation => {
                let Some(duration) = self.tuning.break_animation_seconds else {
                    return LockpickEvent::NeedsNativeValue(
                        LockpickNativeValue::BreakAnimationSeconds,
                    );
                };
                let elapsed = self.advance_state_seconds(dt);
                if elapsed >= duration {
                    self.enter_state(LockpickState::Reinserting);
                    return LockpickEvent::BreakAnimationFinished;
                }
                LockpickEvent::None
            }
            LockpickState::Reinserting => {
                let elapsed = self.advance_state_seconds(dt);
                if elapsed >= REINSERT_SECONDS {
                    self.enter_state(LockpickState::Ready);
                    self.lock_angle = 0.0;
                    self.force_lock_success = false;
                    self.reset_pick_health();
                    return LockpickEvent::PickReinserted;
                }
                LockpickEvent::None
            }
            LockpickState::Opened => LockpickEvent::None,
        }
    }

    pub const fn state(&self) -> LockpickState {
        self.state
    }

    pub const fn lock_level(&self) -> usize {
        self.lock_level
    }

    pub const fn skill(&self) -> i32 {
        self.skill
    }

    pub const fn skill_share(&self) -> f32 {
        self.skill_share
    }

    pub const fn sweet_spot_width(&self) -> i32 {
        self.sweet_spot_width
    }

    pub const fn concentric_width(&self) -> i32 {
        self.concentric_width
    }

    pub const fn sweet_spot_radius(&self) -> f32 {
        self.sweet_spot_radius
    }

    pub const fn sweet_spot_center(&self) -> Option<f32> {
        self.sweet_spot_center
    }

    pub const fn pick_position(&self) -> Option<f32> {
        self.pick_position
    }

    pub const fn max_lock_angle(&self) -> f32 {
        self.max_lock_angle
    }

    pub const fn lock_angle(&self) -> f32 {
        self.lock_angle
    }

    pub const fn pick_health(&self) -> Option<f32> {
        self.pick_health
    }
}

/// Apply native `DoClick` buttons 3, 5, 6 or 8 to the retained tiles and model.
/// Returns the exact per-level INI-setting deltas for the game's GameSettings
/// adapter to persist. Other button IDs are left to the menu/world controller.
pub fn adjust_lockpick_menu_tweak<R: LockpickRng>(
    menu: &mut MenuInstance,
    game: &mut LockpickGame<R>,
    ui: &mut LockpickMenuUiBindings,
    button_id: u32,
) -> Result<Option<LockpickSettingsDelta>, String> {
    match button_id {
        3 | 5 => {
            let step = if button_id == 3 { SWEET_SPOT_STEP } else { -SWEET_SPOT_STEP };
            let settings_delta = game.apply_sweet_spot_tweak(step);
            for ring in 0..RING_COUNT {
                ui.ring_width[ring] = (ui.ring_width[ring] as f64 + step as f64) as f32;
                ui.ring_x[ring] = (ui.ring_x[ring] as f64 - (step / 2) as f64) as f32;
                set_menu_number(
                    menu,
                    ui.sweet_spot_rings[ring],
                    "width",
                    ui.ring_width[ring] as f64,
                )?;
                set_menu_number(
                    menu,
                    ui.sweet_spot_rings[ring],
                    "x",
                    ui.ring_x[ring] as f64,
                )?;
            }
            game.set_native_ring_widths(ui.ring_width);
            set_menu_text(
                menu,
                ui.tiles.sweet_spot_value,
                "string",
                &game.sweet_spot_width().to_string(),
            )?;
            Ok(Some(settings_delta))
        }
        6 | 8 => {
            let step = if button_id == 6 { SWEET_SPOT_STEP } else { -SWEET_SPOT_STEP };
            let settings_delta = game.apply_concentric_tweak(step);
            for ring in 1..RING_COUNT {
                let index = ring as f64;
                let width_delta = index * game.tuning.spot_scale * step as f64 / ui.spot_steps;
                let x_delta = index * step as f64 / ui.spot_steps;
                ui.ring_width[ring] = (ui.ring_width[ring] as f64 + width_delta) as f32;
                ui.ring_x[ring] = (ui.ring_x[ring] as f64 - x_delta) as f32;
                set_menu_number(
                    menu,
                    ui.sweet_spot_rings[ring],
                    "width",
                    ui.ring_width[ring] as f64,
                )?;
                set_menu_number(
                    menu,
                    ui.sweet_spot_rings[ring],
                    "x",
                    ui.ring_x[ring] as f64,
                )?;
            }
            game.set_native_ring_widths(ui.ring_width);
            set_menu_text(
                menu,
                ui.tiles.concentric_value,
                "string",
                &game.concentric_width().to_string(),
            )?;
            Ok(Some(settings_delta))
        }
        _ => Ok(None),
    }
}

/// Reproduce the tile-visible part of native `idle_new_pick` after the model
/// reports `LockpickEvent::PickReinserted`. The native menu deletes and
/// recreates the six template children; this retained-menu API cannot delete
/// children, so the same six child tiles are rewritten with the new random
/// centre and all the traits `CreateSweetSpot` sets. Their rendered result is
/// equivalent; their internal tile identities are intentionally retained.
pub fn reset_lockpick_menu_after_reinsert<R: LockpickRng>(
    menu: &mut MenuInstance,
    game: &mut LockpickGame<R>,
    ui: &mut LockpickMenuUiBindings,
    pick_health_prompt: &str,
) -> Result<(), String> {
    game.reroll_sweet_spot();
    let centre = game
        .sweet_spot_center()
        .ok_or_else(|| "native sweet-spot centre has not been computed".to_owned())?;
    let mut start_value = (centre as f64 - (game.sweet_spot_width() / 2) as f64) as i32;
    let mut depth = 6i32;
    let start_colour = [0.0f32, 1.0f32, 0.0f32];
    let end_colour = [1.0f32, 0.0f32, 0.0f32];

    for ring in 0..RING_COUNT {
        let offset = centre as f64 - start_value as f64;
        let width = (offset + offset) as f32;
        let colour_fraction = (ring as f64 / ui.spot_steps) as f32;
        let colour = [
            start_colour[0] + (end_colour[0] - start_colour[0]) * colour_fraction,
            start_colour[1] + (end_colour[1] - start_colour[1]) * colour_fraction,
            start_colour[2] + (end_colour[2] - start_colour[2]) * colour_fraction,
        ];
        let scaled_colour = [
            (colour[0] as f64 * ui.spot_color_scale) as f32 as f64,
            (colour[1] as f64 * ui.spot_color_scale) as f32 as f64,
            (colour[2] as f64 * ui.spot_color_scale) as f32 as f64,
        ];
        let tile = ui.sweet_spot_rings[ring];
        set_menu_number(menu, tile, "id", (ring + 0x11) as f64)?;
        set_menu_number(menu, tile, "width", width as f64)?;
        set_menu_number(menu, tile, "x", start_value as f64)?;
        set_menu_number(menu, tile, "depth", depth as f64)?;
        for (component, trait_name) in ["red", "green", "blue"].iter().enumerate() {
            set_menu_number(menu, tile, trait_name, scaled_colour[component])?;
        }
        ui.ring_x[ring] = start_value as f32;
        ui.ring_width[ring] = width;
        ui.ring_colour[ring] = scaled_colour;
        start_value = start_value.wrapping_sub(game.concentric_width() / 5);
        depth -= 1;
    }
    game.set_native_ring_widths(ui.ring_width);

    let middle = ui.axis_width as f64 / game.tuning.spot_scale;
    game.pick_position = Some(middle as f32);
    game.lock_angle = 0.0;
    set_menu_number(menu, ui.tiles.detect_arrow, "_x", middle)?;
    set_menu_number(menu, ui.tiles.status_text, "visible", 0.0)?;
    set_menu_text(menu, ui.tiles.pick_health_text, "string", pick_health_prompt)?;
    set_menu_text(
        menu,
        ui.tiles.sweet_spot_value,
        "string",
        &game.sweet_spot_width().to_string(),
    )?;
    set_menu_text(
        menu,
        ui.tiles.concentric_value,
        "string",
        &game.concentric_width().to_string(),
    )?;
    Ok(())
}

/// Apply native `RotateLockpick` tile writes and the text/value outputs from
/// the current idle tick. This does not evaluate or render the menu; it only
/// updates the concrete `_x`, RGB, `string`, `visible` and `_value` traits.
pub fn update_lockpick_menu_tiles<R: LockpickRng>(
    menu: &mut MenuInstance,
    game: &LockpickGame<R>,
    ui: &LockpickMenuUiBindings,
    frame: LockpickMenuFrame<'_>,
) -> Result<(), String> {
    if let Some(position) = game.pick_position() {
        set_menu_number(menu, ui.tiles.detect_arrow, "_x", position as f64)?;
        if let Some(centre) = game.sweet_spot_center() {
            let distance = (position - centre).abs() as f64;
            if distance < game.sweet_spot_radius() as f64 {
                // Native inside_sweet_spot starts with the meter's full width,
                // then selects the smallest ring half-width strictly above the
                // pick distance. If none matches, it leaves the arrow RGB alone.
                let mut best = ui.axis_width as f64;
                let mut best_ring = None;
                for ring in 0..RING_COUNT {
                    let half_width = ui.ring_width[ring] as f64 / game.tuning.spot_scale;
                    if best > half_width && half_width > distance {
                        best = half_width;
                        best_ring = Some(ring);
                    }
                }
                if let Some(ring) = best_ring {
                    for (component, trait_name) in ["red", "green", "blue"].iter().enumerate() {
                        set_menu_number(
                            menu,
                            ui.tiles.detect_arrow,
                            trait_name,
                            ui.ring_colour[ring][component],
                        )?;
                    }
                }
            } else {
                // Native outside_sweet_spot calls GetFloat on the parent for
                // all RGB traits and copies the resulting values to the arrow.
                for (component, trait_name) in ["red", "green", "blue"].iter().enumerate() {
                    set_menu_number(
                        menu,
                        ui.tiles.detect_arrow,
                        trait_name,
                        ui.parent_colour[component],
                    )?;
                }
            }
        }
    }

    if let Some(value) = frame.pick_health_text {
        set_menu_text(menu, ui.tiles.pick_health_text, "string", value)?;
    }
    if let Some(visible) = frame.pick_health_visible {
        set_menu_number(menu, ui.tiles.pick_health_text, "visible", if visible { 1.0 } else { 0.0 })?;
    }
    if let Some(value) = frame.status_text {
        set_menu_text(menu, ui.tiles.status_text, "string", value)?;
    }
    if let Some(visible) = frame.status_visible {
        set_menu_number(menu, ui.tiles.status_text, "visible", if visible { 1.0 } else { 0.0 })?;
    }
    if let Some(count) = frame.pick_count {
        set_menu_number(menu, ui.tiles.pick_count_value, "_value", count)?;
    }
    Ok(())
}

fn interpolate_width(low: i32, high: i32, share: f32) -> i32 {
    (low as f64 + (high.wrapping_sub(low) as f64) * share as f64) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_eval::EmptyMenuEnvironment;

    #[derive(Debug, Clone, Copy)]
    struct FixedRng {
        float: f64,
        integer: u32,
    }

    impl LockpickRng for FixedRng {
        fn random_float(&mut self) -> f64 {
            self.float
        }

        fn random_unsigned(&mut self, upper_exclusive: u32) -> u32 {
            if upper_exclusive == 0 {
                0
            } else {
                self.integer.min(upper_exclusive - 1)
            }
        }
    }

    fn configured_game(level: i32, skill: i32, rng: FixedRng) -> LockpickGame<FixedRng> {
        let mut tuning = LockpickTuning::default();
        tuning.sweet_spot_axis_width = Some(1000.0);
        tuning.outside_scale = Some(0.0);
        tuning.force_lock_angle = Some(90.0);
        tuning.lockpick_skill_float = Some(0.0);
        tuning.skill_scale_setting = Some(0.0);
        tuning.health_setting = Some(0.1);
        tuning.break_animation_seconds = Some(0.25);
        LockpickGame::with_tuning(level, skill, rng, tuning)
    }

    #[test]
    fn levels_clamp_and_native_skill_share_sets_widths() {
        let rng = FixedRng { float: 0.0, integer: 0 };
        let novice = configured_game(-1, 0, rng);
        let very_hard = configured_game(99, 125, rng);
        assert_eq!(novice.lock_level(), 0);
        assert_eq!(novice.sweet_spot_width(), 400);
        assert_eq!(novice.concentric_width(), 200);
        assert_eq!(novice.sweet_spot_radius(), 400.0);
        assert_eq!(very_hard.lock_level(), 4);
        assert_eq!(very_hard.sweet_spot_width(), 25);
        assert_eq!(very_hard.concentric_width(), 200);
    }

    #[test]
    fn random_spot_is_clamped_in_native_max_then_min_order() {
        let game = configured_game(
            0,
            0,
            FixedRng {
                float: 0.0,
                integer: 0,
            },
        );
        assert_eq!(game.sweet_spot_center(), Some(400.0));
        let game = configured_game(
            0,
            0,
            FixedRng {
                float: 1.0,
                integer: 0,
            },
        );
        assert_eq!(game.sweet_spot_center(), Some(600.0));
    }

    #[test]
    fn best_covering_ring_controls_inside_sweet_spot_limit() {
        let mut game = configured_game(
            0,
            0,
            FixedRng {
                float: 0.0,
                integer: 0,
            },
        );
        assert_eq!(game.update(0.0, 400.0, false), LockpickEvent::None);
        assert_eq!(game.max_lock_angle(), 90.0);
        assert_eq!(game.update(0.0, 799.0, false), LockpickEvent::None);
        assert_eq!(game.max_lock_angle(), 0.0);
    }

    #[test]
    fn outside_limit_reports_unresolved_native_global_instead_of_guessing() {
        let rng = FixedRng { float: 0.0, integer: 0 };
        let mut tuning = LockpickTuning::default();
        tuning.sweet_spot_axis_width = Some(1000.0);
        tuning.outside_scale = None;
        let mut game = LockpickGame::with_tuning(0, 0, rng, tuning);
        assert_eq!(
            game.update(0.0, 0.0, false),
            LockpickEvent::NeedsNativeValue(LockpickNativeValue::OutsideScale),
        );
    }

    #[test]
    fn turning_is_ninety_degrees_per_second_then_unlocks() {
        let mut game = configured_game(
            0,
            0,
            FixedRng {
                float: 0.0,
                integer: 0,
            },
        );
        assert_eq!(game.update(0.0, 400.0, true), LockpickEvent::TurnStarted);
        assert_eq!(game.update(1.0, 400.0, true), LockpickEvent::Unlocked);
        assert_eq!(game.state(), LockpickState::Opened);
        assert_eq!(game.lock_angle(), 90.0);
    }

    #[test]
    fn bending_wear_uses_frame_delta_and_reinserts_after_one_second() {
        let mut game = configured_game(
            0,
            0,
            FixedRng {
                float: 0.0,
                integer: 0,
            },
        );
        assert_eq!(game.update(0.0, 0.0, true), LockpickEvent::TurnStarted);
        assert_eq!(game.update(0.0, 0.0, true), LockpickEvent::PickBending);
        assert_eq!(game.update(0.025, 0.0, true), LockpickEvent::PickDamaged { health: 0.75 });
        assert_eq!(game.update(0.025, 0.0, true), LockpickEvent::PickDamaged { health: 0.5 });
        assert_eq!(game.update(0.025, 0.0, true), LockpickEvent::PickDamaged { health: 0.25 });
        assert_eq!(game.update(0.025, 0.0, true), LockpickEvent::PickBroken);
        assert_eq!(game.update(0.0, 0.0, true), LockpickEvent::None);
        assert_eq!(game.update(0.25, 0.0, true), LockpickEvent::BreakAnimationFinished);
        assert_eq!(game.update(0.0, 0.0, true), LockpickEvent::None);
        assert_eq!(game.update(1.0, 0.0, true), LockpickEvent::PickReinserted);
        assert_eq!(game.state(), LockpickState::Ready);
    }

    #[test]
    fn force_lock_uses_native_bounded_integer_comparison() {
        let mut game = configured_game(
            2,
            50,
            FixedRng {
                float: 0.5,
                integer: 7,
            },
        );
        assert_eq!(game.force_lock(7), LockpickEvent::ForceLockFailed);
        assert_eq!(game.force_lock(8), LockpickEvent::ForceLockStarted);
        assert_eq!(game.update(1.0, 0.0, false), LockpickEvent::Unlocked);
    }

    const FIXTURE: &str = r#"
    <menu name="LockPickMenu">
      <rect name="NOGLOW_BRANCH">
        <rect name="LPM_MainRect">
          <rect name="LPM_InfoRect">
            <rect name="LPM_SkillDisplay"><id>0</id><_value>0</_value><text name="LPM_SkillTitle"><font>1</font><string></string></text><text name="LPM_SkillValue"><font>1</font><string></string><justify>2</justify><x>0</x></text></rect>
            <rect name="LPM_PickCountDisplay"><id>0</id><_value>0</_value><text name="LPM_PickCountTitle"><font>1</font><string></string></text><text name="LPM_PickCountValue"><font>1</font><string></string><justify>2</justify><x>0</x></text></rect>
            <rect name="LPM_LevelDisplay"><id>0</id><_value>0</_value><text name="LPM_LevelTitle"><font>1</font><string></string></text><text name="LPM_LevelValue"><font>1</font><string></string><justify>2</justify><x>0</x></text></rect>
          </rect>
          <rect name="LPM_ButtonRect">
            <hotrect name="LPM_ForceLockButton"><id>0</id><_xbox_button>0</_xbox_button><string></string><justify>2</justify><_glow>0</_glow><_verbuf>0</_verbuf><_pcbuttontext></_pcbuttontext></hotrect>
            <hotrect name="LPM_ExitButton"><id>0</id><_y>0</_y><_xbox_button>0</_xbox_button><string></string><justify>2</justify><_glow>0</_glow><_verbuf>0</_verbuf><_pcbuttontext></_pcbuttontext></hotrect>
          </rect>
          <text name="LPM_StatusText"><id>0</id><font>1</font><justify>2</justify><x>0</x><y>0</y><visible>1</visible></text>
          <text name="LPM_PickHealthText"><id>0</id><font>1</font><justify>2</justify><x>0</x><y>0</y><visible>1</visible></text>
          <hotrect name="LPM_DetectArea"><id>0</id><_selected>0</_selected><x>0</x><y>0</y><width>10</width><height>10</height><alpha>255</alpha><depth>0</depth></hotrect>
          <hotrect name="LPM_DetectMeter"><id>0</id><y>0</y><width>1000</width><height>10</height><depth>0</depth><alpha>255</alpha><locus>0</locus><clipwindow>0</clipwindow><visible>1</visible></hotrect>
          <rect name="LPM_TweakRect">
            <text name="LPM_Tweak_SweetSpotValue"><id>0</id><font>1</font><justify>2</justify><x>0</x></text>
            <text name="LPM_Tweak_ConcentricValue"><id>0</id><font>1</font><justify>2</justify><x>0</x><y>0</y></text>
          </rect>
          <image name="LPM_DetectArrow"><id>0</id><filename></filename><texatlas></texatlas><width>10</width><height>10</height><_x>0</_x><x>0</x><y>0</y><visible>1</visible></image>
        </rect>
      </rect>
      <template name="LPM_SweetSpotTemplate">
        <image name="LPM_SweetSpot"><filename></filename><texatlas></texatlas><height>10</height><clips>0</clips></image>
      </template>
    </menu>
    "#;

    fn fixture() -> MenuInstance {
        MenuInstance::load(
            LOCKPICK_MENU_FILE,
            960.0,
            544.0,
            |path| {
                if path.ends_with("lockpickmenu.xml") {
                    Some((FIXTURE.as_bytes().to_vec(), "hand-built LockPickMenu fixture".to_owned()))
                } else {
                    None
                }
            },
            &EmptyMenuEnvironment,
        )
        .unwrap()
    }

    #[test]
    fn binds_native_lockpick_tiles_from_hand_built_xml() {
        let menu = fixture();
        let bindings = bind_lockpick_menu(&menu).unwrap();
        assert_eq!(menu.tile_path(bindings.root), Some("LockPickMenu"));
        assert_eq!(
            menu.tile_path(bindings.skill_value),
            Some("LockPickMenu/NOGLOW_BRANCH/LPM_MainRect/LPM_InfoRect/LPM_SkillDisplay"),
        );
        assert_eq!(
            menu.tile_path(bindings.status_text),
            Some("LockPickMenu/NOGLOW_BRANCH/LPM_MainRect/LPM_StatusText"),
        );
        assert_ne!(bindings.force_lock_button, bindings.exit_button);
        assert_ne!(bindings.detect_area, bindings.detect_meter);
    }

    fn create_ui_fixture(
        menu: &mut MenuInstance,
        game: &mut LockpickGame<FixedRng>,
    ) -> LockpickMenuUiBindings {
        create_lockpick_menu_tiles(
            menu,
            &EmptyMenuEnvironment,
            game,
            LockpickMenuInitialValues {
                skill_value: "25",
                pick_count: 3.0,
                level_value: "Average",
                force_lock_label: "Force lock 5%",
                pick_health_text: "Pick health",
                captions: Some(LockpickMenuCaptions {
                    skill: "Lockpick",
                    pick_count: "Bobby pins",
                    lock_level: "Lock level",
                    exit: "Exit",
                }),
                spot_color_scale: 255.0,
                spot_steps: 6.0,
            },
        )
        .unwrap()
    }

    #[test]
    fn create_rejects_repeated_ring_builds_to_prevent_duplicate_template_children() {
        let mut menu = fixture();
        let mut game = configured_game(
            0,
            0,
            FixedRng {
                float: 0.25,
                integer: 0,
            },
        );
        let _ui = create_ui_fixture(&mut menu, &mut game);
        let error = create_lockpick_menu_tiles(
            &mut menu,
            &EmptyMenuEnvironment,
            &mut game,
            LockpickMenuInitialValues {
                skill_value: "25",
                pick_count: 3.0,
                level_value: "Average",
                force_lock_label: "Force lock 5%",
                pick_health_text: "Pick health",
                captions: None,
                spot_color_scale: 255.0,
                spot_steps: 6.0,
            },
        )
        .unwrap_err();
        assert!(error.contains("TileDeleteChildren"));
    }

    #[test]
    fn create_writes_native_values_and_six_sweet_spot_template_rings() {
        let mut menu = fixture();
        let mut game = configured_game(
            0,
            0,
            FixedRng {
                float: 0.25,
                integer: 0,
            },
        );
        let ui = create_ui_fixture(&mut menu, &mut game);
        assert_eq!(ui.sweet_spot_rings.len(), 6);
        assert_eq!(ui.axis_width, 1000.0);

        let evaluated = menu.evaluate(&EmptyMenuEnvironment);
        let skill = &evaluated[ui.tiles.skill_value];
        assert_eq!(
            skill.traits.get("_value").map(MenuValue::as_text).as_deref(),
            Some("25"),
        );
        let count = &evaluated[ui.tiles.pick_count_value];
        assert_eq!(
            count.traits.get("_value").and_then(MenuValue::as_number),
            Some(3.0),
        );
        let first = &evaluated[ui.sweet_spot_rings[0]];
        assert_eq!(first.traits.get("id").and_then(MenuValue::as_number), Some(17.0));
        assert_eq!(first.traits.get("x").and_then(MenuValue::as_number), Some(200.0));
        assert_eq!(first.traits.get("width").and_then(MenuValue::as_number), Some(400.0));
        assert_eq!(first.traits.get("depth").and_then(MenuValue::as_number), Some(6.0));
        assert_eq!(first.traits.get("red").and_then(MenuValue::as_number), Some(0.0));
        assert_eq!(first.traits.get("green").and_then(MenuValue::as_number), Some(255.0));
        let second = &evaluated[ui.sweet_spot_rings[1]];
        assert_eq!(second.traits.get("id").and_then(MenuValue::as_number), Some(18.0));
        assert_eq!(second.traits.get("red").and_then(MenuValue::as_number), Some(42.5));
        assert_eq!(second.traits.get("green").and_then(MenuValue::as_number), Some(212.5));
    }

    #[test]
    fn rotate_writes_custom_pick_x_and_native_ring_or_parent_colour() {
        let mut menu = fixture();
        let mut game = configured_game(
            0,
            0,
            FixedRng {
                float: 0.25,
                integer: 0,
            },
        );
        let ui = create_ui_fixture(&mut menu, &mut game);
        assert_eq!(game.update(0.0, 400.0, false), LockpickEvent::None);
        update_lockpick_menu_tiles(&mut menu, &game, &ui, LockpickMenuFrame::default()).unwrap();
        let evaluated = menu.evaluate(&EmptyMenuEnvironment);
        let arrow = &evaluated[ui.tiles.detect_arrow];
        assert_eq!(arrow.traits.get("_x").and_then(MenuValue::as_number), Some(400.0));
        assert_eq!(arrow.traits.get("red").and_then(MenuValue::as_number), Some(0.0));
        assert_eq!(arrow.traits.get("green").and_then(MenuValue::as_number), Some(255.0));

        assert_eq!(game.update(0.0, 0.0, false), LockpickEvent::None);
        update_lockpick_menu_tiles(&mut menu, &game, &ui, LockpickMenuFrame::default()).unwrap();
        let evaluated = menu.evaluate(&EmptyMenuEnvironment);
        let arrow = &evaluated[ui.tiles.detect_arrow];
        assert_eq!(arrow.traits.get("red").and_then(MenuValue::as_number), Some(0.0));
        assert_eq!(arrow.traits.get("green").and_then(MenuValue::as_number), Some(0.0));
        assert_eq!(arrow.traits.get("blue").and_then(MenuValue::as_number), Some(0.0));
    }

    #[test]
    fn reinsert_refreshes_six_existing_rings_and_resets_pick_ui() {
        let mut menu = fixture();
        let mut game = configured_game(
            0,
            0,
            FixedRng {
                float: 0.25,
                integer: 0,
            },
        );
        let mut ui = create_ui_fixture(&mut menu, &mut game);
        let original_rings = ui.sweet_spot_rings;
        game.rng.float = 0.75;
        game.pick_position = Some(123.0);
        update_lockpick_menu_tiles(
            &mut menu,
            &game,
            &ui,
            LockpickMenuFrame {
                status_text: Some("LOCK BROKEN!  :("),
                status_visible: Some(true),
                ..LockpickMenuFrame::default()
            },
        )
        .unwrap();

        reset_lockpick_menu_after_reinsert(&mut menu, &mut game, &mut ui, "Pick health").unwrap();
        assert_eq!(game.sweet_spot_center(), Some(600.0));
        assert_eq!(game.pick_position(), Some(500.0));
        assert_eq!(ui.sweet_spot_rings, original_rings);
        let evaluated = menu.evaluate(&EmptyMenuEnvironment);
        assert_eq!(evaluated.iter().filter(|tile| tile.parent_index == Some(ui.tiles.detect_meter)).count(), 6);
        assert_eq!(menu.trait_value(
            "LockPickMenu/NOGLOW_BRANCH/LPM_MainRect/LPM_DetectArrow",
            "_x",
        ).and_then(|value| value.as_number()), Some(500.0));
        assert_eq!(menu.trait_value(
            "LockPickMenu/NOGLOW_BRANCH/LPM_MainRect/LPM_StatusText",
            "visible",
        ).and_then(|value| value.as_number()), Some(0.0));
        assert_eq!(menu.trait_value(
            "LockPickMenu/NOGLOW_BRANCH/LPM_MainRect/LPM_PickHealthText",
            "string",
        ).map(|value| value.as_text()), Some("Pick health".to_owned()));
        assert_eq!(menu.trait_value(
            "LockPickMenu/NOGLOW_BRANCH/LPM_MainRect/LPM_DetectMeter/LPM_SweetSpot",
            "x",
        ).and_then(|value| value.as_number()), Some(400.0));
    }

    #[test]
    fn native_tweak_buttons_update_widths_rings_and_return_ini_deltas() {
        let mut menu = fixture();
        let mut game = configured_game(
            0,
            0,
            FixedRng {
                float: 0.25,
                integer: 0,
            },
        );
        let mut ui = create_ui_fixture(&mut menu, &mut game);
        let sweet_delta = adjust_lockpick_menu_tweak(&mut menu, &mut game, &mut ui, 3)
            .unwrap()
            .unwrap();
        assert_eq!(game.sweet_spot_width(), 405);
        assert_eq!(game.sweet_spot_radius(), 402.0);
        assert_eq!(sweet_delta.sweet_spot_min_delta, 5);
        assert_eq!(sweet_delta.sweet_spot_max_delta, 0);
        assert_eq!(ui.ring_x[0], 198.0);
        assert_eq!(ui.ring_width[0], 405.0);

        let concentric_delta = adjust_lockpick_menu_tweak(&mut menu, &mut game, &mut ui, 6)
            .unwrap()
            .unwrap();
        assert_eq!(game.concentric_width(), 205);
        assert_eq!(game.sweet_spot_radius(), 407.0);
        assert_eq!(concentric_delta.concentric_min_delta, 5);
        assert_eq!(concentric_delta.concentric_max_delta, 0);
        assert_eq!(ui.ring_width[0], 405.0);
        assert!((ui.ring_width[1] - 486.66666).abs() < 0.001);
        assert!((ui.ring_x[1] - 157.16666).abs() < 0.001);
        // The native button applies fractional per-ring changes; use the live
        // tile widths rather than re-dividing the new B width by five.
        assert_eq!(game.maximum_angle_for_position(643.1).unwrap(), Some(72.0));
    }

    #[test]
    fn frame_writes_are_targeted_and_localized_strings_are_not_fabricated() {
        let mut menu = fixture();
        let mut game = configured_game(
            0,
            0,
            FixedRng {
                float: 0.25,
                integer: 0,
            },
        );
        let ui = create_ui_fixture(&mut menu, &mut game);
        update_lockpick_menu_tiles(
            &mut menu,
            &game,
            &ui,
            LockpickMenuFrame {
                pick_health_text: Some("Pick health 75%"),
                pick_health_visible: Some(true),
                status_text: Some("LOCK BROKEN!  :("),
                status_visible: None,
                pick_count: Some(2.0),
            },
        )
        .unwrap();
        assert_eq!(
            menu.trait_value(
                "LockPickMenu/NOGLOW_BRANCH/LPM_MainRect/LPM_StatusText",
                "string",
            )
            .map(|value| value.as_text()),
            Some("LOCK BROKEN!  :(".to_owned()),
        );
        assert_eq!(
            menu.trait_value(
                "LockPickMenu/NOGLOW_BRANCH/LPM_MainRect/LPM_PickHealthText",
                "string",
            )
            .map(|value| value.as_text()),
            Some("Pick health 75%".to_owned()),
        );
    }
}
