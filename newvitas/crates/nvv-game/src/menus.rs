//! The original's container, barter, message and quantity menus as the Vita draws them,
//! at the places the game's interface files give (NVForever docs/spec-notes
//! barter-menu.md §2, §3, §7, §8; message-menu.md §2, §3, §5a), with the game's fonts
//! (2, `Monofonto_Large`, for rows and words; 6, `Glow_Monofonto_VL_dialogs`, for titles
//! and amounts) and pictures (`nvv-loading` cooks them to `ui/hud/`).
//!
//! Lengths are the interface's units (960 to the view's height), drawn [`MENU_SCALE`]
//! larger than the original about the view's middle: the Vita's screen is small, and the
//! menus' rows and figures read better a little larger. Text stands on its line as the
//! original's does (NVForever fonts.md §3.1: a line under its text box's top by font).

use crate::hud::{highlight, HudArt};
use crate::mainmenu::UNIT;
use nvv_render::ui::{Align, Ui, AMBER};
use std::cell::Cell;

/// How much larger than the original the menus are drawn [design: the Vita's screen].
pub const MENU_SCALE: f32 = 1.15;
/// The view's width in interface units.
const VIEW_W: f32 = 960.0 / UNIT;
/// The container and barter menus' rectangle, centred [documented: barter_menu.xml,
/// container_menu.xml].
const MENU_W: f32 = 1024.0;
const MENU_H: f32 = 800.0;
/// The menus' black backing: alpha 193.8 of 255 [observed: NVForever barter-menu.md §8].
const BACKING: f32 = 193.8 / 255.0;
/// A half: 464 × 480, the player's 20 in and down, the other's 560 further right.
const HALF_W: f32 = 464.0;
const HALF_H: f32 = 480.0;
const HALF_GAP: f32 = 560.0;
/// The list: 15 left of its half and 60 down, 365 high; rows start 32 into it (the scroll
/// bar's room); a row is its text's height and 20.
const LIST_X: f32 = -15.0;
const LIST_Y: f32 = 60.0;
const LIST_H: f32 = 365.0;
const ROW_X: f32 = 32.0;
const ROW_PAD: f32 = 20.0;
/// Font 2's one-line height and line pitch [observed: NVForever fonts.md §3.1].
const LINE_H: f32 = 32.0;
const PITCH: f32 = 35.0;
/// An item tile: a third of 530 × 120 [documented: item_stats_display.xml].
const TILE_W: f32 = 530.0 / 3.0;
const TILE_H: f32 = 40.0;
/// The interface's line thickness, 2 units [documented: globals.xml].
const LINE: f32 = 2.0;
/// A disabled button's brightness, 128 of 255.
const DIM: f32 = 128.0 / 255.0;

/// Where the original stands a font's first line under its text box's top [observed:
/// NVForever fonts.md §3.1, `text_base`].
fn text_base(font: u32) -> f32 {
    match font {
        1 => 20.0,
        6 => 22.0,
        7 => 24.0,
        8 => 30.0,
        _ => 16.0,
    }
}

/// Interface units to the Vita's pixels: `k` pixels a unit, unit (`ax`, `ay`) at pixel
/// (`px`, `py`) (the view's middle for the menus).
#[derive(Clone, Copy)]
struct V {
    k: f32,
    ax: f32,
    ay: f32,
    px: f32,
    py: f32,
}

impl V {
    const fn new() -> V {
        V { k: UNIT * MENU_SCALE, ax: VIEW_W * 0.5, ay: 480.0, px: 480.0, py: 272.0 }
    }
    /// `scale` times the original's size, unit (`ax`, `ay`) kept where the original
    /// draws it.
    fn about(scale: f32, ax: f32, ay: f32) -> V {
        V { k: UNIT * scale, ax, ay, px: ax * UNIT, py: ay * UNIT }
    }
    fn x(self, u: f32) -> f32 {
        self.px + (u - self.ax) * self.k
    }
    fn y(self, u: f32) -> f32 {
        self.py + (u - self.ay) * self.k
    }
    fn l(self, u: f32) -> f32 {
        u * self.k
    }
    fn inv_x(self, px: f32) -> f32 {
        self.ax + (px - self.px) / self.k
    }
    fn inv_y(self, py: f32) -> f32 {
        self.ay + (py - self.py) / self.k
    }
    /// The interface's line in pixels: never thinner than two.
    fn line(self) -> f32 {
        self.l(LINE).max(2.0)
    }
    /// A text box's words at (`x`, `top`) units, standing on the original's line.
    #[allow(clippy::too_many_arguments)]
    fn text(self, ui: &mut Ui, font: u32, x: f32, top: f32, color: [f32; 4], align: Align, s: &str) {
        let y = self.y(top) + self.l(text_base(font)) - ui.baseline(font, self.k);
        ui.text(font, self.x(x), y, self.k, color, align, s);
    }
    /// A text's width in units.
    fn measure(self, ui: &Ui, font: u32, s: &str) -> f32 {
        ui.measure(font, self.k, s) / self.k
    }
    fn rect(self, ui: &mut Ui, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) {
        ui.rect(self.x(x), self.y(y), self.l(w), self.l(h), color);
    }
    /// A line along `y` from `x0` to `x1`.
    fn hline(self, ui: &mut Ui, x0: f32, x1: f32, y: f32, color: [f32; 4]) {
        if x1 > x0 {
            let t = self.line();
            ui.rect(self.x(x0), self.y(y) - t * 0.5, self.x(x1) - self.x(x0), t, color);
        }
    }
    /// An upright from `y` `h` long (down when `h` > 0, up when below 0), fading out
    /// toward its far end (the shared `fade_to_bottom` / `fade_to_top` lines).
    fn fade(self, ui: &mut Ui, x: f32, y: f32, h: f32, color: [f32; 4]) {
        const STEPS: usize = 8;
        let t = self.line();
        for k in 0..STEPS {
            let a = 1.0 - (k as f32 + 0.5) / STEPS as f32;
            let (y0, y1) = (y + h * k as f32 / STEPS as f32, y + h * (k + 1) as f32 / STEPS as f32);
            let (top, bottom) = (y0.min(y1), y0.max(y1));
            ui.rect(self.x(x) - t * 0.5, self.y(top), t, self.y(bottom) - self.y(top), [color[0], color[1], color[2], color[3] * a]);
        }
    }
    /// The shared black backing with soft edges about `soft` units wide.
    fn backing(self, ui: &mut Ui, x: f32, y: f32, w: f32, h: f32, alpha: f32, soft: f32) {
        const STEPS: usize = 5;
        let c = |a: f32| [0.0, 0.0, 0.0, alpha * a];
        self.rect(ui, x + soft, y + soft, w - 2.0 * soft, h - 2.0 * soft, c(1.0));
        let step = soft / STEPS as f32;
        for k in 0..STEPS {
            let a = (k as f32 + 0.5) / STEPS as f32;
            let o = k as f32 * step;
            // The four sides' strips, each one step deep, inset by the steps before.
            self.rect(ui, x + o, y + o, w - 2.0 * o, step, c(a));
            self.rect(ui, x + o, y + h - o - step, w - 2.0 * o, step, c(a));
            self.rect(ui, x + o, y + o + step, step, h - 2.0 * o - 2.0 * step, c(a));
            self.rect(ui, x + w - o - step, y + o + step, step, h - 2.0 * o - 2.0 * step, c(a));
        }
    }
}

fn amber(k: f32) -> [f32; 4] {
    [AMBER[0] * k, AMBER[1] * k, AMBER[2] * k, 1.0]
}

/// A button of the Vita's pad, for the key hints after the buttons' words (the original
/// writes its PC keys there: "Take All A)").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pad {
    Cross,
    Circle,
    Square,
    Triangle,
}

/// A button's words and its pad hint, right-aligned at `right` units, its text box's top
/// at `top`: `Take All □)`.
fn button(ui: &mut Ui, v: V, right: f32, top: f32, label: &str, pad: Pad, color: [f32; 4]) {
    // The pad's buttons as pictures (the PlayStation Prompts mod's): the hint in the line.
    if ui.has_buttons() {
        let hint = match pad {
            Pad::Cross => "X)",
            Pad::Circle => "O)",
            Pad::Square => "[])",
            Pad::Triangle => "TRIANGLE)",
        };
        v.text(ui, 2, right, top, color, Align::Right, &format!("{label} {hint}"));
        return;
    }
    let close = v.measure(ui, 2, ")");
    let glyph = v.measure(ui, 2, "X");
    v.text(ui, 2, right, top, color, Align::Right, ")");
    let gx = right - close - glyph;
    match pad {
        Pad::Cross => v.text(ui, 2, gx, top, color, Align::Left, "X"),
        Pad::Circle => v.text(ui, 2, gx, top, color, Align::Left, "O"),
        Pad::Square => {
            // An outline as tall as a capital, on the words' line.
            let s = 18.0;
            let (x, y) = (gx + (glyph - s) * 0.5, top + text_base(2) - s);
            let t = v.line() / v.k;
            v.rect(ui, x, y, s, t, color);
            v.rect(ui, x, y + s - t, s, t, color);
            v.rect(ui, x, y, t, s, color);
            v.rect(ui, x + s - t, y, t, s, color);
        }
        Pad::Triangle => {
            let s = 20.0;
            let (cx, base) = (gx + glyph * 0.5, top + text_base(2));
            for k in 0..5 {
                let w = s * (k as f32 + 1.0) / 5.0;
                v.rect(ui, cx - w * 0.5, base - s + k as f32 * s / 5.0, w, s / 5.0, color);
            }
        }
    }
    v.text(ui, 2, gx - v.measure(ui, 2, " "), top, color, Align::Right, label);
}

/// A list's row.
#[derive(Clone, Debug, Default)]
pub struct Row {
    pub name: String,
    pub count: i32,
    /// The barter menu's price column ("--" for nothing).
    pub price: Option<String>,
    /// A filled square: the player wears or holds it.
    pub equipped: bool,
    /// An open square: chosen for the trade.
    pub offered: bool,
    /// Drawn at half brightness (a recipe the player cannot make).
    pub dim: bool,
}

impl Row {
    /// "Name (count)" when there is more than one [observed: NVForever barter-menu.md §3].
    fn label(&self) -> String {
        if self.count > 1 {
            format!("{} ({})", self.name, self.count)
        } else {
            self.name.clone()
        }
    }
}

/// One of the two halves: its heading's title and figure, its rows, the row chosen, and
/// how far its list is scrolled (units, kept between frames).
pub struct Half<'a> {
    pub title: &'a str,
    pub figure: &'a str,
    pub rows: &'a [Row],
    pub sel: Option<usize>,
    pub scroll: &'a Cell<f32>,
}

/// An item tile of the card: its column (0-2) and row (-1 above the first, 0, 1), its
/// title and value.
#[derive(Clone, Debug)]
pub struct Tile {
    pub col: u8,
    pub row: i8,
    pub title: String,
    pub value: String,
}

/// The chosen item's picture and figures.
#[derive(Clone, Debug, Default)]
pub struct Card {
    pub icon: Option<usize>,
    pub tiles: Vec<Tile>,
    /// The condition (0..1): a bar in the second row's first tile.
    pub condition: Option<f32>,
    /// The second row's other two tiles as one: the ammunition, or the effects.
    pub wide: Option<String>,
}

/// What stands between the halves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Flow {
    None,
    /// The container menu's item arrow: toward the player's half or the container's.
    Item { to_player: bool },
    /// The barter menu's caps: how many, toward whom, whether the payer has them.
    Caps { amount: i32, to_player: bool, afford: bool },
}

/// The container or barter menu.
pub struct ItemMenu<'a> {
    pub barter: bool,
    /// The player's half (left) and the container's or merchant's (right).
    pub left: Half<'a>,
    pub right: Half<'a>,
    /// Which half has the keys: 0 the left, 1 the right.
    pub focus: usize,
    pub card: Option<&'a Card>,
    pub flow: Flow,
    /// Take All / Accept, then Exit: words, pad button, whether it can be used.
    pub buttons: [(&'a str, Pad, bool); 2],
    /// The container menu's line under the menu (and the barter menu's refusals).
    pub subtitle: &'a str,
}

/// Draws the container or barter menu over the world.
pub fn draw_item_menu(ui: &mut Ui, art: &HudArt, m: &ItemMenu) {
    let v = V::new();
    let x0 = (VIEW_W - MENU_W) * 0.5;
    let y0 = (960.0 - MENU_H) * 0.5;
    // The backing: 40 left of the menu and 105 above it, 1144 × 970.
    v.backing(ui, x0 - 40.0, y0 - 105.0, 1144.0, 970.0, BACKING, 25.0);
    let (lx, hy) = (x0 + 20.0, y0 + 20.0);
    let rx = lx + HALF_GAP;
    // The barter menu's titles stand 10 above their line, the container menu's 12.5.
    let up = if m.barter { 10.0 } else { 12.5 };
    // Names wrap at 300 in the barter menu (its price column), 370 in the container menu.
    let wrap = if m.barter { 300.0 } else { 370.0 };
    for (k, (half, hx)) in [(&m.left, lx), (&m.right, rx)].into_iter().enumerate() {
        let focused = m.focus == k;
        heading(ui, art, v, hx, hy, half.title, half.figure, up, focused);
        list(ui, v, hx, hy, half, if focused { half.sel } else { None }, wrap);
        // The footer: a line along 480, its ends fading upwards to 440.
        v.hline(ui, hx, hx + HALF_W, hy + HALF_H, amber(1.0));
        v.fade(ui, hx + LINE * 0.5, hy + HALF_H, -40.0, amber(1.0));
        v.fade(ui, hx + HALF_W - LINE * 0.5, hy + HALF_H, -40.0, amber(1.0));
    }
    // The bottom bracket, 820 down the view, under both halves.
    v.hline(ui, lx, rx + HALF_W, 820.0, amber(1.0));
    v.fade(ui, lx + LINE * 0.5, 820.0, -40.0, amber(1.0));
    v.fade(ui, rx + HALF_W - LINE * 0.5, 820.0, -40.0, amber(1.0));
    match m.flow {
        Flow::None => {}
        Flow::Item { to_player } => {
            // 64 × 128, 474 right of the player's half and 250 down the view.
            if let Some(t) = if to_player { art.item_left } else { art.item_right } {
                ui.image(t, v.x(lx + 474.0), v.y(250.0), v.l(64.0), v.l(128.0), [0.0, 0.0, 1.0, 1.0], amber(1.0));
            }
        }
        Flow::Caps { amount, to_player, afford } => {
            // The arrow's rectangle 449 right of the player's half and 260 down the view;
            // toward the player everything 20 right, the picture 25 left within it and
            // the figure 7.5 right [documented: barter_menu.xml].
            let col = if afford { amber(1.0) } else { [AMBER[0], AMBER[1], AMBER[2], 64.0 / 255.0] };
            let (ax, ay) = (lx + 449.0 + if to_player { 20.0 } else { 0.0 }, 260.0);
            let pic = if to_player { art.caps_sell } else { art.caps_buy };
            if let Some(t) = pic {
                let px = ax - if to_player { 25.0 } else { 0.0 };
                ui.image(t, v.x(px), v.y(ay), v.l(120.0), v.l(360.0), [0.0, 0.0, 1.0, 1.0], col);
            }
            let fx = ax + 60.0 + if to_player { 7.5 } else { 0.0 };
            v.text(ui, 6, fx, ay + 140.0, col, Align::Center, &amount.to_string());
            let word = match ui.string("sInventoryCaps").trim() {
                "sInventoryCaps" | "" => "Caps".to_string(),
                w => w.to_string(),
            };
            v.text(ui, 2, fx, ay + 182.0, col, Align::Center, &word);
        }
    }
    if let Some(card) = m.card {
        // The picture, 256 × 256, 22 right of the player's half and 472 down from it.
        if let Some(t) = card.icon {
            ui.image(t, v.x(lx + 22.0), v.y(hy + 472.0), v.l(256.0), v.l(256.0), [0.0, 0.0, 1.0, 1.0], amber(1.0));
        }
        // The figures 535 under the halves: 287 into the menu (barter) or 307 into the
        // player's half (container).
        let cx = if m.barter { x0 + 287.0 } else { lx + 307.0 };
        draw_card(ui, v, cx, hy + 535.0, card);
    }
    // The buttons: right-aligned 10 short of the other half's end, 670 and 715 down.
    let right = rx + HALF_W - 10.0;
    for (k, (label, pad, on)) in m.buttons.iter().enumerate() {
        button(ui, v, right, 670.0 + 45.0 * k as f32, label, *pad, amber(if *on { 1.0 } else { DIM }));
    }
    if !m.subtitle.is_empty() {
        v.text(ui, 2, VIEW_W * 0.5, 800.0, amber(1.0), Align::Center, m.subtitle);
    }
}

/// What a tap hit in a Container / Barter [`ItemMenu`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemTouch {
    /// Category header (`0` left/player, `1` right/other).
    Header(usize),
    /// A visible row (`side`: `0` left/player, `1` right/other, `row`: index in that half).
    Row { side: usize, row: usize },
    /// Footer button (`0` Square/TakeAll/Accept, `1` Circle/Exit).
    Button(usize),
}

/// Computes the `(y0, h, index)` of rows in `half`'s visible list window (in interface units).
fn row_boxes(ui: &Ui, v: V, hx: f32, hy: f32, half: &Half, wrap: f32) -> Vec<(usize, f32, f32)> {
    let list_y = hy + LIST_Y;
    let lines: Vec<Vec<String>> = half.rows.iter().map(|r| crate::dialogue::wrap(ui, 2, v.k, v.l(wrap), &r.label())).collect();
    let heights: Vec<f32> = lines.iter().map(|l| LINE_H + PITCH * (l.len().max(1) - 1) as f32 + ROW_PAD).collect();
    let mut tops = Vec::with_capacity(heights.len());
    let mut total = 0.0;
    for h in &heights {
        tops.push(total);
        total += h;
    }
    let off = half.scroll.get().clamp(0.0, (total - LIST_H).max(0.0));
    let _ = hx;
    half.rows
        .iter()
        .enumerate()
        .filter_map(|(i, _)| {
            let (top, h) = (tops[i] - off, heights[i]);
            (top >= -0.5 && top + h <= LIST_H + 0.5).then_some((i, list_y + top, h))
        })
        .collect()
}

/// Hit-tests a front screen tap `(px, py)` against [`draw_item_menu`]'s layout.
pub fn item_menu_touch(ui: &Ui, m: &ItemMenu, px: f32, py: f32) -> Option<ItemTouch> {
    let v = V::new();
    let (ux, uy) = (v.inv_x(px), v.inv_y(py));
    let x0 = (VIEW_W - MENU_W) * 0.5;
    let y0 = (960.0 - MENU_H) * 0.5;
    let (lx, hy) = (x0 + 20.0, y0 + 20.0);
    let rx = lx + HALF_GAP;
    let wrap = if m.barter { 300.0 } else { 370.0 };
    let right = rx + HALF_W - 10.0;
    for k in 0..2 {
        let top = 670.0 + 45.0 * k as f32;
        if ux >= right - 240.0 && ux <= right + 10.0 && uy >= top - 4.0 && uy <= top + 40.0 {
            return Some(ItemTouch::Button(k));
        }
    }
    for (side, (half, hx)) in [(&m.left, lx), (&m.right, rx)].into_iter().enumerate() {
        if ux >= hx && ux <= hx + HALF_W && uy >= hy - 25.0 && uy <= hy + 52.0 {
            return Some(ItemTouch::Header(side));
        }
        if ux >= hx && ux <= hx + HALF_W {
            for (i, ry, rh) in row_boxes(ui, v, hx, hy, half, wrap) {
                if uy >= ry && uy <= ry + rh {
                    return Some(ItemTouch::Row { side, row: i });
                }
            }
        }
    }
    None
}

/// What a tap hit in [`draw_recipe_menu`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipeTouch {
    Filter,
    Row(usize),
    Button(usize),
}

/// Hit-tests a front screen tap `(px, py)` against [`draw_recipe_menu`]'s layout.
pub fn recipe_menu_touch(ui: &Ui, m: &RecipeMenu, px: f32, py: f32) -> Option<RecipeTouch> {
    let v = V::new();
    let (ux, uy) = (v.inv_x(px), v.inv_y(py));
    let x0 = (VIEW_W - MENU_W) * 0.5;
    let y0 = (960.0 - MENU_H) * 0.5;
    let (lx, hy) = (x0 + 20.0, y0 + 20.0);
    let rx = lx + HALF_GAP;
    let right = rx + HALF_W - 10.0;
    for k in 0..2 {
        let top = 670.0 + 45.0 * k as f32;
        if ux >= right - 240.0 && ux <= right + 10.0 && uy >= top - 4.0 && uy <= top + 40.0 {
            return Some(RecipeTouch::Button(k));
        }
    }
    if ux >= lx && ux <= lx + HALF_W && uy >= hy - 25.0 && uy <= hy + 52.0 {
        return Some(RecipeTouch::Filter);
    }
    if ux >= lx && ux <= lx + HALF_W {
        let half = Half { title: m.title, figure: "", rows: m.rows, sel: m.sel, scroll: m.scroll };
        for (i, ry, rh) in row_boxes(ui, v, lx, hy, &half, 370.0) {
            if uy >= ry && uy <= ry + rh {
                return Some(RecipeTouch::Row(i));
            }
        }
    }
    None
}

/// What a tap hit in [`draw_quantity`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum QuantityTouch {
    Fraction(f32),
    Step(i32),
    Ok,
    Cancel,
}

/// Hit-tests a front screen tap `(px, py)` against [`draw_quantity`].
pub fn quantity_touch(px: f32, py: f32) -> Option<QuantityTouch> {
    let v = V::new();
    let (ux, uy) = (v.inv_x(px), v.inv_y(py));
    let (bw, bh) = (740.0, 370.0);
    let (bx, by) = ((VIEW_W - bw) * 0.5, (960.0 - bh) * 0.5);
    let (fx, fy) = (bx + 22.0, by + 42.0);
    let (mx, my, mw, mh) = (fx + 149.5, fy + 115.0, 391.0, 24.0);
    if ux >= fx + 100.0 && ux < mx && uy >= my - 20.0 && uy <= my + mh + 20.0 {
        return Some(QuantityTouch::Step(-1));
    }
    if ux > mx + mw && ux <= fx + 590.0 && uy >= my - 20.0 && uy <= my + mh + 20.0 {
        return Some(QuantityTouch::Step(1));
    }
    if ux >= mx && ux <= mx + mw && uy >= my - 18.0 && uy <= my + mh + 18.0 {
        return Some(QuantityTouch::Fraction(((ux - mx) / mw).clamp(0.0, 1.0)));
    }
    let btn_r = fx + 665.0;
    if ux >= btn_r - 220.0 && ux <= btn_r + 16.0 {
        if uy >= fy + 150.0 && uy <= fy + 194.0 {
            return Some(QuantityTouch::Ok);
        }
        if uy >= fy + 195.0 && uy <= fy + 240.0 {
            return Some(QuantityTouch::Cancel);
        }
    }
    None
}

struct MessageLayout {
    lines: Vec<String>,
    shown: usize,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    tw: f32,
    list_w: f32,
    list_y: f32,
    row_h: f32,
    list_h: f32,
}

fn message_layout(ui: &Ui, v: V, title: &str, text: &str, buttons: &[&str]) -> MessageLayout {
    let wrap_at = 620.0;
    let mut lines: Vec<String> = Vec::new();
    for para in text.split('\n') {
        if para.trim().is_empty() {
            lines.push(String::new());
        } else {
            lines.extend(crate::dialogue::wrap(ui, 2, v.k, v.l(wrap_at), para));
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let widest_line = lines.iter().map(|l| v.measure(ui, 2, l)).fold(0.0, f32::max);
    let widest_button = buttons.iter().map(|b| v.measure(ui, 2, b)).fold(0.0, f32::max);
    let tw = if title.is_empty() { 0.0 } else { v.measure(ui, 6, title) };
    let list_w = widest_button + 80.0;
    let w = (widest_line + 80.0).max(60.0 + tw + 10.0 + 60.0).max(list_w + 80.0).clamp(200.0, 700.0);
    let text_h = if lines.is_empty() { 0.0 } else { LINE_H + PITCH * (lines.len() - 1) as f32 };
    let row_h = LINE_H + ROW_PAD;
    let list_h = row_h * buttons.len() as f32;
    let mut h = 43.0 + text_h + 20.0 + list_h + 20.0;
    let room = 960.0 - 120.0;
    let mut shown = lines.len();
    while h > room && shown > 1 {
        shown -= 1;
        h -= PITCH;
    }
    let (x, y) = ((VIEW_W - w) * 0.5, (960.0 - h) * 0.5);
    let shown_h = if shown == 0 { 0.0 } else { LINE_H + PITCH * (shown - 1) as f32 };
    let list_y = y + 43.0 + shown_h + 20.0;
    MessageLayout { lines, shown, x, y, w, h, tw, list_w, list_y, row_h, list_h }
}

/// Hit-tests a front screen tap `(px, py)` against [`draw_message`]'s button rows.
pub fn message_touch(ui: &Ui, title: &str, text: &str, buttons: &[&str], px: f32, py: f32) -> Option<usize> {
    let v = V::new();
    let (ux, uy) = (v.inv_x(px), v.inv_y(py));
    let m = message_layout(ui, v, title, text, buttons);
    let mid = m.x + m.w * 0.5 + 3.5;
    let fw = m.list_w.max(180.0);
    if ux >= mid - fw * 0.5 && ux <= mid + fw * 0.5 {
        for k in 0..buttons.len() {
            let ry = m.list_y + m.row_h * k as f32;
            if uy >= ry && uy <= ry + m.row_h {
                return Some(k);
            }
        }
    }
    None
}

/// A half's heading: the line along its top with its ends fading down, the title in
/// font 6 between the category arrows, the figure right-aligned at 449.
#[allow(clippy::too_many_arguments)]
fn heading(ui: &mut Ui, art: &HudArt, v: V, hx: f32, hy: f32, title: &str, figure: &str, up: f32, focused: bool) {
    heading_with(ui, art, v, hx, hy, title, figure, up, Some(focused));
}

/// [`heading`], its arrows shown (bright when `arrows` is `Some(true)`) or not (`None`).
#[allow(clippy::too_many_arguments)]
fn heading_with(ui: &mut Ui, art: &HudArt, v: V, hx: f32, hy: f32, title: &str, figure: &str, up: f32, arrows: Option<bool>) {
    let col = amber(1.0);
    let show_arrows = arrows.is_some();
    let arrows = amber(if arrows == Some(true) { 1.0 } else { DIM });
    let tw = v.measure(ui, 6, title);
    // The arrows 17.5 × 35, the left one at 30, the right one after the title; the
    // line resumes 20 after it.
    let (aw, ah) = (17.5, 35.0);
    let ay = hy - up + 1.5;
    let right_arrow = hx + 50.0 + tw + 2.5;
    if show_arrows {
        if let Some(t) = art.arrow_left {
            ui.image(t, v.x(hx + 30.0), v.y(ay), v.l(aw), v.l(ah), [0.0, 0.0, 1.0, 1.0], arrows);
        }
        if let Some(t) = art.arrow_right {
            ui.image(t, v.x(right_arrow), v.y(ay), v.l(aw), v.l(ah), [0.0, 0.0, 1.0, 1.0], arrows);
        }
    }
    v.hline(ui, hx, hx + 10.0, hy, col);
    v.hline(ui, right_arrow + aw + 20.0, hx + HALF_W, hy, col);
    v.fade(ui, hx + LINE * 0.5, hy, 40.0, col);
    v.fade(ui, hx + HALF_W - LINE * 0.5, hy, 40.0, col);
    v.text(ui, 6, hx + 50.0, hy - up, col, Align::Left, title);
    if !figure.is_empty() {
        v.text(ui, 2, hx + 449.0, hy + 20.0, col, Align::Right, figure);
    }
}

/// A half's list: its rows (wrapped names, the price column, the squares), the chosen
/// row's highlight box, scrolled to keep it in the window, and the scroll bar when the
/// rows overflow.
fn list(ui: &mut Ui, v: V, hx: f32, hy: f32, half: &Half, sel: Option<usize>, wrap: f32) {
    let (list_x, list_y) = (hx + LIST_X, hy + LIST_Y);
    let row_x = list_x + ROW_X;
    let lines: Vec<Vec<String>> = half.rows.iter().map(|r| crate::dialogue::wrap(ui, 2, v.k, v.l(wrap), &r.label())).collect();
    let heights: Vec<f32> = lines.iter().map(|l| LINE_H + PITCH * (l.len().max(1) - 1) as f32 + ROW_PAD).collect();
    let mut tops = Vec::with_capacity(heights.len());
    let mut total = 0.0;
    for h in &heights {
        tops.push(total);
        total += h;
    }
    // Keep the chosen row in the window, and the window over the rows.
    let mut off = half.scroll.get();
    if let Some(s) = sel.filter(|s| *s < tops.len()) {
        if tops[s] < off {
            off = tops[s];
        }
        if tops[s] + heights[s] > off + LIST_H {
            off = tops[s] + heights[s] - LIST_H;
        }
    }
    off = off.clamp(0.0, (total - LIST_H).max(0.0));
    half.scroll.set(off);
    let col = amber(1.0);
    for (i, r) in half.rows.iter().enumerate() {
        let (top, h) = (tops[i] - off, heights[i]);
        if top < -0.5 || top + h > LIST_H + 0.5 {
            continue;
        }
        let y = list_y + top;
        let col = if r.dim { amber(DIM) } else { col };
        if sel == Some(i) {
            // The highlight box: the list less 37 wide, a unit less high than the row.
            highlight(ui, v.x(row_x), v.y(y), v.l(HALF_W - 37.0), v.l(h - 1.0));
        }
        if r.equipped || r.offered {
            // A 25 × 25 square at (15, 15): filled for what is worn, open for an offer.
            let (sx, sy, s) = (row_x + 15.0, y + 15.0, 25.0);
            if r.equipped && !r.offered {
                v.rect(ui, sx, sy, s, s, col);
            } else {
                let t = v.line() / v.k;
                v.rect(ui, sx, sy, s, t, col);
                v.rect(ui, sx, sy + s - t, s, t, col);
                v.rect(ui, sx, sy, t, s, col);
                v.rect(ui, sx + s - t, sy, t, s, col);
            }
        }
        for (k, l) in lines[i].iter().enumerate() {
            v.text(ui, 2, row_x + 40.0, y + ROW_PAD + PITCH * k as f32, col, Align::Left, l);
        }
        if let Some(p) = &r.price {
            v.text(ui, 2, row_x + 403.0, y + ROW_PAD, col, Align::Right, p);
        }
    }
    if total > LIST_H {
        // The scroll bar at the list's left, 32 wide: arrows 16 high at its ends, the
        // marker 6 wide 12 in, at least 32 high [documented: scrollbar_vert.xml].
        let cx = list_x + 16.0;
        triangle(ui, v, cx, list_y, 16.0, 16.0, true, col);
        triangle(ui, v, cx, list_y + LIST_H - 16.0, 16.0, 16.0, false, col);
        let track = LIST_H - 32.0;
        let mh = (track * LIST_H / total).max(32.0).min(track);
        let my = list_y + 16.0 + (track - mh) * (off / (total - LIST_H)).clamp(0.0, 1.0);
        v.rect(ui, list_x + 12.0, my, 6.0, mh, col);
    }
}

/// A small triangle `w` × `h` with its top at `y`, pointing up or down.
#[allow(clippy::too_many_arguments)]
fn triangle(ui: &mut Ui, v: V, cx: f32, y: f32, w: f32, h: f32, pointing_up: bool, col: [f32; 4]) {
    const STEPS: usize = 6;
    for k in 0..STEPS {
        let f = (k as f32 + 1.0) / STEPS as f32;
        let ww = w * if pointing_up { f } else { 1.0 - k as f32 / STEPS as f32 };
        v.rect(ui, cx - ww * 0.5, y + h * k as f32 / STEPS as f32, ww, h / STEPS as f32, col);
    }
}

/// The item's figures at (`cx`, `cy`): its tiles (a line along each one's top and one
/// fading down its right side, the title at 5 and the value right-aligned 10 before its
/// end, both 20 down), the condition's bar, the wide tile.
fn draw_card(ui: &mut Ui, v: V, cx: f32, cy: f32, card: &Card) {
    let col = amber(1.0);
    let frame = |ui: &mut Ui, x: f32, y: f32, w: f32| {
        v.hline(ui, x, x + w - 2.0, y, col);
        v.fade(ui, x + w - 2.0 - LINE * 0.5, y, TILE_H, col);
    };
    for t in &card.tiles {
        let (x, y) = (cx + TILE_W * f32::from(t.col), cy + TILE_H * f32::from(t.row));
        frame(ui, x, y, TILE_W);
        v.text(ui, 2, x + 5.0, y + 20.0, col, Align::Left, &t.title);
        v.text(ui, 2, x + TILE_W - 10.0, y + 20.0, col, Align::Right, &t.value);
    }
    let y = cy + TILE_H;
    if let Some(c) = card.condition {
        frame(ui, cx, y, TILE_W);
        v.text(ui, 2, cx + 5.0, y + 20.0, col, Align::Left, "CND");
        // The bar 62 in, 15 down, 20 high, 72 short of the tile.
        let (bx, by, bw, bh) = (cx + 62.0, y + 15.0, TILE_W - 72.0, 20.0);
        v.rect(ui, bx, by, bw, bh, [AMBER[0], AMBER[1], AMBER[2], 0.25]);
        v.rect(ui, bx, by, bw * c.clamp(0.0, 1.0), bh, amber(175.0 / 255.0));
    }
    if let Some(w) = card.wide.as_deref().filter(|w| !w.is_empty()) {
        let x = cx + TILE_W;
        frame(ui, x, y, TILE_W * 2.0);
        v.text(ui, 2, x + 5.0, y + 20.0, col, Align::Left, w);
    }
}

/// The recipe menu (a workbench's, a campfire's, a reloading bench's).
pub struct RecipeMenu<'a> {
    /// The list: its title ("RECIPES", or the subcategory its arrows chose), the recipes
    /// (dim: not makeable now), the chosen one, the scroll.
    pub title: &'a str,
    pub rows: &'a [Row],
    pub sel: Option<usize>,
    pub scroll: &'a Cell<f32>,
    /// Where it is made (the category's name).
    pub made_at: &'a str,
    /// The words over the skill and the ingredients.
    pub skill_word: &'a str,
    pub ingredients_word: &'a str,
    /// The skill ("Survival (45/30)") and whether the player has it.
    pub skill: Option<(String, bool)>,
    /// Each ingredient ("Pinyon Nuts (3/2)") and whether the player has enough.
    pub ingredients: &'a [(String, bool)],
    /// The first output's picture and figures.
    pub card: Option<&'a Card>,
    pub buttons: [(&'a str, Pad, bool); 2],
    pub subtitle: &'a str,
}

/// Draws the recipe menu as the container menu's frame holds it [documented:
/// `menus\recipe_menu.xml`, NVForever crafting.md §3]: the recipes at the left, the chosen
/// one at the right (where it is made, the skill it needs, its ingredients with what the
/// player has of each, dimmer when short), the first output's picture and figures under
/// the list, Accept and Exit.
pub fn draw_recipe_menu(ui: &mut Ui, art: &HudArt, m: &RecipeMenu) {
    let v = V::new();
    let x0 = (VIEW_W - MENU_W) * 0.5;
    let y0 = (960.0 - MENU_H) * 0.5;
    v.backing(ui, x0 - 40.0, y0 - 105.0, 1144.0, 970.0, BACKING, 25.0);
    let (lx, hy) = (x0 + 20.0, y0 + 20.0);
    let rx = lx + HALF_GAP;
    let col = amber(1.0);
    heading_with(ui, art, v, lx, hy, m.title, "", 12.5, Some(true));
    let half = Half { title: m.title, figure: "", rows: m.rows, sel: m.sel, scroll: m.scroll };
    list(ui, v, lx, hy, &half, m.sel, 370.0);
    heading_with(ui, art, v, rx, hy, m.made_at, "", 12.5, None);
    for hx in [lx, rx] {
        v.hline(ui, hx, hx + HALF_W, hy + HALF_H, col);
        v.fade(ui, hx + LINE * 0.5, hy + HALF_H, -40.0, col);
        v.fade(ui, hx + HALF_W - LINE * 0.5, hy + HALF_H, -40.0, col);
    }
    // The chosen recipe at the right: the skill, then the ingredients one under the other.
    let mut y = hy + 45.0;
    if m.sel.is_some() {
        v.text(ui, 2, rx + 20.0, y, col, Align::Left, m.skill_word);
        let (skill, met) = m.skill.clone().unwrap_or_else(|| ("--".to_string(), true));
        v.text(ui, 2, rx + HALF_W - 20.0, y, amber(if met { 1.0 } else { DIM }), Align::Right, &skill);
        y += 55.0;
        v.hline(ui, rx + 20.0, rx + HALF_W - 20.0, y, amber(DIM));
        y += 10.0;
        v.text(ui, 2, rx + 20.0, y, col, Align::Left, m.ingredients_word);
        y += PITCH + 5.0;
        for (text, enough) in m.ingredients {
            let c = amber(if *enough { 1.0 } else { DIM });
            for (k, l) in crate::dialogue::wrap(ui, 2, v.k, v.l(HALF_W - 70.0), text).iter().enumerate() {
                if y > hy + HALF_H - 45.0 {
                    break;
                }
                v.text(ui, 2, rx + 50.0 + if k > 0 { 20.0 } else { 0.0 }, y, c, Align::Left, l);
                y += PITCH;
            }
        }
    }
    v.hline(ui, lx, rx + HALF_W, 820.0, col);
    v.fade(ui, lx + LINE * 0.5, 820.0, -40.0, col);
    v.fade(ui, rx + HALF_W - LINE * 0.5, 820.0, -40.0, col);
    if let Some(card) = m.card {
        // The output's picture, 22 right of the list box and 472 under it [documented:
        // `RM_ItemIcon`], and its figures as the container menu's.
        if let Some(t) = card.icon {
            ui.image(t, v.x(lx + 22.0), v.y(hy + 472.0), v.l(256.0), v.l(256.0), [0.0, 0.0, 1.0, 1.0], col);
        }
        draw_card(ui, v, lx + 307.0, hy + 535.0, card);
    }
    let right = rx + HALF_W - 10.0;
    for (k, (label, pad, on)) in m.buttons.iter().enumerate() {
        button(ui, v, right, 670.0 + 45.0 * k as f32, label, *pad, amber(if *on { 1.0 } else { DIM }));
    }
    if !m.subtitle.is_empty() {
        v.text(ui, 2, VIEW_W * 0.5, 800.0, col, Align::Center, m.subtitle);
    }
}

/// The message box: `title` (none for an empty one), the text, the buttons one under
/// the other, `sel` framed (none before a choice).
pub fn draw_message(ui: &mut Ui, title: &str, text: &str, buttons: &[&str], sel: Option<usize>) {
    let v = V::new();
    let m = message_layout(ui, v, title, text, buttons);
    let (x, y, w, h, tw) = (m.x, m.y, m.w, m.h, m.tw);
    // The backing: a tenth wider and three tenths taller, soft above and below.
    v.backing(ui, x - w * 0.05, y - h * 0.15, w * 1.1, h * 1.3, 0.9, 30.0);
    let col = amber(1.0);
    // The top line, broken for the title (10 before and after it, the title 60 in and 10
    // above the line), its ends fading down 40.
    if title.is_empty() {
        v.hline(ui, x, x + w, y, col);
    } else {
        v.hline(ui, x, x + 50.0, y, col);
        v.hline(ui, x + 60.0 + tw + 10.0, x + w, y, col);
        v.text(ui, 6, x + 60.0, y - 10.0, col, Align::Left, title);
    }
    v.fade(ui, x + LINE * 0.5, y, 40.0, col);
    v.fade(ui, x + w - LINE * 0.5, y, 40.0, col);
    for (k, l) in m.lines.iter().take(m.shown).enumerate() {
        v.text(ui, 2, x + 40.0, y + 43.0 + PITCH * k as f32, col, Align::Left, l);
    }
    // The list centred with room for a scroll bar at its left; the frame the list less 37
    // wide, 3.5 right of the box's middle [hypothesis: NVForever message-menu.md §5a].
    let mid = x + w * 0.5 + 3.5;
    for (k, b) in buttons.iter().enumerate() {
        let ry = m.list_y + m.row_h * k as f32;
        if sel == Some(k) {
            let fw = m.list_w - 37.0;
            highlight(ui, v.x(mid - fw * 0.5), v.y(ry), v.l(fw), v.l(m.row_h - 1.0));
        }
        v.text(ui, 2, mid, ry + ROW_PAD, col, Align::Center, b);
    }
    let bottom = m.list_y + m.list_h + 20.0;
    v.hline(ui, x, x + w, bottom, col);
    v.fade(ui, x + LINE * 0.5, bottom, -40.0, col);
    v.fade(ui, x + w - LINE * 0.5, bottom, -40.0, col);
}

/// The quantity prompt ("How many?") over a menu: `amount` of `most`, the meter, its
/// arrows, the amount, Ok and Cancel [documented: quantity_menu.xml; NVForever
/// barter-menu.md §7].
pub fn draw_quantity(ui: &mut Ui, art: &HudArt, question: &str, ok: &str, cancel: &str, amount: i32, most: i32) {
    let v = V::new();
    let (bw, bh) = (740.0, 370.0);
    let (bx, by) = ((VIEW_W - bw) * 0.5, (960.0 - bh) * 0.5);
    v.backing(ui, bx, by, bw, bh, 0.92, 25.0);
    // The frame, 22 in and 42 down, 690 wide: a top and a bottom bracket 290 apart, each
    // a line with 50-long ends fading toward the other.
    let (fx, fy, fw) = (bx + 22.0, by + 42.0, 690.0);
    let col = amber(1.0);
    for (y, h) in [(fy, 50.0), (fy + 290.0, -50.0)] {
        v.hline(ui, fx, fx + fw, y, col);
        v.fade(ui, fx + LINE * 0.5, y, h, col);
        v.fade(ui, fx + fw - LINE * 0.5, y, h, col);
    }
    v.text(ui, 2, fx + 345.0, fy + 50.0, col, Align::Center, question);
    // The meter at (149.5, 115), 391 × 24: a ground at a quarter of the colour, the tick
    // picture repeated as far as the amount reaches; its arrows at 130 and 549.
    let (mx, my, mw, mh) = (fx + 149.5, fy + 115.0, 391.0, 24.0);
    v.rect(ui, mx, my, mw, mh, [AMBER[0], AMBER[1], AMBER[2], 0.25]);
    let f = if most > 0 { (amount as f32 / most as f32).clamp(0.0, 1.0) } else { 0.0 };
    let ticks = ((mw * f) / 8.0).floor() as usize;
    for k in 0..ticks {
        let tx = mx + 8.0 * k as f32;
        match art.tick {
            Some(t) => ui.image(t, v.x(tx), v.y(my), v.l(8.0), v.l(mh), [0.0, 0.0, 1.0, 20.0 / 32.0], col),
            None => v.rect(ui, tx, my, 6.0, mh, col),
        }
    }
    let ay = my + mh * 0.5 - 17.5;
    if let Some(t) = art.arrow_left {
        ui.image(t, v.x(fx + 130.0), v.y(ay), v.l(17.5), v.l(35.0), [0.0, 0.0, 1.0, 1.0], col);
    }
    if let Some(t) = art.arrow_right {
        ui.image(t, v.x(fx + 549.0), v.y(ay), v.l(17.5), v.l(35.0), [0.0, 0.0, 1.0, 1.0], col);
    }
    v.text(ui, 6, fx + 345.0, fy + 170.0, col, Align::Center, &amount.to_string());
    button(ui, v, fx + 665.0, fy + 155.0, ok, Pad::Cross, col);
    button(ui, v, fx + 665.0, fy + 200.0, cancel, Pad::Circle, col);
}

/// The dialogue's band: 1080 wide, centred, about 0.87 dark [NVForever dialogue-menu.md
/// §2, §3: the file's alpha reads lighter than the pictures show].
const BAND_W: f32 = 1080.0;
const BAND_ALPHA: f32 = 0.87;
/// The line and the choices are centred on 744 (0.8 of the height inside the safe zone),
/// kept 40 above the safe zone's bottom.
const TALK_MID: f32 = 744.0;
/// Font 6's line: 38 high, the next 38 lower [NVForever fonts.md §3.1].
const TALK_LINE: f32 = 38.0;
/// The choices' list: at least 110 high, at most 290 (whole choices only) [NVForever
/// dialogue-menu.md §3].
const TALK_LIST_MAX: f32 = 290.0;
const TALK_LIST_MIN: f32 = 110.0;
/// The safe zone above and below [documented: `iSafeZoneY` 15].
const SAFE_Y: f32 = 15.0;
/// The dialogue drawn this much larger than the original, about its middle line.
const TALK_SCALE: f32 = 1.1;

/// The safe zone at the sides: 15 at 4:3, 15 × 1280 / the view's width in units wider
/// [hypothesis: NVForever dialogue-menu.md §3].
fn safe_x() -> f32 {
    15.0 * 1280.0 / VIEW_W
}

/// A line as the original shows it: without the acting notes in braces ("{Sadly}Okay."
/// reads "Okay."; a note closed by ")" ends there) [NVForever dialogue-menu.md §4].
pub fn shown_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut skipping = false;
    for c in s.chars() {
        match (skipping, c) {
            (false, '{') => skipping = true,
            (true, '}' | ')') => skipping = false,
            (true, _) => {}
            (false, c) => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The speaker's name at the top right: font 7, its right end 50 short of the safe zone's
/// edge and its top 170 under it, the safe zone counted twice [documented:
/// dialog_menu.xml].
fn talk_name(ui: &mut Ui, name: &str) {
    if name.is_empty() {
        return;
    }
    let v = V::about(TALK_SCALE, VIEW_W - 2.0 * safe_x() - 50.0, 2.0 * SAFE_Y + 170.0);
    v.text(ui, 7, VIEW_W - 2.0 * safe_x() - 50.0, 2.0 * SAFE_Y + 170.0, amber(1.0), Align::Right, name);
}

/// The dialogue's view about its middle line, moved up when the band would leave the view.
fn talk_view(band_top: f32, band_bottom: f32) -> V {
    let mut v = V::about(TALK_SCALE, VIEW_W * 0.5, TALK_MID);
    let over = v.y(band_bottom) - (544.0 - 4.0);
    if over > 0.0 {
        v.py -= over;
    }
    let under = v.y(band_top);
    if under < 0.0 {
        v.py -= under;
    }
    v
}

/// The actor's line while it is said: the band and the words (font 6) centred on the
/// middle line, the name. Returns the band's rectangle in pixels (a tap on it goes on).
pub fn draw_talk_line(ui: &mut Ui, name: &str, text: &str) -> [f32; 4] {
    let base = V::about(TALK_SCALE, VIEW_W * 0.5, TALK_MID);
    let text = shown_text(text);
    // The words start 60 into the band and wrap 120 short of it.
    let lines = crate::dialogue::wrap(ui, 6, base.k, base.l(BAND_W - 120.0), &text);
    let lines = &lines[..lines.len().min(6)];
    let h = TALK_LINE * lines.len().max(1) as f32;
    let top = TALK_MID - h * 0.5;
    // The band: 45 above the words, their height and 80.
    let (bx, by, bh) = (VIEW_W * 0.5 - BAND_W * 0.5, top - 45.0, h + 80.0);
    let v = talk_view(by, by + bh);
    v.backing(ui, bx, by, BAND_W, bh, BAND_ALPHA, 14.0);
    for (k, l) in lines.iter().enumerate() {
        v.text(ui, 6, bx + 60.0, top + TALK_LINE * k as f32, amber(1.0), Align::Left, l);
    }
    talk_name(ui, name);
    [v.x(bx), v.y(by), v.l(BAND_W), v.l(bh)]
}

/// The choices (their words, and whether said before: dimmer), `sel` framed: the band,
/// the brackets above and below the list, the rows (font 6) scrolled by whole choices to
/// keep `sel` in sight, the scroll bar when they do not all fit, the name. Returns each
/// shown choice's rectangle in pixels with its index.
pub fn draw_talk_choices(ui: &mut Ui, name: &str, choices: &[(String, bool)], sel: usize) -> Vec<([f32; 4], usize)> {
    let base = V::about(TALK_SCALE, VIEW_W * 0.5, TALK_MID);
    // The list: 20 into the band, 1010 wide; the rows right of the scroll bar's 32, 5
    // short of its end; a row's words 25 in and 15 down, wrapped 40 short of the row.
    let bx = VIEW_W * 0.5 - BAND_W * 0.5;
    let (list_x, list_w) = (bx + 20.0, 1010.0);
    let (row_x, row_w) = (list_x + 32.0, list_w - 32.0 - 5.0);
    let rows: Vec<Vec<String>> = choices.iter().map(|(t, _)| crate::dialogue::wrap(ui, 6, base.k, base.l(row_w - 40.0), &shown_text(t))).collect();
    let heights: Vec<f32> = rows.iter().map(|r| TALK_LINE * r.len().max(1) as f32 + 20.0).collect();
    // The list's height: the whole choices from the top that fit the most, at every
    // scroll [NVForever dialogue-menu.md §3].
    let mut list_h = 0.0;
    for h in &heights {
        if list_h + h > TALK_LIST_MAX && list_h > 0.0 {
            break;
        }
        list_h += h;
    }
    let list_h = list_h.max(TALK_LIST_MIN);
    let sel = sel.min(choices.len().saturating_sub(1));
    // The first choice shown: the fewest scrolled with `sel` whole in the list.
    let mut first = 0;
    while first < sel && heights[first..=sel].iter().sum::<f32>() > list_h {
        first += 1;
    }
    let list_y = TALK_MID - list_h * 0.5;
    // The brackets: lines 15 right of the list and as wide, 20 above it and 10 under it;
    // the band from 30 above the one to 30 under the other.
    let (top_line, bottom_line) = (list_y - 20.0, list_y + list_h + 10.0);
    let (by, bh) = (top_line - 30.0, bottom_line - top_line + 60.0);
    let v = talk_view(by, by + bh);
    v.backing(ui, bx, by, BAND_W, bh, BAND_ALPHA, 14.0);
    let col = amber(1.0);
    for (y, h) in [(top_line, 40.0), (bottom_line, -40.0)] {
        v.hline(ui, list_x + 15.0, list_x + 15.0 + list_w, y, col);
        v.fade(ui, list_x + 15.0 + LINE * 0.5, y, h, col);
        v.fade(ui, list_x + 15.0 + list_w - LINE * 0.5, y, h, col);
    }
    let mut hits = Vec::new();
    let mut y = list_y;
    for i in first..choices.len() {
        let h = heights[i];
        if y + h > list_y + list_h + 0.5 {
            break;
        }
        if i == sel {
            highlight(ui, v.x(row_x), v.y(y), v.l(row_w), v.l(h - 1.0));
        }
        // Said before: at the disabled brightness, 128 of 255.
        let c = if choices[i].1 && i != sel { amber(DIM) } else { col };
        for (k, l) in rows[i].iter().enumerate() {
            // The rows stand 7.2 higher than the file puts them [observed: NVForever
            // dialogue-menu.md §3].
            v.text(ui, 6, row_x + 25.0, y + 15.0 - 7.2 + TALK_LINE * k as f32, c, Align::Left, l);
        }
        hits.push(([v.x(row_x), v.y(y), v.l(row_w), v.l(h)], i));
        y += h;
    }
    let total: f32 = heights.iter().sum();
    if total > list_h + 0.5 {
        // The scroll bar at the list's left: its arrows at the ends, a marker 40 long on
        // a track from 60 under the list's top to 52 above its bottom, placed by the
        // first choice shown.
        let cx = list_x + 16.0;
        triangle(ui, v, cx, list_y, 16.0, 16.0, true, col);
        triangle(ui, v, cx, list_y + list_h - 16.0, 16.0, 16.0, false, col);
        let (t0, t1) = (list_y + 60.0 - 20.0, list_y + list_h - 52.0 - 20.0);
        let last_first = (0..choices.len()).find(|&f| heights[f..].iter().sum::<f32>() <= list_h).unwrap_or(0).max(1);
        let f = (first as f32 / last_first as f32).clamp(0.0, 1.0);
        v.rect(ui, list_x + 13.0, t0 + (t1 - t0).max(0.0) * f, 6.0, 40.0, col);
    }
    talk_name(ui, name);
    hits
}

/// A line said aloud outside a conversation, at the bottom middle of the HUD: font 7,
/// centred, broken at 800, the first line's base 633 under the view's top, lines 38 apart,
/// without the speaker's name [NVForever corner-messages.md §8].
pub fn draw_subtitle(ui: &mut Ui, text: &str, alpha: f32) {
    let v = V::about(1.0, 0.0, 0.0);
    let text = shown_text(text);
    let lines = crate::dialogue::wrap(ui, 7, v.k, v.l(800.0), &text);
    for (k, l) in lines.iter().take(3).enumerate() {
        v.text(ui, 7, VIEW_W * 0.5, 633.0 - text_base(7) + 38.0 * k as f32, [AMBER[0], AMBER[1], AMBER[2], alpha], Align::Center, l);
    }
}

/// The items' pictures (`ui/icons/`, cooked by `nvv-loading`): the index of each item's
/// picture, and the one texture the chosen item's picture is read into (one shown at a
/// time, so one slot is reused).
#[derive(Default)]
pub struct ItemIcons {
    dir: std::path::PathBuf,
    index: std::collections::HashMap<u32, u32>,
    /// The STATS lists' records (`stats.txt`): by kind and lower-case name, the picture's
    /// number and the description.
    named: std::collections::HashMap<(String, String), (Option<u32>, String)>,
    slot: Option<usize>,
    /// The picture in the slot, and the last picture that could not be read.
    in_slot: Option<u32>,
    failed: Option<u32>,
}

impl ItemIcons {
    /// Reads `ui/icons/index.txt` and `stats.txt` under the cooked folder (none: no
    /// pictures).
    pub fn load(cooked: &std::path::Path) -> ItemIcons {
        let dir = cooked.join("ui").join("icons");
        let text = std::fs::read_to_string(dir.join("index.txt")).unwrap_or_default();
        let index = text
            .lines()
            .filter_map(|l| {
                let mut f = l.split_whitespace();
                Some((u32::from_str_radix(f.next()?, 16).ok()?, f.next()?.parse().ok()?))
            })
            .collect();
        let named = std::fs::read_to_string(dir.join("stats.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.splitn(4, '\t').collect();
                (f.len() == 4).then(|| ((f[0].to_string(), f[1].to_ascii_lowercase()), (f[2].parse().ok(), f[3].replace("\\n", "\n"))))
            })
            .collect();
        ItemIcons { dir, index, named, ..ItemIcons::default() }
    }

    /// How many items have a picture.
    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// How many S.P.E.C.I.A.L., skills and perks have words.
    pub fn named_len(&self) -> usize {
        self.named.len()
    }

    /// The texture holding `item`'s picture, read into the slot when another was there;
    /// None for an item without one.
    pub fn show(&mut self, r: &mut nvv_render::Renderer, item: u32) -> Option<usize> {
        let n = *self.index.get(&item)?;
        self.show_picture(r, n)
    }

    /// A STATS record's picture (read into the same slot) and its description, by its
    /// kind (`AVIF`, `PERK`) and name.
    pub fn stat(&mut self, r: &mut nvv_render::Renderer, kind: &str, name: &str) -> Option<(Option<usize>, String)> {
        let (n, desc) = self.named.get(&(kind.to_string(), name.to_ascii_lowercase()))?.clone();
        Some((n.and_then(|n| self.show_picture(r, n)), desc))
    }

    fn show_picture(&mut self, r: &mut nvv_render::Renderer, n: u32) -> Option<usize> {
        if self.in_slot == Some(n) {
            return self.slot;
        }
        if self.failed == Some(n) {
            // Not read before: do not read the card again every frame.
            return None;
        }
        self.failed = Some(n);
        let bytes = std::fs::read(self.dir.join(format!("{n}.dds"))).ok()?;
        let gl = &r.gl;
        match self.slot {
            Some(t) => {
                if !r.textures.replace_dds(gl, t, &bytes, 0) {
                    return None;
                }
            }
            None => self.slot = Some(r.textures.load_dds(gl, "item_icon", &bytes, 0)?),
        }
        self.failed = None;
        self.in_slot = Some(n);
        self.slot
    }
}

/// The categories a heading's arrows step through: everything, then the Pip-Boy's ITEMS
/// pages (weapons, apparel, aid, misc, ammunition).
pub const CATEGORIES: [&str; 6] = ["", "Weapons", "Apparel", "Aid", "Misc", "Ammo"];

/// Whether an item of Pip-Boy page `tab` (0 weapons .. 4 ammunition) shows under
/// category `cat` (0 all).
pub fn in_category(cat: usize, tab: usize) -> bool {
    cat == 0 || cat == tab + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_cover_every_page() {
        for tab in 0..5 {
            assert!(in_category(0, tab));
            assert_eq!((1..CATEGORIES.len()).filter(|c| in_category(*c, tab)).count(), 1);
        }
    }

    #[test]
    fn acting_notes_are_left_out() {
        assert_eq!(shown_text("{questioning}You know how to play Caravan?"), "You know how to play Caravan?");
        assert_eq!(shown_text("{Sadly)Okay."), "Okay.");
        assert_eq!(shown_text("[SUCCEEDED] {pleased} Fine."), "[SUCCEEDED] Fine.");
    }

    #[test]
    fn row_labels_count_stacks() {
        let r = Row { name: "Stimpak".into(), count: 3, ..Row::default() };
        assert_eq!(r.label(), "Stimpak (3)");
        let r = Row { name: "Stimpak".into(), count: 1, ..Row::default() };
        assert_eq!(r.label(), "Stimpak");
    }

    #[test]
    fn the_scaled_menu_stays_on_the_view() {
        let v = V::new();
        // The menu's rectangle and its lowest pieces (the picture to 828, the bracket at
        // 820) stay inside the Vita's 960 × 544.
        let x0 = (VIEW_W - MENU_W) * 0.5;
        assert!(v.x(x0) >= 0.0 && v.x(x0 + 20.0 + HALF_GAP + HALF_W) <= 960.0);
        assert!(v.y(80.0 + 20.0 - 12.5) >= 0.0 && v.y(80.0 + 20.0 + 472.0 + 256.0) <= 544.0);
    }

    #[test]
    fn quantity_modal_touch_hits_buttons_and_slider() {
        let v = V::new();
        let (bw, bh) = (740.0, 370.0);
        let (fx, fy) = ((VIEW_W - bw) * 0.5 + 22.0, (960.0 - bh) * 0.5 + 42.0);
        assert_eq!(quantity_touch(v.x(fx + 149.5 + 391.0 * 0.5), v.y(fy + 125.0)), Some(QuantityTouch::Fraction(0.5)));
        assert_eq!(quantity_touch(v.x(fx + 620.0), v.y(fy + 170.0)), Some(QuantityTouch::Ok));
        assert_eq!(quantity_touch(v.x(fx + 620.0), v.y(fy + 215.0)), Some(QuantityTouch::Cancel));
    }
}
