//! The pause menu's Settings page: the original's gameplay settings (Difficulty, Hardcore
//! Mode, sights and autosaves), Display, Audio and Controls. Kept in
//! `ux0:data/newvitas/settings.txt` (`key value` lines). Hardcore belongs to the saved game.

use nvv_audio::Volume;

pub const ROWS: [Row; 23] = [
    Row::Difficulty, Row::Hardcore, Row::TrueIronSights, Row::SaveOnTravel, Row::SaveOnWait, Row::SaveOnRest,
    Row::Brightness, Row::HudColor, Row::PipColor, Row::HudOpacity, Row::Crosshair, Row::Subtitles, Row::DialogueSubtitles,
    Row::Volume(Volume::Master), Row::Volume(Volume::Effects), Row::Volume(Volume::Footsteps),
    Row::Volume(Volume::Voice), Row::Volume(Volume::Music), Row::Volume(Volume::Radio),
    Row::Look, Row::InvertY, Row::Gyro, Row::Ds4,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Group {
    Gameplay,
    Display,
    Audio,
    Controls,
}

impl Group {
    const ALL: [Self; 4] = [Self::Gameplay, Self::Display, Self::Audio, Self::Controls];
    pub const LABELS: [&'static str; 4] = ["Gameplay", "Display", "Audio", "Controls"];

    pub fn first(self) -> usize {
        ROWS.iter().position(|row| row.group() == self).expect("settings group has rows")
    }

    pub fn step(self, by: i32) -> Self {
        Self::ALL[(self as i32 + by).rem_euclid(Self::ALL.len() as i32) as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Difficulty,
    Hardcore,
    TrueIronSights,
    Look,
    InvertY,
    Gyro,
    /// A DualShock 4 (or 3) through a Bluetooth plugin (ds34vita, ds4vita): its L1/R1,
    /// L3/R3 read, and the pad's ports 0 and 1 both read.
    Ds4,
    Brightness,
    HudColor,
    PipColor,
    HudOpacity,
    Crosshair,
    Subtitles,
    DialogueSubtitles,
    SaveOnTravel,
    SaveOnWait,
    SaveOnRest,
    Volume(Volume),
}

impl Row {
    pub fn group(self) -> Group {
        match self {
            Row::Difficulty | Row::Hardcore | Row::TrueIronSights | Row::SaveOnTravel | Row::SaveOnWait | Row::SaveOnRest => Group::Gameplay,
            Row::Brightness | Row::HudColor | Row::PipColor | Row::HudOpacity | Row::Crosshair | Row::Subtitles | Row::DialogueSubtitles => Group::Display,
            Row::Volume(_) => Group::Audio,
            Row::Look | Row::InvertY | Row::Gyro | Row::Ds4 => Group::Controls,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Row::Difficulty => "Difficulty",
            Row::Hardcore => "Hardcore Mode",
            Row::TrueIronSights => "True Iron Sights",
            Row::Look => "Look Sensitivity",
            Row::InvertY => "Invert Y Axis",
            Row::Gyro => "Gyro Aiming",
            Row::Ds4 => "DualShock 4 Controller",
            Row::Brightness => "Brightness",
            Row::HudColor => "HUD Color",
            Row::PipColor => "Pip-Boy Color",
            Row::HudOpacity => "HUD Opacity",
            Row::Crosshair => "Crosshair",
            Row::Subtitles => "General Subtitles",
            Row::DialogueSubtitles => "Dialogue Subtitles",
            Row::SaveOnTravel => "Save on Travel",
            Row::SaveOnWait => "Save on Wait",
            Row::SaveOnRest => "Save on Rest",
            Row::Volume(volume) => VOLUMES[volume as usize].1,
        }
    }
}

const VOLUMES: [(&str, &str); Volume::ALL.len()] = [
    ("volume_master", "Master"), ("volume_effects", "Effects"), ("volume_footsteps", "Footsteps"),
    ("volume_voice", "Voice"), ("volume_music", "Music"), ("volume_radio", "Radio"),
];

/// The HUD colours to choose from: name and colour (the first is the game's amber).
pub const HUD_COLORS: [(&str, [f32; 3]); 5] = [
    ("Amber", [1.0, 0.71, 0.26]),
    ("Green", [0.10, 1.0, 0.36]),
    ("Blue", [0.30, 0.75, 1.0]),
    ("White", [0.92, 0.92, 0.92]),
    ("Red", [1.0, 0.30, 0.22]),
];

/// The difficulty levels' names [documented: GECK wiki GetGameDifficulty, levels 0-4].
pub const DIFFICULTIES: [&str; 5] = ["Very Easy", "Easy", "Normal", "Hard", "Very Hard"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// 0 Very Easy … 4 Very Hard.
    pub difficulty: u8,
    pub true_iron_sights: bool,
    /// 1 … 10, 5 the view's turn as before.
    pub look: u8,
    pub invert_y: bool,
    pub gyro: bool,
    /// A DualShock 4 through a Bluetooth plugin ([`Row::Ds4`]); off by default.
    pub ds4: bool,
    /// The picture's brightness, 1 … 10, 5 as cooked [the original's Display page has a
    /// Brightness slider; here one more colour grade after the world's].
    pub brightness: u8,
    /// Index into [`HUD_COLORS`].
    pub hud_color: u8,
    /// Old settings use the HUD color until a separate Pip-Boy color is chosen.
    pub pip_color: Option<u8>,
    pub hud_opacity: u8,
    pub crosshair: bool,
    pub subtitles: bool,
    pub dialogue_subtitles: bool,
    pub save_on_travel: bool,
    pub save_on_wait: bool,
    pub save_on_rest: bool,
    volumes: [u8; Volume::ALL.len()],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            difficulty: 2, true_iron_sights: true, look: 5, invert_y: false, gyro: true, ds4: false, brightness: 5, hud_color: 0, pip_color: None,
            hud_opacity: 100, crosshair: true, subtitles: true, dialogue_subtitles: true,
            save_on_travel: true, save_on_wait: true, save_on_rest: true, volumes: [100; Volume::ALL.len()],
        }
    }
}

impl Settings {
    /// The right stick's turn rate against the old one (5 is 1).
    pub fn look_scale(&self) -> f32 {
        0.4 + 0.12 * self.look.clamp(1, 10) as f32
    }

    /// The brightness setting as a multiplier of the picture (5 is 1).
    pub fn brightness_scale(&self) -> f32 {
        0.7 + 0.06 * self.brightness.clamp(1, 10) as f32
    }

    /// The HUD's colour now.
    pub fn hud_rgb(&self) -> [f32; 3] {
        HUD_COLORS[self.hud_color as usize % HUD_COLORS.len()].1
    }

    fn pip_index(&self) -> usize {
        self.pip_color.unwrap_or(self.hud_color) as usize % HUD_COLORS.len()
    }

    pub fn pip_rgb(&self) -> [f32; 3] {
        HUD_COLORS[self.pip_index()].1
    }

    pub fn apply_audio(&self, mixer: &mut nvv_audio::Mixer) {
        for volume in Volume::ALL {
            mixer.set_volume(volume, self.volumes[volume as usize] as f32 * 0.01);
        }
    }

    /// A row's value as the page writes it (`hardcore` the game's).
    pub fn value(&self, row: Row, hardcore: bool) -> String {
        let on = |b: bool| if b { "On" } else { "Off" }.to_string();
        match row {
            Row::Difficulty => DIFFICULTIES[self.difficulty.min(4) as usize].to_string(),
            Row::Hardcore => on(hardcore),
            Row::TrueIronSights => on(self.true_iron_sights),
            Row::Look => self.look.to_string(),
            Row::InvertY => on(self.invert_y),
            Row::Gyro => on(self.gyro),
            Row::Ds4 => on(self.ds4),
            Row::Brightness => self.brightness.to_string(),
            Row::HudColor => HUD_COLORS[self.hud_color as usize % HUD_COLORS.len()].0.to_string(),
            Row::PipColor => HUD_COLORS[self.pip_index()].0.to_string(),
            Row::HudOpacity => format!("{}%", self.hud_opacity),
            Row::Crosshair => on(self.crosshair),
            Row::Subtitles => on(self.subtitles),
            Row::DialogueSubtitles => on(self.dialogue_subtitles),
            Row::SaveOnTravel => on(self.save_on_travel),
            Row::SaveOnWait => on(self.save_on_wait),
            Row::SaveOnRest => on(self.save_on_rest),
            Row::Volume(volume) => format!("{}%", self.volumes[volume as usize]),
        }
    }

    /// Steps a row's value by `by` (±1). Hardcore is the caller's (the game holds it).
    pub fn step(&mut self, row: Row, by: i32) {
        let percentage = |n: u8| (i32::from(n) + 10 * by).clamp(0, 100) as u8;
        match row {
            Row::Difficulty => self.difficulty = (self.difficulty as i32 + by).clamp(0, 4) as u8,
            Row::TrueIronSights => self.true_iron_sights = !self.true_iron_sights,
            Row::Look => self.look = (self.look as i32 + by).clamp(1, 10) as u8,
            Row::InvertY => self.invert_y = !self.invert_y,
            Row::Gyro => self.gyro = !self.gyro,
            Row::Ds4 => self.ds4 = !self.ds4,
            Row::Brightness => self.brightness = (self.brightness as i32 + by).clamp(1, 10) as u8,
            Row::HudColor => self.hud_color = (self.hud_color as i32 + by).rem_euclid(HUD_COLORS.len() as i32) as u8,
            Row::PipColor => self.pip_color = Some((self.pip_index() as i32 + by).rem_euclid(HUD_COLORS.len() as i32) as u8),
            Row::HudOpacity => self.hud_opacity = percentage(self.hud_opacity),
            Row::Crosshair => self.crosshair = !self.crosshair,
            Row::Subtitles => self.subtitles = !self.subtitles,
            Row::DialogueSubtitles => self.dialogue_subtitles = !self.dialogue_subtitles,
            Row::SaveOnTravel => self.save_on_travel = !self.save_on_travel,
            Row::SaveOnWait => self.save_on_wait = !self.save_on_wait,
            Row::SaveOnRest => self.save_on_rest = !self.save_on_rest,
            Row::Volume(volume) => self.volumes[volume as usize] = percentage(self.volumes[volume as usize]),
            Row::Hardcore => {}
        }
    }

    pub fn write(&self) -> String {
        [
            ("difficulty", self.difficulty),
            ("true_iron_sights", self.true_iron_sights as u8),
            ("look", self.look),
            ("invert_y", self.invert_y as u8),
            ("gyro", self.gyro as u8),
            ("ds4", self.ds4 as u8),
            ("brightness", self.brightness),
            ("hud_color", self.hud_color),
            ("pip_color", self.pip_color.unwrap_or(u8::MAX)),
            ("hud_opacity", self.hud_opacity),
            ("crosshair", self.crosshair as u8),
            ("subtitles", self.subtitles as u8),
            ("dialogue_subtitles", self.dialogue_subtitles as u8),
            ("save_on_travel", self.save_on_travel as u8),
            ("save_on_wait", self.save_on_wait as u8),
            ("save_on_rest", self.save_on_rest as u8),
        ]
        .into_iter()
        .chain(VOLUMES.into_iter().zip(self.volumes).map(|((key, _), value)| (key, value)))
        .map(|(k, v)| format!("{k} {v}"))
        .collect::<Vec<_>>()
        .join("\n")
            + "\n"
    }

    pub fn read(text: &str) -> Settings {
        let mut s = Settings::default();
        for l in text.lines() {
            let mut f = l.split_whitespace();
            let (Some(k), Some(v)) = (f.next(), f.next()) else { continue };
            let n: Option<u8> = v.parse().ok();
            match (k, n) {
                ("difficulty", Some(n)) => s.difficulty = n.min(4),
                ("true_iron_sights", Some(n)) => s.true_iron_sights = n != 0,
                ("look", Some(n)) => s.look = n.clamp(1, 10),
                ("invert_y", Some(n)) => s.invert_y = n != 0,
                ("gyro", Some(n)) => s.gyro = n != 0,
                ("ds4", Some(n)) => s.ds4 = n != 0,
                ("brightness", Some(n)) => s.brightness = n.clamp(1, 10),
                ("hud_color", Some(n)) => s.hud_color = n % HUD_COLORS.len() as u8,
                ("pip_color", Some(n)) => s.pip_color = (usize::from(n) < HUD_COLORS.len()).then_some(n),
                ("hud_opacity", Some(n)) => s.hud_opacity = n.min(100),
                ("crosshair", Some(n)) => s.crosshair = n != 0,
                ("subtitles", Some(n)) => s.subtitles = n != 0,
                ("dialogue_subtitles", Some(n)) => s.dialogue_subtitles = n != 0,
                ("save_on_travel", Some(n)) => s.save_on_travel = n != 0,
                ("save_on_wait", Some(n)) => s.save_on_wait = n != 0,
                ("save_on_rest", Some(n)) => s.save_on_rest = n != 0,
                (key, Some(n)) => {
                    if let Some(index) = VOLUMES.iter().position(|(name, _)| *name == key) {
                        s.volumes[index] = n.min(100);
                    }
                }
                _ => {}
            }
        }
        s
    }

    pub fn load(path: &std::path::Path) -> Settings {
        std::fs::read_to_string(path).map(|t| Settings::read(&t)).unwrap_or_default()
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        std::fs::write(path, self.write())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_step() {
        let mut s = Settings::default();
        assert_eq!(s.look_scale(), 1.0, "5 turns as before");
        s.step(Row::Difficulty, 1);
        s.step(Row::Difficulty, 5);
        s.step(Row::Look, -9);
        s.step(Row::InvertY, 1);
        s.step(Row::HudColor, -1);
        assert_eq!(s.pip_rgb(), s.hud_rgb(), "legacy setting also colours the Pip-Boy");
        s.step(Row::PipColor, 1);
        s.step(Row::HudOpacity, -2);
        s.step(Row::Crosshair, 1);
        s.step(Row::DialogueSubtitles, -1);
        s.step(Row::SaveOnWait, -1);
        s.step(Row::TrueIronSights, -1);
        s.step(Row::Ds4, 1);
        s.step(Row::Volume(Volume::Music), -3);
        assert_eq!((s.difficulty, s.look, s.invert_y), (4, 1, true));
        assert_eq!(s.value(Row::HudColor, false), "Red");
        assert_eq!(s.value(Row::PipColor, false), "Amber");
        assert_eq!(s.value(Row::HudOpacity, false), "80%");
        assert_eq!(s.value(Row::Volume(Volume::Music), false), "70%");
        assert!(!s.crosshair && s.subtitles && !s.dialogue_subtitles);
        assert!(s.save_on_rest && !s.save_on_wait && !s.true_iron_sights && s.ds4);
        assert_eq!(s.value(Row::Ds4, false), "On");
        assert_eq!(Settings::read(&s.write()), s);
        assert_eq!(s.value(Row::Difficulty, false), "Very Hard");
        assert_eq!(s.value(Row::Hardcore, true), "On");
    }

    #[test]
    fn an_old_settings_file_keeps_the_new_rows_default() {
        let s = Settings::read("difficulty 3\nlook 5\ninvert_y 0\ngyro 1\n");
        assert_eq!((s.difficulty, s.hud_color, s.crosshair, s.subtitles), (3, 0, true, true));
        assert_eq!(s.value(Row::Volume(Volume::Effects), false), "100%");
        assert!(s.dialogue_subtitles && s.save_on_travel && s.true_iron_sights && !s.ds4);
    }
}
