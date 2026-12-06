//! The Pip-Boy's menu, laid out as the game's own (`menus\main\stats_menu.xml` and its
//! siblings, read from the user's install): a 1024 × 768 canvas (`_pipboy_width`,
//! `_pipboy_height` in `menus\globals.xml`) with the background `Interface\Shared\Background\
//! pipboy.dds`, a headline (the tab's title at x 120, its figures in boxes at x 270, 380, 545,
//! 690), the page from (50, 110), and the bottom tab bar of five sub-tabs. Three tabs, each with
//! the game's five sub-tabs:
//!
//! - STATS: Status (the Vault Boy, at the XML's sizes and offsets at zoom 145), S.P.E.C.I.A.L.,
//!   Skills, Perks, General;
//! - ITEMS: Weapons, Apparel, Aid, Misc, Ammo;
//! - DATA: Local Map, World Map, Quests, Misc, Radio.
//!
//! The canvas is drawn into the Pip-Boy model's screen texture by the caller
//! (`nvv_render::pipboy`). Map markers the player has found (within [`DISCOVER`] units
//! [hypothesis: the distance]) can be fast travelled to from World Map.
//!
//! Buttons: L/R change tab, LEFT/RIGHT the sub-tab, UP/DOWN pick, CROSS uses, CIRCLE or
//! TRIANGLE closes. Touch: [`PipBoy::touch`] with a point on the canvas.

use glam::Vec3;
use nvv_render::ui::{Align, Ui, AMBER};

/// A map marker is found within this distance [hypothesis].
pub const DISCOVER: f32 = 1500.0;
/// The canvas (the game's `_pipboy_width`, `_pipboy_height`).
pub const CANVAS: (f32, f32) = (1024.0, 768.0);
/// Rows of a list page.
const ROWS: usize = 8;
const ROW_H: f32 = 58.0;
const LIST_TOP: f32 = 130.0;
/// Text sizes (font 3) [design: readable on the Vita's screen through the glass].
const BODY: f32 = 2.1;
const HEAD: f32 = 1.6;
/// The headline's figures (their boxes are narrow).
const FIGURES: f32 = 1.15;
/// The bottom tab bar's labels.
const TAB: f32 = 1.25;
const DIM: [f32; 4] = [AMBER[0], AMBER[1], AMBER[2], 0.5];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Stats,
    Items,
    Data,
}

pub const TABS: [(Tab, &str); 3] = [(Tab::Stats, "STATS"), (Tab::Items, "ITEMS"), (Tab::Data, "DATA")];

/// The game's sub-tabs of each tab (the bottom tab bar).
pub fn subtabs(t: Tab) -> [&'static str; 5] {
    match t {
        Tab::Stats => ["Status", "S.P.E.C.I.A.L.", "Skills", "Perks", "General"],
        Tab::Items => ["Weapons", "Apparel", "Aid", "Misc", "Ammo"],
        Tab::Data => ["Local Map", "World Map", "Quests", "Misc", "Radio"],
    }
}

/// The world map picture (`cooked/map`, the worldspace's `ICON`) and the cells at its corners
/// (`MNAM`): x from the north-west cell's west edge to the south-east cell's east edge, y
/// from the north-west cell's north edge down [documented: xEdit WRLD MNAM; hypothesis: the
/// picture spans those cells exactly].
#[derive(Clone, Copy, Debug)]
pub struct WorldMap {
    pub texture: usize,
    pub nw: (i32, i32),
    pub se: (i32, i32),
}

impl WorldMap {
    /// Reads `map/map.txt`'s corner cells.
    pub fn corners(text: &str) -> Option<((i32, i32), (i32, i32))> {
        let l = text.lines().find(|l| l.starts_with("cells "))?;
        let v: Vec<i32> = l.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
        (v.len() == 4).then(|| ((v[0], v[1]), (v[2], v[3])))
    }

    /// Where world position `p` (already in its map's projection) is on the picture, 0..1
    /// each way: the cells' span scaled by 51/64 about the picture's middle, as the original
    /// places its markers and arrow [observed: NVForever pipboy.md §5.3, the original's
    /// marker positions read from its map menu fit this to under 0.0001 texel].
    pub fn uv(&self, p: Vec3) -> (f32, f32) {
        const F: f32 = 51.0 / 64.0;
        let cx = (self.se.0 - self.nw.0 + 1) as f32;
        let cy = (self.nw.1 - self.se.1 + 1) as f32;
        let u = 0.5 + F * ((p.x / 4096.0 - self.nw.0 as f32) / cx - 0.5);
        let v = 0.5 + F * (((self.nw.1 + 1) as f32 - p.y / 4096.0) / cy - 0.5);
        (u, v)
    }
}

/// The map pages' picture area on the canvas (x, y, width, height).
pub const MAP_RECT: (f32, f32, f32, f32) = (60.0, 115.0, 835.0, 510.0);
/// How much of the picture's width the local map shows at first [design: the original's
/// local map is a few cells across].
pub const LOCAL_SPAN: f32 = 0.12;
/// The nearest a map page zooms in: this much of the picture's width across the page.
pub const MIN_SPAN: f32 = 0.02;

/// Where a map page looks: the picture's point at the page's middle (0..1 each way) and
/// how much of the picture's width shows across the page (1: all of it). Moved by the
/// fingers (`PipBoy::map_drag`, `PipBoy::map_pinch`), as a phone's map is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapView {
    pub cu: f32,
    pub cv: f32,
    pub span: f32,
}

impl MapView {
    /// Held within the picture (and at most all of it).
    pub fn clamped(self) -> MapView {
        let (_, _, w, h) = MAP_RECT;
        let span = self.span.clamp(MIN_SPAN, 1.0);
        let sv = span * h / w;
        let cu = if span >= 1.0 { 0.5 } else { self.cu.clamp(span * 0.5, 1.0 - span * 0.5) };
        let cv = if sv >= 1.0 { 0.5 } else { self.cv.clamp(sv * 0.5, 1.0 - sv * 0.5) };
        MapView { cu, cv, span }
    }

    /// The picture's corner at the page's top left and its size across and down.
    pub fn window(self) -> (f32, f32, f32, f32) {
        let (_, _, w, h) = MAP_RECT;
        let sv = self.span * h / w;
        (self.cu - self.span * 0.5, self.cv - sv * 0.5, self.span, sv)
    }

    /// Moved with a finger by (`dx`, `dy`) canvas points: the picture follows the finger.
    pub fn dragged(self, dx: f32, dy: f32) -> MapView {
        let (_, _, w, h) = MAP_RECT;
        let (_, _, su, sv) = self.window();
        MapView { cu: self.cu - dx / w * su, cv: self.cv - dy / h * sv, span: self.span }.clamped()
    }

    /// Zoomed `factor` times (more than 1: closer) about canvas point `at`, which keeps
    /// the picture's point under it.
    pub fn pinched(self, factor: f32, at: (f32, f32)) -> MapView {
        let (x, y, w, h) = MAP_RECT;
        let (u0, v0, su, sv) = self.window();
        let (fx, fy) = (((at.0 - x) / w).clamp(0.0, 1.0), ((at.1 - y) / h).clamp(0.0, 1.0));
        let (pu, pv) = (u0 + fx * su, v0 + fy * sv);
        let span = (self.span / factor.max(0.05)).clamp(MIN_SPAN, 1.0);
        let sv2 = span * h / w;
        MapView { cu: pu - fx * span + span * 0.5, cv: pv - fy * sv2 + sv2 * 0.5, span }.clamped()
    }
}

/// The menu's pictures (renderer texture ids): background, Vault Boy parts (whole and
/// crippled) in the order head, torso, left arm, right arm, left leg, right leg; the face.
#[derive(Clone, Debug, Default)]
pub struct Art {
    pub background: Option<usize>,
    pub scanlines: Option<usize>,
    pub body: [Option<usize>; 6],
    pub face: Option<usize>,
    /// The map's pictures (`ui/map/`, from the game's interface textures): each marker type's
    /// icon (0 undiscovered, 1 City … 14 Vault) and its inverted form, the player's arrow
    /// and the highlight box's dot.
    pub map_icon: [Option<usize>; 15],
    pub map_icon_inv: [Option<usize>; 15],
    pub cursor: Option<usize>,
    pub node: Option<usize>,
}

impl Art {
    /// Reads the menu's pictures from `ui/` under the cooked folder (copied from the game's
    /// interface textures) into the renderer's texture cache; the missing ones stay None.
    pub fn load(r: &mut nvv_render::Renderer, dir: &std::path::Path) -> Art {
        let mut load = |name: &str| -> Option<usize> {
            let b = std::fs::read(dir.join("ui").join(format!("{name}.dds"))).ok()?;
            let gl = &r.gl;
            r.textures.load_dds(gl, name, &b, 0)
        };
        let body = ["vb_head", "vb_torso", "vb_left_arm", "vb_right_arm", "vb_left_leg", "vb_right_leg"].map(&mut load);
        let (background, scanlines, face) = (load("pipboy_bg"), load("pipboy_scanlines"), load("vb_face"));
        let mut load_map = |name: String| -> Option<usize> {
            let b = std::fs::read(dir.join("ui").join("map").join(format!("{name}.dds"))).ok()?;
            let gl = &r.gl;
            r.textures.load_dds(gl, &format!("map_{name}"), &b, 0)
        };
        let map_icon = std::array::from_fn(|k| load_map(format!("icon_{k}")));
        let map_icon_inv = std::array::from_fn(|k| load_map(format!("icon_{k}_inv")));
        let (cursor, node) = (load_map("cursor".into()), load_map("node".into()));
        Art { background, scanlines, body, face, map_icon, map_icon_inv, cursor, node }
    }
}

#[derive(Clone, Debug)]
pub struct MapMarker {
    pub name: String,
    /// Where it stands in its worldspace.
    pub pos: Vec3,
    /// Its worldspace (the Mojave's, or a child's: Freeside, The Strip).
    pub world: u32,
    /// Where it is on its map (its worldspace's projection of `pos`).
    pub map: Vec3,
    /// The map it is on: the worldspace whose picture shows it (the Mojave's for Freeside,
    /// Big MT's for Higgs Village).
    pub root: u32,
    /// Its type (`TNAM`: 0 None, 1 City … 14 Vault), the icon it shows.
    pub kind: u8,
}

/// The Mojave (WastelandNV).
pub const MOJAVE: u32 = 0x000D_A726;

#[derive(Clone, Copy, Default)]
pub struct Buttons {
    pub tab_left: bool,
    pub tab_right: bool,
    pub sub_left: bool,
    pub sub_right: bool,
    pub up: bool,
    pub down: bool,
    pub accept: bool,
    pub close: bool,
    /// SQUARE: the ITEMS page's Repair, the Status CND's Doctor's Bag.
    pub square: bool,
    /// SELECT: the ITEMS page's Mod (a weapon's mods) [the original's Mod button].
    pub select: bool,
    /// TRIANGLE: the ITEMS page's Drop button.
    pub drop_item: bool,
    /// START: bind selected ITEMS row to the Quick-Select Hotkey Wheel.
    pub hotkey_bind: bool,
}

/// A weapon's mods while their list is open (NVForever weapon-mods.md): the mods on it and
/// the carried ones that fit a free slot.
#[derive(Clone, Debug, Default)]
pub struct ModList {
    pub weapon: u32,
    pub name: String,
    pub rows: Vec<ModRow>,
    pub sel: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ModRow {
    pub item: u32,
    pub name: String,
    pub count: i32,
    pub attached: bool,
    pub effect: String,
}

/// The STATS Status page's figures, gathered by the caller [NVForever pipboy.md, Status].
#[derive(Clone, Debug)]
pub struct StatusPage {
    /// Each body part's condition from 0 to 1: head, torso, left arm, right arm, left leg,
    /// right leg (the Vault Boy's pieces in the same order).
    pub limbs: [f32; 6],
    /// Rad Resistance (percent) and the rads taken.
    pub rad_resist: f32,
    pub rads: f32,
    /// EFF: one line per source, its name and its changes ("Speech +2, Melee Weap. +2").
    pub effects: Vec<(String, String)>,
    /// The hints' items (Stimpak, Doctor's Bag, RadAway, Rad-X): form id, count carried, name.
    pub items: [Option<u32>; 4],
    pub counts: [i32; 4],
    pub names: [String; 4],
    pub hardcore: bool,
    /// Hardcore's needs (dehydration, hunger, sleep deprivation; 0 … 1000) and the stage
    /// each has reached ("Minor Dehydration"; empty under the first).
    pub needs: [f32; 3],
    pub need_stages: [String; 3],
    /// The radiation's stage ("Advanced Radiation Poisoning"), empty under the first.
    pub rad_stage: String,
}

impl Default for StatusPage {
    fn default() -> Self {
        StatusPage {
            limbs: [1.0; 6],
            rad_resist: 0.0,
            rads: 0.0,
            effects: Vec::new(),
            items: [None; 4],
            counts: [0; 4],
            names: ["Stimpak", "Doctor's Bag", "RadAway", "Rad-X"].map(String::from),
            hardcore: false,
            needs: [0.0; 3],
            need_stages: Default::default(),
            rad_stage: String::new(),
        }
    }
}

/// The STATS General page's figures, gathered by the caller [NVForever pipboy.md, General].
#[derive(Clone, Debug, Default)]
pub struct GeneralPage {
    /// The 43 statistics: name and counter ("--" without the game).
    pub stats: Vec<(String, String)>,
    pub karma: Option<Karma>,
    /// The reputations with fame or infamy, by name.
    pub reputations: Vec<Reputation>,
}

/// The player's karma: the alignment ("Good"), its picture's name ("karma_good"), the
/// karma title, the number.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Karma {
    pub word: String,
    pub picture: String,
    pub title: String,
    pub value: i32,
}

/// A reputation: its name, its title by the levels of fame and infamy, the two figures.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reputation {
    pub name: String,
    pub title: String,
    pub fame: i32,
    pub infamy: i32,
}

/// The Status page's views, chosen with UP/DOWN; Hardcore's three needs under the first
/// three [NVForever pipboy.md: "CND, RAD, EFF down the left … The hardcore buttons (H2O,
/// FOD, SLP) under them"].
/// CND's body parts, in [`StatusPage::limbs`]' order.
pub const LIMB_NAMES: [&str; 6] = ["Head", "Torso", "Left Arm", "Right Arm", "Left Leg", "Right Leg"];
const STATUS_VIEWS: [&str; 6] = ["CND", "RAD", "EFF", "H2O", "FOD", "SLP"];
/// The needs' names over their meters.
const NEED_TITLES: [&str; 3] = ["DEHYDRATION", "HUNGER", "SLEEP DEPRIVATION"];
/// The rads the meter shows at its end [NVForever pipboy.md: "500" and "1000" over it].
const RAD_MAX: f32 = 1000.0;

/// The repair list of a weapon or a piece of apparel (NVForever repair.md §5): the item,
/// its condition, the parts it can take (each used up whole) with the condition it would
/// have after, the row chosen.
#[derive(Clone, Debug, Default)]
pub struct RepairList {
    pub item: u32,
    pub name: String,
    pub condition: f32,
    pub parts: Vec<RepairRow>,
    pub sel: usize,
}

#[derive(Clone, Debug, Default)]
pub struct RepairRow {
    pub id: u32,
    pub name: String,
    pub condition: f32,
    pub count: i32,
    pub after: f32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Close,
    /// Fast travel to marker `i` (index into [`PipBoy::markers`]).
    Travel(usize),
    /// Tune to the radio list's entry (index into `radio`), or switch off (None).
    Tune(Option<usize>),
    /// Use a Stimpak (Aid).
    UseStimpak,
    /// Hold the carried weapon `i` (index into [`PipBoy::weapons`]).
    Equip(usize),
    /// Spend a skill point on skill `k` (index into the status's skills).
    AddSkill(usize),
    /// Use, equip or take off item `id` of NVForever's inventory (an [`InvRow`]).
    Item(u32),
    /// Make the quest of this name the active one (its targets on the compass).
    SetActiveQuest(String),
    /// Open the repair list of item `id`.
    Repair(u32),
    /// Repair the open list's item with its part `k`.
    RepairWith(usize),
    /// Open the mod list of weapon `id`.
    Mods(u32),
    /// Attach or remove the open mod list's row `k`.
    ModToggle(usize),
    /// Drop one unit of item `id`.
    Drop(u32),
    /// Assign item `id` to a quick-select hotkey slot.
    BindHotkey(u32),
}

/// An item of NVForever's inventory as the ITEMS pages list it (phase 5).
#[derive(Clone, Debug)]
pub struct InvRow {
    /// The ITEMS sub-tab: 0 weapons, 1 apparel, 2 aid, 3 misc, 4 ammo.
    pub tab: usize,
    pub id: u32,
    pub name: String,
    pub count: i32,
    pub equipped: bool,
    pub weight: f32,
    pub value: i32,
}

/// What the pages show, gathered by the caller.
pub struct Status<'a> {
    /// The player's name (the one typed in the opening).
    pub name: &'a str,
    pub health: f32,
    pub max_health: f32,
    pub kills: u32,
    pub hour: f32,
    pub location: &'a str,
    pub weapon: &'a str,
    pub damage: f32,
    pub mag: u32,
    pub clip: u32,
    pub reserve: u32,
    pub ammo: &'a str,
    /// Where the player is (for the maps and distances) and which way they look (radians
    /// anticlockwise from east).
    pub pos: Vec3,
    pub yaw: f32,
    pub stimpaks: u32,
    pub caps: u32,
    /// Rounds for other weapons.
    pub other_ammo: Vec<(String, u32)>,
    pub level: u32,
    pub xp: u32,
    /// Experience for the next level (None at the cap).
    pub next_xp: Option<u32>,
    pub special: &'a [u32],
    pub skills: &'a [(String, u32)],
    /// Skill points to spend.
    pub points: u32,
    /// What the player carries and the most they can (ITEMS' Wg), and the damage
    /// threshold of what they wear (ITEMS' DT).
    pub weight: (f32, f32),
    pub dt: f32,
    /// Action points now and at most (STATS' AP).
    pub ap: (f32, f32),
    /// The date and time as DATA's heading writes them ("10.25.81, 9:29").
    pub date: &'a str,
}

/// Something on the canvas that answers a touch.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Sub(usize),
    Row(usize),
    /// One of the Status page's CND, RAD, EFF.
    View(usize),
    Drop(u32),
    Hotkey(u32),
    /// One of the Status page's hints: 0 Stimpak, 1 Doctor's Bag, 2 RadAway, 3 Rad-X.
    Hint(usize),
    /// One of CND's body parts (the Stimpak's limb).
    Limb(usize),
}

pub struct PipBoy {
    pub open: bool,
    pub tab: Tab,
    /// The sub-tab picked in each tab.
    pub sub: [usize; 3],
    pub markers: Vec<MapMarker>,
    /// The map shown: the root of the worldspace the player is in (the caller's); its
    /// markers only are listed and travelled to.
    pub family: u32,
    pub found: Vec<bool>,
    /// Picked row of the page's list.
    sel: usize,
    /// The stations heard here (name, tuned), set by the caller each frame while open.
    pub radio: Vec<(String, bool)>,
    /// The weapons carried (name, held), set by the caller each frame while open.
    pub weapons: Vec<(String, bool)>,
    /// The quests (name, objectives shown with whether done, completed), set by the caller
    /// each frame while open (NVForever's game layer).
    pub quests: Vec<(String, Vec<(String, bool)>, bool)>,
    /// NVForever's inventory, set by the caller each frame while open (empty without the
    /// game layer: the pages then show New Vitas's own counts).
    pub inv: Vec<InvRow>,
    /// NVForever's perks of the player and notes (name, text), set by the caller each frame
    /// while open.
    pub perks: Vec<String>,
    pub notes: Vec<(String, String)>,
    /// The STATS General page's figures (the caller's, each frame the page shows), and
    /// whether it shows the reputations (the original's first list) or the statistics.
    pub general: GeneralPage,
    pub general_reputations: bool,
    /// The selected item's picture and figures (the caller fills it from
    /// [`PipBoy::selected_item`]).
    pub card: Option<crate::menus::Card>,
    /// The quest the player made active (its name): its square filled, its targets on the
    /// compass; none, or one no longer running, is the first running one.
    pub active_quest: Option<String>,
    /// The repair list while open (over the ITEMS page), and a line for the page (a
    /// repair's result, why one cannot be made).
    pub repair: Option<RepairList>,
    pub msg: String,
    /// The limb CND's Stimpak goes to (0 head .. 5 right leg, as [`StatusPage::limbs`]):
    /// SELECT steps through them or a tap on one picks it; none spreads it over the body
    /// [NVForever aid.rs, `Game::ingest_on`].
    pub limb: Option<usize>,
    /// The mod list while open (over the ITEMS page), and whether the selected item takes
    /// mods (the caller's: the "Mod" hint).
    pub mods: Option<ModList>,
    pub moddable: bool,
    /// The STATS Status page's figures (the caller's, each frame the page shows).
    pub status_page: StatusPage,
    /// The selected S.P.E.C.I.A.L., skill or perk's picture and description (the caller
    /// fills it from [`PipBoy::selected_stat`]).
    pub stat: Option<(Option<usize>, String)>,
    /// Seconds the radio's trace has run (it moves while a station plays).
    wave: f32,
    pub map: Option<WorldMap>,
    /// Where the local and the world map look once a finger moved them (none: the local
    /// map on the player, the world map all of it); and where each was drawn last.
    local_view: Option<MapView>,
    world_view: Option<MapView>,
    drawn_view: [Option<MapView>; 2],
    pub art: Art,
    /// Touch zones of the last drawn page (canvas rectangles).
    hits: Vec<([f32; 4], Hit)>,
}

fn tab_index(t: Tab) -> usize {
    TABS.iter().position(|x| x.0 == t).unwrap_or(0)
}

impl PipBoy {
    /// From the worldspace's map markers (name, position); the same name at the same spot
    /// once.
    pub fn new(places: &[(String, Vec3)]) -> PipBoy {
        // The main worldspace of the current game (@GP02).
        let main = nvv_cooked::game_profile::current().main_world();
        let mut markers: Vec<MapMarker> = Vec::new();
        for (name, pos) in places {
            let name = name.trim();
            if name.is_empty() || markers.iter().any(|m| m.name == name && m.pos.distance(*pos) < 10.0) {
                continue;
            }
            markers.push(MapMarker { name: name.to_string(), pos: *pos, world: main, map: *pos, root: main, kind: 0 });
        }
        markers.sort_by(|a, b| a.name.cmp(&b.name));
        let found = vec![false; markers.len()];
        PipBoy { open: false, tab: Tab::Stats, sub: [0, 0, 1], markers, family: main, found, sel: 0, radio: Vec::new(), weapons: Vec::new(), quests: Vec::new(), inv: Vec::new(), perks: Vec::new(), notes: Vec::new(), general: GeneralPage::default(), general_reputations: nvv_cooked::game_profile::current() == nvv_cooked::game_profile::Game::Fnv, card: None, active_quest: None, repair: None, msg: String::new(), limb: None, mods: None, moddable: false, status_page: StatusPage::default(), stat: None, wave: 0.0, map: None, local_view: None, world_view: None, drawn_view: [None; 2], art: Art::default(), hits: Vec::new() }
    }

    /// Marks the markers within [`DISCOVER`] of `pos` (horizontally) found; returns the
    /// names newly found.
    pub fn discover(&mut self, world: u32, pos: Vec3) -> Vec<String> {
        self.discover_markers(world, pos).into_iter().map(|i| self.markers[i].name.clone()).collect()
    }

    pub fn discover_markers(&mut self, world: u32, pos: Vec3) -> Vec<usize> {
        let mut new = Vec::new();
        for (i, (m, f)) in self.markers.iter().zip(self.found.iter_mut()).enumerate() {
            if !*f && m.world == world && m.pos.truncate().distance(pos.truncate()) < DISCOVER {
                *f = true;
                new.push(i);
            }
        }
        new
    }

    /// The markers' types from `places_types.txt` (`x y type` lines), matched by place.
    pub fn set_kinds(&mut self, text: &str) {
        let kinds: Vec<(f32, f32, u8)> = text.lines().filter_map(|l| {
            let v: Vec<&str> = l.split_whitespace().collect();
            Some((v.first()?.parse().ok()?, v.get(1)?.parse().ok()?, v.get(2)?.parse().ok()?))
        }).collect();
        for m in &mut self.markers {
            if let Some(k) = kinds.iter().find(|k| (k.0 - m.pos.x).abs() < 2.0 && (k.1 - m.pos.y).abs() < 2.0) {
                m.kind = k.2.min(14);
            }
        }
    }

    /// Adds the map markers of the Mojave's child worldspaces (name, worldspace, position,
    /// where it is on the Mojave's map); the list stays in name order.
    pub fn add_markers(&mut self, more: &[(String, u32, u32, Vec3, Vec3)]) {
        for (name, world, root, pos, map) in more {
            let name = name.trim();
            if name.is_empty() || self.markers.iter().any(|m| m.name == name && m.world == *world && m.pos.distance(*pos) < 10.0) {
                continue;
            }
            self.markers.push(MapMarker { name: name.to_string(), pos: *pos, world: *world, map: *map, root: *root, kind: 0 });
            self.found.push(false);
        }
        let mut both: Vec<(MapMarker, bool)> = self.markers.drain(..).zip(self.found.drain(..)).collect();
        both.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        for (m, f) in both {
            self.markers.push(m);
            self.found.push(f);
        }
    }

    /// The found markers' indices, in list order.
    pub fn list(&self) -> Vec<usize> {
        (0..self.markers.len()).filter(|&i| self.found[i] && self.markers[i].root == self.family).collect()
    }

    pub fn found_count(&self) -> usize {
        self.found.iter().filter(|f| **f).count()
    }

    /// The found markers as rounded positions (for the saved game).
    pub fn found_keys(&self) -> Vec<(i32, i32)> {
        self.list().iter().map(|&i| (self.markers[i].pos.x.round() as i32, self.markers[i].pos.y.round() as i32)).collect()
    }

    /// Restores the markers found in this saved game.
    pub fn set_found(&mut self, keys: &[(i32, i32)]) {
        for (m, f) in self.markers.iter().zip(self.found.iter_mut()) {
            let k = (m.pos.x.round() as i32, m.pos.y.round() as i32);
            *f = keys.contains(&k);
        }
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
        // The local map comes back on the player each time the Pip-Boy is raised.
        if self.open {
            self.local_view = None;
        }
    }

    /// Whether a map page shows now (and which: true for the local map).
    pub fn on_map(&self) -> Option<bool> {
        if !self.open || self.repair.is_some() || self.mods.is_some() || self.map.is_none() {
            return None;
        }
        match self.page() {
            (Tab::Data, 0) => Some(true),
            (Tab::Data, 1) => Some(false),
            _ => None,
        }
    }

    fn view_mut(&mut self, local: bool) -> Option<MapView> {
        let v = if local { self.local_view } else { self.world_view };
        v.or(self.drawn_view[local as usize])
    }

    /// A finger dragged the map by (`dx`, `dy`) canvas points.
    pub fn map_drag(&mut self, local: bool, dx: f32, dy: f32) {
        if let Some(v) = self.view_mut(local) {
            let v = Some(v.dragged(dx, dy));
            if local {
                self.local_view = v;
            } else {
                self.world_view = v;
            }
        }
    }

    /// Two fingers pinched the map `factor` times (spread: more than 1) about `at`.
    pub fn map_pinch(&mut self, local: bool, factor: f32, at: (f32, f32)) {
        if let Some(v) = self.view_mut(local) {
            let v = Some(v.pinched(factor, at));
            if local {
                self.local_view = v;
            } else {
                self.world_view = v;
            }
        }
    }

    /// The sub-tab shown.
    pub fn page(&self) -> (Tab, usize) {
        (self.tab, self.sub[tab_index(self.tab)])
    }

    /// Goes to tab `t` (the device's buttons).
    pub fn set_tab(&mut self, t: Tab) {
        if self.tab != t {
            self.tab = t;
            self.sel = 0;
        }
    }

    fn set_sub(&mut self, k: usize) {
        let i = tab_index(self.tab);
        if self.sub[i] != k {
            self.sub[i] = k.min(4);
            self.sel = 0;
        }
    }

    /// NVForever's items of the ITEMS page shown.
    fn inv_rows(&self) -> Vec<&InvRow> {
        let (t, k) = self.page();
        if t != Tab::Items {
            return Vec::new();
        }
        self.inv.iter().filter(|r| r.tab == k).collect()
    }

    /// Rows of the page's list (for picking).
    /// The General page's rows: the reputations or the statistics.
    fn general_rows(&self) -> usize {
        if self.general_reputations {
            self.general.reputations.len()
        } else {
            self.general.stats.len()
        }
    }

    /// Show the General page's other list.
    pub fn switch_general(&mut self) {
        self.general_reputations = !self.general_reputations;
        self.sel = 0;
    }

    /// The Status page's views now: three, six in Hardcore.
    fn status_views(&self) -> usize {
        if self.status_page.hardcore {
            STATUS_VIEWS.len()
        } else {
            3
        }
    }

    /// Use the Status hint's item `k` (0 Stimpak, 1 Doctor's Bag, 2 RadAway, 3 Rad-X), or say there
    /// is none.
    fn hint_item(&mut self, k: usize) -> Action {
        let s = &self.status_page;
        match s.items[k] {
            Some(id) if s.counts[k] > 0 => Action::Item(id),
            _ => {
                self.msg = format!("No {}", s.names[k]);
                Action::None
            }
        }
    }

    /// The active quest's place in the Quests list: the one chosen while it runs, else the
    /// first running one.
    pub fn active_index(&self) -> Option<usize> {
        self.active_quest
            .as_deref()
            .and_then(|a| self.quests.iter().position(|q| !q.2 && q.0 == a))
            .or_else(|| self.quests.iter().position(|q| !q.2))
    }

    /// The S.P.E.C.I.A.L., skill or perk the STATS lists have selected, as the record kind
    /// and name its picture and description go by (`AVIF` or `PERK`, the name without a
    /// rank); `skills` the Skills page's names.
    pub fn selected_stat(&self, skills: &[(String, u32)]) -> Option<(&'static str, String)> {
        if !self.open || self.page().0 != Tab::Stats {
            return None;
        }
        match self.page().1 {
            1 => SPECIAL.get(self.sel.min(SPECIAL.len() - 1)).map(|n| ("AVIF", n.to_string())),
            2 => skills.get(self.sel.min(skills.len().checked_sub(1)?)).map(|(n, _)| ("AVIF", n.clone())),
            3 => {
                let p = self.perks.get(self.sel.min(self.perks.len().checked_sub(1)?))?;
                // "Name (2)": the rank goes.
                let name = match p.rfind(" (") {
                    Some(i) if p.ends_with(')') && p[i + 2..p.len() - 1].chars().all(|c| c.is_ascii_digit()) => &p[..i],
                    _ => p.as_str(),
                };
                Some(("PERK", name.to_string()))
            }
            4 if self.general_reputations => {
                let r = &self.general.reputations;
                r.get(self.sel.min(r.len().checked_sub(1)?)).map(|r| ("REPU", r.name.clone()))
            }
            4 => self.general.karma.as_ref().map(|k| ("KARMA", k.picture.clone())),
            _ => None,
        }
    }

    /// The item the ITEMS list has selected, when it shows the inventory.
    /// The row picked on the page shown.
    pub fn selection(&self) -> usize {
        self.sel
    }

    pub fn selected_item(&self) -> Option<u32> {
        if !self.open || self.page().0 != Tab::Items {
            return None;
        }
        let items = self.inv_rows();
        items.get(self.sel.min(items.len().checked_sub(1)?)).map(|r| r.id)
    }

    fn rows(&self) -> usize {
        if self.page().0 == Tab::Items && !self.inv.is_empty() {
            return self.inv_rows().len();
        }
        match self.page() {
            (Tab::Data, 1) => self.list().len(),
            (Tab::Data, 4) => self.radio.len(),
            (Tab::Data, 2) => self.quests.len(),
            (Tab::Stats, 0) => self.status_views(),
            (Tab::Stats, 4) => self.general_rows(),
            (Tab::Stats, 1) => 7,
            (Tab::Stats, 2) => 13,
            (Tab::Stats, 3) => self.perks.len(),
            (Tab::Data, 3) => self.notes.len(),
            (Tab::Items, 0) => self.weapons.len().max(1),
            (Tab::Items, 2) => 1,
            _ => 0,
        }
    }

    /// What the picked row does.
    fn accept(&mut self) -> Action {
        if self.page().0 == Tab::Items && !self.inv.is_empty() {
            return self.inv_rows().get(self.sel).map_or(Action::None, |r| Action::Item(r.id));
        }
        match self.page() {
            (Tab::Data, 1) => match self.list().get(self.sel) {
                Some(&i) => {
                    self.open = false;
                    Action::Travel(i)
                }
                None => Action::None,
            },
            (Tab::Data, 4) => match self.radio.get(self.sel) {
                Some((_, on)) => Action::Tune(if *on { None } else { Some(self.sel) }),
                None => Action::None,
            },
            (Tab::Data, 2) => match self.quests.get(self.sel) {
                // A running quest becomes the active one [NVForever pipboy.md §5.3: "a click
                // or Enter on a running quest makes it active"].
                Some((name, _, false)) => {
                    self.active_quest = Some(name.clone());
                    Action::SetActiveQuest(name.clone())
                }
                _ => Action::None,
            },
            (Tab::Items, 2) => Action::UseStimpak,
            // Status: CND's Stimpak, RAD's RadAway [NVForever pipboy.md: the hints, "On
            // RAD, keyboard A and controller A/Cross both belong to RadAway"].
            (Tab::Stats, 0) => match self.sel {
                0 => Action::UseStimpak,
                1 => self.hint_item(2),
                _ => Action::None,
            },
            (Tab::Stats, 2) => Action::AddSkill(self.sel),
            (Tab::Items, 0) if self.sel < self.weapons.len() => Action::Equip(self.sel),
            _ => Action::None,
        }
    }

    /// One frame of buttons while open.
    pub fn input(&mut self, b: Buttons) -> Action {
        // The mod list takes the buttons while open: UP/DOWN the mod, CROSS attaches or
        // removes it, CIRCLE goes back to the ITEMS page.
        if let Some(m) = self.mods.as_mut() {
            if b.close {
                self.mods = None;
                return Action::None;
            }
            let n = m.rows.len().max(1);
            if b.up {
                m.sel = (m.sel + n - 1) % n;
            }
            if b.down {
                m.sel = (m.sel + 1) % n;
            }
            m.sel = m.sel.min(n - 1);
            return if b.accept && !m.rows.is_empty() { Action::ModToggle(m.sel) } else { Action::None };
        }
        if b.select && self.page() == (Tab::Stats, 0) && self.sel == 0 {
            self.limb = match self.limb {
                None => Some(0),
                Some(k) if k + 1 < LIMB_NAMES.len() => Some(k + 1),
                Some(_) => None,
            };
            return Action::None;
        }
        if b.select && self.page().0 == Tab::Items && !self.inv.is_empty() {
            if let Some(r) = self.inv_rows().get(self.sel) {
                if r.tab == 0 {
                    return Action::Mods(r.id);
                }
            }
        }
        if self.page().0 == Tab::Items && self.repair.is_none() && self.mods.is_none() && !self.inv.is_empty() {
            if let Some(r) = self.inv_rows().get(self.sel).copied() {
                if b.drop_item {
                    return Action::Drop(r.id);
                }
                if b.hotkey_bind && r.tab <= 2 {
                    return Action::BindHotkey(r.id);
                }
            }
        }
        // The repair list takes the buttons while open: UP/DOWN the part, CROSS repairs,
        // CIRCLE goes back to the ITEMS page.
        if let Some(r) = self.repair.as_mut() {
            if b.close {
                self.repair = None;
                return Action::None;
            }
            let n = r.parts.len().max(1);
            if b.up {
                r.sel = (r.sel + n - 1) % n;
            }
            if b.down {
                r.sel = (r.sel + 1) % n;
            }
            r.sel = r.sel.min(n - 1);
            return if b.accept && !r.parts.is_empty() { Action::RepairWith(r.sel) } else { Action::None };
        }
        if b.tab_left || b.tab_right || b.sub_left || b.sub_right {
            self.msg.clear();
        }
        if b.square && self.page() == (Tab::Stats, 0) && self.sel == 0 {
            return self.hint_item(1);
        }
        // RAD's Rad-X: the original's hint "Rad-X X)" under RadAway [NVForever pipboy.md,
        // the hints; controller.md: "RAD view: RadAway A, Rad-X X"]; on the Vita the
        // CROSS is RadAway, so Rad-X takes the SQUARE, as the Doctor's Bag does on CND.
        if b.square && self.page() == (Tab::Stats, 0) && self.sel == 1 {
            return self.hint_item(3);
        }
        if b.square && self.page() == (Tab::Stats, 4) {
            self.switch_general();
            return Action::None;
        }
        if b.square && self.page().0 == Tab::Items && !self.inv.is_empty() {
            if let Some(r) = self.inv_rows().get(self.sel) {
                if r.tab <= 1 {
                    return Action::Repair(r.id);
                }
            }
        }
        if b.close {
            self.open = false;
            return Action::Close;
        }
        let k = tab_index(self.tab);
        if b.tab_left {
            self.set_tab(TABS[(k + TABS.len() - 1) % TABS.len()].0);
        }
        if b.tab_right {
            self.set_tab(TABS[(k + 1) % TABS.len()].0);
        }
        let s = self.page().1;
        if b.sub_left {
            self.set_sub((s + 4) % 5);
        }
        if b.sub_right {
            self.set_sub((s + 1) % 5);
        }
        let n = self.rows();
        if n > 0 {
            if b.up {
                self.sel = (self.sel + n - 1) % n;
            }
            if b.down {
                self.sel = (self.sel + 1) % n;
            }
            self.sel = self.sel.min(n - 1);
        }
        if b.accept {
            return self.accept();
        }
        Action::None
    }

    /// A touch at `(x, y)` on the canvas: a sub-tab goes there; a row is picked, and used when
    /// it is already the picked one.
    pub fn touch(&mut self, x: f32, y: f32) -> Action {
        let hit = self.hits.iter().find(|(r, _)| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]).map(|h| h.1);
        // The repair list: a part is picked, and repairs with when it is already picked; a
        // sub-tab closes the list.
        if let Some(r) = self.repair.as_mut() {
            match hit {
                Some(Hit::Row(i)) if i < r.parts.len() => {
                    if r.sel == i {
                        return Action::RepairWith(i);
                    }
                    r.sel = i;
                    return Action::None;
                }
                Some(Hit::Sub(_)) => self.repair = None,
                _ => return Action::None,
            }
        }
        match hit {
            Some(Hit::Sub(k)) => {
                self.set_sub(k);
                Action::None
            }
            Some(Hit::View(k)) => {
                self.sel = k;
                Action::None
            }
            Some(Hit::Drop(id)) => Action::Drop(id),
            Some(Hit::Hotkey(id)) => Action::BindHotkey(id),
            Some(Hit::Hint(0)) => Action::UseStimpak,
            Some(Hit::Limb(k)) => {
                self.limb = if self.limb == Some(k) { None } else { Some(k) };
                Action::None
            }
            Some(Hit::Hint(k)) => self.hint_item(k),
            Some(Hit::Row(i)) => {
                if self.sel == i {
                    self.accept()
                } else {
                    self.sel = i;
                    Action::None
                }
            }
            None => Action::None,
        }
    }

    /// Draws the canvas (1024 × 768) into `ui`'s queue; the caller draws the queue into the
    /// screen texture (`Ui::draw_to(.., 1024, 768, ..)`).
    pub fn draw(&mut self, ui: &mut Ui, st: &Status) {
        self.hits.clear();
        let (w, h) = CANVAS;
        match self.art.background {
            Some(t) => ui.image(t, 0.0, 0.0, w, h, [0.0, 0.0, 1.0, 1.0], [AMBER[0], AMBER[1], AMBER[2], 0.35]),
            None => ui.rect(0.0, 0.0, w, h, [0.05, 0.035, 0.01, 1.0]),
        }
        self.headline(ui, st);
        match self.page() {
            (Tab::Stats, 0) => self.status(ui, st),
            (Tab::Stats, 1) => {
                let rows: Vec<(String, String)> = SPECIAL.iter().enumerate().map(|(k, n)| (n.to_string(), st.special.get(k).map_or("-".into(), |v| v.to_string()))).collect();
                self.list_page(ui, &rows);
                self.stat_panel(ui);
            }
            (Tab::Stats, 2) => {
                // One list, as the original's, scrolled to the selection; the picture and
                // the description beside it.
                let rows: Vec<(String, String)> = st.skills.iter().map(|(n, v)| (n.clone(), v.to_string())).collect();
                self.list_page(ui, &rows);
                self.stat_panel(ui);
                if st.points > 0 {
                    ui.text(3, 75.0, 600.0, HEAD * 0.8, AMBER, Align::Left, &format!("Skill points: {} (X adds one)", st.points));
                }
            }
            (Tab::Stats, 3) => {
                if self.perks.is_empty() {
                    self.plain_rows(ui, &[("No perks yet".to_string(), String::new())]);
                } else {
                    let rows: Vec<(String, String)> = self.perks.iter().map(|p| (p.clone(), String::new())).collect();
                    self.list_page(ui, &rows);
                    self.stat_panel(ui);
                }
            }
            (Tab::Data, 3) => {
                if self.notes.is_empty() {
                    self.plain_rows(ui, &[("No notes".to_string(), String::new())]);
                } else {
                    let rows: Vec<(String, Option<bool>, bool)> = self.notes.iter().map(|n| (n.0.clone(), Some(false), false)).collect();
                    self.mark_list(ui, &rows);
                    // The picked note's text, at the right.
                    let sel = self.sel.min(self.notes.len() - 1);
                    let text = self.notes[sel].1.clone();
                    right_text(ui, &[(text, None)]);
                }
            }
            (Tab::Stats, 4) => self.general_page(ui),
            (Tab::Items, _) if !self.inv.is_empty() => {
                let items = self.inv_rows();
                if items.is_empty() {
                    self.plain_rows(ui, &[("Nothing".to_string(), String::new())]);
                } else {
                    // "Name (count)", a filled square before what is worn or held
                    // [NVForever pipboy.md §5].
                    let rows: Vec<(String, bool)> = items.iter().map(|r| (if r.count > 1 { format!("{} ({})", r.name, r.count) } else { r.name.clone() }, r.equipped)).collect();
                    let sel = self.sel.min(items.len() - 1);
                    let it = items[sel];
                    let (it_id, it_tab) = (it.id, it.tab);
                    let fallback = vec![("WG".to_string(), format!("{:.1}", it.weight)), ("VAL".to_string(), it.value.to_string()), ("Count".to_string(), it.count.to_string())];
                    match (&self.repair, &self.mods) {
                        (_, Some(m)) => {
                            let m = m.clone();
                            self.mods_page(ui, &m);
                        }
                        (Some(r), None) => {
                            let r = r.clone();
                            self.repair_page(ui, &r);
                        }
                        (None, None) => {
                            self.item_list(ui, &rows);
                            match &self.card {
                                Some(c) => self.item_card(ui, c),
                                None => self.detail(ui, &fallback),
                            }
                            // The Maintain, Mod, Drop and Hotkey hints at the top right as the original has them,
                            // the word before its key (placed right-to-left with exact touch zones).
                            let scale = HEAD * 0.72;
                            let mut hints: Vec<(String, Option<Hit>)> = Vec::new();
                            if it_tab <= 2 {
                                hints.push(("Hotkey START)".into(), Some(Hit::Hotkey(it_id))));
                            }
                            hints.push(("Drop /\\)".into(), Some(Hit::Drop(it_id))));
                            if it_tab <= 1 {
                                if it_tab == 0 && self.moddable {
                                    hints.push(("Mod SELECT)".into(), None));
                                }
                                if let Some(c) = self.card.as_ref().and_then(|c| c.condition) {
                                    let word = if c >= if it_tab == 0 { 0.75 } else { 0.5 } { "Maintain" } else { "Repair" };
                                    hints.push((format!("{word} [])"), None));
                                }
                            }
                            let mut rx = 905.0;
                            let gap = 22.0;
                            for (text, hit) in hints.into_iter().rev() {
                                let tw = ui.measure(3, scale, &text).max(36.0);
                                ui.text(3, rx, 96.0, scale, AMBER, Align::Right, &text);
                                if let Some(h) = hit {
                                    self.hits.push(([rx - tw - 8.0, 88.0, tw + 16.0, 40.0], h));
                                }
                                rx -= tw + gap;
                            }
                        }
                    }
                    if !self.msg.is_empty() {
                        ui.text(3, 75.0, 598.0, HEAD * 0.75, AMBER, Align::Left, &self.msg);
                    }
                }
            }
            (Tab::Items, 0) => {
                let rows: Vec<(String, String)> = if self.weapons.is_empty() {
                    vec![(st.weapon.to_string(), String::new())]
                } else {
                    self.weapons.iter().map(|(n, held)| (n.clone(), if *held { "held".to_string() } else { String::new() })).collect()
                };
                self.list_page(ui, &rows);
                let rows = vec![
                    ("DAM".to_string(), format!("{:.0}", st.damage)),
                    ("Magazine".to_string(), format!("{}/{}", st.mag, st.clip)),
                    ("Ammo".to_string(), format!("{} ({})", if st.ammo.is_empty() { "-" } else { st.ammo }, st.mag + st.reserve)),
                ];
                self.detail(ui, &rows);
            }
            (Tab::Items, 2) => {
                self.list_page(ui, &[(format!("Stimpak ({})", st.stimpaks), String::new())]);
                self.detail(ui, &[("Effect".to_string(), "+30 HP over 6 s".to_string()), ("Use".to_string(), "X / tap again".to_string())]);
            }
            (Tab::Items, 3) => self.plain_rows(ui, &[("Caps".to_string(), st.caps.to_string())]),
            (Tab::Items, 4) => {
                let mut rows = vec![(format!("{} Round", if st.ammo.is_empty() { "Pistol" } else { st.ammo }), (st.mag + st.reserve).to_string())];
                rows.extend(st.other_ammo.iter().map(|(k, n)| (format!("{} Round", k.replace('_', " ")), n.to_string())));
                self.plain_rows(ui, &rows);
            }
            (Tab::Data, 0) => self.map_page(ui, st, true),
            (Tab::Data, 1) => self.map_page(ui, st, false),
            (Tab::Data, 2) => {
                if self.quests.is_empty() {
                    self.plain_rows(ui, &[("No quests".to_string(), String::new())]);
                } else {
                    // The active quest's square filled (the one the player chose, else the
                    // first running one), done quests at half strength [NVForever pipboy.md
                    // §5.3].
                    let active = self.active_index();
                    let rows: Vec<(String, Option<bool>, bool)> = self.quests.iter().enumerate().map(|(k, (n, _, done))| (n.clone(), Some(Some(k) == active), *done)).collect();
                    self.mark_list(ui, &rows);
                    // The selected quest's objectives at the right, each behind a square:
                    // those to do first, done ones filled and dimmer.
                    let sel = self.sel.min(self.quests.len() - 1);
                    let mut objectives: Vec<(String, Option<bool>)> = self.quests[sel].1.iter().filter(|o| !o.1).map(|o| (o.0.clone(), Some(false))).collect();
                    objectives.extend(self.quests[sel].1.iter().filter(|o| o.1).map(|o| (o.0.clone(), Some(true))));
                    right_text(ui, &objectives);
                }
            }
            (Tab::Data, 4) => {
                let rows: Vec<(String, Option<bool>, bool)> = self.radio.iter().map(|(n, on)| (n.clone(), Some(*on), false)).collect();
                if rows.is_empty() {
                    self.plain_rows(ui, &[("No signal".to_string(), String::new())]);
                } else {
                    self.mark_list(ui, &rows);
                }
                self.wave += 1.0 / 30.0;
                let playing = self.radio.iter().any(|r| r.1);
                radio_panel(ui, playing, self.wave);
            }
            _ => self.plain_rows(ui, &[("None".to_string(), String::new())]),
        }
        self.bottom_bar(ui);
        if let Some(t) = self.art.scanlines {
            ui.image(t, 0.0, 0.0, w, h, [0.0, 0.0, 1.0, h / 4.0 / 64.0], [0.0, 0.0, 0.0, 0.18]);
        }
    }

    /// The headline: the tab's title and its figures (STATS: LVL, HP, AP, XP; ITEMS: Wg, HP,
    /// DT, Caps; DATA: the place and the time), as `stats_menu.xml` places them.
    fn headline(&self, ui: &mut Ui, st: &Status) {
        let y = 50.0;
        let line = |ui: &mut Ui, x: f32, w: f32| ui.rect(x, y + 34.0, w, 3.0, AMBER);
        line(ui, 50.0, 60.0);
        ui.rect(50.0, y + 34.0, 3.0, 22.0, AMBER);
        ui.text(1, 120.0, y + 8.0, 1.0, AMBER, Align::Left, TABS[tab_index(self.tab)].1);
        let boxes: Vec<(f32, f32, String)> = match self.tab {
            // The game's boxes (x 270, 380, 545, 690), widened for the larger figures.
            Tab::Stats => vec![
                (230.0, 110.0, format!("LVL {}", st.level)),
                (350.0, 205.0, format!("HP {:.0}/{:.0}", st.health, st.max_health)),
                (565.0, 135.0, format!("AP {:.0}/{:.0}", st.ap.0, st.ap.1)),
                (710.0, 195.0, st.next_xp.map_or(format!("XP {}", st.xp), |n| format!("XP {}/{n}", st.xp))),
            ],
            // The game's boxes (Wg 215, HP 380, DT 545, Caps 665), moved for the larger figures.
            Tab::Items => vec![
                (225.0, 160.0, format!("Wg {}/{}", st.weight.0.floor() as i32, st.weight.1.round() as i32)),
                (395.0, 160.0, format!("HP {:.0}/{:.0}", st.health, st.max_health)),
                (565.0, 120.0, format!("DT {:.1}", st.dt)),
                (695.0, 210.0, format!("Caps {}", st.caps)),
            ],
            // The place right-aligned at 630, the date and time at 855 [documented:
            // map_menu.xml; NVForever pipboy.md §5.3].
            Tab::Data => vec![(230.0, 400.0, st.location.to_string()), (640.0, 265.0, if st.date.is_empty() { format!("{}:{:02}", st.hour as u32, (st.hour.fract() * 60.0) as u32) } else { st.date.to_string() })],
        };
        for (x, w, text) in boxes {
            line(ui, x, w);
            ui.rect(x + w - 3.0, y + 8.0, 3.0, 29.0, AMBER);
            ui.text(3, x + w - 10.0, y + 12.0, FIGURES, AMBER, Align::Right, &text);
        }
    }

    /// The bottom tab bar: a line and the five sub-tabs, the one shown in a box.
    fn bottom_bar(&mut self, ui: &mut Ui) {
        // Higher than the game's (the curved glass hides the canvas's bottom rows here).
        let (y, x0, x1) = (640.0, 50.0, 905.0);
        ui.rect(x0, y + 40.0, x1 - x0, 3.0, AMBER);
        ui.rect(x0, y - 10.0, 3.0, 53.0, AMBER);
        ui.rect(x1 - 3.0, y - 10.0, 3.0, 53.0, AMBER);
        let names = subtabs(self.tab);
        let step = (x1 - x0) / 5.0;
        let shown = self.page().1;
        for (k, n) in names.iter().enumerate() {
            let cx = x0 + step * (k as f32 + 0.5);
            let tw = ui.measure(3, TAB, n) + 16.0;
            if k == shown {
                ui.rect(cx - tw * 0.5, y, tw, 40.0, [0.05, 0.03, 0.0, 1.0]);
                for (rx, ry, rw, rh) in [(cx - tw * 0.5, y, tw, 3.0), (cx - tw * 0.5, y + 37.0, tw, 3.0), (cx - tw * 0.5, y, 3.0, 40.0), (cx + tw * 0.5 - 3.0, y, 3.0, 40.0)] {
                    ui.rect(rx, ry, rw, rh, AMBER);
                }
            }
            ui.text(3, cx, y + 8.0, TAB, if k == shown { AMBER } else { DIM }, Align::Center, n);
            self.hits.push(([cx - step * 0.5, y - 10.0, step, 60.0], Hit::Sub(k)));
        }
    }

    /// A list of rows (name, value) with the picked one highlighted; touchable.
    fn list_page(&mut self, ui: &mut Ui, rows: &[(String, String)]) {
        let sel = self.sel.min(rows.len().saturating_sub(1));
        let start = if sel >= ROWS { sel + 1 - ROWS } else { 0 };
        for (k, (name, value)) in rows.iter().enumerate().skip(start).take(ROWS) {
            let y = LIST_TOP + (k - start) as f32 * ROW_H;
            if k == sel {
                highlight(ui, 60.0, y - 4.0, 520.0, ROW_H - 4.0);
            }
            ui.text(3, 75.0, y, BODY, AMBER, Align::Left, name);
            ui.text(3, 565.0, y, BODY, AMBER, Align::Right, value);
            self.hits.push(([60.0, y - 4.0, 845.0, ROW_H], Hit::Row(k)));
        }        scroll_arrows(ui, start, rows.len());
    }

    /// The ITEMS list: the names (cut to the list's width), the filled square of what is
    /// worn or held, the selected row boxed; touchable.
    fn item_list(&mut self, ui: &mut Ui, rows: &[(String, bool)]) {
        let sel = self.sel.min(rows.len().saturating_sub(1));
        let start = if sel >= ROWS { sel + 1 - ROWS } else { 0 };
        let room = 440.0;
        for (k, (name, worn)) in rows.iter().enumerate().skip(start).take(ROWS) {
            let y = LIST_TOP + (k - start) as f32 * ROW_H;
            if k == sel {
                highlight(ui, 60.0, y - 4.0, 485.0, ROW_H - 4.0);
            }
            if *worn {
                ui.rect(68.0, y + 12.0, 18.0, 18.0, AMBER);
            }
            let mut shown = name.clone();
            if ui.measure(3, BODY, &shown) > room {
                while !shown.is_empty() && ui.measure(3, BODY, &format!("{shown}...")) > room {
                    shown.pop();
                }
                shown = format!("{}...", shown.trim_end());
            }
            ui.text(3, 95.0, y, BODY, AMBER, Align::Left, &shown);
            self.hits.push(([60.0, y - 4.0, 845.0, ROW_H], Hit::Row(k)));
        }        scroll_arrows(ui, start, rows.len());
    }

    /// The selected item's picture (the game's `IM_ItemIcon`, the top of the right half)
    /// and its figures under it: cards a third of the room wide (a line along each one's
    /// top, one fading down its right side, the title at the left and the value at the
    /// right), STR over VAL, the condition's bar and the ammunition in the second row
    /// [NVForever pipboy.md §5: `inventory_menu.xml`, `item_stats_display.xml`], drawn
    /// larger for the Vita's screen.
    fn item_card(&self, ui: &mut Ui, card: &crate::menus::Card) {
        if let Some(t) = card.icon {
            ui.image(t, 625.0, 135.0, 255.0, 255.0, [0.0, 0.0, 1.0, 1.0], AMBER);
        }
        let (x0, y0, w, h) = (555.0, 420.0, 350.0 / 3.0, 52.0);
        let frame = |ui: &mut Ui, x: f32, y: f32, ww: f32| {
            ui.rect(x, y, ww - 4.0, 3.0, AMBER);
            for k in 0..6 {
                let a = 1.0 - k as f32 / 6.0;
                ui.rect(x + ww - 7.0, y + k as f32 * 7.0, 3.0, 7.0, [AMBER[0], AMBER[1], AMBER[2], a]);
            }
        };
        let s = FIGURES;
        for t in &card.tiles {
            let (x, y) = (x0 + w * f32::from(t.col), y0 + h * f32::from(t.row));
            frame(ui, x, y, w);
            ui.text(3, x + 5.0, y + 12.0, s, AMBER, Align::Left, &t.title);
            ui.text(3, x + w - 12.0, y + 12.0, s, AMBER, Align::Right, &t.value);
        }
        // The condition and the ammunition each have a whole row here (the original puts
        // them side by side in its second row): the larger words leave the bar no room.
        let mut y = y0 + h;
        if let Some(c) = card.condition {
            frame(ui, x0, y, w * 3.0);
            ui.text(3, x0 + 5.0, y + 12.0, s, AMBER, Align::Left, "CND");
            let (bx, by, bw, bh) = (x0 + 62.0, y + 15.0, w * 2.0, 22.0);
            ui.rect(bx, by, bw, bh, [AMBER[0], AMBER[1], AMBER[2], 0.25]);
            ui.rect(bx, by, bw * c.clamp(0.0, 1.0), bh, [AMBER[0] * 0.69, AMBER[1] * 0.69, AMBER[2] * 0.69, 1.0]);
            y += h;
        }
        if let Some(wide) = card.wide.as_deref().filter(|w| !w.is_empty()) {
            frame(ui, x0, y, w * 3.0);
            ui.text(3, x0 + 5.0, y + 12.0, s, AMBER, Align::Left, wide);
        }
    }

    /// A DATA list: each row's square (none, open or filled) at its left and its words,
    /// broken onto a second line when long (the row grows), dimmer when `dim`; scrolled to
    /// keep the selection whole in the list; touchable.
    fn mark_list(&mut self, ui: &mut Ui, rows: &[(String, Option<bool>, bool)]) {
        let scale = BODY * 0.8;
        let (x0, w) = (60.0, 485.0);
        let room = w - 55.0;
        let pitch = ROW_H * 0.75;
        let lines: Vec<Vec<String>> = rows
            .iter()
            .map(|(t, _, _)| {
                let mut l = crate::dialogue::wrap(ui, 3, scale, room, t);
                if l.len() > 2 {
                    l.truncate(2);
                    l[1].push_str("...");
                }
                if l.is_empty() {
                    l.push(String::new());
                }
                l
            })
            .collect();
        let heights: Vec<f32> = lines.iter().map(|l| ROW_H + pitch * (l.len() - 1) as f32).collect();
        let area = ROW_H * ROWS as f32;
        let sel = self.sel.min(rows.len().saturating_sub(1));
        let mut start = 0;
        while start < sel && heights[start..=sel].iter().sum::<f32>() > area {
            start += 1;
        }
        let mut y = LIST_TOP;
        for k in start..rows.len() {
            let h = heights[k];
            if y + h > LIST_TOP + area + 0.5 {
                break;
            }
            if k == sel {
                highlight(ui, x0, y - 4.0, w, h - 4.0);
            }
            let col = if rows[k].2 { DIM } else { AMBER };
            if let Some(filled) = rows[k].1 {
                square(ui, x0 + 10.0, y + 12.0, 20.0, filled, col);
            }
            for (i, l) in lines[k].iter().enumerate() {
                ui.text(3, x0 + 40.0, y + 4.0 + pitch * i as f32, scale, col, Align::Left, l);
            }
            self.hits.push(([x0, y - 4.0, w, h], Hit::Row(k)));
            y += h;
        }
    }

    /// The selected S.P.E.C.I.A.L., skill or perk beside the list: its picture, a line
    /// with a fading end, the description under it [documented: stats_menu.xml
    /// `stats_display_rect`; NVForever pipboy.md §5.1], drawn for the Vita's screen.
    fn stat_panel(&self, ui: &mut Ui) {
        let Some((icon, desc)) = &self.stat else { return };
        if let Some(t) = icon {
            ui.image(*t, 640.0, 105.0, 230.0, 230.0, [0.0, 0.0, 1.0, 1.0], AMBER);
        }
        let (x, y, w) = (600.0, 345.0, 305.0);
        ui.rect(x, y, w - 3.0, 3.0, AMBER);
        for k in 0..6 {
            ui.rect(x + w - 3.0, y + k as f32 * 7.0, 3.0, 7.0, [AMBER[0], AMBER[1], AMBER[2], 1.0 - k as f32 / 6.0]);
        }
        let scale = 1.05;
        let mut ty = y + 12.0;
        for para in desc.split('\n') {
            for l in crate::dialogue::wrap(ui, 3, scale, w - 20.0, para) {
                if ty > 610.0 {
                    return;
                }
                ui.text(3, x + 10.0, ty, scale, AMBER, Align::Left, &l);
                ty += 28.0;
            }
        }
    }

    /// The mod list: the weapon's name over its mods (a filled square before those on it,
    /// the carried count, what each does), the weapon's picture at the right, the hints.
    fn mods_page(&mut self, ui: &mut Ui, m: &ModList) {
        ui.text(3, 75.0, LIST_TOP - 6.0, HEAD * 0.9, AMBER, Align::Left, &format!("Mods: {}", m.name));
        let top = LIST_TOP + 42.0;
        let rows = ROWS - 1;
        let first = m.sel.saturating_sub(rows - 1);
        if m.rows.is_empty() {
            ui.text(3, 75.0, top, BODY * 0.8, DIM, Align::Left, "No mods carried for it");
        }
        for (k, r) in m.rows.iter().enumerate().skip(first).take(rows) {
            let y = top + (k - first) as f32 * ROW_H;
            if k == m.sel {
                highlight(ui, 60.0, y - 4.0, 485.0, ROW_H - 4.0);
            }
            if r.attached {
                ui.rect(68.0, y + 10.0, 16.0, 16.0, AMBER);
            }
            let label = if r.count > 1 { format!("{} ({})", r.name, r.count) } else { r.name.clone() };
            let (n, ns) = fitted(ui, &label, 420.0, BODY * 0.7);
            ui.text(3, 95.0, y, ns, AMBER, Align::Left, &n);
            if !r.effect.is_empty() {
                ui.text(3, 95.0, y + 28.0, HEAD * 0.65, DIM, Align::Left, &r.effect);
            }
            self.hits.push(([60.0, y - 4.0, 485.0, ROW_H], Hit::Row(k)));
        }
        if let Some(c) = &self.card {
            if let Some(t) = c.icon {
                ui.image(t, 640.0, 105.0, 230.0, 230.0, [0.0, 0.0, 1.0, 1.0], AMBER);
            }
        }
        if let Some(r) = m.rows.get(m.sel) {
            let (x, w) = (590.0, 300.0);
            for (k, l) in crate::dialogue::wrap(ui, 3, 1.05, w, if r.attached { "On the weapon: CROSS takes it off and gives it back." } else { "CROSS attaches it (the mod is used up)." }).iter().enumerate() {
                ui.text(3, x, 380.0 + k as f32 * 28.0, 1.05, AMBER, Align::Left, l);
            }
            if !r.effect.is_empty() {
                ui.text(3, x, 470.0, FIGURES * 1.1, AMBER, Align::Left, &r.effect);
            }
        }
        ui.text(3, 905.0, 598.0, HEAD * 0.75, DIM, Align::Right, "X) Attach / Remove   O) Back");
    }

    /// The repair list: the item's name and condition over the parts (name, count, a bar of
    /// its condition), the chosen part's result at the right (the condition before and
    /// after) under the item's picture, the hints.
    fn repair_page(&mut self, ui: &mut Ui, r: &RepairList) {
        let pct = |c: f32| format!("{}%", (c.clamp(0.0, 1.0) * 100.0).floor() as i32);
        ui.text(3, 75.0, LIST_TOP - 6.0, HEAD * 0.9, AMBER, Align::Left, &format!("Repair {} ({})", r.name, pct(r.condition)));
        let top = LIST_TOP + 42.0;
        let rows = ROWS - 1;
        let first = r.sel.saturating_sub(rows - 1);
        for (k, p) in r.parts.iter().enumerate().skip(first).take(rows) {
            let y = top + (k - first) as f32 * ROW_H;
            if k == r.sel {
                highlight(ui, 60.0, y - 4.0, 485.0, ROW_H - 4.0);
            }
            let label = if p.count > 1 { format!("{} ({})", p.name, p.count) } else { p.name.clone() };
            let mut shown = label.clone();
            if ui.measure(3, BODY * 0.8, &shown) > 330.0 {
                while !shown.is_empty() && ui.measure(3, BODY * 0.8, &format!("{shown}...")) > 330.0 {
                    shown.pop();
                }
                shown = format!("{}...", shown.trim_end());
            }
            ui.text(3, 75.0, y + 4.0, BODY * 0.8, AMBER, Align::Left, &shown);
            // The part's condition as a bar.
            ui.rect(430.0, y + 16.0, 100.0, 18.0, [AMBER[0], AMBER[1], AMBER[2], 0.25]);
            ui.rect(430.0, y + 16.0, 100.0 * p.condition.clamp(0.0, 1.0), 18.0, AMBER);
            self.hits.push(([60.0, y - 4.0, 485.0, ROW_H], Hit::Row(k)));
        }
        if let Some(c) = &self.card {
            if let Some(t) = c.icon {
                ui.image(t, 640.0, 105.0, 230.0, 230.0, [0.0, 0.0, 1.0, 1.0], AMBER);
            }
        }
        if let Some(p) = r.parts.get(r.sel) {
            // CND now, the arrow, CND after, with the gain.
            let (x, y) = (590.0, 380.0);
            ui.text(3, x, y, FIGURES * 1.1, AMBER, Align::Left, "CND");
            let bar = |ui: &mut Ui, yy: f32, c: f32| {
                ui.rect(x + 80.0, yy + 8.0, 200.0, 22.0, [AMBER[0], AMBER[1], AMBER[2], 0.25]);
                ui.rect(x + 80.0, yy + 8.0, 200.0 * c.clamp(0.0, 1.0), 22.0, AMBER);
            };
            bar(ui, y, r.condition);
            ui.text(3, x + 300.0, y, FIGURES, AMBER, Align::Left, &pct(r.condition));
            ui.text(3, x + 180.0, y + 46.0, FIGURES * 1.2, AMBER, Align::Center, "v");
            bar(ui, y + 92.0, p.after);
            ui.text(3, x, y + 92.0, FIGURES * 1.1, AMBER, Align::Left, "CND");
            ui.text(3, x + 300.0, y + 92.0, FIGURES, AMBER, Align::Left, &pct(p.after));
            let gain = ((p.after - r.condition) * 100.0).floor() as i32;
            ui.text(3, x + 180.0, y + 140.0, FIGURES * 1.1, AMBER, Align::Center, &format!("+{gain}%"));
        }
        ui.text(3, 905.0, 598.0, HEAD * 0.75, DIM, Align::Right, "X) Repair   O) Back");
    }

    /// Rows that are only shown (no picking).
    fn plain_rows(&self, ui: &mut Ui, rows: &[(String, String)]) {
        for (k, (name, value)) in rows.iter().enumerate() {
            let y = LIST_TOP + k as f32 * ROW_H;
            ui.text(3, 75.0, y, BODY, AMBER, Align::Left, name);
            ui.text(3, 890.0, y, BODY, AMBER, Align::Right, value);
        }
    }

    /// The picked item's figures, on the right.
    fn detail(&self, ui: &mut Ui, rows: &[(String, String)]) {
        for (k, (name, value)) in rows.iter().enumerate() {
            let y = 380.0 + k as f32 * ROW_H;
            ui.rect(610.0, y + 34.0, 290.0, 2.0, DIM);
            ui.text(3, 620.0, y, HEAD, AMBER, Align::Left, name);
            ui.text(3, 895.0, y, HEAD, AMBER, Align::Right, value);
        }
    }

    /// STATS / Status: the Vault Boy (`stats_menu.xml`: zoom 145; head 85 × 92 centred at
    /// y 40 of the page; face 48 × 64; torso 102 × 128 at (−14, 86) from the head; arms and
    /// legs from the torso), CND / RAD / EFF on the left, the Stimpaks on the right, the
    /// player's name and level under it.
    fn status(&mut self, ui: &mut Ui, st: &Status) {
        let views = self.status_views();
        let view = self.sel.min(views - 1);
        let sp = self.status_page.clone();
        // CND, RAD, EFF down the left (H2O, FOD, SLP under them in Hardcore), the chosen
        // one boxed.
        for (k, name) in STATUS_VIEWS.iter().take(views).enumerate() {
            let y = 130.0 + k as f32 * 52.0;
            if k == view {
                for (rx, ry, rw, rh) in [(62.0, y - 4.0, 80.0, 3.0), (62.0, y + 34.0, 80.0, 3.0), (62.0, y - 4.0, 3.0, 40.0), (139.0, y - 4.0, 3.0, 40.0)] {
                    ui.rect(rx, ry, rw, rh, AMBER);
                }
            }
            ui.text(3, 102.0, y, HEAD, if k == view { AMBER } else { DIM }, Align::Center, name);
            self.hits.push(([55.0, y - 6.0, 95.0, 46.0], Hit::View(k)));
        }
        // The hints at the top right, dim when there is none to use; the count left out
        // at 0 [NVForever pipboy.md: hypothesis].
        let hint = |n: i32, name: &str, pad: &str| if n > 0 { format!("({n}) {name} {pad}") } else { format!("{name} {pad}") };
        // (text, lit, which item a tap uses)
        let hints: Vec<(String, bool, usize)> = match view {
            0 => vec![(hint(st.stimpaks as i32, &sp.names[0], "X)"), st.stimpaks > 0, 0), (hint(sp.counts[1], &sp.names[1], "[])"), sp.counts[1] > 0, 1)],
            1 => vec![(hint(sp.counts[2], &sp.names[2], "X)"), sp.counts[2] > 0, 2), (hint(sp.counts[3], &sp.names[3], "[])"), sp.counts[3] > 0, 3)],
            _ => Vec::new(),
        };
        for (k, (text, lit, item)) in hints.iter().enumerate() {
            let y = 130.0 + k as f32 * 51.0;
            ui.text(3, 895.0, y, HEAD * 0.9, if *lit { AMBER } else { DIM }, Align::Right, text);
            self.hits.push(([655.0, y - 6.0, 245.0, 44.0], Hit::Hint(*item)));
        }
        if !self.msg.is_empty() {
            ui.text(3, 895.0, 130.0 + hints.len() as f32 * 51.0, HEAD * 0.8, AMBER, Align::Right, &self.msg);
        }
        if view == 0 {
            let on = self.limb.map_or("Whole body", |k| LIMB_NAMES[k]);
            let y = 130.0 + (hints.len() + !self.msg.is_empty() as usize) as f32 * 51.0;
            ui.text(3, 895.0, y, HEAD * 0.75, AMBER, Align::Right, &format!("{} on: {on} (SELECT)", sp.names[0]));
        }
        match view {
            0 => self.condition_view(ui, &sp),
            1 => radiation_view(ui, &sp),
            2 => effects_view(ui, &sp),
            k => need_view(ui, NEED_TITLES[k - 3], sp.needs[k - 3], &sp.need_stages[k - 3]),
        }
        ui.text(3, 480.0, 588.0, BODY, AMBER, Align::Center, &format!("{} - Level {}", st.name, st.level));
    }

    /// General: the reputations (names; the selected one's picture, title, fame and
    /// infamy at the right) or the statistics (names and counters; the karma at the right:
    /// "Karma: <alignment>", its picture, the title, the number); the switch at the top
    /// right names the other list [NVForever pipboy.md, General].
    fn general_page(&mut self, ui: &mut Ui) {
        let switch = if self.general_reputations { "General []) " } else { "Reputation []) " };
        ui.text(3, 895.0, 92.0, HEAD * 0.8, AMBER, Align::Right, switch);
        let sel = self.sel.min(self.general_rows().saturating_sub(1));
        let rows: Vec<(String, String)> = if self.general_reputations {
            self.general.reputations.iter().map(|r| (r.name.clone(), String::new())).collect()
        } else {
            self.general.stats.clone()
        };
        if rows.is_empty() {
            ui.text(3, 75.0, LIST_TOP, BODY * 0.85, DIM, Align::Left, if self.general_reputations { "No reputations yet" } else { "No statistics" });
        }
        let start = if sel >= ROWS { sel + 1 - ROWS } else { 0 };
        for (k, (name, value)) in rows.iter().enumerate().skip(start).take(ROWS) {
            let y = LIST_TOP + (k - start) as f32 * ROW_H;
            if k == sel {
                highlight(ui, 60.0, y - 4.0, 500.0, ROW_H - 4.0);
            }
            let room = if value.is_empty() { 470.0 } else { 400.0 };
            let (n, ns) = fitted(ui, name, room, BODY * 0.75);
            ui.text(3, 75.0, y + 6.0, ns, AMBER, Align::Left, &n);
            ui.text(3, 545.0, y + 6.0, BODY * 0.75, AMBER, Align::Right, value);
            self.hits.push(([60.0, y - 4.0, 500.0, ROW_H], Hit::Row(k)));
        }
        // The scroll marker when the rows do not all show.
        if rows.len() > ROWS {
            let (x, top, h) = (568.0, LIST_TOP - 4.0, ROWS as f32 * ROW_H);
            ui.rect(x, top, 3.0, h, DIM);
            let mh = (h * ROWS as f32 / rows.len() as f32).max(24.0);
            ui.rect(x - 3.0, top + (h - mh) * start as f32 / (rows.len() - ROWS) as f32, 9.0, mh, AMBER);
        }
        // The picture at the right (the caller's from `selected_stat`), the words under it.
        if let Some((Some(t), _)) = &self.stat {
            ui.image(*t, 640.0, 120.0, 230.0, 230.0, [0.0, 0.0, 1.0, 1.0], AMBER);
        }
        let (x, w) = (600.0, 305.0);
        let centre = x + w * 0.5;
        let lines: Vec<String> = if self.general_reputations {
            match self.general.reputations.get(sel) {
                Some(r) => vec![r.name.clone(), r.title.clone(), format!("Fame {}, Infamy {}", r.fame, r.infamy)],
                None => Vec::new(),
            }
        } else {
            match &self.general.karma {
                Some(k) => vec![format!("Karma: {}", k.word), k.title.clone(), format!("Karma {}", k.value)],
                None => vec!["Karma: --".to_string()],
            }
        };
        ui.rect(x, 362.0, w - 3.0, 3.0, AMBER);
        for k in 0..6 {
            ui.rect(x + w - 3.0, 362.0 + k as f32 * 7.0, 3.0, 7.0, [AMBER[0], AMBER[1], AMBER[2], 1.0 - k as f32 / 6.0]);
        }
        let mut y = 378.0;
        for l in &lines {
            for part in crate::dialogue::wrap(ui, 3, 1.05, w - 20.0, l) {
                if y > 600.0 {
                    break;
                }
                ui.text(3, centre, y, 1.05, AMBER, Align::Center, &part);
                y += 30.0;
            }
            y += 6.0;
        }
    }

    /// CND: the Vault Boy, a bar beside each body part as long as its condition, "Crippled"
    /// in its place at 0 (the part dim) [NVForever pipboy.md, Status CND].
    fn condition_view(&mut self, ui: &mut Ui, sp: &StatusPage) {
        let z = 1.45;
        let (px, py, pw) = (50.0, 110.0, 855.0);
        let (hw, hh) = (85.0 * z, 92.0 * z);
        let (hx, hy) = (px + (pw - hw) * 0.5, py + 40.0);
        let (tx, ty) = (hx - 14.0 * z, hy + 86.0 * z);
        // (part, x, y, w, h, texture w, texture h) relative to the head (0, 1) or the torso
        // (2..5). The textures are padded to powers of two with the drawing in the top-left
        // corner: the game draws a texture at its size × zoom, cut to w × h, so only that
        // corner is shown (stretching the whole texture bent each piece by its own padding).
        // The parts are in the limbs' order; the Vault Boy's left is the screen's right.
        let parts = [
            (1, tx, ty, 102.0, 128.0, 128.0, 128.0),
            (2, tx + 90.0 * z, ty, 100.0, 52.0, 128.0, 64.0),
            (3, tx - 88.0 * z, ty - 5.0 * z, 96.0, 54.0, 128.0, 64.0),
            (4, tx + 47.0 * z, ty + 86.0 * z, 72.0, 112.0, 128.0, 128.0),
            (5, tx - 37.0 * z, ty + 83.0 * z, 84.0, 112.0, 128.0, 128.0),
            (0, hx, hy, 85.0, 92.0, 128.0, 128.0),
        ];
        let crippled = |k: usize| sp.limbs[k] <= 0.0;
        for (k, x, y, w, h, tw, th) in parts {
            if let Some(t) = self.art.body[k] {
                ui.image(t, x, y, w * z, h * z, [0.0, 0.0, w / tw, h / th], if crippled(k) { DIM } else { AMBER });
            }
        }
        if let Some(t) = self.art.face {
            let (fw, fh) = (48.0 * z, 64.0 * z);
            ui.image(t, hx + 21.0, hy + (hh - fh) * 0.5 + 16.0 * z, fw, fh, [0.0, 0.0, 48.0 / 64.0, 1.0], AMBER);
        }
        // Each part's bar: head, torso, left arm (screen right), right arm, left leg, right
        // leg.
        let bars = [(hx + hw * 0.5 - 45.0, hy - 22.0), (tx + 190.0, ty + 120.0), (tx + 250.0, ty - 10.0), (tx - 150.0, ty - 10.0), (tx + 215.0, ty + 255.0), (tx - 110.0, ty + 255.0)];
        for (k, (x, y)) in bars.into_iter().enumerate() {
            self.hits.push(([x - 15.0, y - 34.0, 120.0, 56.0], Hit::Limb(k)));
            if self.limb == Some(k) {
                for (rx, ry, rw, rh) in [(x - 8.0, y - 30.0, 106.0, 3.0), (x - 8.0, y + 19.0, 106.0, 3.0), (x - 8.0, y - 30.0, 3.0, 52.0), (x + 95.0, y - 30.0, 3.0, 52.0)] {
                    ui.rect(rx, ry, rw, rh, AMBER);
                }
            }
            if crippled(k) {
                ui.text(3, x + 45.0, y - 12.0, HEAD * 0.75, AMBER, Align::Center, "Crippled");
            } else {
                ui.rect(x, y, 90.0, 12.0, [AMBER[0], AMBER[1], AMBER[2], 0.2]);
                ui.rect(x, y, 90.0 * sp.limbs[k].clamp(0.0, 1.0), 12.0, AMBER);
            }
        }
    }

    /// DATA / World Map (the found markers, the picked one named; CROSS travels) or Local
    /// Map (the same picture around the player).
    fn map_page(&mut self, ui: &mut Ui, st: &Status, local: bool) {
        let Some(m) = self.map else {
            ui.text(3, 480.0, 360.0, BODY, AMBER, Align::Center, "No map");
            return;
        };
        let (x, y, w, h) = MAP_RECT;
        let (pu, pv) = m.uv(st.pos);
        // The part of the picture shown (u0, v0, size u, size v), keeping the page's aspect:
        // where the fingers left it, else the local map on the player and the world map
        // whole.
        let fallback = if local { MapView { cu: pu, cv: pv, span: LOCAL_SPAN } } else { MapView { cu: 0.5, cv: pv, span: 1.0 } };
        let view = if local { self.local_view } else { self.world_view }.unwrap_or(fallback).clamped();
        self.drawn_view[local as usize] = Some(view);
        let (u0, v0, su, sv) = view.window();
        // As the game's map menu draws it [NVForever pipboy.md §5.3; sizes the original's
        // scaled by 0.75 to the Vita's page]: the picture at half alpha in the HUD's colour;
        // each found marker its type's icon (24 wide in the original); the one under the
        // highlight box its inverted icon 1.75 times as big; the box (160 square, corners
        // of 40, a dot at its middle, the name under it); the player's arrow over the
        // markers and under the picked one.
        const K: f32 = 0.75;
        ui.image(m.texture, x, y, w, h, [u0, v0, u0 + su, v0 + sv], [AMBER[0], AMBER[1], AMBER[2], 0.5]);
        let to = |u: f32, v: f32| (x + (u - u0) / su * w, y + (v - v0) / sv * h);
        let inside = |p: (f32, f32)| p.0 >= x && p.0 <= x + w && p.1 >= y && p.1 <= y + h;
        let list = self.list();
        let picked = if local { None } else { list.get(self.sel.min(list.len().saturating_sub(1))).copied() };
        let icon = 24.0 * K;
        let dim = [AMBER[0], AMBER[1], AMBER[2], 220.0 / 255.0];
        for (row, &i) in list.iter().enumerate() {
            let (u, v) = m.uv(self.markers[i].map);
            let p = to(u, v);
            if !inside(p) {
                continue;
            }
            if Some(i) != picked {
                match self.art.map_icon[self.markers[i].kind as usize].or(self.art.map_icon[0]) {
                    Some(t) => ui.image(t, p.0 - icon * 0.5, p.1 - icon * 0.5, icon, icon, [0.0, 0.0, 1.0, 1.0], dim),
                    None => ui.rect(p.0 - 5.0, p.1 - 5.0, 10.0, 10.0, dim),
                }
            }
            if !local {
                self.hits.push(([p.0 - 22.0, p.1 - 22.0, 44.0, 44.0], Hit::Row(row)));
            }
        }
        // The player's arrow: the part of `glow_cursor.dds` the menu's zoom shows (1.4 times
        // its texels from its top left in a 40 × 51.2 box), turned to the heading plus the
        // picture's own lean (its point 24 degrees left of up).
        let me = to(pu, pv);
        if inside(me) {
            let angle = std::f32::consts::FRAC_PI_2 - st.yaw + 24f32.to_radians();
            match self.art.cursor {
                Some(t) => ui.image_region_rotated_tinted(t, [me.0, me.1], [40.0 * K, 51.2 * K], angle, [0.0, 0.0, 40.0 / 1.4 / 32.0, 51.2 / 1.4 / 64.0], AMBER),
                None => ui.rect(me.0 - 6.0, me.1 - 6.0, 12.0, 12.0, AMBER),
            }
        }
        // The highlight box: on the picked marker, else at the page's middle (the local map).
        let (bx, by, name) = match picked {
            Some(i) => {
                let (u, v) = m.uv(self.markers[i].map);
                let p = to(u, v);
                (p.0, p.1, Some(self.markers[i].name.clone()))
            }
            None => (x + w * 0.5, y + h * 0.5, None),
        };
        if let Some(i) = picked.filter(|_| inside((bx, by))) {
            let big = icon * 1.75;
            match self.art.map_icon_inv[self.markers[i].kind as usize].or(self.art.map_icon_inv[0]) {
                Some(t) => ui.image(t, bx - big * 0.5, by - big * 0.5, big, big, [0.0, 0.0, 1.0, 1.0], AMBER),
                None => ui.rect(bx - 8.0, by - 8.0, 16.0, 16.0, AMBER),
            }
        }
        if !local && inside((bx, by)) {
            let (half, arm, t) = (80.0 * K, 40.0 * K, 2.0);
            let (l, r, tp, bt) = (bx - half, bx + half, by - half, by + half);
            for (cx, cy, sx, sy) in [(l, tp, 1.0, 1.0), (r, tp, -1.0, 1.0), (l, bt, 1.0, -1.0), (r, bt, -1.0, -1.0)] {
                let hx = if sx > 0.0 { cx } else { cx - arm };
                let vy = if sy > 0.0 { cy } else { cy - arm };
                ui.rect(hx, if sy > 0.0 { cy } else { cy - t }, arm, t, AMBER);
                ui.rect(if sx > 0.0 { cx } else { cx - t }, vy, t, arm, AMBER);
            }
            if picked.is_none() {
                match self.art.node {
                    Some(n) => ui.image(n, bx - 4.0, by - 4.0, 8.0, 8.0, [0.0, 0.0, 1.0, 1.0], AMBER),
                    None => ui.rect(bx - 3.0, by - 3.0, 6.0, 6.0, AMBER),
                }
            }
            if let Some(name) = name {
                ui.text(3, bx.clamp(x + 100.0, x + w - 100.0), (bt + 4.0).min(y + h - 30.0), HEAD, AMBER, Align::Center, &name);
            }
        }
    }
}

/// The S.P.E.C.I.A.L. in their order.
const SPECIAL: [&str; 7] = ["Strength", "Perception", "Endurance", "Charisma", "Intelligence", "Agility", "Luck"];

/// A perk or trait the player has, as the game holds it (for the STATS Perks page).
#[derive(Clone, Debug, PartialEq)]
pub struct PerkEntry {
    pub name: String,
    pub rank: u8,
    /// The most ranks the perk has.
    pub ranks: u8,
    pub hidden: bool,
}

/// The Perks page's rows: the perks and the traits the player has, in the order they were
/// taken, hidden ones left out, "Name (rank)" for a perk of more than one rank [design:
/// the traits picked at Doc Mitchell's are listed with the perks, as the original's page
/// lists them].
pub fn perk_rows(perks: &[PerkEntry]) -> Vec<String> {
    perks.iter().filter(|p| !p.hidden && !p.name.trim().is_empty()).map(|p| if p.ranks > 1 { format!("{} ({})", p.name, p.rank) } else { p.name.clone() }).collect()
}

/// A S.P.E.C.I.A.L. or skill value as the STATS pages write it: the game's current value
/// (with what perks, traits and effects add) rounded, never below 0.
pub fn stat_value(v: f64) -> u32 {
    if v.is_finite() {
        v.round().max(0.0) as u32
    } else {
        0
    }
}

/// A square `s` wide at (`x`, `y`): filled, or its outline.
fn square(ui: &mut Ui, x: f32, y: f32, s: f32, filled: bool, col: [f32; 4]) {
    if filled {
        ui.rect(x, y, s, s, col);
    } else {
        ui.rect(x, y, s, 3.0, col);
        ui.rect(x, y + s - 3.0, s, 3.0, col);
        ui.rect(x, y, 3.0, s, col);
        ui.rect(x + s - 3.0, y, 3.0, s, col);
    }
}

/// DATA's right pane: texts (a quest's objectives, a note's text), each behind a square
/// when it has one (filled, and dimmer, when done), broken to the pane's width, cut at its
/// foot [documented: map_menu.xml `MM_DataRect`, 400 wide at the menus' right edge].
fn right_text(ui: &mut Ui, texts: &[(String, Option<bool>)]) {
    let (x, w, scale, pitch) = (575.0, 330.0, 1.2, 30.0);
    let mut y = LIST_TOP;
    for (t, mark) in texts {
        let col = if *mark == Some(true) { DIM } else { AMBER };
        let tx = if mark.is_some() { x + 28.0 } else { x };
        if let Some(done) = mark {
            square(ui, x, y + 6.0, 16.0, *done, col);
        }
        for para in t.split('\n') {
            for l in crate::dialogue::wrap(ui, 3, scale, x + w - tx, para) {
                if y > 600.0 {
                    return;
                }
                ui.text(3, tx, y, scale, col, Align::Left, &l);
                y += pitch;
            }
        }
        y += pitch * 0.4;
    }
}

/// The radio's panel at the right: a box with tick meters along its foot and right side,
/// the trace across its middle: a flat line while nothing plays, waves under an envelope
/// running left while a station plays [documented: map_menu.xml, 350 square; observed:
/// NVForever pipboy.md §5.3].
fn radio_panel(ui: &mut Ui, playing: bool, t: f32) {
    let (x, y, s) = (580.0, 140.0, 320.0);
    let dim = [AMBER[0], AMBER[1], AMBER[2], 0.6];
    for k in 0..=16 {
        let long = k % 4 == 0;
        let l = if long { 14.0 } else { 7.0 };
        ui.rect(x + s * k as f32 / 16.0, y + s - l, 2.0, l, dim);
        ui.rect(x + s - l, y + s * k as f32 / 16.0, l, 2.0, dim);
    }
    ui.rect(x, y + s, s, 2.0, dim);
    ui.rect(x + s, y, 2.0, s, dim);
    let mid = y + s * 0.5;
    if !playing {
        ui.rect(x + 5.0, mid - 1.0, s - 10.0, 2.0, AMBER);
        return;
    }
    // About eight waves across, under an envelope running left some panel widths a second.
    let steps = 120;
    let mut prev: Option<(f32, f32)> = None;
    for i in 0..=steps {
        let f = i as f32 / steps as f32;
        let env = 0.55 + 0.45 * ((f * 3.0 + t * 7.0) * std::f32::consts::TAU / 3.0).sin();
        let v = (f * 8.0 * std::f32::consts::TAU + t * 0.6).sin() * env * s * 0.32;
        let (px, py) = (x + 5.0 + f * (s - 10.0), mid - v);
        if let Some((qx, qy)) = prev {
            let (top, h) = (qy.min(py), (qy - py).abs().max(2.0));
            ui.rect(qx, top, (px - qx).max(2.0), h, AMBER);
        }
        prev = Some((px, py));
    }
}

/// The selected row's box: lines all round at brightness 200 and a faint fill [documented:
/// list_box.xml `lb_highlight_box`], with the canvas's 3-wide lines.
/// RAD: "RAD RESIST" and its value, then the meter from 0 to 1000 rads with "500" and
/// "1000" over it and the arrow at the player's rads [NVForever pipboy.md, Status RAD].
fn radiation_view(ui: &mut Ui, sp: &StatusPage) {
    let (x, w) = (215.0, 650.0);
    ui.text(3, x, 300.0, HEAD, AMBER, Align::Left, "RAD RESIST");
    ui.text(3, x + w, 300.0, HEAD, AMBER, Align::Right, &format!("{}%", sp.rad_resist.round() as i32));
    ui.rect(x, 352.0, w, 3.0, DIM);
    let y = 470.0;
    // The scale, its marks at 0, 500 and 1000.
    ui.rect(x, y, w, 4.0, AMBER);
    for (k, label) in [(0.0, ""), (0.5, "500"), (1.0, "1000")] {
        let mx = x + w * k;
        ui.rect(mx - 1.5, y - 22.0, 3.0, 26.0, AMBER);
        if !label.is_empty() {
            ui.text(3, mx, y - 62.0, HEAD * 0.8, AMBER, Align::Center, label);
        }
    }
    for k in 1..10 {
        if k != 5 {
            ui.rect(x + w * k as f32 / 10.0 - 1.0, y - 10.0, 2.0, 14.0, DIM);
        }
    }
    let f = (sp.rads / RAD_MAX).clamp(0.0, 1.0);
    ui.rect(x, y - 8.0, w * f, 12.0, [AMBER[0], AMBER[1], AMBER[2], 0.55]);
    // The arrow under the scale, the rads under it once there are some.
    let ax = x + w * f;
    for (k, half) in [(0.0, 2.0), (6.0, 5.0), (12.0, 8.0), (18.0, 11.0)] {
        ui.rect(ax - half, y + 10.0 + k, half * 2.0, 6.0, AMBER);
    }
    if sp.rads >= 1.0 {
        ui.text(3, ax.clamp(x + 40.0, x + w - 40.0), y + 40.0, HEAD * 0.8, AMBER, Align::Center, &format!("{} RADS", sp.rads.floor() as i32));
    }
    if !sp.rad_stage.is_empty() {
        ui.text(3, x + w * 0.5, y + 85.0, HEAD * 0.85, AMBER, Align::Center, &sp.rad_stage);
    }
}

/// A Hardcore need: its name, the meter from 0 to 1000 with "500" and "1000" over it, the
/// arrow at the need's points and the stage it has reached [design: as the RAD view's
/// meter; NVForever's snapshot gives the needs "the same scale"].
fn need_view(ui: &mut Ui, title: &str, value: f32, stage: &str) {
    let (x, w) = (215.0, 650.0);
    ui.text(3, x, 300.0, HEAD, AMBER, Align::Left, title);
    ui.text(3, x + w, 300.0, HEAD, AMBER, Align::Right, &format!("{}", value.max(0.0).floor() as i32));
    ui.rect(x, 352.0, w, 3.0, DIM);
    let y = 470.0;
    ui.rect(x, y, w, 4.0, AMBER);
    for (k, label) in [(0.0, ""), (0.5, "500"), (1.0, "1000")] {
        let mx = x + w * k;
        ui.rect(mx - 1.5, y - 22.0, 3.0, 26.0, AMBER);
        if !label.is_empty() {
            ui.text(3, mx, y - 62.0, HEAD * 0.8, AMBER, Align::Center, label);
        }
    }
    let f = (value / RAD_MAX).clamp(0.0, 1.0);
    ui.rect(x, y - 8.0, w * f, 12.0, [AMBER[0], AMBER[1], AMBER[2], 0.55]);
    let ax = x + w * f;
    for (k, half) in [(0.0, 2.0), (6.0, 5.0), (12.0, 8.0), (18.0, 11.0)] {
        ui.rect(ax - half, y + 10.0 + k, half * 2.0, 6.0, AMBER);
    }
    if !stage.is_empty() {
        ui.text(3, x + w * 0.5, y + 85.0, HEAD * 0.85, AMBER, Align::Center, stage);
    }
}

/// EFF: one line per source, its name and its changes to the right, lines between, the
/// list centred in the page; "No Effects" when none [NVForever pipboy.md, Status EFF].
fn effects_view(ui: &mut Ui, sp: &StatusPage) {
    let (x, w) = (170.0, 735.0);
    if sp.effects.is_empty() {
        ui.text(3, x + w * 0.5, 330.0, BODY * 0.8, AMBER, Align::Center, "No Effects");
        return;
    }
    let shown = sp.effects.len().min(7);
    let top = 350.0 - shown as f32 * 28.0;
    for (k, (name, text)) in sp.effects.iter().take(shown).enumerate() {
        let y = top + k as f32 * 56.0;
        let (n, ns) = fitted(ui, name, 275.0, HEAD * 0.85);
        ui.text(3, x + 15.0, y + 10.0, ns, AMBER, Align::Left, &n);
        let (t, ts) = fitted(ui, text, w - 330.0, HEAD * 0.8);
        ui.text(3, x + 320.0, y + 10.0, ts, AMBER, Align::Left, &t);
        if k + 1 < shown {
            ui.rect(x, y + 53.0, w, 2.0, DIM);
        }
    }
}

/// `text` within `room` at `scale` (font 3): smaller down to four fifths of it, then cut
/// with "...".
fn fitted(ui: &Ui, text: &str, room: f32, scale: f32) -> (String, f32) {
    let small = scale * 0.8;
    let fits = |s: f32, t: &str| ui.measure(3, s, t) <= room;
    if fits(scale, text) {
        return (text.to_string(), scale);
    }
    let s = (scale * room / ui.measure(3, scale, text).max(1.0)).max(small);
    if fits(s, text) {
        return (text.to_string(), s);
    }
    let mut t = text.to_string();
    while !t.is_empty() && !fits(s, &format!("{t}...")) {
        t.pop();
    }
    (format!("{}...", t.trim_end()), s)
}

/// The list's arrows at its left (the original's up and down arrows): up while rows are
/// above the shown ones, down while rows are below.
fn scroll_arrows(ui: &mut Ui, start: usize, total: usize) {
    let tri = |ui: &mut Ui, cx: f32, tip: f32, down: bool| {
        for k in 0..9 {
            let half = 1.5 * k as f32 + 1.0;
            let y = if down { tip - 2.0 * k as f32 - 2.0 } else { tip + 2.0 * k as f32 };
            ui.rect(cx - half, y, half * 2.0, 2.0, AMBER);
        }
    };
    if start > 0 {
        tri(ui, 40.0, LIST_TOP + 2.0, false);
    }
    if start + ROWS < total {
        tri(ui, 40.0, LIST_TOP + ROWS as f32 * ROW_H - 10.0, true);
    }
}

fn highlight(ui: &mut Ui, x: f32, y: f32, w: f32, h: f32) {
    let b = 200.0 / 255.0;
    let lc = [AMBER[0] * b, AMBER[1] * b, AMBER[2] * b, 1.0];
    ui.rect(x, y, w, h, [AMBER[0], AMBER[1], AMBER[2], 40.0 / 255.0]);
    ui.rect(x, y, w, 3.0, lc);
    ui.rect(x, y + h - 3.0, w, 3.0, lc);
    ui.rect(x, y, 3.0, h, lc);
    ui.rect(x + w - 3.0, y, 3.0, h, lc);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pip() -> PipBoy {
        let places = vec![
            ("Goodsprings".to_string(), Vec3::new(-70992.0, 2560.0, 9344.0)),
            ("Abandoned BoS Bunker".to_string(), Vec3::new(66007.0, -21924.0, 3039.0)),
            ("Abandoned BoS Bunker".to_string(), Vec3::new(66007.0, -21924.0, 3039.0)),
            ("Goodsprings Cemetery".to_string(), Vec3::new(-62219.0, 12673.0, 10493.0)),
        ];
        PipBoy::new(&places)
    }

    #[test]
    fn the_perks_page_lists_traits_and_ranks_but_not_hidden_perks() {
        let e = |name: &str, rank, ranks, hidden| PerkEntry { name: name.into(), rank, ranks, hidden };
        // Two traits from Doc Mitchell's, a perk of three ranks, a hidden one.
        let perks = [e("Trait A", 1, 1, false), e("Trait B", 1, 1, false), e("Ranked", 2, 3, false), e("Hidden", 1, 1, true), e("  ", 1, 1, false)];
        assert_eq!(perk_rows(&perks), vec!["Trait A".to_string(), "Trait B".into(), "Ranked (2)".into()]);
        assert!(perk_rows(&[]).is_empty());
    }

    #[test]
    fn stat_values_are_the_games_current_values_rounded() {
        // A Vigor Tester's 9 with a trait's +1; a skill of 37.6; nothing below 0.
        assert_eq!(stat_value(10.0), 10);
        assert_eq!(stat_value(37.6), 38);
        assert_eq!(stat_value(-2.0), 0);
        assert_eq!(stat_value(f64::NAN), 0);
    }

    #[test]
    fn markers_are_found_nearby_and_listed_by_name() {
        let mut p = pip();
        assert_eq!(p.markers.len(), 3, "the bunker once");
        assert_eq!(p.discover(MOJAVE, Vec3::new(-71000.0, 3000.0, 0.0)), vec!["Goodsprings".to_string()]);
        assert!(p.discover(MOJAVE, Vec3::new(-71000.0, 3000.0, 0.0)).is_empty(), "found once");
        p.discover(MOJAVE, Vec3::new(-62000.0, 12000.0, 0.0));
        let names: Vec<&str> = p.list().iter().map(|&i| p.markers[i].name.as_str()).collect();
        assert_eq!(names, vec!["Goodsprings", "Goodsprings Cemetery"]);
    }

    #[test]
    fn map_views_follow_the_fingers() {
        let (x, y, w, h) = MAP_RECT;
        let whole = MapView { cu: 0.5, cv: 0.5, span: 1.0 };
        // Spread twice about the page's middle: half the width, the same middle.
        let z = whole.pinched(2.0, (x + w * 0.5, y + h * 0.5));
        assert!((z.span - 0.5).abs() < 1e-5 && (z.cu - 0.5).abs() < 1e-5, "{z:?}");
        // About the left edge: that edge's point stays put (the picture's left side).
        let l = whole.pinched(2.0, (x, y + h * 0.5));
        assert!((l.window().0).abs() < 1e-5, "{l:?}");
        // A drag of the page's width moves the view by the span shown, held in the picture.
        let d = z.dragged(-w * 0.25, 0.0);
        assert!((d.cu - 0.625).abs() < 1e-5, "{d:?}");
        assert!((z.dragged(-10.0 * w, 0.0).cu - 0.75).abs() < 1e-5);
        // Never nearer than MIN_SPAN, never farther than all of it.
        assert_eq!(whole.pinched(1000.0, (x, y)).span, MIN_SPAN);
        assert_eq!(z.pinched(0.01, (x, y)).span, 1.0);
        let _ = h;
    }

    #[test]
    fn the_map_places_goodsprings_south_west() {
        let m = WorldMap { texture: 0, nw: (-35, 35), se: (25, -25) };
        // Where the original's map menu puts the markers [observed: NVForever pipboy.md §5.3,
        // its capture of the original: Goodsprings, Hoover Dam, Jacobstown].
        for (x, y, ou, ov) in [(-70992.0, 2560.0, 0.33236843, 0.5636847), (74712.0, 24848.0, 0.79706764, 0.49260074), (-108427.35, 96469.77, 0.21297449, 0.26417476)] {
            let (u, v) = m.uv(Vec3::new(x, y, 0.0));
            assert!((u - ou).abs() < 1e-5 && (v - ov).abs() < 1e-5, "{u} {v}");
        }
        assert_eq!(WorldMap::corners("usable 2048 2048\ncells -35 35 25 -25\n"), Some(((-35, 35), (25, -25))));
    }

    #[test]
    fn found_markers_survive_a_save() {
        let mut p = pip();
        p.discover(MOJAVE, Vec3::new(66000.0, -21900.0, 0.0));
        let keys = p.found_keys();
        let mut q = pip();
        q.set_found(&keys);
        assert_eq!(q.list(), p.list());
    }

    #[test]
    fn tabs_subtabs_and_travel() {
        let mut p = pip();
        p.discover(MOJAVE, Vec3::new(-71000.0, 3000.0, 0.0));
        p.discover(MOJAVE, Vec3::new(-62000.0, 12000.0, 0.0));
        p.open = true;
        p.input(Buttons { tab_left: true, ..Default::default() });
        assert_eq!(p.tab, Tab::Data, "wraps to the last tab");
        assert_eq!(p.page(), (Tab::Data, 1), "World Map first");
        p.input(Buttons { down: true, ..Default::default() });
        let a = p.input(Buttons { accept: true, ..Default::default() });
        let cemetery = p.markers.iter().position(|m| m.name == "Goodsprings Cemetery").unwrap();
        assert_eq!(a, Action::Travel(cemetery));
        assert!(!p.open);
        p.open = true;
        p.input(Buttons { sub_right: true, ..Default::default() });
        p.input(Buttons { sub_right: true, ..Default::default() });
        p.input(Buttons { sub_right: true, ..Default::default() });
        assert_eq!(p.page(), (Tab::Data, 4), "Radio");
        p.radio = vec![("Radio New Vegas".into(), false)];
        assert_eq!(p.input(Buttons { accept: true, ..Default::default() }), Action::Tune(Some(0)));
    }

    #[test]
    fn touching_a_row_picks_then_uses() {
        let mut p = pip();
        p.radio = vec![("Radio New Vegas".into(), false), ("Mojave Music Radio".into(), false)];
        p.set_tab(Tab::Data);
        p.set_sub(4);
        p.hits = vec![([60.0, 126.0, 845.0, 44.0], Hit::Row(0)), ([60.0, 170.0, 845.0, 44.0], Hit::Row(1)), ([50.0, 680.0, 171.0, 60.0], Hit::Sub(0))];
        assert_eq!(p.touch(300.0, 190.0), Action::None, "picks the second");
        assert_eq!(p.touch(300.0, 190.0), Action::Tune(Some(1)), "a second touch tunes");
        p.touch(100.0, 700.0);
        assert_eq!(p.page(), (Tab::Data, 0), "a sub-tab");
    }

    #[test]
    fn square_opens_the_repair_list_which_takes_the_buttons() {
        let mut p = pip();
        p.open = true;
        p.set_tab(Tab::Items);
        let row = |tab: usize, id: u32| InvRow { tab, id, name: "x".into(), count: 1, equipped: false, weight: 1.0, value: 1 };
        p.inv = vec![row(0, 0x10), row(2, 0x20)];
        assert_eq!(p.input(Buttons { square: true, ..Default::default() }), Action::Repair(0x10), "a weapon");
        p.set_sub(2);
        assert_eq!(p.input(Buttons { square: true, ..Default::default() }), Action::None, "aid is not repaired");
        p.set_sub(0);
        let part = RepairRow { id: 0x10, name: "x".into(), condition: 0.5, count: 1, after: 0.7 };
        p.repair = Some(RepairList { item: 0x10, name: "x".into(), condition: 0.3, parts: vec![part.clone(), part], sel: 0 });
        p.input(Buttons { down: true, ..Default::default() });
        assert_eq!(p.input(Buttons { accept: true, ..Default::default() }), Action::RepairWith(1));
        assert_eq!(p.input(Buttons { close: true, ..Default::default() }), Action::None, "back to the page");
        assert!(p.repair.is_none() && p.open);
    }

    #[test]
    fn general_switches_lists_and_names_the_picture() {
        let mut p = pip();
        p.open = true;
        p.set_tab(Tab::Stats);
        p.set_sub(4);
        p.general.stats = vec![("Quests Completed".into(), "2".into()), ("Locations Discovered".into(), "5".into())];
        p.general.karma = Some(Karma { word: "Good".into(), picture: "karma_good".into(), title: "Pilgrim".into(), value: 300 });
        p.general.reputations = vec![Reputation { name: "Goodsprings".into(), title: "Welcomed".into(), fame: 12, infamy: 0 }];
        assert_eq!(p.selected_stat(&[]), Some(("REPU", "Goodsprings".to_string())), "the reputations first");
        p.input(Buttons { square: true, ..Default::default() });
        assert!(!p.general_reputations);
        p.input(Buttons { down: true, ..Default::default() });
        assert_eq!(p.sel, 1, "two statistics");
        assert_eq!(p.selected_stat(&[]), Some(("KARMA", "karma_good".to_string())));
        p.input(Buttons { square: true, ..Default::default() });
        assert_eq!(p.sel, 0, "the other list from its top");
    }

    #[test]
    fn select_on_cnd_steps_the_stimpaks_limb_and_back_to_the_whole_body() {
        let mut p = pip();
        p.open = true;
        p.set_tab(Tab::Stats);
        p.set_sub(0);
        assert_eq!(p.limb, None);
        for k in 0..LIMB_NAMES.len() {
            p.input(Buttons { select: true, ..Default::default() });
            assert_eq!(p.limb, Some(k));
        }
        p.input(Buttons { select: true, ..Default::default() });
        assert_eq!(p.limb, None, "after the right leg, the whole body");
        p.input(Buttons { down: true, ..Default::default() });
        p.input(Buttons { select: true, ..Default::default() });
        assert_eq!(p.limb, None, "RAD has no limbs");
    }

    #[test]
    fn status_views_take_up_down_and_use_their_items() {
        let mut p = pip();
        p.open = true;
        p.set_tab(Tab::Stats);
        p.set_sub(0);
        p.status_page.items = [Some(1), Some(2), Some(3), Some(4)];
        p.status_page.counts = [2, 0, 1, 1];
        assert_eq!(p.input(Buttons { accept: true, ..Default::default() }), Action::UseStimpak, "CND's Stimpak");
        assert_eq!(p.input(Buttons { square: true, ..Default::default() }), Action::None, "no Doctor's Bag");
        assert_eq!(p.msg, "No Doctor's Bag");
        p.input(Buttons { down: true, ..Default::default() });
        assert_eq!(p.input(Buttons { accept: true, ..Default::default() }), Action::Item(3), "RAD's RadAway");
        assert_eq!(p.input(Buttons { square: true, ..Default::default() }), Action::Item(4), "RAD's Rad-X");
        p.input(Buttons { down: true, ..Default::default() });
        assert_eq!(p.input(Buttons { accept: true, ..Default::default() }), Action::None, "EFF");
        p.input(Buttons { down: true, ..Default::default() });
        assert_eq!(p.sel, 0, "back to CND");
    }

    #[test]
    fn items_drop_and_hotkey_bind_actions() {
        let mut p = pip();
        p.open = true;
        p.set_tab(Tab::Items);
        let row = |tab: usize, id: u32| InvRow { tab, id, name: "Item".into(), count: 1, equipped: false, weight: 1.0, value: 1 };
        p.inv = vec![row(0, 0x10), row(3, 0x30)];
        assert_eq!(p.input(Buttons { drop_item: true, ..Default::default() }), Action::Drop(0x10));
        assert_eq!(p.input(Buttons { hotkey_bind: true, ..Default::default() }), Action::BindHotkey(0x10));
        p.set_sub(3);
        assert_eq!(p.input(Buttons { drop_item: true, ..Default::default() }), Action::Drop(0x30));
        assert_eq!(p.input(Buttons { hotkey_bind: true, ..Default::default() }), Action::None, "misc items are not hotkeyed");
    }
}
