//! Character creation on the Vita: the menus the opening's scripts open in NVForever's game
//! (`fnv_game::chargen`, its rules): the name (menu 1051), the Vigor Tester's
//! S.P.E.C.I.A.L. (1074), the tag skills (1048) and the traits (1084), drawn by New Vitas in
//! the HUD's amber and answered with the pad or the front screen. The race and face menu
//! (1036) closes at once: the player keeps the default look (no face editor on the Vita).
//!
//! Each sheet starts from the player as the game holds them and changes nothing until Done
//! ([`GameLayer::chargen_done`]), which writes it into the game and closes the menu, so the
//! opening's scripts go on (Doc Mitchell's next line).

use crate::gamelayer::GameLayer;
use fnv_game::chargen::{self, SpecialSheet, TagSheet, TraitSheet};
use fnv_game::game::menus;
use fnv_sim::FormId;
use nvv_render::ui::{Align, Ui, AMBER};

/// The name's keys, a row each; the last row is Delete and Done.
pub const KEYS: [&str; 5] = ["ABCDEFGHIJKLM", "NOPQRSTUVWXYZ", "abcdefghijklm", "nopqrstuvwxyz", "0123456789-' "];

pub enum Sheet {
    Name { text: String, row: usize, col: usize, limit: usize },
    Special { sheet: SpecialSheet, names: Vec<String> },
    /// The skills with their names and values now (a tagged one shows its bonus).
    Tags { sheet: TagSheet, rows: Vec<(u16, String)>, values: Vec<i32> },
    /// Each trait: its id, name, description, and whether its requirements are met.
    Traits { sheet: TraitSheet, rows: Vec<(FormId, String, String, bool)> },
}

pub struct Chargen {
    pub code: u16,
    pub sheet: Sheet,
    pub sel: usize,
    /// The screen's touch targets: (rectangle, what: a row, or a key `row * 100 + col`,
    /// or [`DONE`]).
    pub hits: Vec<([f32; 4], usize)>,
    /// A line under the name once the Vita's keyboard gave one.
    pub notice: Option<String>,
}

/// The Done button's touch target.
pub const DONE: usize = usize::MAX;
/// The name's Delete key's touch target.
pub const DELETE: usize = usize::MAX - 1;

impl Chargen {
    /// The record whose picture and words go beside the row picked: its kind (`AVIF` for
    /// an attribute or a skill, `PERK` for a trait) and its name as the Pip-Boy's STATS
    /// pages name it (`nvv_game::menus::ItemIcons::stat`).
    pub fn picked_stat(&self) -> Option<(&'static str, String)> {
        match &self.sheet {
            Sheet::Special { names, .. } => names.get(self.sel).map(|n| ("AVIF", n.clone())),
            Sheet::Tags { rows, .. } => rows.get(self.sel).map(|(_, n)| ("AVIF", n.clone())),
            Sheet::Traits { rows, .. } => rows.get(self.sel).map(|(_, n, ..)| ("PERK", n.clone())),
            Sheet::Name { .. } => None,
        }
    }

    /// Whether Done may be pressed now.
    pub fn complete(&self) -> bool {
        match &self.sheet {
            Sheet::Name { text, .. } => chargen::name_acceptable(text),
            Sheet::Special { sheet, .. } => sheet.complete(),
            Sheet::Tags { sheet, .. } => sheet.complete(),
            Sheet::Traits { .. } => true,
        }
    }

    fn rows(&self) -> usize {
        match &self.sheet {
            Sheet::Name { .. } => KEYS.len() + 1,
            Sheet::Special { names, .. } => names.len(),
            Sheet::Tags { rows, .. } => rows.len(),
            Sheet::Traits { rows, .. } => rows.len(),
        }
    }

    /// A key of the name's keyboard typed (or Delete).
    pub fn type_key(&mut self, row: usize, col: usize) {
        let Sheet::Name { text, limit, .. } = &mut self.sheet else { return };
        if row >= KEYS.len() {
            if col == 0 {
                text.pop();
            }
            return;
        }
        if let Some(c) = KEYS[row].chars().nth(col) {
            if text.chars().count() < *limit {
                text.push(c);
            }
        }
    }

    /// The pad: UP/DOWN (and LEFT/RIGHT on the keyboard and the S.P.E.C.I.A.L.) move or
    /// change; CROSS takes (a key, a skill, a trait); SQUARE deletes a letter. Returns
    /// whether a tag or trait was toggled (`toggle` asked of the caller with the game).
    pub fn pad(&mut self, up: bool, down: bool, left: bool, right: bool, cross: bool, square: bool) -> Option<usize> {
        let n = self.rows().max(1);
        match &mut self.sheet {
            Sheet::Name { row, col, .. } => {
                if up {
                    *row = (*row + KEYS.len()) % (KEYS.len() + 1);
                }
                if down {
                    *row = (*row + 1) % (KEYS.len() + 1);
                }
                let width = if *row >= KEYS.len() { 2 } else { KEYS[*row].chars().count() };
                if left {
                    *col = (*col + width - 1) % width;
                }
                if right {
                    *col = (*col + 1) % width;
                }
                *col = (*col).min(width - 1);
                let (r, c) = (*row, *col);
                if square {
                    self.type_key(KEYS.len(), 0);
                }
                if cross {
                    if r >= KEYS.len() && c == 1 {
                        return Some(DONE);
                    }
                    self.type_key(r, c);
                }
                None
            }
            Sheet::Special { sheet, .. } => {
                if up {
                    self.sel = (self.sel + n - 1) % n;
                }
                if down {
                    self.sel = (self.sel + 1) % n;
                }
                if left {
                    sheet.lower(self.sel);
                }
                if right {
                    sheet.raise(self.sel);
                }
                None
            }
            Sheet::Tags { .. } | Sheet::Traits { .. } => {
                if up {
                    self.sel = (self.sel + n - 1) % n;
                }
                if down {
                    self.sel = (self.sel + 1) % n;
                }
                cross.then_some(self.sel)
            }
        }
    }
}

impl GameLayer {
    /// The Reflectron's Done: the player looks as picked (race, sex, hair, hair colour,
    /// eyes, head parts, the face's FaceGen values: `fnv_game::chargen::apply_look`).
    #[allow(clippy::type_complexity)]
    pub fn apply_player_look(&mut self, look: (u32, bool, Option<u32>, [u8; 3], Option<u32>, Vec<u32>, [Vec<f32>; 3])) {
        let GameLayer::Running(g, ..) = self else { return };
        let (race, female, hair, colour, eyes, parts, [fggs, fgga, fgts]) = look;
        chargen::apply_look(
            g,
            chargen::Look { race: FormId(race), female, hair: hair.map(FormId), hair_color: Some(colour), eyes: eyes.map(FormId), head_parts: parts.into_iter().map(FormId).collect(), fggs, fgga, fgts },
        );
    }

    /// The player's S.P.E.C.I.A.L. (Strength … Luck) and skills (name, value; every skill
    /// but Big Guns, in code order) as the game holds them now: what the Vigor Tester, the
    /// tag skills, the traits, perks and effects made of them (each its current value,
    /// within 1–10 and 0–100), for the Pip-Boy's STATS pages. None without the game.
    #[allow(clippy::type_complexity)]
    pub fn player_stats(&mut self) -> Option<(Vec<u32>, Vec<(String, u32)>)> {
        use fnv_game::actor_values::{BIG_GUNS, SKILLS, SPECIALS};
        let GameLayer::Running(g, ..) = self else { return None };
        let p = FormId::PLAYER_REF;
        let special = SPECIALS.map(|c| nvv_game::pipboy::stat_value(fnv_game::functions::actor_value_capped(g, p, c))).collect();
        // Fallout 3: its thirteen skills (Big Guns and Small Guns, no Throwing; fo3_actor_values).
        let codes: Vec<u16> = if nvv_cooked::game_profile::current() == nvv_cooked::game_profile::Game::Fo3 { nvv_game::fo3_actor_values::fo3_skills().to_vec() } else { SKILLS.filter(|&c| c != BIG_GUNS).collect() };
        let skills = codes.into_iter().map(|c| (chargen::skill_name(g, c), nvv_game::pipboy::stat_value(fnv_game::functions::actor_value_capped(g, p, c)))).collect();
        Some((special, skills))
    }

    /// Whether the player is a woman (the game's: GetPCIsSex).
    pub fn player_is_female(&self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.player.female.unwrap_or(false)
    }

    /// The player's look as the game has it (set in the Reflectron, kept in saves): race,
    /// sex, hair, hair colour, eyes, head parts, the face's symmetric shape values.
    #[allow(clippy::type_complexity)]
    pub fn player_look(&self) -> Option<(u32, bool, Option<u32>, Option<[u8; 3]>, Option<u32>, Vec<u32>, Vec<f32>)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let l = g.player.look.as_ref()?;
        Some((l.race.0, l.female, l.hair.map(|h| h.0), l.hair_color, l.eyes.map(|e| e.0), l.head_parts.iter().map(|h| h.0).collect(), l.fggs.clone()))
    }

    /// The player's FaceGen values as the game keeps them (symmetric, asymmetric, texture).
    pub fn player_look_fg(&self) -> Option<[Vec<f32>; 3]> {
        let GameLayer::Running(g, ..) = self else { return None };
        let l = g.player.look.as_ref()?;
        Some([l.fggs.clone(), l.fgga.clone(), l.fgts.clone()])
    }

    /// The player is called `name` (the name menu's Done; also when the menu went away
    /// while the Vita's keyboard was up).
    pub fn set_player_name(&mut self, name: &str) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        chargen::apply_name(g, name);
        g.player.name.clone()
    }

    /// Closes NVForever's open menu (the face menu, which New Vitas does not draw).
    pub fn close_menu_now(&mut self) {
        if let GameLayer::Running(g, ..) = self {
            g.close_menu();
        }
    }

    /// The code of the menu NVForever has open, if any.
    pub fn menu_code(&self) -> Option<u16> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.menu
    }

    /// The character-creation menu NVForever has open, as a sheet to draw; the race menu
    /// is closed at once. None for any other menu.
    pub fn chargen_open(&mut self) -> Option<Chargen> {
        let GameLayer::Running(g, ..) = self else { return None };
        let code = g.menu?;
        let sheet = match code {
            menus::NAME => Sheet::Name { text: chargen::name_offered(g), row: 0, col: 0, limit: chargen::name_limit(g) },
            menus::LOVE_TESTER => {
                let sheet = SpecialSheet::for_menu(g);
                let names = (0..7).map(|i| chargen::skill_name(g, chargen::special_code(i))).collect();
                Sheet::Special { sheet, names }
            }
            menus::TAG_SKILLS => {
                let mut sheet = TagSheet::for_menu(g);
                // Fallout 3: its thirteen skills (Big Guns and Small Guns, no Survival), by
                // name as the menu lists them; tags outside them dropped.
                if nvv_cooked::game_profile::current() == nvv_cooked::game_profile::Game::Fo3 {
                    let mut skills = nvv_game::fo3_actor_values::fo3_skills().to_vec();
                    skills.sort_by_key(|&c| chargen::skill_name(g, c).to_lowercase());
                    sheet.tagged.retain(|c| skills.contains(c));
                    sheet.locked.retain(|c| skills.contains(c));
                    sheet.skills = skills;
                }
                let rows: Vec<(u16, String)> = sheet.skills.iter().map(|&c| (c, chargen::skill_name(g, c))).collect();
                let values = rows.iter().map(|(c, _)| sheet.value(g, *c)).collect();
                Sheet::Tags { sheet, rows, values }
            }
            menus::TRAITS => {
                let sheet = TraitSheet::of_player(g);
                let rows = sheet
                    .traits
                    .clone()
                    .into_iter()
                    .map(|t| {
                        let (name, desc) = g.perk_def(t).map_or((g.data.name(t), String::new()), |p| (p.name.clone(), p.description.clone()));
                        let ok = chargen::requirements_met(g, t);
                        (t, name, desc, ok)
                    })
                    .collect();
                Sheet::Traits { sheet, rows }
            }
            // The face menu has no screen here; the world closes it after a moment
            // (`close_menu_now`): the opening's MenuMode 1036 block moves VCG01 on while
            // it is open.
            menus::RACE => return None,
            _ => return None,
        };
        Some(Chargen { code, sheet, sel: 0, hits: Vec::new(), notice: None })
    }

    /// A skill tagged or untagged, or a trait taken or given back (row `i`); the values
    /// shown follow.
    pub fn chargen_toggle(&mut self, c: &mut Chargen, i: usize) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        match &mut c.sheet {
            Sheet::Tags { sheet, rows, values } => {
                let Some(&(code, _)) = rows.get(i) else { return false };
                let ok = sheet.toggle(code);
                *values = rows.iter().map(|(c, _)| sheet.value(g, *c)).collect();
                ok
            }
            Sheet::Traits { sheet, rows } => {
                let Some(&(t, _, _, allowed)) = rows.get(i) else { return false };
                sheet.toggle(t, allowed)
            }
            _ => false,
        }
    }

    /// Done: the sheet written into the game and the menu closed. A line for the log.
    pub fn chargen_done(&mut self, c: &Chargen) -> String {
        let GameLayer::Running(g, ..) = self else { return String::new() };
        let line = match &c.sheet {
            Sheet::Name { text, .. } => {
                chargen::apply_name(g, text);
                format!("name {}", g.player.name.clone().unwrap_or_default())
            }
            Sheet::Special { sheet, names } => {
                sheet.apply(g);
                format!("S.P.E.C.I.A.L. {}", names.iter().zip(sheet.values).map(|(n, v)| format!("{} {v}", n.chars().take(3).collect::<String>())).collect::<Vec<_>>().join(" "))
            }
            Sheet::Tags { sheet, rows, .. } => {
                sheet.apply(g);
                format!("tag skills {}", rows.iter().filter(|(c, _)| sheet.tagged.contains(c)).map(|(_, n)| n.as_str()).collect::<Vec<_>>().join(", "))
            }
            Sheet::Traits { sheet, rows } => {
                sheet.apply(g);
                format!("traits {}", rows.iter().filter(|(t, ..)| sheet.chosen.contains(t)).map(|(_, n, ..)| n.as_str()).collect::<Vec<_>>().join(", "))
            }
        };
        g.close_menu();
        format!("Character creation: {line}")
    }
}

/// Wraps `text` to lines of at most `chars` characters at spaces (and between Chinese
/// characters, each two wide).
fn wrap(text: &str, chars: usize) -> Vec<String> {
    let wide = |s: &str| s.chars().map(|c| if nvv_cooked::text::breaks_alone(c) { 2.0 } else { 1.0 }).sum::<f32>();
    nvv_cooked::text::wrap(text, chars as f32, wide)
}

/// The picked row's picture (a texture) and words, as the original's machine shows them
/// beside its list (the Vault Boy of the attribute, skill or trait and its description).
fn draw_stat(ui: &mut Ui, stat: &Option<(Option<usize>, String)>, x: f32, y: f32, w: f32) {
    let Some((pic, desc)) = stat else { return };
    let mut top = y;
    if let Some(t) = pic {
        let size = 150.0;
        ui.image(*t, x + (w - size) * 0.5, top, size, size, [0.0, 0.0, 1.0, 1.0], AMBER);
        top += size + 10.0;
    }
    let chars = ((w / 11.0) as usize).max(16);
    let lines: Vec<String> = desc.split('\n').flat_map(|p| wrap(p, chars)).collect();
    for (k, l) in lines.iter().take(((508.0 - top) / 22.0).max(0.0) as usize).enumerate() {
        ui.text(3, x, top + k as f32 * 22.0, 0.8, AMBER, Align::Left, l);
    }
}

/// Draws the sheet over the screen (the world dimmed) and notes its touch targets;
/// `stat`: the picked row's picture and words.
pub fn draw(ui: &mut Ui, c: &mut Chargen, stat: &Option<(Option<usize>, String)>) {
    let dim = [AMBER[0], AMBER[1], AMBER[2], 0.45];
    let lit = [AMBER[0], AMBER[1], AMBER[2], 0.22];
    c.hits.clear();
    ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 0.7]);
    ui.rect(80.0, 24.0, 800.0, 496.0, [0.02, 0.03, 0.02, 0.92]);
    ui.rect(80.0, 24.0, 800.0, 2.0, AMBER);
    ui.rect(80.0, 518.0, 800.0, 2.0, AMBER);
    let complete = c.complete();
    let sel = c.sel;
    match &c.sheet {
        Sheet::Name { text, row, col, .. } => {
            ui.text(1, 480.0, 40.0, 1.2, AMBER, Align::Center, "NAME");
            ui.rect(260.0, 92.0, 440.0, 44.0, [0.0, 0.0, 0.0, 0.6]);
            ui.rect(260.0, 134.0, 440.0, 2.0, AMBER);
            ui.text(1, 480.0, 98.0, 1.1, AMBER, Align::Center, &format!("{text}_"));
            let hint = c.notice.clone().map_or("(R) The Vita's keyboard".to_string(), |n| format!("{n}   (X) DONE   (R) Type again"));
            ui.text(3, 480.0, 140.0, 0.8, AMBER, Align::Center, &hint);
            for (r, keys) in KEYS.iter().enumerate() {
                for (k, ch) in keys.chars().enumerate() {
                    let rect = [128.0 + k as f32 * 54.0, 160.0 + r as f32 * 50.0, 48.0, 44.0];
                    let on = *row == r && *col == k;
                    ui.rect(rect[0], rect[1], rect[2], rect[3], if on { lit } else { [0.0, 0.0, 0.0, 0.4] });
                    ui.text(3, rect[0] + 24.0, rect[1] + 10.0, 1.0, AMBER, Align::Center, if ch == ' ' { "_" } else { &keys[k..k + ch.len_utf8()] });
                    c.hits.push((rect, r * 100 + k));
                }
            }
            let y = 160.0 + KEYS.len() as f32 * 50.0 + 6.0;
            for (k, label) in ["DELETE", "DONE"].iter().enumerate() {
                let rect = [260.0 + k as f32 * 240.0, y, 200.0, 44.0];
                let on = *row == KEYS.len() && *col == k;
                ui.rect(rect[0], rect[1], rect[2], rect[3], if on { lit } else { [0.0, 0.0, 0.0, 0.4] });
                ui.text(3, rect[0] + 100.0, rect[1] + 10.0, 1.0, if k == 1 && !complete { dim } else { AMBER }, Align::Center, label);
                c.hits.push((rect, if k == 0 { DELETE } else { DONE }));
            }
        }
        Sheet::Special { sheet, names } => {
            ui.text(1, 480.0, 40.0, 1.2, AMBER, Align::Center, "S.P.E.C.I.A.L.");
            ui.text(3, 480.0, 80.0, 0.9, AMBER, Align::Center, &format!("{:02} POINTS LEFT   UP/DOWN) LEFT/RIGHT)", sheet.remaining()));
            for (i, n) in names.iter().enumerate() {
                let y = 120.0 + i as f32 * 44.0;
                let rect = [96.0, y - 4.0, 420.0, 40.0];
                if i == sel {
                    ui.rect(rect[0], rect[1], rect[2], rect[3], lit);
                }
                ui.text(3, 110.0, y + 4.0, 1.0, AMBER, Align::Left, n);
                ui.text(3, 380.0, y + 4.0, 1.0, if sheet.can_lower(i) { AMBER } else { dim }, Align::Center, "<");
                ui.text(1, 432.0, y, 1.1, AMBER, Align::Center, &format!("{:02}", sheet.values[i]));
                ui.text(3, 484.0, y + 4.0, 1.0, if sheet.remaining() > 0 && sheet.values[i] < chargen::SPECIAL_MAX { AMBER } else { dim }, Align::Center, ">");
                // Touch: the arrows lower and raise, the rest selects.
                c.hits.push(([350.0, y - 4.0, 60.0, 40.0], 1000 + i));
                c.hits.push(([456.0, y - 4.0, 60.0, 40.0], 2000 + i));
                c.hits.push((rect, i));
            }
            draw_stat(ui, stat, 540.0, 104.0, 320.0);
        }
        Sheet::Tags { sheet, rows, values } => {
            ui.text(1, 480.0, 40.0, 1.2, AMBER, Align::Center, "TAG SKILLS");
            ui.text(3, 480.0, 76.0, 0.9, AMBER, Align::Center, &format!("{} / {} CHOSEN   (X tags)", sheet.tagged.len(), sheet.count));
            for (i, (code, n)) in rows.iter().enumerate() {
                let y = 104.0 + i as f32 * 28.0;
                let rect = [96.0, y - 2.0, 420.0, 27.0];
                if i == sel {
                    ui.rect(rect[0], rect[1], rect[2], rect[3], lit);
                }
                let tagged = sheet.tagged.contains(code);
                ui.text(3, 110.0, y, 0.95, AMBER, Align::Left, &format!("{}{n}", if tagged { "[X] " } else { "[ ] " }));
                ui.text(3, 500.0, y, 0.95, AMBER, Align::Right, &values.get(i).copied().unwrap_or(0).to_string());
                c.hits.push((rect, i));
            }
            draw_stat(ui, stat, 540.0, 104.0, 320.0);
        }
        Sheet::Traits { sheet, rows } => {
            ui.text(1, 480.0, 40.0, 1.2, AMBER, Align::Center, "TRAITS");
            ui.text(3, 480.0, 76.0, 0.9, AMBER, Align::Center, &format!("UP TO {} MORE   (X takes or gives back)", sheet.left()));
            let fit = 11usize;
            let start = sel.saturating_sub(fit - 1);
            for (k, i) in (start..rows.len()).take(fit).enumerate() {
                let (t, n, _, ok) = &rows[i];
                let y = 104.0 + k as f32 * 26.0;
                let rect = [100.0, y - 2.0, 330.0, 25.0];
                if i == sel {
                    ui.rect(rect[0], rect[1], rect[2], rect[3], lit);
                }
                let chosen = sheet.chosen.contains(t);
                ui.text(3, 112.0, y, 0.9, if *ok { AMBER } else { dim }, Align::Left, &format!("{}{n}", if chosen { "[X] " } else { "[ ] " }));
                c.hits.push((rect, i));
            }
            match stat {
                Some(_) => draw_stat(ui, stat, 460.0, 104.0, 400.0),
                None => {
                    if let Some((_, _, d, _)) = rows.get(sel) {
                        for (k, l) in wrap(d, 34).iter().take(14).enumerate() {
                            ui.text(3, 460.0, 104.0 + k as f32 * 24.0, 0.85, AMBER, Align::Left, l);
                        }
                    }
                }
            }
        }
    }
    if !matches!(c.sheet, Sheet::Name { .. }) {
        let rect = [380.0, 466.0, 200.0, 44.0];
        ui.rect(rect[0], rect[1], rect[2], rect[3], if complete { lit } else { [0.0, 0.0, 0.0, 0.4] });
        ui.text(3, 480.0, 476.0, 1.0, if complete { AMBER } else { dim }, Align::Center, "DONE  /\\");
        c.hits.push((rect, DONE));
    }
}
