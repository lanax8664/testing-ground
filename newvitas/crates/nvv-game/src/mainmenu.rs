//! The main menu, as the original's start menu (`menus\options\start_menu.xml`, class
//! StartMenu, menu 1013) lays it out, read from the player's install:
//!
//! - **The column of entries** at the right, right-justified: CONTINUE, NEW, LOAD, SETTINGS,
//!   CREDITS, QUIT (`main_container`: 375 wide, its right edge [`RIGHT`] from the screen's,
//!   centred top to bottom; `_item_height` 48; the text font 7, 20 in from the right, 10
//!   down). An entry that cannot be taken is at half (`ListItemText` alpha 255 - 128,
//!   brightness = alpha); a list that lost the keys is at half but for its chosen entry. The
//!   chosen entry has the highlight box: lines at brightness 200, inside at alpha 40
//!   (list_box.xml `lb_highlight_box`, NVForever start_menu.rs). The caller runs Settings.
//! - **The title** (`main_title`: `textures\interface\main\main_title.dds` at its file's
//!   size, zoom 133.33 on a 16:9 screen) at the left, centred top to bottom; it and the
//!   column fade in as the menu opens ("fade value set in code").
//! - **The save list** (LOAD; `saveload_container`: 650 wide, its right edge at the column's
//!   left, at 521) with the save's details above it (`saveload_playername` 347,
//!   `saveload_playerlevel` 388, `saveload_playtime` 429) over a dark panel
//!   (`container_background`, alpha 160); the title is hidden meanwhile [design, as
//!   NVForever].
//! - **The confirm box** (`confirm_container`, three items, its question right-justified
//!   with the warning above): here asked before a new game replaces the one save slot
//!   [design: the original keeps every save], and before a save is deleted from the load
//!   list (SQUARE, as the pause menu's; NO first) [design].
//! - **Keys held** repeat (UP/DOWN after [`REPEAT_AFTER`], every [`REPEAT_EVERY`]); L/R turn
//!   the load list a page; the key hints at the bottom right can be tapped [design].
//! - **Behind it**, the pictures of the loading screens flagged Displays In Main Menu
//!   (`nvv-loading --menu` -> `ui/menu/slideNN.dds`; NVForever loading-screens.md §5), in a
//!   shuffled order, each held [`HOLD`] seconds and faded through black over [`FADE`],
//!   slowly drawn in and drifting, dimmed so the amber reads, the edges darkened [design:
//!   NVForever main_menu.rs; the original's own scene behind its menu is not known].
//! - **Sounds**: `UIMenuFocus` as the choice moves, `UIMenuOK` taking one, `UIMenuCancel`
//!   going back (list_box_template.xml; cooked as the player sounds `menu_*`).
//! - **The theme** (`ui/menu/theme.mp3`, `SMainMenuMusicTrack=special\maintitle.mp3`) is
//!   played by the caller at [`THEME_GAIN`] (NVForever audio.md: the original plays it at
//!   0.61 of the file) times [`MainMenu::theme_gain`], which fades it with the screen when
//!   an entry is taken.
//!
//! Lengths are the menus' interface units (960 high) times [`UNIT`] (544 / 960 on the Vita).

use nvv_render::ui::{Align, Ui, AMBER};
use nvv_render::Renderer;
use std::path::{Path, PathBuf};

/// Interface units (the menus' canvas is 960 high) to Vita pixels.
pub const UNIT: f32 = 544.0 / 960.0;
/// One entry's height, the column's width and its right edge from the screen's
/// [documented: start_menu.xml `_item_height`, `main_container` width; NVForever
/// start_menu.rs RIGHT, observed on the original].
const ITEM: f32 = 48.0;
const COLUMN: f32 = 375.0;
const RIGHT: f32 = 50.0;
/// The highlight box's lines (NVForever: 2 interface units) [hypothesis], drawn at least
/// 1.5 pixels.
const LINE: f32 = 2.0;
/// Where an entry's words stand in it [documented: `ListItemText` x = width - 20, y 10].
const TEXT_IN: f32 = 20.0;
const TEXT_DOWN: f32 = 10.0;
/// Font 7 (`Baked-in_Monofonto_Large`) for the entries, 3 for small print
/// [documented: start_menu.xml; Fallout_default.ini].
const FONT: u32 = 7;
const SMALL: u32 = 3;
/// The title's zoom on a 16:9 screen [documented: `main_title` zoom 100 + 33.33 when
/// `user0`, "16:9 or wider"].
const TITLE_ZOOM: f32 = 1.3333;
/// The title's left edge [design: about NVForever's, after the owner's screenshot].
const TITLE_LEFT: f32 = 52.0;
/// The save list [documented: `saveload_container`].
const SAVES_TOP: f32 = 521.0;
const SAVES_WIDTH: f32 = 650.0;
/// The save's details, each line's top [documented: `saveload_playername` etc.].
const DETAIL_TOPS: [f32; 3] = [347.0, 388.0, 429.0];
/// The confirm box's width [documented: `confirm_question` wrapwidth 520, plus its margins].
const CONFIRM_WIDTH: f32 = 560.0;

/// Seconds a picture is held, and each half of the change (out to black, the next in)
/// [design: NVForever main_menu.rs].
pub const HOLD: f32 = 7.0;
pub const FADE: f32 = 0.9;
/// The pictures' brightness behind the menu [design].
const SLIDE_LIGHT: f32 = 0.62;
/// The title and the column fade in over these seconds after the menu opens [design].
const OPEN_AT: f32 = 0.3;
const OPEN_FOR: f32 = 0.9;
/// Seconds the screen (and the theme) take to fade out once an entry is taken [design].
pub const LEAVE: f32 = 0.7;
/// The theme's level [observed: NVForever audio.md, the original's theme at 0.61 of the
/// file with the default sliders].
pub const THEME_GAIN: f32 = 0.6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Continue,
    New,
    Load,
    Settings,
    /// New Vitas's own: the mod profiles cooked on the PC (shown only when the card has one).
    Mods,
    /// New Vitas's own: the original game's saves (`.fos`) put on the card to import (shown
    /// only when there is one).
    Import,
    Credits,
    Quit,
}

/// The original's entries, in its order (start_menu's code fills `main_container`) [observed:
/// the original's main menu], and MODS, New Vitas's, only with a mod profile on the card.
pub const ENTRIES: [(Entry, &str); 8] = [
    (Entry::Continue, "CONTINUE"),
    (Entry::New, "NEW"),
    (Entry::Load, "LOAD"),
    (Entry::Settings, "SETTINGS"),
    (Entry::Mods, "MODS"),
    (Entry::Import, "IMPORT"),
    (Entry::Credits, "CREDITS"),
    (Entry::Quit, "QUIT"),
];

/// A mod profile on the card (`ux0:data/newvitas/profiles/<name>/cooked`, made by
/// `nvv-cooker --profile <name> --mods ...`), or the plain game (no name).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModProfile {
    pub name: Option<String>,
    /// Its plugins after the game's own.
    pub mods: Vec<String>,
}

impl ModProfile {
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or(nvv_cooked::game_profile::current().plain_label())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Main,
    Load,
    ConfirmNew,
    /// Deleting the save at this place in the list?
    ConfirmDelete(usize),
    Settings(usize),
    Credits,
    /// The mod profiles.
    Mods,
    /// The original game's saves to import.
    Import,
}

/// What the player took, given once the screen has faded out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// The newest save.
    Continue,
    /// The save at this place in the list (newest first).
    Load(usize),
    New,
    Quit,
    /// Play with the mod profile at this place in [`MainMenu::profiles`]: the caller keeps it
    /// and starts the app again on it.
    Profile(usize),
}

/// The keys pressed this frame (and a tap on the front screen, in screen pixels).
#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    pub up: bool,
    pub down: bool,
    pub ok: bool,
    pub back: bool,
    /// SQUARE: delete the picked save (the load list).
    pub delete: bool,
    /// L / R: a page up / down the load list.
    pub page_up: bool,
    pub page_down: bool,
    /// UP / DOWN still held (they repeat).
    pub held_up: bool,
    pub held_down: bool,
    pub touch: Option<(f32, f32)>,
}

/// Seconds UP/DOWN are held before they repeat, and between repeats [design].
pub const REPEAT_AFTER: f32 = 0.45;
pub const REPEAT_EVERY: f32 = 0.09;

/// A save as the load list shows it: its row and the details above the list.
#[derive(Clone, Debug, Default)]
pub struct SaveInfo {
    pub row: String,
    pub details: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Entry(usize),
    Save(usize),
    Yes,
    No,
    /// The key hints: back, delete.
    Back,
    Delete,
    Profile(usize),
    Import(usize),
}

/// Rows of the load list shown at once.
const SAVE_ROWS: usize = 7;

pub struct MainMenu {
    pub sel: usize,
    pub page: Page,
    /// The saves, newest first, and the one picked in the load list.
    pub saves: Vec<SaveInfo>,
    pub save_sel: usize,
    /// The first row of the load list shown.
    save_first: usize,
    /// Seconds UP/DOWN has been held (for the repeat).
    hold: f32,
    /// A save the player chose to delete (its place in the list), for the caller.
    delete: Option<usize>,
    /// The confirm box's choice (YES first).
    yes: bool,
    /// Seconds since the menu opened.
    age: f32,
    /// An entry taken: what, and the seconds of the fade out so far.
    leaving: Option<(Choice, f32)>,
    given: bool,
    /// Small print at the bottom left, where the original's `main_version` stands.
    pub status: Option<String>,
    /// Whether cooked `ui/credits/credits.txt` is present to enable the CREDITS entry.
    pub has_credits: bool,
    /// The plain game first, then the mod profiles on the card; the one played now and the
    /// one picked in the Mods list.
    pub profiles: Vec<ModProfile>,
    pub active_profile: usize,
    profile_sel: usize,
    /// The original game's saves on the card to import (`.fos`), the one picked,
    /// one being imported (or waiting for the game's data), and the one the player
    /// chose (its place in the list), for the caller.
    pub imports: Vec<SaveInfo>,
    import_sel: usize,
    pub importing: bool,
    import: Option<usize>,
    hits: Vec<([f32; 4], Hit)>,
    sounds: Vec<&'static str>,
}

impl MainMenu {
    pub fn new(saves: Vec<SaveInfo>) -> MainMenu {
        let mut m = MainMenu { sel: 0, page: Page::Main, saves, save_sel: 0, save_first: 0, hold: 0.0, delete: None, yes: false, age: 0.0, leaving: None, given: false, status: None, has_credits: false, profiles: vec![ModProfile::default()], active_profile: 0, profile_sel: 0, imports: Vec::new(), import_sel: 0, importing: false, import: None, hits: Vec::new(), sounds: Vec::new() };
        m.sel = if m.enabled(0) { 0 } else { m.step(0, 1) };
        m
    }

    /// Whether entry `i` can be taken: CONTINUE and LOAD with a save, CREDITS when cooked, NEW/SETTINGS/QUIT always.
    pub fn enabled(&self, i: usize) -> bool {
        match ENTRIES[i].0 {
            Entry::Continue | Entry::Load => !self.saves.is_empty(),
            Entry::New | Entry::Settings | Entry::Quit => true,
            Entry::Credits => self.has_credits,
            Entry::Mods => self.profiles.len() > 1,
            Entry::Import => !self.imports.is_empty(),
        }
    }

    /// Whether entry `i` is in the column: MODS only with a mod profile on the card, IMPORT
    /// only with an original game's save on it.
    fn listed(&self, i: usize) -> bool {
        match ENTRIES[i].0 {
            Entry::Mods => self.profiles.len() > 1,
            Entry::Import => !self.imports.is_empty(),
            _ => true,
        }
    }

    /// The original game's save the player chose to import (its place in
    /// [`MainMenu::imports`]), taken: the caller imports it (`importing` meanwhile) and starts
    /// on the save made.
    pub fn take_import(&mut self) -> Option<usize> {
        self.import.take()
    }

    /// Opens the Mods list at once (the app started from the LiveArea's Mods button).
    pub fn open_mods(&mut self) {
        if let Some(i) = ENTRIES.iter().position(|e| e.0 == Entry::Mods) {
            self.sel = i;
        }
        self.page = Page::Mods;
        self.profile_sel = self.active_profile.min(self.profiles.len().saturating_sub(1));
    }

    /// The next entry that can be taken from `from`, `dir` (1 down, -1 up), round the ends.
    fn step(&self, from: usize, dir: i32) -> usize {
        let n = ENTRIES.len() as i32;
        let mut i = from as i32;
        for _ in 0..n {
            i = (i + dir).rem_euclid(n);
            if self.enabled(i as usize) {
                return i as usize;
            }
        }
        from
    }

    /// The save the player chose to delete (its place in the list), taken: the caller deletes
    /// it and gives the list again with [`MainMenu::set_saves`].
    pub fn take_delete(&mut self) -> Option<usize> {
        self.delete.take()
    }

    /// The saves again (after one was deleted): the pick kept in the list, back to the column
    /// when none is left.
    pub fn set_saves(&mut self, saves: Vec<SaveInfo>) {
        self.saves = saves;
        self.save_sel = self.save_sel.min(self.saves.len().saturating_sub(1));
        self.scroll();
        if self.saves.is_empty() {
            if matches!(self.page, Page::Load | Page::ConfirmDelete(_)) {
                self.page = Page::Main;
            }
            if !self.enabled(self.sel) {
                self.sel = self.step(self.sel, 1);
            }
        }
    }

    /// Keeps the picked save among the rows shown.
    fn scroll(&mut self) {
        if self.save_sel < self.save_first {
            self.save_first = self.save_sel;
        } else if self.save_sel >= self.save_first + SAVE_ROWS {
            self.save_first = self.save_sel + 1 - SAVE_ROWS;
        }
        self.save_first = self.save_first.min(self.saves.len().saturating_sub(SAVE_ROWS));
    }

    fn pick_save(&mut self, j: usize) {
        if j != self.save_sel {
            self.save_sel = j;
            self.scroll();
            self.sounds.push("menu_focus");
        }
    }

    /// The sounds to play (the player sounds' base names), taken.
    pub fn take_sounds(&mut self) -> Vec<&'static str> {
        std::mem::take(&mut self.sounds)
    }

    /// The theme's share of [`THEME_GAIN`] now: faded out with the screen once an entry is
    /// taken.
    pub fn theme_gain(&self) -> f32 {
        match self.leaving {
            Some((_, t)) => (1.0 - t / LEAVE).clamp(0.0, 1.0),
            None => 1.0,
        }
    }

    /// How much of the menu shows: fading in as it opens, out once an entry is taken.
    pub fn shown(&self) -> f32 {
        let open = ((self.age - OPEN_AT) / OPEN_FOR).clamp(0.0, 1.0);
        open * self.theme_gain()
    }

    /// Whether the screen behind (the pictures) still shows.
    pub fn backdrop(&self) -> f32 {
        self.theme_gain()
    }

    fn leave(&mut self, c: Choice) {
        self.leaving = Some((c, 0.0));
        self.sounds.push("menu_ok");
    }

    fn take(&mut self, i: usize) {
        if !self.enabled(i) {
            return;
        }
        match ENTRIES[i].0 {
            Entry::Continue => self.leave(Choice::Continue),
            Entry::New if !self.saves.is_empty() => {
                self.page = Page::ConfirmNew;
                self.yes = false;
                self.sounds.push("menu_ok");
            }
            Entry::New => self.leave(Choice::New),
            Entry::Load => {
                self.page = Page::Load;
                self.save_sel = 0;
                self.save_first = 0;
                self.sounds.push("menu_ok");
            }
            Entry::Quit => self.leave(Choice::Quit),
            Entry::Settings => {
                self.page = Page::Settings(0);
                self.sounds.push("menu_ok");
            }
            Entry::Credits => {
                self.page = Page::Credits;
                self.sounds.push("menu_ok");
            }
            Entry::Mods => {
                self.open_mods();
                self.sounds.push("menu_ok");
            }
            Entry::Import => {
                self.page = Page::Import;
                self.import_sel = self.import_sel.min(self.imports.len().saturating_sub(1));
                self.sounds.push("menu_ok");
            }
        }
    }

    fn back(&mut self) {
        self.page = Page::Main;
        self.sounds.push("menu_cancel");
    }

    /// One frame of `dt` seconds with the keys of `input`; the choice once the screen has
    /// faded out after it (given once).
    pub fn update(&mut self, input: Input, dt: f32) -> Option<Choice> {
        self.age += dt;
        if let Some((c, t)) = self.leaving.as_mut() {
            *t += dt;
            if *t >= LEAVE && !self.given {
                self.given = true;
                return Some(*c);
            }
            return None;
        }
        // Nothing is taken before the column shows.
        if self.age < OPEN_AT {
            return None;
        }
        let mut input = input;
        // UP/DOWN held repeat, on the column and the load list.
        if matches!(self.page, Page::Main | Page::Load) && (input.held_up || input.held_down) && !(input.up || input.down) {
            self.hold += dt;
            if self.hold >= REPEAT_AFTER {
                self.hold -= REPEAT_EVERY;
                input.up = input.held_up;
                input.down = !input.held_up && input.held_down;
            }
        } else {
            self.hold = 0.0;
        }
        let tapped = input.touch.and_then(|(x, y)| self.hits.iter().find(|(r, _)| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]).map(|h| h.1));
        match self.page {
            Page::Main => {
                if input.up || input.down {
                    let s = self.step(self.sel, if input.up { -1 } else { 1 });
                    if s != self.sel {
                        self.sel = s;
                        self.sounds.push("menu_focus");
                    }
                }
                if input.ok {
                    self.take(self.sel);
                } else if let Some(Hit::Entry(k)) = tapped {
                    if k == self.sel {
                        self.take(k);
                    } else if self.enabled(k) {
                        self.sel = k;
                        self.sounds.push("menu_focus");
                    }
                }
            }
            Page::Load => {
                let n = self.saves.len().max(1);
                if input.up || input.down {
                    let s = if input.up { (self.save_sel + n - 1) % n } else { (self.save_sel + 1) % n };
                    self.pick_save(s);
                } else if input.page_up || input.page_down {
                    let s = if input.page_up { self.save_sel.saturating_sub(SAVE_ROWS) } else { (self.save_sel + SAVE_ROWS).min(n - 1) };
                    self.pick_save(s);
                }
                if self.saves.is_empty() || input.back || tapped == Some(Hit::Back) {
                    self.back();
                } else if input.ok {
                    self.leave(Choice::Load(self.save_sel));
                } else if input.delete || tapped == Some(Hit::Delete) {
                    self.page = Page::ConfirmDelete(self.save_sel);
                    self.yes = false;
                    self.sounds.push("menu_ok");
                } else if let Some(Hit::Save(j)) = tapped {
                    if j == self.save_sel {
                        self.leave(Choice::Load(j));
                    } else {
                        self.pick_save(j);
                    }
                } else if let Some(Hit::Entry(k)) = tapped {
                    // A tap on the column goes back to it.
                    self.page = Page::Main;
                    self.sel = if self.enabled(k) { k } else { self.sel };
                    self.sounds.push("menu_cancel");
                }
            }
            Page::ConfirmNew | Page::ConfirmDelete(_) => {
                if input.up || input.down {
                    self.yes = !self.yes;
                    self.sounds.push("menu_focus");
                }
                let pick = if input.ok {
                    Some(self.yes)
                } else {
                    match tapped {
                        Some(Hit::Yes) => Some(true),
                        Some(Hit::No) => Some(false),
                        _ => None,
                    }
                };
                let deleting = match self.page {
                    Page::ConfirmDelete(j) => Some(j),
                    _ => None,
                };
                let no = input.back || pick == Some(false) || tapped == Some(Hit::Back);
                match (deleting, no, pick) {
                    // Back to the load list it was asked from.
                    (Some(_), true, _) => {
                        self.page = Page::Load;
                        self.sounds.push("menu_cancel");
                    }
                    (None, true, _) => self.back(),
                    (Some(j), false, Some(true)) => {
                        self.delete = Some(j);
                        self.page = Page::Load;
                        self.sounds.push("menu_ok");
                    }
                    (None, false, Some(true)) => self.leave(Choice::New),
                    _ => {}
                }
            }
            Page::Mods => {
                let n = self.profiles.len().max(1);
                if input.up || input.down {
                    self.profile_sel = if input.up { (self.profile_sel + n - 1) % n } else { (self.profile_sel + 1) % n };
                    self.sounds.push("menu_focus");
                }
                let picked = if input.ok {
                    Some(self.profile_sel)
                } else if let Some(Hit::Profile(j)) = tapped {
                    if j == self.profile_sel {
                        Some(j)
                    } else {
                        self.profile_sel = j;
                        self.sounds.push("menu_focus");
                        None
                    }
                } else {
                    None
                };
                if input.back || tapped == Some(Hit::Back) {
                    self.back();
                } else if let Some(j) = picked {
                    if j == self.active_profile {
                        self.back();
                    } else {
                        self.leave(Choice::Profile(j));
                    }
                } else if let Some(Hit::Entry(k)) = tapped {
                    self.page = Page::Main;
                    self.sel = if self.enabled(k) { k } else { self.sel };
                    self.sounds.push("menu_cancel");
                }
            }
            Page::Import => {
                // Nothing is taken while one is being imported.
                if self.importing {
                    return None;
                }
                let n = self.imports.len().max(1);
                if input.up || input.down {
                    self.import_sel = if input.up { (self.import_sel + n - 1) % n } else { (self.import_sel + 1) % n };
                    self.sounds.push("menu_focus");
                }
                let picked = if input.ok {
                    Some(self.import_sel)
                } else if let Some(Hit::Import(j)) = tapped {
                    if j == self.import_sel {
                        Some(j)
                    } else {
                        self.import_sel = j;
                        self.sounds.push("menu_focus");
                        None
                    }
                } else {
                    None
                };
                if self.imports.is_empty() || input.back || tapped == Some(Hit::Back) {
                    self.back();
                } else if let Some(j) = picked {
                    // Taken even before the game's data is read: the caller waits for it.
                    self.import = Some(j);
                    self.importing = true;
                    self.sounds.push("menu_ok");
                } else if let Some(Hit::Entry(k)) = tapped {
                    self.page = Page::Main;
                    self.sel = if self.enabled(k) { k } else { self.sel };
                    self.sounds.push("menu_cancel");
                }
            }
            Page::Settings(_) | Page::Credits => {}
        }
        None
    }

    /// The menu over the screen (the pictures are [`MenuArt::draw_back`], drawn first).
    pub fn draw(&mut self, ui: &mut Ui, art: &MenuArt) {
        self.hits.clear();
        let k = UNIT;
        let a = self.shown();
        let amber = |alpha: f32| [AMBER[0], AMBER[1], AMBER[2], alpha * a];
        let dim = |alpha: f32| [AMBER[0] * 0.5, AMBER[1] * 0.5, AMBER[2] * 0.5, 0.5 * alpha * a];
        let line = (LINE * k).max(1.5);
        let box_line = [AMBER[0] * 200.0 / 255.0, AMBER[1] * 200.0 / 255.0, AMBER[2] * 200.0 / 255.0, a];
        let box_fill = amber(40.0 / 255.0);
        let highlight = |ui: &mut Ui, x: f32, y: f32, w: f32, h: f32| {
            ui.rect(x, y, w, h, box_fill);
            ui.rect(x, y, w, line, box_line);
            ui.rect(x, y + h - line, w, line, box_line);
            ui.rect(x, y, line, h, box_line);
            ui.rect(x + w - line, y, line, h, box_line);
        };

        // The column.
        let item = ITEM * k;
        let right = 960.0 - RIGHT * k;
        let width = COLUMN * k;
        let left = right - width;
        let listed: Vec<usize> = (0..ENTRIES.len()).filter(|&i| self.listed(i)).collect();
        let top = (544.0 - item * listed.len() as f32) * 0.5;
        let keys_here = self.page == Page::Main;
        for (row, &i) in listed.iter().enumerate() {
            let label = ENTRIES[i].1;
            let y = top + row as f32 * item;
            let chosen = i == self.sel;
            if chosen && keys_here {
                highlight(ui, left, y, width - 5.0 * k, item);
            }
            let bright = self.enabled(i) && (keys_here || chosen);
            ui.text(FONT, right - TEXT_IN * k, y + TEXT_DOWN * k, k, if bright { amber(1.0) } else { dim(1.0) }, Align::Right, label);
            self.hits.push(([left, y, width, item], Hit::Entry(i)));
        }

        match self.page {
            Page::Main => {
                if let Some(t) = art.title {
                    let (w, h) = (art.title_size.0 * TITLE_ZOOM * k, art.title_size.1 * TITLE_ZOOM * k);
                    ui.image(t, TITLE_LEFT * k, (544.0 - h) * 0.5, w, h, [0.0, 0.0, 1.0, 1.0], [1.0, 1.0, 1.0, a]);
                }
                // CONTINUE picked: the save it goes into, under the title.
                if ENTRIES[self.sel].0 == Entry::Continue {
                    if let Some(s) = self.saves.first() {
                        let y = 544.0 * 0.5 + art.title_size.1 * TITLE_ZOOM * k * 0.5 + 16.0;
                        for (j, d) in s.details.iter().enumerate().take(2) {
                            ui.text(SMALL, TITLE_LEFT * k + 8.0, y + j as f32 * 20.0, k * 1.2, amber(0.85), Align::Left, d);
                        }
                    }
                }
            }
            Page::Load => {
                let x1 = left;
                let x0 = x1 - SAVES_WIDTH * k;
                // The dark panel behind the list (`container_background`, alpha 160).
                ui.rect(x0 - 50.0 * k, 0.0, SAVES_WIDTH * k + 50.0 * k, 544.0, [0.0, 0.0, 0.0, 0.63 * a]);
                // The picked save's details above the list, the list a page at a time.
                if let Some(s) = self.saves.get(self.save_sel) {
                    for (j, d) in s.details.iter().enumerate().take(DETAIL_TOPS.len()) {
                        ui.text(FONT, x0 + 10.0 * k, DETAIL_TOPS[j] * k, k, amber(1.0), Align::Left, d);
                    }
                }
                let first = self.save_first;
                // Which save of how many, and a bar beside the list when they do not all show.
                if !self.saves.is_empty() {
                    ui.text(SMALL, x1 - TEXT_IN * k, SAVES_TOP * k - 22.0, k * 1.2, amber(0.6), Align::Right, &format!("{} / {}", self.save_sel + 1, self.saves.len()));
                }
                if self.saves.len() > SAVE_ROWS {
                    let (top, h) = (SAVES_TOP * k, SAVE_ROWS as f32 * item);
                    let n = self.saves.len() as f32;
                    ui.rect(x0 - 12.0 * k, top, 3.0, h, amber(0.2));
                    ui.rect(x0 - 12.0 * k, top + h * first as f32 / n, 3.0, h * SAVE_ROWS as f32 / n, amber(0.8));
                }
                for (j, s) in self.saves.iter().enumerate().skip(first).take(SAVE_ROWS) {
                    let y = SAVES_TOP * k + (j - first) as f32 * item;
                    if j == self.save_sel {
                        highlight(ui, x0, y, SAVES_WIDTH * k - 5.0 * k, item);
                    }
                    ui.text(FONT, x1 - TEXT_IN * k, y + TEXT_DOWN * k, k, if j == self.save_sel { amber(1.0) } else { amber(0.7) }, Align::Right, &s.row);
                    self.hits.push(([x0, y, SAVES_WIDTH * k, item], Hit::Save(j)));
                }
            }
            Page::ConfirmNew | Page::ConfirmDelete(_) => {
                let (warning, question) = match self.page {
                    Page::ConfirmDelete(j) => ("It cannot be undone.".to_string(), format!("Delete {}?", self.saves.get(j).map_or("the save", |s| s.row.split(',').next().unwrap_or("the save")))),
                    _ => ("Its autosave will replace the one there.".to_string(), "Start a new game?".to_string()),
                };
                let x1 = left - 10.0 * k;
                let x0 = x1 - CONFIRM_WIDTH * k;
                let y0 = top + item;
                ui.rect(x0 - 30.0 * k, y0 - 80.0 * k, CONFIRM_WIDTH * k + 30.0 * k, item * 3.0 + 110.0 * k, [0.0, 0.0, 0.0, 0.63 * a]);
                ui.text(FONT, x1 - TEXT_IN * k, y0 - 46.0 * k, k, amber(1.0), Align::Right, &warning);
                ui.text(FONT, x1 - TEXT_IN * k, y0 + TEXT_DOWN * k, k, amber(1.0), Align::Right, &question);
                for (j, (label, hit, on)) in [("YES", Hit::Yes, self.yes), ("NO", Hit::No, !self.yes)].into_iter().enumerate() {
                    let y = y0 + (j + 1) as f32 * item;
                    if on {
                        highlight(ui, x0, y, CONFIRM_WIDTH * k - 5.0 * k, item);
                    }
                    ui.text(FONT, x1 - TEXT_IN * k, y + TEXT_DOWN * k, k, amber(1.0), Align::Right, label);
                    self.hits.push(([x0, y, CONFIRM_WIDTH * k, item], hit));
                }
            }
            Page::Mods => {
                let x1 = left;
                let x0 = x1 - SAVES_WIDTH * k;
                ui.rect(x0 - 50.0 * k, 0.0, SAVES_WIDTH * k + 50.0 * k, 544.0, [0.0, 0.0, 0.0, 0.63 * a]);
                // The picked profile's plugins above the list.
                let picked = self.profiles.get(self.profile_sel);
                let about: Vec<String> = match picked {
                    Some(p) if p.name.is_some() => {
                        let mut l = vec![format!("{} mods", p.mods.len())];
                        l.extend(p.mods.iter().take(DETAIL_TOPS.len() - 1).cloned());
                        l
                    }
                    // Only the plain game: how to make a profile (the LiveArea's Mods
                    // button opens this page even with none on the card).
                    _ if self.profiles.len() <= 1 => vec![
                        "No mod profiles on the card yet.".to_string(),
                        "PC: nvv-cooker --profile <name> --mods <a.esp,...>".to_string(),
                        "Copy to ux0:data/newvitas/profiles/<name>/cooked".to_string(),
                    ],
                    _ => vec!["The game and its add-ons, no mods".to_string()],
                };
                for (j, d) in about.iter().enumerate().take(DETAIL_TOPS.len()) {
                    ui.text(FONT, x0 + 10.0 * k, DETAIL_TOPS[j] * k, k, amber(1.0), Align::Left, d);
                }
                for (j, p) in self.profiles.iter().enumerate().take(SAVE_ROWS) {
                    let y = SAVES_TOP * k + j as f32 * item;
                    if j == self.profile_sel {
                        highlight(ui, x0, y, SAVES_WIDTH * k - 5.0 * k, item);
                    }
                    let row = if j == self.active_profile { format!("{}  (playing)", p.label()) } else { p.label().to_string() };
                    ui.text(FONT, x1 - TEXT_IN * k, y + TEXT_DOWN * k, k, if j == self.profile_sel { amber(1.0) } else { amber(0.7) }, Align::Right, &row);
                    self.hits.push(([x0, y, SAVES_WIDTH * k, item], Hit::Profile(j)));
                }
            }
            Page::Import => {
                let x1 = left;
                let x0 = x1 - SAVES_WIDTH * k;
                ui.rect(x0 - 50.0 * k, 0.0, SAVES_WIDTH * k + 50.0 * k, 544.0, [0.0, 0.0, 0.0, 0.63 * a]);
                if let Some(s) = self.imports.get(self.import_sel) {
                    for (j, d) in s.details.iter().enumerate().take(DETAIL_TOPS.len()) {
                        ui.text(FONT, x0 + 10.0 * k, DETAIL_TOPS[j] * k, k, amber(1.0), Align::Left, d);
                    }
                }
                let first = self.import_sel.saturating_sub(SAVE_ROWS - 1);
                for (j, s) in self.imports.iter().enumerate().skip(first).take(SAVE_ROWS) {
                    let y = SAVES_TOP * k + (j - first) as f32 * item;
                    if j == self.import_sel {
                        highlight(ui, x0, y, SAVES_WIDTH * k - 5.0 * k, item);
                    }
                    ui.text(FONT, x1 - TEXT_IN * k, y + TEXT_DOWN * k, k, if j == self.import_sel { amber(1.0) } else { amber(0.7) }, Align::Right, &s.row);
                    self.hits.push(([x0, y, SAVES_WIDTH * k, item], Hit::Import(j)));
                }
            }
            Page::Settings(_) | Page::Credits => return,
        }

        // Small print: the status at the bottom left (`main_version`: font 3, 31 up from the
        // bottom), the buttons at the bottom right.
        if let Some(s) = &self.status {
            ui.text(SMALL, TITLE_LEFT * k, 544.0 - 31.0 * k - 6.0, k, amber(0.6), Align::Left, s);
        }
        // The key hints; BACK and DELETE can be tapped.
        let y = 544.0 - 31.0 * k - 6.0;
        let hint_h = 24.0;
        match self.page {
            Page::Main => {
                ui.text(SMALL, right, y, k, amber(0.6), Align::Right, "(X) SELECT");
            }
            Page::Load => {
                let back_w = 90.0;
                let del_w = 130.0;
                ui.text(SMALL, right, y, k, amber(0.6), Align::Right, "(O) BACK");
                ui.text(SMALL, right - back_w, y, k, amber(0.6), Align::Right, "([]) DELETE");
                ui.text(SMALL, right - back_w - del_w, y, k, amber(0.6), Align::Right, "(L/R) PAGE   (X) LOAD");
                self.hits.push(([right - back_w, y - 6.0, back_w, hint_h], Hit::Back));
                self.hits.push(([right - back_w - del_w, y - 6.0, del_w, hint_h], Hit::Delete));
            }
            Page::Mods => {
                ui.text(SMALL, right, y, k, amber(0.6), Align::Right, "(X) PLAY WITH IT    (O) BACK");
                self.hits.push(([right - 90.0, y - 6.0, 90.0, hint_h], Hit::Back));
            }
            Page::Import if self.importing => {}
            Page::Import => {
                ui.text(SMALL, right, y, k, amber(0.6), Align::Right, "(X) IMPORT AND PLAY    (O) BACK");
                self.hits.push(([right - 90.0, y - 6.0, 90.0, hint_h], Hit::Back));
            }
            _ => {
                ui.text(SMALL, right, y, k, amber(0.6), Align::Right, "(X) SELECT    (O) BACK");
                self.hits.push(([right - 90.0, y - 6.0, 90.0, hint_h], Hit::Back));
            }
        }
    }
}

/// Where the slideshow is: fading in, held, fading out (seconds into each).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    In(f32),
    Hold(f32),
    Out(f32),
}

/// The pictures behind the menu and its title, read from `ui/menu/` (`nvv-loading --menu`).
pub struct MenuArt {
    files: Vec<PathBuf>,
    shown: usize,
    /// The one texture the pictures take turns in (they fade through black).
    slide: Option<usize>,
    slide_aspect: f32,
    phase: Phase,
    /// The picture's drift: from and to (centre x, centre y in the picture, 0..1).
    pan: [f32; 4],
    pub title: Option<usize>,
    pub title_size: (f32, f32),
    vignette: Option<usize>,
    rng: u32,
}

fn dds_size(bytes: &[u8]) -> Option<(f32, f32)> {
    let h = u32::from_le_bytes(bytes.get(12..16)?.try_into().ok()?);
    let w = u32::from_le_bytes(bytes.get(16..20)?.try_into().ok()?);
    (w > 0 && h > 0).then_some((w as f32, h as f32))
}

impl MenuArt {
    /// Reads the art; `seed` shuffles the pictures' order. Without `ui/menu/` the loading
    /// screen's background stands in.
    pub fn load(r: &mut Renderer, cooked: &Path, seed: u32) -> MenuArt {
        let menu = cooked.join("ui").join("menu");
        let mut files: Vec<PathBuf> = (1..=99).map(|i| menu.join(format!("slide{i:02}.dds"))).take_while(|p| p.exists()).collect();
        if files.is_empty() {
            files.push(cooked.join("ui").join("menu_bg.dds"));
        }
        let mut art = MenuArt {
            files,
            shown: 0,
            slide: None,
            slide_aspect: 2.0,
            phase: Phase::In(0.0),
            pan: [0.5; 4],
            title: None,
            title_size: (512.0, 128.0),
            vignette: None,
            rng: seed | 1,
        };
        // Shuffled (Fisher-Yates on a small generator).
        for i in (1..art.files.len()).rev() {
            let j = (art.next() as usize) % (i + 1);
            art.files.swap(i, j);
        }
        if let Ok(bytes) = std::fs::read(&art.files[0]) {
            art.slide_aspect = dds_size(&bytes).map_or(2.0, |(w, h)| w / h);
            let gl = &r.gl;
            art.slide = r.textures.load_dds(gl, "main_menu_slide", &bytes, 0);
        }
        art.new_pan();
        if let Ok(bytes) = std::fs::read(menu.join("title.dds")) {
            art.title_size = dds_size(&bytes).unwrap_or((512.0, 128.0));
            let gl = &r.gl;
            art.title = r.textures.load_dds(gl, "main_menu_title", &bytes, 0);
        }
        art.vignette = Self::make_vignette(r);
        art
    }

    /// Frees the main menu's slideshow, title, and vignette textures from the GPU cache.
    pub fn free(&mut self, r: &mut Renderer) {
        let gl = &r.gl;
        for id in [self.slide.take(), self.title.take(), self.vignette.take()].into_iter().flatten() {
            r.textures.free(gl, id);
        }
    }

    fn next(&mut self) -> u32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        self.rng
    }

    fn unit(&mut self) -> f32 {
        (self.next() % 10_000) as f32 / 10_000.0
    }

    fn new_pan(&mut self) {
        let (a, b, c, d) = (self.unit(), self.unit(), self.unit(), self.unit());
        self.pan = [0.35 + 0.3 * a, 0.4 + 0.2 * b, 0.35 + 0.3 * c, 0.4 + 0.2 * d];
    }

    /// The darkened, rounded edges: black, clear inside a rounded box, over the whole screen.
    fn make_vignette(r: &mut Renderer) -> Option<usize> {
        let (w, h) = (128usize, 64usize);
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let nx = ((x as f32 + 0.5) / w as f32) * 2.0 - 1.0;
                let ny = ((y as f32 + 0.5) / h as f32) * 2.0 - 1.0;
                let (bx, by, rad) = (0.86, 0.78, 0.2);
                let qx = nx.abs() - bx + rad;
                let qy = ny.abs() - by + rad;
                let out = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - rad;
                let t = ((out + 0.12) / 0.3).clamp(0.0, 1.0);
                let alpha = t * t * (3.0 - 2.0 * t) * 0.9;
                px[(y * w + x) * 4 + 3] = (alpha * 255.0) as u8;
            }
        }
        let gl = &r.gl;
        r.textures.load_rgba(gl, "main_menu_vignette", w as u32, h as u32, &px)
    }

    /// Moves the slideshow on by `dt` seconds; the next picture is read into the slide's
    /// texture while the screen is black between two.
    pub fn update(&mut self, r: &mut Renderer, dt: f32) {
        self.phase = match self.phase {
            Phase::In(t) if t + dt >= FADE => Phase::Hold(0.0),
            Phase::In(t) => Phase::In(t + dt),
            Phase::Hold(t) if t + dt >= HOLD => Phase::Out(0.0),
            Phase::Hold(t) => Phase::Hold(t + dt),
            Phase::Out(t) if t + dt >= FADE => {
                if self.files.len() > 1 {
                    self.shown = (self.shown + 1) % self.files.len();
                    if let (Some(slot), Ok(bytes)) = (self.slide, std::fs::read(&self.files[self.shown])) {
                        let gl = &r.gl;
                        if r.textures.replace_dds(gl, slot, &bytes, 0) {
                            self.slide_aspect = dds_size(&bytes).map_or(2.0, |(w, h)| w / h);
                        }
                    }
                }
                self.new_pan();
                Phase::In(0.0)
            }
            Phase::Out(t) => Phase::Out(t + dt),
        };
    }

    /// The picture over the whole screen at `alpha` (its own fade times this), then the
    /// darkened edges.
    pub fn draw_back(&self, ui: &mut Ui, alpha: f32) {
        let (fade, t) = match self.phase {
            Phase::In(t) => ((t / FADE).clamp(0.0, 1.0), t),
            Phase::Hold(t) => (1.0, FADE + t),
            Phase::Out(t) => (1.0 - (t / FADE).clamp(0.0, 1.0), FADE + HOLD + t),
        };
        let along = (t / (HOLD + 2.0 * FADE)).clamp(0.0, 1.0);
        if let Some(s) = self.slide {
            // Covering the screen, drawn in from 1.04 to 1.12 and drifting.
            let zoom = 1.04 + 0.08 * along;
            let hv = 1.0 / zoom;
            let wv = ((960.0 / 544.0) / self.slide_aspect / zoom).min(1.0);
            let cx = self.pan[0] + (self.pan[2] - self.pan[0]) * along;
            let cy = self.pan[1] + (self.pan[3] - self.pan[1]) * along;
            let cx = cx.clamp(wv * 0.5, 1.0 - wv * 0.5);
            let cy = cy.clamp(hv * 0.5, 1.0 - hv * 0.5);
            let l = SLIDE_LIGHT * fade * alpha;
            ui.image(s, 0.0, 0.0, 960.0, 544.0, [cx - wv * 0.5, cy - hv * 0.5, cx + wv * 0.5, cy + hv * 0.5], [l, l, l, 1.0]);
        }
        if let Some(v) = self.vignette {
            ui.image(v, 0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 1.0, 1.0], [1.0, 1.0, 1.0, 1.0]);
        }
    }
}

/// The game's loading roulette (the loading menu's `loading_pinwheel`, `loading01.nif`)
/// at `t` seconds: centred at the bottom, 90 % down the screen, 54 interface units wide (a
/// little bigger here to read on the Vita's screen); its wheel turns once in 5.33 s and
/// its ball goes round the rim twice the other way in that time, the bars beside it
/// pointing out [observed: the model's Idle sequence and its quads]. `parts`: the wheel,
/// ball and bars textures (`ui/loading/roulette_*.dds`).
pub fn draw_roulette(ui: &mut Ui, parts: (usize, usize, usize), t: f32) {
    let (wheel, ball, bars) = parts;
    let turn = std::f32::consts::TAU / 5.333;
    let (cx, cy, w) = (480.0, 500.0, 52.0);
    // The bars, as wide as the wheel, their centres 0.857 of it out (the model's
    // planes), the left one turned half round.
    let off = w * 0.857;
    ui.image(bars, cx + off - w * 0.5, cy - w * 0.5, w, w, [0.0, 0.0, 1.0, 1.0], AMBER);
    ui.image(bars, cx - off - w * 0.5, cy - w * 0.5, w, w, [1.0, 1.0, 0.0, 0.0], AMBER);
    ui.image_rotated(wheel, cx, cy, w, w, t * turn, AMBER);
    // The ball's strip runs from the centre to the rim (0.49 of the wheel long, the
    // ball at its outer end), turned with the ball.
    let a = -t * 2.0 * turn;
    let len = w * 0.49;
    let (s, c) = a.sin_cos();
    ui.image_rotated(ball, cx + s * len * 0.5, cy - c * len * 0.5, w * 0.1, len, a, AMBER);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credits_entry_enables_when_available_and_opens_credits_page() {
        let mut m = MainMenu::new(Vec::new());
        let credits_idx = ENTRIES.iter().position(|(e, _)| *e == Entry::Credits).unwrap();
        assert!(!m.enabled(credits_idx));
        m.has_credits = true;
        assert!(m.enabled(credits_idx));
        m.age = OPEN_AT + 1.0;
        m.sel = credits_idx;
        let choice = m.update(Input { ok: true, ..Default::default() }, 0.016);
        assert_eq!(choice, None);
        assert_eq!(m.page, Page::Credits);
    }

    #[test]
    fn mods_entry_only_with_a_profile_and_picking_another_restarts_on_it() {
        let mut m = MainMenu::new(Vec::new());
        let mods = ENTRIES.iter().position(|(e, _)| *e == Entry::Mods).unwrap();
        assert!(!m.listed(mods) && !m.enabled(mods), "no profile: no MODS");
        m.profiles.push(ModProfile { name: Some("Tweaks".into()), mods: vec!["Tweaks.esp".into()] });
        assert!(m.listed(mods) && m.enabled(mods));
        m.age = OPEN_AT + 1.0;
        m.open_mods();
        assert_eq!(m.page, Page::Mods);
        // The one played now: back to the column.
        m.update(Input { ok: true, ..Default::default() }, 0.016);
        assert_eq!(m.page, Page::Main);
        m.open_mods();
        m.update(Input { down: true, ..Default::default() }, 0.016);
        m.update(Input { ok: true, ..Default::default() }, 0.016);
        let mut choice = None;
        for _ in 0..200 {
            choice = choice.or(m.update(Input::default(), 0.016));
        }
        assert_eq!(choice, Some(Choice::Profile(1)));
    }

    #[test]
    fn import_entry_only_with_a_fos_and_waits_for_the_games_data() {
        let mut m = MainMenu::new(Vec::new());
        let import = ENTRIES.iter().position(|(e, _)| *e == Entry::Import).unwrap();
        assert!(!m.listed(import) && !m.enabled(import), "no .fos: no IMPORT");
        m.imports = saves(2);
        assert!(m.listed(import) && m.enabled(import));
        m.age = OPEN_AT + 1.0;
        m.sel = import;
        m.update(Input { ok: true, ..Default::default() }, 0.016);
        assert_eq!(m.page, Page::Import);
        m.update(Input { down: true, ..Default::default() }, 0.016);
        // Taken even with the game's data not read yet (the caller waits for it).
        m.update(Input { ok: true, ..Default::default() }, 0.016);
        assert_eq!(m.take_import(), Some(1));
        assert!(m.importing);
        // While it imports, the keys do nothing.
        m.update(Input { back: true, ..Default::default() }, 0.016);
        assert_eq!(m.page, Page::Import);
    }

    fn saves(n: usize) -> Vec<SaveInfo> {
        (0..n).map(|i| SaveInfo { row: format!("Save {i}, Goodsprings"), details: Vec::new() }).collect()
    }

    #[test]
    fn delete_asks_first_and_gives_the_save_to_the_caller() {
        let mut m = MainMenu::new(saves(3));
        m.age = OPEN_AT + 1.0;
        m.sel = 2; // LOAD
        m.update(Input { ok: true, ..Default::default() }, 0.016);
        assert_eq!(m.page, Page::Load);
        m.update(Input { down: true, ..Default::default() }, 0.016);
        m.update(Input { delete: true, ..Default::default() }, 0.016);
        assert_eq!(m.page, Page::ConfirmDelete(1));
        // NO first: CROSS keeps it.
        m.update(Input { ok: true, ..Default::default() }, 0.016);
        assert_eq!(m.page, Page::Load);
        assert_eq!(m.take_delete(), None);
        m.update(Input { delete: true, ..Default::default() }, 0.016);
        m.update(Input { up: true, ..Default::default() }, 0.016);
        m.update(Input { ok: true, ..Default::default() }, 0.016);
        assert_eq!(m.take_delete(), Some(1));
        m.set_saves(saves(2));
        assert_eq!((m.page, m.save_sel), (Page::Load, 1));
        // The last ones gone: back to the column, off LOAD.
        m.set_saves(Vec::new());
        assert_eq!(m.page, Page::Main);
        assert!(m.enabled(m.sel));
    }

    #[test]
    fn held_keys_repeat_and_the_list_scrolls() {
        let mut m = MainMenu::new(saves(20));
        m.age = OPEN_AT + 1.0;
        m.page = Page::Load;
        for _ in 0..60 {
            m.update(Input { held_down: true, ..Default::default() }, 0.016);
        }
        assert!(m.save_sel >= 3, "{}", m.save_sel);
        assert!(m.save_sel >= m.save_first && m.save_sel < m.save_first + SAVE_ROWS);
        m.update(Input { page_down: true, ..Default::default() }, 0.016);
        m.update(Input { page_down: true, ..Default::default() }, 0.016);
        m.update(Input { page_down: true, ..Default::default() }, 0.016);
        assert_eq!(m.save_sel, 19);
        assert_eq!(m.save_first, 20 - SAVE_ROWS);
    }
}
