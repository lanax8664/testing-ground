//! The hotkeys menu: the player's eight hotkeys as the original's hotkey panel lays them
//! out, over its compass rose, opened on foot with `D-Pad UP` and from the Pip-Boy's ITEMS
//! (`START` on a row: assign it).
//!
//! What follows the original [documented: `menus\prefabs\hotkeys.xml`, `hotkey.xml`, read
//! as data; NVForever docs/design/weapon-wheel.md §3]: eight boxes (`HK_Item_0` … `_7`) in a
//! square around the rose, keys 1-3 along the top, 4 and 5 at the middle's left and right,
//! 6-8 along the bottom; each box its item's type icon (`hot_keys_icon_*`), its frame and
//! its number; the selected item's name under it. Key 2 is not a slot: it is Ammo Swap,
//! drawn with its own icon. An item is in one key at most (assigning it moves it)
//! [hypothesis: NVForever's move rule].
//!
//! The Vita's own [design]: a stick points at a box (the eight directions are the eight
//! boxes), a held `D-Pad UP` flicked at a box and let go uses it at once; the front screen
//! taps a box (twice: use it), drags an item from a box onto another (the two swap) or off
//! the panel (cleared), or drags the item being assigned onto a box; an empty box's `X`
//! (or `[]` on any box) opens a list of what can go in it; the selected item's picture
//! and figures beside the panel; the PlayStation buttons' pictures in the hints when the
//! PlayStation Prompts pictures are cooked (else words); the menu sounds for each step.

use nvv_render::ui::{Align, Ui, AMBER};
use std::collections::HashMap;
use std::path::Path;

pub const SLOTS: usize = 8;
/// Key 2: Ammo Swap, never an item's [documented: `hotkeys.xml` comments `HK_Item_1` out
/// for the fixed `IM_AmmoSwap` picture].
pub const AMMO_SWAP: usize = 1;

/// Each key's cell in the panel's 3 × 3 square (column, row); the middle is the rose's
/// [documented: `hotkeys.xml`, each `HK_Item_n`'s x and y].
pub const GRID: [(i32, i32); SLOTS] = [(0, 0), (1, 0), (2, 0), (0, 1), (2, 1), (0, 2), (1, 2), (2, 2)];

/// The panel on the 960 × 544 screen: its left, top and side; a box's side (a touch target
/// of 84 points, the original's 60 of a 400 panel scaled up for a finger) [design].
pub const PANEL_X: f32 = 300.0;
pub const PANEL_Y: f32 = 58.0;
pub const PANEL: f32 = 360.0;
pub const BOX: f32 = 84.0;
/// The middle of the panel (the rose's).
pub const MID: (f32, f32) = (PANEL_X + PANEL * 0.5, PANEL_Y + PANEL * 0.5);
/// The close chip at the top right.
pub const CLOSE: [f32; 4] = [842.0, 8.0, 108.0, 36.0];
/// The list of what can go in a key, at the panel's right.
pub const LIST_X: f32 = 684.0;
pub const LIST_W: f32 = 256.0;
pub const LIST_Y: f32 = 96.0;
pub const ROW_H: f32 = 34.0;
pub const ROWS: usize = 9;
/// The pictures' drawn parts, each in the top left of its texture [observed: the cooked
/// files' opaque texels: the frame 34 of 64, the selection 40 of 64 (the frame's box
/// and a glow round it), the rose 79 of 128], and the rose's side on the screen [design].
const FRAME_SIDE: f32 = 34.0;
const SELECTION_SIDE: f32 = 40.0;
const FRAME_UV: [f32; 4] = [0.0, 0.0, FRAME_SIDE / 64.0, FRAME_SIDE / 64.0];
const SELECTION_UV: [f32; 4] = [0.0, 0.0, SELECTION_SIDE / 64.0, SELECTION_SIDE / 64.0];
const ROSE_UV: [f32; 4] = [0.0, 0.0, 79.0 / 128.0, 79.0 / 128.0];
const ROSE: f32 = 250.0;
/// How far a finger moves before a touch is a drag (points).
const DRAG_START: f32 = 14.0;

/// A hotkey's type icon [documented: `textures\interface\icons\typeicons\hot_keys_icon_*`;
/// hypothesis: which item gets which, from its equip type and skill].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Icon {
    #[default]
    None,
    AmmoSwap,
    SmallGuns,
    BigGuns,
    EnergyWeapons,
    MeleeWeapons,
    UnarmedWeapons,
    ThrowWeapons,
    Mine,
    HeadWear,
    BodyWear,
    HandWear,
    Stimpack,
    Chems,
    Food,
    Alcohol,
    Books,
    RepairKit,
    SurgeryKit,
}

impl Icon {
    pub const ALL: [Icon; 18] = [
        Icon::AmmoSwap,
        Icon::SmallGuns,
        Icon::BigGuns,
        Icon::EnergyWeapons,
        Icon::MeleeWeapons,
        Icon::UnarmedWeapons,
        Icon::ThrowWeapons,
        Icon::Mine,
        Icon::HeadWear,
        Icon::BodyWear,
        Icon::HandWear,
        Icon::Stimpack,
        Icon::Chems,
        Icon::Food,
        Icon::Alcohol,
        Icon::Books,
        Icon::RepairKit,
        Icon::SurgeryKit,
    ];

    /// The picture's name under `typeicons` (and in the cooked `ui/hotkeys/`), without
    /// `hot_keys_icon_` and `.dds`.
    pub fn file(self) -> Option<&'static str> {
        Some(match self {
            Icon::None => return None,
            Icon::AmmoSwap => "ammoswap",
            Icon::SmallGuns => "smallguns",
            Icon::BigGuns => "bigguns",
            Icon::EnergyWeapons => "energyweapons",
            Icon::MeleeWeapons => "meleeweapons",
            Icon::UnarmedWeapons => "unarmedweapons",
            Icon::ThrowWeapons => "throwweapons",
            Icon::Mine => "mine",
            Icon::HeadWear => "headwear",
            Icon::BodyWear => "bodywear",
            Icon::HandWear => "handwear",
            Icon::Stimpack => "stimpack",
            Icon::Chems => "chems",
            Icon::Food => "food",
            Icon::Alcohol => "alcohol",
            Icon::Books => "books",
            Icon::RepairKit => "repair_kit",
            Icon::SurgeryKit => "surgerykit",
        })
    }

    /// Two letters for the box when the pictures are not cooked.
    fn short(self) -> &'static str {
        match self {
            Icon::None => "",
            Icon::AmmoSwap => "AMMO",
            Icon::SmallGuns => "GUN",
            Icon::BigGuns => "BIG",
            Icon::EnergyWeapons => "NRG",
            Icon::MeleeWeapons => "MEL",
            Icon::UnarmedWeapons => "UNA",
            Icon::ThrowWeapons => "THR",
            Icon::Mine => "MINE",
            Icon::HeadWear => "HEAD",
            Icon::BodyWear => "BODY",
            Icon::HandWear => "HAND",
            Icon::Stimpack => "STIM",
            Icon::Chems => "CHEM",
            Icon::Food => "FOOD",
            Icon::Alcohol => "ALC",
            Icon::Books => "BOOK",
            Icon::RepairKit => "REP",
            Icon::SurgeryKit => "DOC",
        }
    }
}

/// One key as the menu shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlotView {
    pub id: Option<u32>,
    pub label: String,
    /// Under the name (the count, the rounds, "Equipped").
    pub sub: String,
    pub equipped: bool,
    /// Whether using it does something (the item carried; Ammo Swap with another ammo).
    pub enabled: bool,
    pub icon: Icon,
    /// In the box's corner: the count or the magazine.
    pub badge: String,
    /// The lines beside the panel for the selected key.
    pub info: Vec<String>,
}

/// A row of the list of what can go in a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickRow {
    pub id: u32,
    pub name: String,
    pub count: i32,
    pub icon: Icon,
    /// The key it is in now (0-7), if any.
    pub key: Option<usize>,
}

/// The list open for a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picker {
    pub key: usize,
    pub rows: Vec<PickRow>,
    pub sel: usize,
    pub top: usize,
}

impl Picker {
    /// Scrolls the list so the chosen row shows.
    pub fn keep_in_view(&mut self) {
        if self.sel < self.top {
            self.top = self.sel;
        } else if self.sel >= self.top + ROWS {
            self.top = self.sel + 1 - ROWS;
        }
    }
}

/// What a point of the screen is in the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Slot(usize),
    /// The rose's middle (the item being assigned stands there).
    Centre,
    Close,
    Row(usize),
    /// Inside the panel, between the boxes.
    Panel,
    Outside,
}

/// A finger on the screen since it touched down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drag {
    pub from: Hit,
    pub at: (f32, f32),
    start: (f32, f32),
    pub moved: bool,
}

/// What the menu asks the world to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    None,
    Close,
    /// Use or equip key `k`'s item (the menu closes).
    Use(usize),
    /// Put the item being assigned in key `k`.
    Assign(usize),
    Clear(usize),
    Swap(usize, usize),
    AutoFill,
    /// Open the list of what can go in key `k` (the world fills it).
    List(usize),
    /// Put item `id` in key `k` (from the list).
    Put(usize, u32),
    AmmoSwap,
    /// The list closed (a step back).
    Back,
    Refused(&'static str),
}

/// This frame's buttons, sticks and touch.
#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub cross: bool,
    pub circle: bool,
    pub square: bool,
    pub triangle: bool,
    pub select: bool,
    pub start: bool,
    /// Both sticks, -1..1, y down.
    pub sticks: [(f32, f32); 2],
    /// `D-Pad UP` still held (the press that opened the menu).
    pub open_held: bool,
    /// A finger touched down this frame / where one is now.
    pub tap: Option<(f32, f32)>,
    pub finger: Option<(f32, f32)>,
    pub dt: f32,
}

/// The menu while open.
#[derive(Clone, Debug, Default)]
pub struct HotkeyWheel {
    /// Assigning from the Pip-Boy's ITEMS: the item, its name and icon.
    pub binding: Option<(u32, String, Icon)>,
    pub sel: usize,
    pub msg: String,
    /// Back to the Pip-Boy when it closes (opened from ITEMS).
    pub reopen_pipboy: bool,
    /// Opened by a `D-Pad UP` press still held, and whether a stick picked a key since.
    pub held_open: bool,
    pub flicked: bool,
    pub drag: Option<Drag>,
    pub picker: Option<Picker>,
    /// A key lit for a moment after something happened to it.
    pub flash: Option<(usize, f32)>,
    /// Seconds open (the selection's glow).
    pub age: f32,
}

impl HotkeyWheel {
    /// On foot (`D-Pad UP`, held for a flick): the last key used selected.
    pub fn quick(last: Option<usize>) -> Self {
        Self { sel: last.filter(|&k| k < SLOTS).unwrap_or(0), held_open: true, ..Self::default() }
    }

    /// From the Pip-Boy's ITEMS: the key the item is in, else the first empty one.
    pub fn bind(id: u32, name: String, icon: Icon, keys: &[Option<u32>; SLOTS]) -> Self {
        let sel = keys
            .iter()
            .position(|k| *k == Some(id))
            .or_else(|| (0..SLOTS).find(|&k| k != AMMO_SWAP && keys[k].is_none()))
            .unwrap_or(0);
        Self { binding: Some((id, name, icon)), sel, reopen_pipboy: true, ..Self::default() }
    }

    /// Lights key `k` for a moment.
    pub fn lit(&mut self, k: usize) {
        self.flash = Some((k, 0.35));
    }

    /// One frame of input: what to do, and whether the selection moved (a focus sound).
    pub fn input(&mut self, i: &Input, slots: &[SlotView; SLOTS]) -> (Command, bool) {
        let before = (self.sel, self.picker.as_ref().map(|p| p.sel));
        self.age += i.dt;
        self.flash = self.flash.and_then(|(k, t)| (t > i.dt).then_some((k, t - i.dt)));
        let cmd = self.step(i, slots);
        let after = (self.sel, self.picker.as_ref().map(|p| p.sel));
        if after != before {
            self.msg.clear();
        }
        let moved = after != before && cmd == Command::None;
        (cmd, moved)
    }

    fn step(&mut self, i: &Input, slots: &[SlotView; SLOTS]) -> Command {
        // The touch: a press starts a drag (a tap if it never moves), acted on when let go.
        if let Some(p) = i.tap {
            if self.drag.is_none() {
                self.drag = Some(Drag { from: hit(p.0, p.1, self.picker.as_ref()), at: p, start: p, moved: false });
            }
        }
        if let Some(d) = self.drag.as_mut() {
            match i.finger {
                Some(p) => {
                    d.at = p;
                    let draggable = match d.from {
                        Hit::Slot(k) => k != AMMO_SWAP && slots[k].id.is_some() && self.picker.is_none(),
                        Hit::Centre => self.binding.is_some(),
                        _ => false,
                    };
                    if draggable && (p.0 - d.start.0).hypot(p.1 - d.start.1) > DRAG_START {
                        d.moved = true;
                    }
                    if d.moved {
                        if let Hit::Slot(k) = hit(p.0, p.1, None) {
                            self.sel = k;
                        }
                    }
                }
                None => {
                    let d = self.drag.take().unwrap_or(Drag { from: Hit::Outside, at: (0.0, 0.0), start: (0.0, 0.0), moved: false });
                    return if d.moved { self.dropped(d) } else { self.tapped(d.from, slots) };
                }
            }
        }
        if let Some(p) = self.picker.as_mut() {
            let n = p.rows.len();
            if n > 0 && (i.up || i.down) {
                p.sel = if i.up { (p.sel + n - 1) % n } else { (p.sel + 1) % n };
                p.keep_in_view();
            }
            if i.left || i.right {
                // A page at a time.
                p.sel = if i.left { p.sel.saturating_sub(ROWS) } else { (p.sel + ROWS).min(n.saturating_sub(1)) };
                p.keep_in_view();
            }
            if i.cross {
                return match p.rows.get(p.sel) {
                    Some(r) => Command::Put(p.key, r.id),
                    None => Command::Back,
                };
            }
            if i.circle || i.start || i.square {
                self.picker = None;
                return Command::Back;
            }
            return Command::None;
        }
        if i.up || i.down || i.left || i.right {
            let dx = i32::from(i.right) - i32::from(i.left);
            let dy = i32::from(i.down) - i32::from(i.up);
            self.sel = step(self.sel, dx, dy);
        }
        for &(sx, sy) in &i.sticks {
            if let Some(k) = aim(sx, sy) {
                if self.held_open {
                    self.flicked = true;
                }
                self.sel = k;
            }
        }
        if self.held_open && !i.open_held {
            self.held_open = false;
            if self.flicked && self.binding.is_none() {
                return self.activate(self.sel, slots);
            }
        }
        if i.circle || i.start {
            return Command::Close;
        }
        if i.cross {
            return self.activate(self.sel, slots);
        }
        if i.triangle {
            return if self.sel != AMMO_SWAP && slots[self.sel].id.is_some() { Command::Clear(self.sel) } else { Command::Refused("Nothing to clear") };
        }
        if i.square && self.binding.is_none() {
            return if self.sel == AMMO_SWAP { Command::Refused("Key 2 is Ammo Swap") } else { Command::List(self.sel) };
        }
        if i.select && self.binding.is_none() {
            return Command::AutoFill;
        }
        Command::None
    }

    /// X on key `k` (or a second tap on it).
    fn activate(&mut self, k: usize, slots: &[SlotView; SLOTS]) -> Command {
        if self.binding.is_some() {
            return if k == AMMO_SWAP { Command::Refused("Key 2 is Ammo Swap") } else { Command::Assign(k) };
        }
        if k == AMMO_SWAP {
            return if slots[k].enabled { Command::AmmoSwap } else { Command::Refused("No other ammunition") };
        }
        match (&slots[k].id, slots[k].enabled) {
            (Some(_), true) => Command::Use(k),
            (Some(_), false) => Command::Refused("None left"),
            (None, _) => Command::List(k),
        }
    }

    fn tapped(&mut self, at: Hit, slots: &[SlotView; SLOTS]) -> Command {
        if let Some(p) = self.picker.as_mut() {
            return match at {
                Hit::Row(r) if r < p.rows.len() => {
                    p.sel = r;
                    Command::Put(p.key, p.rows[r].id)
                }
                Hit::Close => {
                    self.picker = None;
                    Command::Back
                }
                Hit::Slot(k) => {
                    self.picker = None;
                    self.sel = k;
                    Command::Back
                }
                _ => Command::None,
            };
        }
        match at {
            Hit::Slot(k) if self.binding.is_some() => {
                self.sel = k;
                self.activate(k, slots)
            }
            Hit::Slot(k) if k == self.sel => self.activate(k, slots),
            Hit::Slot(k) => {
                self.sel = k;
                Command::None
            }
            Hit::Centre if self.binding.is_none() => Command::Close,
            Hit::Close => Command::Close,
            _ => Command::None,
        }
    }

    fn dropped(&mut self, d: Drag) -> Command {
        let to = hit(d.at.0, d.at.1, None);
        match (d.from, to) {
            (Hit::Slot(k), Hit::Slot(j)) if j == k => Command::None,
            (Hit::Slot(_), Hit::Slot(AMMO_SWAP)) | (Hit::Centre, Hit::Slot(AMMO_SWAP)) => Command::Refused("Key 2 is Ammo Swap"),
            (Hit::Slot(k), Hit::Slot(j)) => {
                self.sel = j;
                Command::Swap(k, j)
            }
            (Hit::Slot(k), Hit::Outside) => Command::Clear(k),
            (Hit::Centre, Hit::Slot(j)) => {
                self.sel = j;
                Command::Assign(j)
            }
            _ => Command::None,
        }
    }
}

/// Key 2 made Ammo Swap again: an item a save (or an older New Vitas) put there moves to
/// the first empty key, else out. Whether one moved.
pub fn free_ammo_swap(keys: &mut [Option<u32>; SLOTS]) -> bool {
    let Some(id) = keys[AMMO_SWAP].take() else { return false };
    if let Some(k) = (0..SLOTS).find(|&k| k != AMMO_SWAP && keys[k].is_none()) {
        keys[k] = Some(id);
    }
    true
}

/// Puts `id` in key `k`, taking it out of any other key (one key per item). Key 2 refuses.
pub fn put(keys: &mut [Option<u32>; SLOTS], k: usize, id: u32) -> bool {
    if k == AMMO_SWAP || k >= SLOTS {
        return false;
    }
    for slot in keys.iter_mut() {
        if *slot == Some(id) {
            *slot = None;
        }
    }
    keys[k] = Some(id);
    true
}

/// Key `k`'s box on the screen `(x, y, w, h)`.
pub fn box_rect(k: usize) -> [f32; 4] {
    let (c, r) = GRID[k % SLOTS];
    let gap = (PANEL - BOX) * 0.5;
    [PANEL_X + c as f32 * gap, PANEL_Y + r as f32 * gap, BOX, BOX]
}

fn inside(r: [f32; 4], x: f32, y: f32, grow: f32) -> bool {
    x >= r[0] - grow && x <= r[0] + r[2] + grow && y >= r[1] - grow && y <= r[1] + r[3] + grow
}

/// What the point `(x, y)` is (`picker`: the list's rows when it is open).
pub fn hit(x: f32, y: f32, picker: Option<&Picker>) -> Hit {
    if inside(CLOSE, x, y, 4.0) {
        return Hit::Close;
    }
    if let Some(p) = picker {
        if (LIST_X..LIST_X + LIST_W).contains(&x) && y >= LIST_Y {
            let r = ((y - LIST_Y) / ROW_H) as usize;
            if r < ROWS && p.top + r < p.rows.len() {
                return Hit::Row(p.top + r);
            }
        }
    }
    for k in 0..SLOTS {
        // A little more than the box: a finger is wider than the frame.
        if inside(box_rect(k), x, y, 8.0) {
            return Hit::Slot(k);
        }
    }
    let gap = (PANEL - BOX) * 0.5;
    if inside([PANEL_X + gap, PANEL_Y + gap, BOX, BOX], x, y, 8.0) {
        return Hit::Centre;
    }
    if inside([PANEL_X, PANEL_Y, PANEL, PANEL], x, y, 0.0) {
        return Hit::Panel;
    }
    Hit::Outside
}

/// The key at a cell of the square (none in the middle).
pub fn key_at(c: i32, r: i32) -> Option<usize> {
    GRID.iter().position(|&g| g == (c, r))
}

/// The key a D-pad press reaches from `sel`: the next cell that way, round the square's
/// edge, over the middle.
pub fn step(sel: usize, dx: i32, dy: i32) -> usize {
    if dx == 0 && dy == 0 {
        return sel;
    }
    let (mut c, mut r) = GRID[sel % SLOTS];
    loop {
        c = (c + dx).rem_euclid(3);
        r = (r + dy).rem_euclid(3);
        if let Some(k) = key_at(c, r) {
            return k;
        }
    }
}

/// The key a stick pushed past half way points at: its eight directions are the eight
/// boxes round the middle (up is key 2, up-left key 1...).
pub fn aim(sx: f32, sy: f32) -> Option<usize> {
    if sx * sx + sy * sy < 0.55 * 0.55 {
        return None;
    }
    let sector = (sy.atan2(sx) / std::f32::consts::FRAC_PI_4).round() as i32;
    const DIRS: [(i32, i32); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];
    let (dx, dy) = DIRS[sector.rem_euclid(8) as usize];
    key_at(1 + dx, 1 + dy)
}

/// The original's pictures for the menu (cooked by `nvv-loading` into `ui/hotkeys/`): the
/// rose, a box's frame, the selection, the type icons. Small (about 0.1 MiB in all), read
/// when the menu opens and freed when it closes.
#[derive(Default)]
pub struct HotkeyArt {
    rose: Option<usize>,
    frame: Option<usize>,
    selection: Option<usize>,
    icons: HashMap<Icon, usize>,
}

impl HotkeyArt {
    pub fn load(r: &mut nvv_render::Renderer, cooked: &Path) -> HotkeyArt {
        let dir = cooked.join("ui").join("hotkeys");
        let mut read = |name: &str| -> Option<usize> {
            let bytes = std::fs::read(dir.join(format!("{name}.dds"))).ok()?;
            let gl = &r.gl;
            r.textures.load_dds(gl, &format!("hotkeys_{name}"), &bytes, 0)
        };
        let mut art = HotkeyArt { rose: read("hot_keys_rose"), frame: read("hot_keys_box"), selection: read("hot_keys_selection"), icons: HashMap::new() };
        for icon in Icon::ALL {
            if let Some(t) = icon.file().and_then(|f| read(&format!("hot_keys_icon_{f}"))) {
                art.icons.insert(icon, t);
            }
        }
        art
    }

    pub fn free(&mut self, r: &mut nvv_render::Renderer) {
        let gl = &r.gl;
        for t in [self.rose.take(), self.frame.take(), self.selection.take()].into_iter().flatten().chain(self.icons.drain().map(|(_, t)| t)) {
            r.textures.free(gl, t);
        }
    }

    pub fn count(&self) -> usize {
        [self.rose, self.frame, self.selection].iter().flatten().count() + self.icons.len()
    }
}

fn with(a: f32) -> [f32; 4] {
    [AMBER[0], AMBER[1], AMBER[2], a]
}

fn frame(ui: &mut Ui, r: [f32; 4], t: f32, color: [f32; 4]) {
    ui.rect(r[0], r[1], r[2], t, color);
    ui.rect(r[0], r[1] + r[3] - t, r[2], t, color);
    ui.rect(r[0], r[1], t, r[3], color);
    ui.rect(r[0] + r[2] - t, r[1], t, r[3], color);
}

/// A type icon in a square of side `s` centred at `(cx, cy)`, or its letters.
fn icon(ui: &mut Ui, art: &HotkeyArt, ic: Icon, cx: f32, cy: f32, s: f32, color: [f32; 4]) {
    match art.icons.get(&ic) {
        Some(&t) => ui.image(t, cx - s * 0.5, cy - s * 0.5, s, s, [0.0, 0.0, 1.0, 1.0], color),
        None if ic != Icon::None => ui.text(3, cx, cy - 11.0 * s / 56.0, 0.8 * s / 56.0, color, Align::Center, ic.short()),
        None => {}
    }
}

fn clip(ui: &Ui, font: u32, scale: f32, text: &str, w: f32) -> String {
    let mut s = text.to_string();
    if ui.measure(font, scale, &s) <= w {
        return s;
    }
    while !s.is_empty() && ui.measure(font, scale, &format!("{s}...")) > w {
        s.pop();
    }
    format!("{}...", s.trim_end())
}

/// Draws the menu. `picture`: the selected item's Pip-Boy picture (a texture).
pub fn draw(ui: &mut Ui, w: &HotkeyWheel, slots: &[SlotView; SLOTS], art: &HotkeyArt, picture: Option<usize>) {
    let t = w.age;
    ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 0.72]);
    let title = match &w.binding {
        Some((_, name, _)) => format!("ASSIGN HOTKEY: {}", name.to_uppercase()),
        None => "HOTKEYS".to_string(),
    };
    let title = clip(ui, 1, 0.95, &title, 520.0);
    ui.text(1, MID.0, 12.0, 0.95, AMBER, Align::Center, &title);

    // The close chip.
    ui.rect(CLOSE[0], CLOSE[1], CLOSE[2], CLOSE[3], [0.0, 0.0, 0.0, 0.6]);
    frame(ui, CLOSE, 1.5, with(0.6));
    let close = if w.binding.is_some() { "O) Cancel" } else { "O) Close" };
    ui.text(3, CLOSE[0] + CLOSE[2] * 0.5, CLOSE[1] + 7.0, 0.8, AMBER, Align::Center, close);

    // The rose behind the boxes.
    match art.rose {
        Some(r) => ui.image(r, MID.0 - ROSE * 0.5, MID.1 - ROSE * 0.5, ROSE, ROSE, ROSE_UV, with(0.6)),
        None => {
            ui.rect(MID.0 - 1.0, PANEL_Y + BOX, 2.0, PANEL - 2.0 * BOX, with(0.3));
            ui.rect(PANEL_X + BOX, MID.1 - 1.0, PANEL - 2.0 * BOX, 2.0, with(0.3));
        }
    }

    let dragging = w.drag.filter(|d| d.moved);
    let drop_on = dragging.and_then(|d| match hit(d.at.0, d.at.1, None) {
        Hit::Slot(k) => Some(k),
        _ => None,
    });
    for (k, s) in slots.iter().enumerate() {
        let r = box_rect(k);
        let picked = w.sel == k && w.picker.as_ref().is_none_or(|p| p.key == k);
        ui.rect(r[0], r[1], r[2], r[3], [0.0, 0.0, 0.0, 0.78]);
        if let Some((fk, left)) = w.flash {
            if fk == k {
                ui.rect(r[0], r[1], r[2], r[3], with(0.6 * left / 0.35));
            }
        }
        let glow = 0.6 + 0.25 * (t * 5.0).sin();
        if picked {
            match art.selection {
                Some(sel) => {
                    let grow = r[2] * (SELECTION_SIDE / FRAME_SIDE - 1.0) * 0.5;
                    ui.image(sel, r[0] - grow, r[1] - grow, r[2] + 2.0 * grow, r[3] + 2.0 * grow, SELECTION_UV, with(glow));
                }
                None => ui.rect(r[0], r[1], r[2], r[3], with(0.2 * glow)),
            }
        }
        let edge = if drop_on == Some(k) {
            AMBER
        } else if picked {
            with(0.95)
        } else if s.id.is_some() || k == AMMO_SWAP {
            with(0.55)
        } else {
            with(0.28)
        };
        match art.frame {
            Some(f) => ui.image(f, r[0], r[1], r[2], r[3], FRAME_UV, edge),
            None => frame(ui, r, if picked { 2.5 } else { 1.5 }, edge),
        }
        if drop_on == Some(k) {
            frame(ui, r, 3.0, AMBER);
        }
        let lifted = dragging.is_some_and(|d| d.from == Hit::Slot(k));
        let strength = if lifted {
            0.25
        } else if s.enabled || w.binding.is_some() {
            1.0
        } else {
            0.4
        };
        // Inside the frame's border (a ninth of the box).
        let inset = r[2] * 4.0 / FRAME_SIDE + 2.0;
        icon(ui, art, s.icon, r[0] + r[2] * 0.5, r[1] + r[3] * 0.5 + 3.0, 46.0, with(strength));
        ui.text(3, r[0] + inset, r[1] + inset - 3.0, 0.66, with(if picked { 1.0 } else { 0.75 }), Align::Left, &(k + 1).to_string());
        if !s.badge.is_empty() && !lifted {
            ui.text(3, r[0] + r[2] - inset, r[1] + r[3] - inset - 15.0, 0.58, with(strength.max(0.6)), Align::Right, &s.badge);
        }
        if s.equipped {
            ui.rect(r[0] + inset, r[1] + r[3] - inset - 7.0, 6.0, 6.0, AMBER);
        }
    }

    // The item being assigned stands in the middle, ready to drag.
    if let Some((_, _, ic)) = &w.binding {
        let lifted = dragging.is_some_and(|d| d.from == Hit::Centre);
        ui.rect(MID.0 - BOX * 0.5, MID.1 - BOX * 0.5, BOX, BOX, [0.0, 0.0, 0.0, 0.85]);
        frame(ui, [MID.0 - BOX * 0.5, MID.1 - BOX * 0.5, BOX, BOX], 2.0, with(0.4 + 0.4 * (t * 4.0).sin().abs()));
        icon(ui, art, *ic, MID.0, MID.1, 60.0, with(if lifted { 0.25 } else { 1.0 }));
    }
    // What a finger carries.
    if let Some(d) = dragging {
        let ic = match d.from {
            Hit::Slot(k) => slots[k].icon,
            Hit::Centre => w.binding.as_ref().map_or(Icon::None, |b| b.2),
            _ => Icon::None,
        };
        ui.rect(d.at.0 - 34.0, d.at.1 - 34.0, 68.0, 68.0, [0.0, 0.0, 0.0, 0.55]);
        frame(ui, [d.at.0 - 34.0, d.at.1 - 34.0, 68.0, 68.0], 2.0, AMBER);
        icon(ui, art, ic, d.at.0, d.at.1, 52.0, AMBER);
    }

    // The selected key's name under the panel [documented: `_SelectedText`].
    let s = &slots[w.sel];
    let name = if w.sel == AMMO_SWAP {
        "Ammo Swap".to_string()
    } else if s.id.is_some() {
        s.label.clone()
    } else {
        format!("Hotkey {} is empty", w.sel + 1)
    };
    let name = clip(ui, 1, 0.85, &name, 600.0);
    ui.text(1, MID.0, PANEL_Y + PANEL + 6.0, 0.85, AMBER, Align::Center, &name);
    if !s.sub.is_empty() {
        ui.text(3, MID.0, PANEL_Y + PANEL + 38.0, 0.8, with(0.75), Align::Center, &s.sub);
    }

    // Left: the selected item's picture.
    if let Some(p) = picture {
        let (x, y, side) = (52.0, 96.0, 200.0);
        ui.image(p, x, y, side, side, [0.0, 0.0, 1.0, 1.0], AMBER);
    }
    if s.id.is_some() || w.sel == AMMO_SWAP {
        ui.text(3, 152.0, 310.0, 0.8, with(0.8), Align::Center, &format!("HOTKEY {}", w.sel + 1));
    }

    // Right: the list, else the selected key's figures.
    match &w.picker {
        Some(p) => {
            ui.text(3, LIST_X, LIST_Y - 30.0, 0.85, AMBER, Align::Left, &format!("PUT IN HOTKEY {}", p.key + 1));
            if p.rows.is_empty() {
                ui.text(3, LIST_X, LIST_Y + 6.0, 0.8, with(0.7), Align::Left, "Nothing carried fits");
            }
            for (row, item) in p.rows.iter().enumerate().skip(p.top).take(ROWS) {
                let y = LIST_Y + (row - p.top) as f32 * ROW_H;
                let on = row == p.sel;
                if on {
                    ui.rect(LIST_X - 4.0, y, LIST_W, ROW_H - 2.0, with(0.22));
                    frame(ui, [LIST_X - 4.0, y, LIST_W, ROW_H - 2.0], 1.5, AMBER);
                }
                let a = if on { 1.0 } else { 0.7 };
                icon(ui, art, item.icon, LIST_X + 14.0, y + ROW_H * 0.5 - 1.0, 26.0, with(a));
                let right = match (item.key, item.count) {
                    (Some(k), n) if n > 1 => format!("[{}] {n}", k + 1),
                    (Some(k), _) => format!("[{}]", k + 1),
                    (None, n) if n > 1 => n.to_string(),
                    _ => String::new(),
                };
                let rw = ui.measure(3, 0.72, &right);
                let name = clip(ui, 3, 0.78, &item.name, LIST_W - 46.0 - rw - 8.0);
                ui.text(3, LIST_X + 32.0, y + 6.0, 0.78, with(a), Align::Left, &name);
                ui.text(3, LIST_X + LIST_W - 10.0, y + 8.0, 0.72, with(a), Align::Right, &right);
            }
            if p.rows.len() > ROWS {
                let h = ROWS as f32 * ROW_H;
                let bar = h * ROWS as f32 / p.rows.len() as f32;
                let at = h * p.top as f32 / p.rows.len() as f32;
                ui.rect(LIST_X + LIST_W, LIST_Y, 2.0, h, with(0.25));
                ui.rect(LIST_X + LIST_W - 1.0, LIST_Y + at, 4.0, bar, AMBER);
            }
        }
        None => {
            for (n, line) in s.info.iter().take(8).enumerate() {
                let line = clip(ui, 3, 0.8, line, LIST_W);
                ui.text(3, LIST_X, LIST_Y + n as f32 * 30.0, 0.8, with(if n == 0 { 1.0 } else { 0.75 }), Align::Left, &line);
            }
        }
    }

    if !w.msg.is_empty() {
        ui.text(3, MID.0, 480.0, 0.85, AMBER, Align::Center, &w.msg);
    }
    let hint = if w.picker.is_some() {
        "UP/DOWN) Choose   X) Put in   O) Back"
    } else if w.binding.is_some() {
        "X) Assign   /\\) Clear   Touch: drag the item onto a key"
    } else {
        "X) Use   []) Assign   /\\) Clear   SELECT) Fill   Touch: tap, drag"
    };
    ui.text(3, MID.0, 512.0, 0.78, with(0.7), Align::Center, hint);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slots() -> [SlotView; SLOTS] {
        let mut s: [SlotView; SLOTS] = Default::default();
        s[0] = SlotView { id: Some(0x10), enabled: true, ..Default::default() };
        s[4] = SlotView { id: Some(0x20), enabled: false, ..Default::default() };
        s[AMMO_SWAP].enabled = true;
        s
    }

    fn centre(k: usize) -> (f32, f32) {
        let r = box_rect(k);
        (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5)
    }

    #[test]
    fn boxes_are_on_screen_and_laid_out_as_the_original() {
        for k in 0..SLOTS {
            let r = box_rect(k);
            assert!(r[0] >= 0.0 && r[0] + r[2] <= 960.0 && r[1] >= 0.0 && r[1] + r[3] <= 544.0, "{k}: {r:?}");
            let c = centre(k);
            assert_eq!(hit(c.0, c.1, None), Hit::Slot(k));
        }
        // 1 2 3 along the top, 4 _ 5, 6 7 8 along the bottom.
        assert!(box_rect(0)[1] == box_rect(2)[1] && box_rect(0)[0] < box_rect(1)[0] && box_rect(1)[0] < box_rect(2)[0]);
        assert!(box_rect(3)[1] > box_rect(0)[1] && box_rect(3)[1] < box_rect(5)[1] && box_rect(3)[0] < box_rect(4)[0]);
        assert_eq!(hit(MID.0, MID.1, None), Hit::Centre);
        assert_eq!(hit(20.0, 500.0, None), Hit::Outside);
        assert_eq!(hit(CLOSE[0] + 10.0, CLOSE[1] + 10.0, None), Hit::Close);
    }

    #[test]
    fn dpad_steps_round_the_square_and_sticks_point_at_keys() {
        assert_eq!(step(0, 1, 0), 1);
        assert_eq!(step(1, 0, 1), 6, "over the middle");
        assert_eq!(step(3, 1, 0), 4, "over the middle");
        assert_eq!(step(2, 1, 0), 0, "round the edge");
        assert_eq!(step(0, 0, -1), 5, "round the edge");
        assert_eq!(aim(0.0, -1.0), Some(1));
        assert_eq!(aim(-0.7, -0.7), Some(0));
        assert_eq!(aim(1.0, 0.0), Some(4));
        assert_eq!(aim(0.7, 0.7), Some(7));
        assert_eq!(aim(0.1, 0.1), None);
    }

    #[test]
    fn buttons_use_assign_clear_and_refuse_key_two() {
        let s = slots();
        let mut w = HotkeyWheel::quick(Some(0));
        w.held_open = false;
        assert_eq!(w.input(&Input { cross: true, ..Default::default() }, &s).0, Command::Use(0));
        w.sel = 4;
        assert_eq!(w.input(&Input { cross: true, ..Default::default() }, &s).0, Command::Refused("None left"));
        w.sel = 3;
        assert_eq!(w.input(&Input { cross: true, ..Default::default() }, &s).0, Command::List(3), "an empty key lists what fits");
        w.sel = AMMO_SWAP;
        assert_eq!(w.input(&Input { cross: true, ..Default::default() }, &s).0, Command::AmmoSwap);
        assert_eq!(w.input(&Input { triangle: true, ..Default::default() }, &s).0, Command::Refused("Nothing to clear"));
        w.sel = 0;
        assert_eq!(w.input(&Input { triangle: true, ..Default::default() }, &s).0, Command::Clear(0));
        assert_eq!(w.input(&Input { select: true, ..Default::default() }, &s).0, Command::AutoFill);
        assert_eq!(w.input(&Input { circle: true, ..Default::default() }, &s).0, Command::Close);

        let keys = [Some(0x10), None, None, None, Some(0x20), None, None, None];
        let mut b = HotkeyWheel::bind(0x30, "Thing".into(), Icon::Food, &keys);
        assert_eq!(b.sel, 2, "the first empty key, not Ammo Swap");
        assert_eq!(HotkeyWheel::bind(0x20, "X".into(), Icon::Food, &keys).sel, 4, "where it is already");
        assert_eq!(b.input(&Input { cross: true, ..Default::default() }, &s).0, Command::Assign(2));
        b.sel = AMMO_SWAP;
        assert_eq!(b.input(&Input { cross: true, ..Default::default() }, &s).0, Command::Refused("Key 2 is Ammo Swap"));
    }

    #[test]
    fn a_held_up_flicked_at_a_key_uses_it_when_let_go() {
        let s = slots();
        let mut w = HotkeyWheel::quick(None);
        let held = Input { open_held: true, sticks: [(-0.8, -0.8), (0.0, 0.0)], ..Default::default() };
        assert_eq!(w.input(&held, &s).0, Command::None);
        assert_eq!(w.sel, 0);
        assert_eq!(w.input(&Input::default(), &s).0, Command::Use(0));
        // A tap of UP with no flick leaves it open.
        let mut w = HotkeyWheel::quick(None);
        assert_eq!(w.input(&Input { open_held: true, ..Default::default() }, &s).0, Command::None);
        assert_eq!(w.input(&Input::default(), &s).0, Command::None);
        assert!(!w.held_open);
    }

    #[test]
    fn touch_taps_select_then_use_and_drags_swap_or_clear() {
        let s = slots();
        let mut w = HotkeyWheel::quick(Some(3));
        w.held_open = false;
        let tap = |w: &mut HotkeyWheel, p: (f32, f32)| {
            w.input(&Input { tap: Some(p), finger: Some(p), ..Default::default() }, &s);
            w.input(&Input::default(), &s).0
        };
        assert_eq!(tap(&mut w, centre(0)), Command::None);
        assert_eq!(w.sel, 0);
        assert_eq!(tap(&mut w, centre(0)), Command::Use(0), "a second tap uses it");
        let drag = |w: &mut HotkeyWheel, from: (f32, f32), to: (f32, f32)| {
            w.input(&Input { tap: Some(from), finger: Some(from), ..Default::default() }, &s);
            w.input(&Input { finger: Some(to), ..Default::default() }, &s);
            w.input(&Input::default(), &s).0
        };
        assert_eq!(drag(&mut w, centre(0), centre(7)), Command::Swap(0, 7));
        assert_eq!(drag(&mut w, centre(0), (30.0, 500.0)), Command::Clear(0));
        assert_eq!(drag(&mut w, centre(0), centre(AMMO_SWAP)), Command::Refused("Key 2 is Ammo Swap"));
        assert_eq!(drag(&mut w, centre(3), centre(7)), Command::None, "an empty key is not dragged");
        let keys = [None; SLOTS];
        let mut b = HotkeyWheel::bind(0x30, "Thing".into(), Icon::Food, &keys);
        assert_eq!(drag(&mut b, MID, centre(5)), Command::Assign(5));
        assert_eq!(tap(&mut b, centre(6)), Command::Assign(6), "a tap assigns at once");
        assert_eq!(tap(&mut b, MID), Command::None, "the item's own card does not cancel");
    }

    #[test]
    fn key_two_stays_ammo_swap_and_an_item_is_in_one_key() {
        let mut keys = [Some(1), Some(2), None, Some(3), None, None, None, None];
        assert!(free_ammo_swap(&mut keys));
        assert_eq!(keys, [Some(1), None, Some(2), Some(3), None, None, None, None]);
        assert!(!free_ammo_swap(&mut keys));
        assert!(!put(&mut keys, AMMO_SWAP, 9));
        assert!(put(&mut keys, 7, 1));
        assert_eq!(keys, [None, None, Some(2), Some(3), None, None, None, Some(1)]);
        let mut full = [Some(1), Some(2), Some(3), Some(4), Some(5), Some(6), Some(7), Some(8)];
        free_ammo_swap(&mut full);
        assert_eq!(full[AMMO_SWAP], None, "no room: it goes out");
    }

    #[test]
    fn the_list_steps_and_puts_an_item_in() {
        let s = slots();
        let mut w = HotkeyWheel::quick(None);
        w.held_open = false;
        let rows = (0..12).map(|n| PickRow { id: 0x100 + n, name: format!("Item {n}"), count: 1, icon: Icon::Food, key: None }).collect();
        w.picker = Some(Picker { key: 3, rows, sel: 0, top: 0 });
        w.input(&Input { up: true, ..Default::default() }, &s);
        assert_eq!(w.picker.as_ref().map(|p| (p.sel, p.top)), Some((11, 3)), "wraps and keeps the row in view");
        assert_eq!(w.input(&Input { cross: true, ..Default::default() }, &s).0, Command::Put(3, 0x10B));
        let y = LIST_Y + ROW_H * 1.5;
        w.input(&Input { tap: Some((LIST_X + 40.0, y)), finger: Some((LIST_X + 40.0, y)), ..Default::default() }, &s);
        assert_eq!(w.input(&Input::default(), &s).0, Command::Put(3, 0x104), "a tap on a row puts it in");
        assert_eq!(w.input(&Input { circle: true, ..Default::default() }, &s).0, Command::Back);
        assert!(w.picker.is_none());
    }
}
