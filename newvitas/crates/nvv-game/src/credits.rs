//! The credits requested by the ending's `ExitGame` command, read from the installed game.

use crate::mainmenu::UNIT;
use nvv_render::{ui::{Align, Ui}, Renderer};
use std::{collections::HashMap, path::Path};

enum Row {
    Text { x: f32, font: u32, align: Align, color: [f32; 4], text: String },
    Image { x: f32, width: f32, height: f32, alpha: f32, file: String },
}

pub struct Credits {
    rows: Vec<(f32, Row)>,
    images: HashMap<String, Option<usize>>,
    height: f32,
    scroll: f32,
}

impl Credits {
    pub fn load(renderer: &mut Renderer, ui: &Ui, cooked: &Path) -> Option<Self> {
        let dir = cooked.join("ui/credits");
        let src = std::fs::read_to_string(dir.join("credits.txt")).ok()?;
        let (rows, height) = parse(&src, |font| (ui.baseline(font, 1.0) / 0.8).max(20.0));
        if rows.is_empty() { return None; }
        let mut images = HashMap::new();
        for (_, row) in &rows {
            if let Row::Image { file, .. } = row {
                images.entry(file.clone()).or_insert_with(|| {
                    let bytes = std::fs::read(dir.join(file)).ok()?;
                    renderer.textures.load_dds_smooth(&renderer.gl, &format!("credits_{file}"), &bytes)
                });
            }
        }
        Some(Self { rows, images, height, scroll: 0.0 })
    }

    pub fn update(&mut self, dt: f32) -> bool {
        self.update_input(dt, false, false, false)
    }

    /// Advances scrolling with optional directional/speed controls (`up` rewinds, `down`/`fast` accelerates).
    pub fn update_input(&mut self, dt: f32, up: bool, down: bool, fast: bool) -> bool {
        let mult = if up && !down { -2.0 } else if down || fast { 3.0 } else { 1.0 };
        self.scroll = (self.scroll + dt * 60.0 * mult).max(0.0);
        self.scroll < self.height + 544.0 / UNIT
    }

    /// Frees any uploaded credits textures from the GPU texture cache.
    pub fn free(&mut self, renderer: &mut Renderer) {
        let gl = &renderer.gl;
        for (_, slot) in self.images.drain() {
            if let Some(id) = slot {
                renderer.textures.free(gl, id);
            }
        }
    }

    pub fn draw(&self, ui: &mut Ui) {
        ui.rect(0.0, 0.0, 960.0, 544.0, [8.0 / 255.0, 8.0 / 255.0, 20.0 / 255.0, 1.0]);
        for (y, row) in &self.rows {
            let y = 544.0 + (y - self.scroll) * UNIT;
            if y > 544.0 || y < -90.0 { continue; }
            match row {
                Row::Text { x, font, align, color, text } => ui.text(*font, 480.0 + x * UNIT, y, UNIT, *color, *align, text),
                Row::Image { x, width, height, alpha, file } => {
                    if let Some(Some(image)) = self.images.get(file) {
                        ui.image(*image, 480.0 + x * UNIT, y, width * UNIT, height * UNIT,
                                 [0.0, 0.0, 1.0, 1.0], [1.0, 1.0, 1.0, *alpha]);
                    }
                }
            }
        }
    }
}

fn parse(source: &str, line_height: impl Fn(u32) -> f32) -> (Vec<(f32, Row)>, f32) {
    let (mut x, mut y) = (0.0, 0.0);
    let mut font = 7;
    let mut color = [1.0; 4];
    let mut align = Align::Left;
    let mut rows = Vec::new();
    for line in source.lines().filter(|line| !line.starts_with('*')) {
        let mut text = String::new();
        let mut rest = line;
        let mut has_command = false;
        while let Some((plain, after)) = rest.split_once('<') {
            text.push_str(plain);
            let Some((tag, tail)) = after.split_once('>') else { rest = &rest[plain.len()..]; break };
            rest = tail;
            let Some((key, value)) = tag.split_once(':') else { continue };
            has_command = true;
            match key {
                "X" => set_coord(&mut x, value),
                "Y" => set_coord(&mut y, value),
                "F" => if let Ok(n) = value.parse() { font = n; },
                "J" => align = match value { "C" => Align::Center, "R" => Align::Right, _ => Align::Left },
                "C" => {
                    if let Ok(values) = value.split(',').map(str::parse::<u8>).collect::<Result<Vec<_>, _>>() {
                        if let Ok(values) = <[u8; 4]>::try_from(values) {
                            color = values.map(|v| f32::from(v) / 255.0);
                        }
                    }
                }
                "I" => {
                    let parts: Vec<_> = value.split(',').map(str::trim).collect();
                    if let [w, h, a, file] = parts.as_slice() {
                        let (Ok(width), Ok(height), Ok(alpha)) = (w.parse::<f32>(), h.parse::<f32>(), a.parse::<u8>()) else { continue };
                        if !file.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_') || !file.to_ascii_lowercase().ends_with(".dds") { continue; }
                        rows.push((y, Row::Image { x, width, height, alpha: f32::from(alpha) / 255.0, file: file.to_ascii_lowercase() }));
                        y += height;
                    }
                }
                _ => {}
            }
        }
        text.push_str(rest);
        if !text.trim().is_empty() {
            rows.push((y, Row::Text { x, font, align, color, text: text.trim().to_string() }));
            y += line_height(font);
        } else if !has_command {
            y += line_height(font);
        }
    }
    (rows, y)
}

fn set_coord(coord: &mut f32, raw: &str) {
    let raw = raw.trim();
    let Ok(value) = raw.parse::<f32>() else { return };
    *coord = if raw.starts_with(['+', '-']) { *coord + value } else { value };
}

#[cfg(test)]
#[test]
fn retains_text_relative_positions_and_embedded_art() {
    let text = "*comment\n<X:-80><Y:0><J:C><F:7>\n<C:255,128,0,255>First<Y:-4>\n<I:0064,0032,128,Logo.dds>\nSecond\n";
    let (rows, height) = parse(text, |_| 24.0);
    assert_eq!(height, 76.0);
    assert_eq!(rows.len(), 3);
    assert!(matches!(&rows[0], (-4.0, Row::Text { x, font: 7, align: Align::Center, text, .. }) if *x == -80.0 && text == "First"));
    assert!(matches!(&rows[1], (20.0, Row::Image { file, width: 64.0, height: 32.0, .. }) if file == "logo.dds"));
    assert!(matches!(&rows[2], (52.0, Row::Text { text, .. }) if text == "Second"));
}
