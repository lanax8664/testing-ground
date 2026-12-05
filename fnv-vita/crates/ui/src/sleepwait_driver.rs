//! Renderer-free SleepWaitMenu bindings and wait/sleep pacing.
//!
//! The native menu assigns tile IDs 0..5 to the question, scrollbar,
//! hours-chosen text, current-time text, wait/sleep button, and cancel button.
//! This driver writes only the string/current-value traits written by those
//! native paths. The current-time string is deliberately left calendar-owned:
//! the native formatter includes weekday/date text which `game_hour` alone
//! cannot reproduce.
//!
//! Native reference: nv-rs
//! `crates/engine-fallout-interface/src/units/fallout_interface/sleepwaitmenu.rs`
//! (FalloutNV.exe 1.4.0.525; addresses are recorded next to each function).
//!
//! The `SETTING_*` values in nv-rs are executable addresses, not EDIDs. The
//! `s*` names used below are semantic matches against GECK's published
//! GameSettings list; their address-to-EDID correspondence is not verified.

use crate::menu_eval::{EvaluatedTile, MenuEnvironment, MenuInstance, MenuValue};

const TILE_QUESTION: &str = "SleepWaitMenu/NOGLOW_BRANCH/SWM_MainRect/SWM_HowManyText";
const TILE_SCROLLBAR: &str = "SleepWaitMenu/NOGLOW_BRANCH/SWM_MainRect/SWM_Scrollbar";
const TILE_HOURS_CHOSEN: &str = "SleepWaitMenu/NOGLOW_BRANCH/SWM_MainRect/SWM_HoursChosen";
const TILE_CURRENT_TIME: &str = "SleepWaitMenu/NOGLOW_BRANCH/SWM_MainRect/SWM_CurrentTime";
const TILE_WAIT_BUTTON: &str = "SleepWaitMenu/NOGLOW_BRANCH/SWM_MainRect/SWM_WaitButton";
const TILE_CANCEL_BUTTON: &str = "SleepWaitMenu/NOGLOW_BRANCH/SWM_MainRect/SWM_CancelButton";

const TRAIT_CURRENT_VALUE: &str = "_current_value";
const TRAIT_SET_IN_CODE: &str = "_SetInCode";

/// The renderer-free state corresponding to native SleepWaitMenu state.
///
/// `selected_index` is the scrollbar's zero-based `_current_value`; the
/// requested duration is `FTOL2(selected_index) + 1` hours. The `sleeping`
/// flag is the native `sleeping in a bed` flag passed to `PlayerCharacter::Wait`.
#[derive(Debug, Clone)]
pub struct SleepWaitBindings {
    question_tile: usize,
    scrollbar_tile: usize,
    hours_chosen_tile: usize,
    current_time_tile: usize,
    wait_button_tile: usize,
    cancel_button_tile: usize,
    number_of_items: f32,
    number_of_visible_items: f32,
    singular_hour: String,
    plural_hours: String,
    selected_index: f32,
    sleeping: bool,
    current_hour: f32,
    requested_hours: u32,
    remaining_hours: u32,
    elapsed_seconds: f32,
    running: bool,
}

fn gmst(environment: &dyn MenuEnvironment, name: &str) -> String {
    environment
        .resolve_game_string(&format!("-{name}"))
        .unwrap_or_default()
}

fn require_tile(menu: &MenuInstance, path: &str) -> Result<usize, String> {
    menu.tile_index(path)
        .ok_or_else(|| format!("SleepWaitMenu tile not found: {path}"))
}

fn number_trait(tile: &EvaluatedTile, name: &str) -> Option<f32> {
    tile.traits
        .get(name)
        .and_then(MenuValue::as_number)
        .filter(|value| value.is_finite())
        .map(|value| value as f32)
}

fn write_number(menu: &mut MenuInstance, tile: usize, name: &str, value: f32) {
    let _ = menu.set_trait_index(tile, name, MenuValue::Number(f64::from(value)));
}

fn write_text(menu: &mut MenuInstance, tile: usize, name: &str, value: &str) {
    let _ = menu.set_trait_text_index(tile, name, value);
}

/// Native `DoIdle` chooses the plural setting from `_current_value > 0.0`,
/// then formats `FTOL2(_current_value + 1.0)`. Keep that test separate from the
/// integer conversion; fractional values therefore retain the native quirk.
fn hours_label(value: f32, singular: &str, plural: &str) -> String {
    let count = (value + 1.0).trunc() as i32;
    let unit = if value > 0.0 { plural } else { singular };
    format!("{count} {unit}")
}

fn uppercase_first(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn evaluated_tile<'a>(tiles: &'a [EvaluatedTile], index: usize, path: &str) -> Result<&'a EvaluatedTile, String> {
    tiles
        .get(index)
        .ok_or_else(|| format!("SleepWaitMenu evaluated tile missing for {path}"))
}

/// Resolve the six native tile slots, bind their native labels, and capture
/// the XML-driven scrollbar limits. No renderer or game data is loaded here.
pub fn create_sleep_wait_menu(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    sleeping: bool,
    game_hour: f32,
) -> Result<SleepWaitBindings, String> {
    if !game_hour.is_finite() || !(0.0..24.0).contains(&game_hour) {
        return Err("SleepWaitMenu game hour must be finite and in [0, 24)".to_owned());
    }

    let question_tile = require_tile(menu, TILE_QUESTION)?;
    let scrollbar_tile = require_tile(menu, TILE_SCROLLBAR)?;
    let hours_chosen_tile = require_tile(menu, TILE_HOURS_CHOSEN)?;
    let current_time_tile = require_tile(menu, TILE_CURRENT_TIME)?;
    let wait_button_tile = require_tile(menu, TILE_WAIT_BUTTON)?;
    let cancel_button_tile = require_tile(menu, TILE_CANCEL_BUTTON)?;

    let evaluated = menu.evaluate(environment).to_vec();
    let scrollbar = evaluated_tile(&evaluated, scrollbar_tile, TILE_SCROLLBAR)?;
    let number_of_items = number_trait(scrollbar, "_number_of_items")
        .ok_or_else(|| format!("{TILE_SCROLLBAR} is missing a finite _number_of_items"))?;
    let number_of_visible_items = number_trait(scrollbar, "_number_of_visible_items")
        .ok_or_else(|| format!("{TILE_SCROLLBAR} is missing a finite _number_of_visible_items"))?;
    if number_of_items < 0.0 || number_of_visible_items <= 0.0 {
        return Err("SleepWaitMenu scrollbar item counts are outside their native range".to_owned());
    }
    let selected_index = number_trait(scrollbar, TRAIT_CURRENT_VALUE).unwrap_or(0.0);
    let selected_index = crate::list_box::clamp_value(
        selected_index,
        number_of_items,
        number_of_visible_items,
    );

    let verb = if sleeping {
        gmst(environment, "sSleep")
    } else {
        gmst(environment, "sWait")
    };
    let question = format!("{} {}?", gmst(environment, "sHowManyWait"), verb);
    let button = uppercase_first(&verb);
    let singular_hour = gmst(environment, "sHour");
    let plural_hours = gmst(environment, "sHours");
    let cancel = gmst(environment, "sCancel");

    // sleep_wait_menu_create (007bfc30): pTiles[0], [4], [2], then the
    // calendar-owned pTiles[3], followed by pTiles[5]. The time text is not
    // written here because the supplied hour lacks the native date/calendar
    // strings; preserving the tile's existing string avoids fabricating them.
    write_text(menu, question_tile, "string", &question);
    write_text(menu, wait_button_tile, "string", &button);
    write_text(
        menu,
        hours_chosen_tile,
        "string",
        &hours_label(selected_index, &singular_hour, &plural_hours),
    );
    write_text(menu, cancel_button_tile, "string", &cancel);

    Ok(SleepWaitBindings {
        question_tile,
        scrollbar_tile,
        hours_chosen_tile,
        current_time_tile,
        wait_button_tile,
        cancel_button_tile,
        number_of_items,
        number_of_visible_items,
        singular_hour,
        plural_hours,
        selected_index,
        sleeping,
        current_hour: game_hour,
        requested_hours: 0,
        remaining_hours: 0,
        elapsed_seconds: 0.0,
        running: false,
    })
}

/// Apply the native gamepad's ±2 scrollbar movement, bounded by the values
/// consumed by `scrollbar_vert.xml`: `[0, _number_of_items - _number_of_visible_items]`.
/// The caller passes the native step (`-2.0` or `2.0`); other finite deltas are
/// accepted for keyboard/accessibility input but are clamped identically.
pub fn change_hours(
    menu: &mut MenuInstance,
    bindings: &mut SleepWaitBindings,
    delta: f32,
) -> bool {
    if bindings.running || !delta.is_finite() {
        return false;
    }
    let next = crate::list_box::clamp_value(
        bindings.selected_index + delta,
        bindings.number_of_items,
        bindings.number_of_visible_items,
    );
    if next == bindings.selected_index {
        return false;
    }

    bindings.selected_index = next;
    write_number(menu, bindings.scrollbar_tile, TRAIT_CURRENT_VALUE, next);
    write_number(menu, bindings.scrollbar_tile, TRAIT_SET_IN_CODE, 1.0);
    write_text(
        menu,
        bindings.hours_chosen_tile,
        "string",
        &hours_label(next, &bindings.singular_hour, &bindings.plural_hours),
    );
    true
}

/// Begin the renderer-free wait state. The game layer must pair this with the
/// native `PlayerCharacter::Wait(requested_hours, sleeping_in_bed)` operation;
/// the UI crate intentionally does not own player/game simulation state.
pub fn start(bindings: &mut SleepWaitBindings) {
    let selected_hours = bindings.selected_index.trunc().max(0.0) as u32;
    bindings.requested_hours = selected_hours.saturating_add(1);
    bindings.remaining_hours = bindings.requested_hours;
    bindings.elapsed_seconds = 0.0;
    bindings.running = bindings.remaining_hours != 0;
}

/// Advance native rest pacing. One game hour passes when accumulated real
/// seconds reach 1.0; the native code resets the accumulator to zero instead
/// of carrying excess time, so at most one hour is returned per call.
pub fn advance(
    menu: &mut MenuInstance,
    bindings: &mut SleepWaitBindings,
    dt: f32,
) -> Option<f32> {
    if !bindings.running || !dt.is_finite() || dt <= 0.0 {
        return None;
    }

    bindings.elapsed_seconds += dt;
    if bindings.elapsed_seconds < 1.0 {
        return None;
    }

    // 007c0580 writes zero after a threshold crossing; excess frame time is lost.
    bindings.elapsed_seconds = 0.0;
    bindings.current_hour += 1.0;
    if bindings.current_hour >= 24.0 {
        bindings.current_hour -= 24.0;
    }
    bindings.remaining_hours = bindings.remaining_hours.saturating_sub(1);

    if bindings.remaining_hours == 0 {
        bindings.running = false;
    } else {
        // UpdateSleeping writes Player::GetWaitHours() - 1 to pTiles[1].
        // Here the remaining duration is the game-layer state supplied by start.
        bindings.selected_index = (bindings.remaining_hours - 1) as f32;
        write_number(
            menu,
            bindings.scrollbar_tile,
            TRAIT_CURRENT_VALUE,
            bindings.selected_index,
        );
        write_number(menu, bindings.scrollbar_tile, TRAIT_SET_IN_CODE, 1.0);
        write_text(
            menu,
            bindings.hours_chosen_tile,
            "string",
            &hours_label(
                bindings.selected_index,
                &bindings.singular_hour,
                &bindings.plural_hours,
            ),
        );
    }

    // The full native current-time string also needs Calendar's weekday/date
    // strings. `current_hour` is exposed so the game/calendar layer can format it.
    Some(1.0)
}

/// Stop the local wait clock. The game layer remains responsible for stopping
/// the corresponding player wait/rest operation and closing/fading the menu.
pub fn interrupt(bindings: &mut SleepWaitBindings) {
    bindings.running = false;
    bindings.elapsed_seconds = 0.0;
}

impl SleepWaitBindings {
    /// Number of hours to pass to native `PlayerCharacter::Wait` after `start`.
    pub fn requested_hours(&self) -> u32 {
        self.requested_hours
    }

    /// Hours still scheduled by this renderer-free clock.
    pub fn remaining_hours(&self) -> u32 {
        self.remaining_hours
    }

    /// Native `bSleepingInBed` argument for `PlayerCharacter::Wait`.
    pub fn sleeping_in_bed(&self) -> bool {
        self.sleeping
    }

    /// Current fractional game hour, advanced once per returned `Some(1.0)`.
    pub fn game_hour(&self) -> f32 {
        self.current_hour
    }

    /// Whether this driver is currently advancing the wait clock.
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Expose the calendar-owned tile index to the caller without writing a
    /// partial date/time string from insufficient inputs.
    pub fn current_time_tile(&self) -> usize {
        self.current_time_tile
    }

    /// These two indices are retained because native click handling disables
    /// their `0xFAF` tile trait while resting; that trait has no verified name
    /// in the menu model, so this driver deliberately does not write it.
    pub fn action_tile_indices(&self) -> (usize, usize) {
        (self.wait_button_tile, self.cancel_button_tile)
    }

    /// The question tile is retained for inspection/binding tests.
    pub fn question_tile(&self) -> usize {
        self.question_tile
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r#"
    <menu name="SleepWaitMenu">
      <rect name="NOGLOW_BRANCH">
        <image name="SWM_Background"><id>0</id><alpha>255</alpha></image>
        <hotrect name="SWM_MainRect">
          <rect name="SWM_TopBracket"><width>500</width></rect>
          <rect name="SWM_BottomBracket"><y>400</y><width>500</width></rect>
          <text name="SWM_HowManyText"><id>0</id><string>old question</string></text>
          <image name="SWM_MeterImage"><filename>meter.dds</filename></image>
          <hotrect name="SWM_Scrollbar">
            <id>1</id>
            <_number_of_items>24</_number_of_items>
            <_number_of_visible_items>1</_number_of_visible_items>
            <_current_value>0</_current_value>
            <_SetInCode>0</_SetInCode>
          </hotrect>
          <text name="SWM_HoursChosen"><id>2</id><string>old hours</string></text>
          <text name="SWM_CurrentTime"><id>3</id><string>calendar-owned text</string></text>
          <hotrect name="SWM_WaitButton"><id>4</id><string>old action</string></hotrect>
          <hotrect name="SWM_CancelButton"><id>5</id><string>old cancel</string></hotrect>
        </hotrect>
      </rect>
    </menu>
    "#;

    #[derive(Debug, Default)]
    struct FixtureEnvironment;

    impl MenuEnvironment for FixtureEnvironment {
        fn resolve_game_string(&self, entity: &str) -> Option<String> {
            let value = match entity {
                "-sHowManyWait" => "How long would you like to",
                "-sSleep" => "sleep",
                "-sWait" => "wait",
                "-sHour" => "hour",
                "-sHours" => "hours",
                "-sCancel" => "Cancel",
                "-sAMTime" => "AM",
                "-sPMTime" => "PM",
                _ => return None,
            };
            Some(value.to_owned())
        }
    }

    fn fixture_menu(environment: &dyn MenuEnvironment) -> MenuInstance {
        MenuInstance::load(
            "menus\\sleepwaitmenu.xml",
            960.0,
            544.0,
            |path| {
                if path.ends_with("sleepwaitmenu.xml") {
                    Some((FIXTURE.as_bytes().to_vec(), "hand-built SleepWaitMenu fixture".to_owned()))
                } else {
                    None
                }
            },
            environment,
        )
        .unwrap()
    }

    fn text_trait(menu: &mut MenuInstance, environment: &dyn MenuEnvironment, path: &str) -> String {
        let index = menu.tile_index(path).unwrap();
        menu.evaluate(environment)[index]
            .traits
            .get("string")
            .map(MenuValue::as_text)
            .unwrap()
    }

    #[test]
    fn creates_native_prompt_labels_and_preserves_calendar_owned_time() {
        let environment = FixtureEnvironment;
        let mut menu = fixture_menu(&environment);
        let bindings = create_sleep_wait_menu(&mut menu, &environment, true, 13.5).unwrap();

        assert_eq!(text_trait(&mut menu, &environment, TILE_QUESTION), "How long would you like to sleep?");
        assert_eq!(text_trait(&mut menu, &environment, TILE_WAIT_BUTTON), "Sleep");
        assert_eq!(text_trait(&mut menu, &environment, TILE_HOURS_CHOSEN), "1 hour");
        assert_eq!(text_trait(&mut menu, &environment, TILE_CANCEL_BUTTON), "Cancel");
        assert_eq!(text_trait(&mut menu, &environment, TILE_CURRENT_TIME), "calendar-owned text");
        assert_eq!(bindings.game_hour(), 13.5);
        assert_eq!(bindings.remaining_hours(), 0);
        assert_eq!(bindings.action_tile_indices(), (
            menu.tile_index(TILE_WAIT_BUTTON).unwrap(),
            menu.tile_index(TILE_CANCEL_BUTTON).unwrap(),
        ));
    }

    #[test]
    fn selection_uses_native_two_step_and_scrollbar_bounds_then_ticks_hourly() {
        let environment = FixtureEnvironment;
        let mut menu = fixture_menu(&environment);
        let mut bindings = create_sleep_wait_menu(&mut menu, &environment, false, 23.5).unwrap();

        assert_eq!(text_trait(&mut menu, &environment, TILE_QUESTION), "How long would you like to wait?");
        assert_eq!(text_trait(&mut menu, &environment, TILE_WAIT_BUTTON), "Wait");
        assert!(change_hours(&mut menu, &mut bindings, 2.0));
        assert_eq!(text_trait(&mut menu, &environment, TILE_HOURS_CHOSEN), "3 hours");
        assert_eq!(menu.trait_value(TILE_SCROLLBAR, TRAIT_CURRENT_VALUE).unwrap().as_number(), Some(2.0));

        // The slider is clamped by the same XML scrollbar bounds used by the UI.
        assert!(change_hours(&mut menu, &mut bindings, 200.0));
        assert_eq!(bindings.selected_index, 23.0);
        assert_eq!(text_trait(&mut menu, &environment, TILE_HOURS_CHOSEN), "24 hours");
        assert!(change_hours(&mut menu, &mut bindings, -200.0));
        assert_eq!(bindings.selected_index, 0.0);

        assert!(change_hours(&mut menu, &mut bindings, 2.0));
        start(&mut bindings);
        assert_eq!(bindings.requested_hours(), 3);
        assert_eq!(bindings.remaining_hours(), 3);
        assert!(bindings.is_running());
        assert_eq!(advance(&mut menu, &mut bindings, 0.5), None);
        assert_eq!(advance(&mut menu, &mut bindings, 0.5), Some(1.0));
        assert_eq!(bindings.remaining_hours(), 2);
        assert_eq!(bindings.game_hour(), 0.5);
        assert_eq!(text_trait(&mut menu, &environment, TILE_HOURS_CHOSEN), "2 hours");
        assert_eq!(menu.trait_value(TILE_SCROLLBAR, TRAIT_CURRENT_VALUE).unwrap().as_number(), Some(1.0));
    }

    #[test]
    fn threshold_discards_excess_seconds_and_completion_stops_the_clock() {
        let environment = FixtureEnvironment;
        let mut menu = fixture_menu(&environment);
        let mut bindings = create_sleep_wait_menu(&mut menu, &environment, true, 8.0).unwrap();
        start(&mut bindings); // default scrollbar index 0 => one hour

        assert_eq!(advance(&mut menu, &mut bindings, 2.5), Some(1.0));
        assert_eq!(bindings.remaining_hours(), 0);
        assert!(!bindings.is_running());
        assert_eq!(bindings.game_hour(), 9.0);
        assert_eq!(advance(&mut menu, &mut bindings, 1.0), None);
    }

    #[test]
    fn interrupt_stops_without_an_additional_game_hour() {
        let environment = FixtureEnvironment;
        let mut menu = fixture_menu(&environment);
        let mut bindings = create_sleep_wait_menu(&mut menu, &environment, true, 6.0).unwrap();
        start(&mut bindings);
        assert_eq!(advance(&mut menu, &mut bindings, 0.75), None);
        interrupt(&mut bindings);
        assert_eq!(advance(&mut menu, &mut bindings, 0.5), None);
        assert_eq!(bindings.game_hour(), 6.0);
        assert!(!bindings.is_running());
    }
}
