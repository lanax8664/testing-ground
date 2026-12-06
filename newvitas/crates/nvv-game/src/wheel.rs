//! The companion wheel, as the original's menu file lays it out [NVForever docs/spec-notes/
//! companion-wheel.md §2; engine/nvf-play/src/companion_wheel.rs]: a 760-unit square centred
//! across and raised 55, a dark matte behind the pie, eight slices (four right, four left,
//! none at the top and bottom), each with its command's icon (its other icon while the
//! companion is in the other state), the title, the picked button's words in a filled bar,
//! its context lines (HP and stimpaks, carry weight), Exit in the hub, the companion's reply
//! under the wheel. NVForever's rules (`fnv_game::companion_wheel`) say what each button
//! does; this draws it and picks a button from the pad, the stick or a touch.

use crate::mainmenu::UNIT;
use nvv_render::ui::{Align, Ui, AMBER};
use nvv_render::Renderer;
use std::collections::HashMap;
use std::path::Path;

/// The wheel's square, its raise and the matte beyond it [documented: CWM_MainRect].
pub const SIZE: f32 = 760.0;
const RAISE: f32 = 55.0;
const MATTE: f32 = 15.0;
/// A point picks a slice between these distances from the middle [documented: user4/user5].
pub const INNER: f32 = 76.0;
pub const OUTER: f32 = 332.0;
const ICON: f32 = 180.0;
const S: f32 = std::f32::consts::FRAC_PI_6;
const TITLE_Y: f32 = 110.0;
const PREVIEW_Y: f32 = 205.0;
const CONTEXT_Y: f32 = 570.0;
const EXIT_AT: [f32; 2] = [385.0, 425.0];
const SUBTITLE_Y: f32 = 740.0;
const SUBTITLE_W: f32 = 800.0;
const LABEL_WRAP: f32 = 190.0;
const TITLE_WRAP: f32 = 230.0;
const BAR: [f32; 2] = [250.0, 34.0];
const BAR_EDGE_GAP: f32 = 4.0;
/// The picked slice's picture's strength, the matte's darkness, a disabled button's.
const LIT: f32 = 0.3;
const MATTE_SHADE: f32 = 0.8;
const DISABLED: f32 = 0.5;
/// The wheel's title [NVForever's words: `companion_wheel::TITLE`].
pub const TITLE: &str = "Companion Commands";
pub const EXIT: &str = "Exit";

/// A slice: its angles (clockwise from straight up), its icon's top left (x in the square,
/// y down the view), its icons off and on, the other state's, its lit picture.
pub struct Slice {
    pub from: f32,
    pub to: f32,
    icon: [f32; 2],
    off: &'static str,
    on: &'static str,
    alt: Option<(&'static str, &'static str)>,
    picture: &'static str,
}

/// In the menu file's order (the buttons' ids 0 to 7: Aggressive/Passive, Use Stimpak,
/// Stay/Follow, Talk, Back Up, Near/Far, Open Inventory, Ranged/Melee) [documented].
pub const SLICES: [Slice; 8] = [
    Slice { from: S, to: 2.0 * S, icon: [467.0, 160.0], off: "comp_peaceful_off", on: "comp_peaceful_on", alt: Some(("comp_aggressive_off", "comp_aggressive_on")), picture: "hud_comp_slice1" },
    Slice { from: 2.0 * S, to: 3.0 * S, icon: [532.0, 275.0], off: "comp_stimpack_off", on: "comp_stimpack_on", alt: None, picture: "hud_comp_slice2" },
    Slice { from: 3.0 * S, to: 4.0 * S, icon: [532.0, 404.0], off: "comp_follow_off", on: "comp_follow_on", alt: Some(("comp_stay_off", "comp_stay_on")), picture: "hud_comp_slice3" },
    Slice { from: 4.0 * S, to: 5.0 * S, icon: [467.0, 510.0], off: "comp_talk_off", on: "comp_talk_on", alt: None, picture: "hud_comp_slice4" },
    Slice { from: 7.0 * S, to: 8.0 * S, icon: [112.0, 500.0], off: "comp_stepback_off", on: "comp_stepback_on", alt: None, picture: "hud_comp_slice5" },
    Slice { from: 8.0 * S, to: 9.0 * S, icon: [52.0, 404.0], off: "comp_stayclose_off", on: "comp_stayclose_on", alt: Some(("comp_stayfar_off", "comp_stayfar_on")), picture: "hud_comp_slice6" },
    Slice { from: 9.0 * S, to: 10.0 * S, icon: [52.0, 275.0], off: "comp_inven_off", on: "comp_inven_on", alt: None, picture: "hud_comp_slice7" },
    Slice { from: 10.0 * S, to: 11.0 * S, icon: [122.0, 160.0], off: "comp_melee_off", on: "comp_melee_on", alt: Some(("comp_ranged_off", "comp_ranged_on")), picture: "hud_comp_slice8" },
];

/// The wheel's pictures (`nvv-loading` cooks them to `ui/wheel/`).
#[derive(Default)]
pub struct WheelArt {
    pictures: HashMap<&'static str, usize>,
}

impl WheelArt {
    pub fn load(r: &mut Renderer, cooked: &Path) -> WheelArt {
        let dir = cooked.join("ui").join("wheel");
        let mut names: Vec<&'static str> = vec!["hud_comp_bkg", "hud_comp_pie"];
        for s in &SLICES {
            names.extend([s.off, s.on, s.picture]);
            if let Some((a, b)) = s.alt {
                names.extend([a, b]);
            }
        }
        let mut pictures = HashMap::new();
        for n in names {
            let Ok(bytes) = std::fs::read(dir.join(format!("{n}.dds"))) else { continue };
            let gl = &r.gl;
            // Keep DXT compression instead of expanding 512x512 wheel sheets to RGBA8 + mipmaps (~15.5 MiB saved).
            if let Some(t) = r.textures.load_dds(gl, &format!("wheel_{n}"), &bytes, 0) {
                pictures.insert(n, t);
            }
        }
        WheelArt { pictures }
    }

    /// Frees every uploaded companion-wheel texture from the GPU cache.
    pub fn free(&mut self, r: &mut Renderer) {
        let gl = &r.gl;
        for (_, tex) in self.pictures.drain() {
            r.textures.free(gl, tex);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pictures.is_empty()
    }
}

/// A button as the wheel shows it (from NVForever's `companion_wheel::State`): its words,
/// whether it shows its other icon, whether it can be picked, its context lines, and why it
/// cannot be picked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Button {
    pub label: String,
    pub alt: bool,
    pub enabled: bool,
    pub context: Option<String>,
    pub reason: Option<String>,
}

/// What a point of the wheel is: a slice, the hub (Exit), or nothing (the top and bottom,
/// beyond the pie). `dx`, `dy`: units from the wheel's middle, y down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Slice(usize),
    Hub,
    None,
}

pub fn hit(dx: f32, dy: f32) -> Spot {
    let r = (dx * dx + dy * dy).sqrt();
    if r < INNER {
        return Spot::Hub;
    }
    if r > OUTER {
        return Spot::None;
    }
    slice_at(dx, dy).map_or(Spot::None, Spot::Slice)
}

/// The slice a direction points into (y down), or None at the top and bottom.
pub fn slice_at(dx: f32, dy: f32) -> Option<usize> {
    let mut a = dx.atan2(-dy);
    if a < 0.0 {
        a += std::f32::consts::TAU;
    }
    SLICES.iter().position(|s| (s.from..s.to).contains(&a))
}

/// The pad's move from `sel`: DOWN goes on round the wheel down its side (right: the next
/// slice; left: the one before), UP back; LEFT and RIGHT cross to the other side's slice at
/// the same height. Nothing picked yet: the first slice.
pub fn navigate(sel: Option<usize>, up: bool, down: bool, left: bool, right: bool) -> Option<usize> {
    let Some(k) = sel else {
        return (up || down || left || right).then_some(if left { 7 } else { 0 });
    };
    let right_side = k < 4;
    if (left && right_side) || (right && !right_side) {
        return Some(7 - k);
    }
    let step = |by: i32| Some(((k as i32 + by).rem_euclid(8)) as usize);
    match (up, down) {
        (false, true) => step(if right_side { 1 } else { -1 }),
        (true, false) => step(if right_side { -1 } else { 1 }),
        _ => Some(k),
    }
}

/// The view's top of the wheel's square, in units (45).
pub(crate) fn top() -> f32 {
    (960.0 - SIZE) / 2.0 - RAISE
}

/// Units of the wheel's square (x across it, y down the view) to the Vita's pixels.
pub(crate) fn px(x: f32, y: f32) -> (f32, f32) {
    (480.0 + (x - SIZE / 2.0) * UNIT, y * UNIT)
}

/// A touch at pixel (`x`, `y`): where it lands on the wheel.
pub fn touched(x: f32, y: f32) -> Spot {
    let (cx, cy) = px(SIZE / 2.0, top() + SIZE / 2.0);
    hit((x - cx) / UNIT, (y - cy) / UNIT)
}

/// Words centred on unit `cx` with their top line's box at unit `y` (down the view), cut
/// into lines `wrap` units wide; returns the lines' count.
fn centred(ui: &mut Ui, font: u32, s: &str, cx: f32, y: f32, wrap: Option<f32>, color: [f32; 4]) -> usize {
    let base = match font {
        1 => 20.0,
        _ => 16.0,
    };
    let lines: Vec<String> = match wrap {
        Some(w) => s.split('\n').flat_map(|p| crate::dialogue::wrap(ui, font, UNIT, w * UNIT, p)).collect(),
        None => s.split('\n').map(str::to_string).collect(),
    };
    let pitch = if font == 1 { 31.0 } else { 25.0 };
    for (k, l) in lines.iter().enumerate() {
        let (x, py) = px(cx, y + k as f32 * pitch);
        ui.text(font, x, py + base * UNIT - ui.baseline(font, UNIT), UNIT, color, Align::Center, l);
    }
    lines.len()
}

/// Draws the wheel over the view: `buttons` in the file's order, `sel` the picked one,
/// `exit` when the hub's Exit is picked, `line` the companion's reply.
pub fn draw(ui: &mut Ui, art: &WheelArt, buttons: &[Button], sel: Option<usize>, exit: bool, line: Option<&str>) {
    let t = top();
    let pic = |ui: &mut Ui, name: &str, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]| {
        if let Some(&tex) = art.pictures.get(name) {
            let (px0, py0) = px(x, y);
            ui.image(tex, px0, py0, w * UNIT, h * UNIT, [0.0, 0.0, 1.0, 1.0], color);
        }
    };
    let bright = AMBER;
    let with = |a: f32| [AMBER[0], AMBER[1], AMBER[2], a];
    // The matte darkens the world inside the wheel, the pie over it.
    if art.pictures.contains_key("hud_comp_bkg") {
        pic(ui, "hud_comp_bkg", -MATTE, t - MATTE, SIZE + 2.0 * MATTE, SIZE + 2.0 * MATTE, [0.0, 0.0, 0.0, MATTE_SHADE]);
    } else {
        let (x, y) = px(0.0, t);
        ui.rect(x, y, SIZE * UNIT, SIZE * UNIT, [0.0, 0.0, 0.0, MATTE_SHADE]);
    }
    pic(ui, "hud_comp_pie", 0.0, t, SIZE, SIZE, bright);
    for (k, (slice, b)) in SLICES.iter().zip(buttons).enumerate() {
        let picked = sel == Some(k) && !exit;
        if picked {
            pic(ui, slice.picture, 0.0, t, SIZE, SIZE, with(LIT));
        }
        let (off, on) = match slice.alt {
            Some(alt) if b.alt => alt,
            _ => (slice.off, slice.on),
        };
        pic(ui, if picked { on } else { off }, slice.icon[0], slice.icon[1], ICON, ICON, with(if b.enabled { 1.0 } else { DISABLED }));
    }
    let cx = SIZE / 2.0;
    centred(ui, 1, TITLE, cx, TITLE_Y, Some(TITLE_WRAP), bright);
    let picked = sel.and_then(|i| buttons.get(i)).filter(|_| !exit);
    let words = if exit { Some((EXIT.to_string(), true)) } else { picked.map(|b| (b.label.clone(), b.enabled)) };
    if let Some((words, enabled)) = words {
        // The bar kept inside the empty top slice (±30° from up).
        let bar_top = PREVIEW_Y - (BAR[1] - 25.0) / 2.0;
        let room = 2.0 * ((cx - (bar_top - t + BAR[1])) * S.tan() - BAR_EDGE_GAP);
        let bar_w = BAR[0].min(room);
        let (x, y) = px(cx - bar_w / 2.0, bar_top);
        ui.rect(x, y, bar_w * UNIT, BAR[1] * UNIT, with(if enabled { 1.0 } else { DISABLED }));
        centred(ui, 3, &words, cx, PREVIEW_Y, Some(LABEL_WRAP), [0.0, 0.0, 0.0, 1.0]);
    }
    if let Some(b) = picked {
        let mut y = CONTEXT_Y;
        if let Some(ctx) = &b.context {
            let n = centred(ui, 3, ctx, cx, y, Some(LABEL_WRAP), with(if b.enabled { 1.0 } else { DISABLED }));
            y += n as f32 * 25.0 + 8.0;
        }
        if let Some(reason) = b.reason.as_deref().filter(|_| !b.enabled) {
            centred(ui, 3, reason, cx, y, Some(LABEL_WRAP + 60.0), bright);
        }
    }
    // Exit in the hub, boxed when picked.
    if exit {
        let (x, y) = px(EXIT_AT[0] - 50.0, EXIT_AT[1] - 26.0);
        ui.rect(x, y, 100.0 * UNIT, 52.0 * UNIT, with(0.35));
    }
    centred(ui, 1, EXIT, EXIT_AT[0], EXIT_AT[1] - 16.0, None, bright);
    // The companion's reply under the wheel.
    if let Some(l) = line.filter(|l| !l.is_empty()) {
        centred(ui, 1, l, cx, t + SUBTITLE_Y, Some(SUBTITLE_W), bright);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icons_lie_in_their_slices() {
        let t = top();
        assert_eq!(t, 45.0);
        for (k, s) in SLICES.iter().enumerate() {
            let (dx, dy) = (s.icon[0] + ICON / 2.0 - SIZE / 2.0, s.icon[1] - t + ICON / 2.0 - SIZE / 2.0);
            assert_eq!(hit(dx, dy), Spot::Slice(k), "icon {k}");
        }
        assert_eq!(hit(0.0, -200.0), Spot::None, "the top is no button's");
        assert_eq!(hit(0.0, 0.0), Spot::Hub);
        assert_eq!(hit(200.0, -20.0), Spot::Slice(1));
    }

    #[test]
    fn the_pad_goes_round_the_wheel() {
        assert_eq!(navigate(None, false, true, false, false), Some(0));
        assert_eq!(navigate(Some(0), false, true, false, false), Some(1), "down the right side");
        assert_eq!(navigate(Some(3), false, true, false, false), Some(4), "round the bottom");
        assert_eq!(navigate(Some(4), false, true, false, false), Some(3), "down the left side is back round");
        assert_eq!(navigate(Some(6), true, false, false, false), Some(7), "up the left side");
        assert_eq!(navigate(Some(1), false, false, true, false), Some(6), "across to the left");
        assert_eq!(navigate(Some(6), false, false, false, true), Some(1), "and back");
        assert_eq!(navigate(Some(2), false, false, false, true), Some(2), "already on the right");
    }

    #[test]
    fn a_touch_on_the_screen_finds_the_hub() {
        let (cx, cy) = px(SIZE / 2.0, top() + SIZE / 2.0);
        assert_eq!(touched(cx, cy), Spot::Hub);
        assert_eq!(touched(cx + 200.0 * UNIT, cy - 20.0 * UNIT), Spot::Slice(1));
    }
}
