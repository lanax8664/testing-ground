//! Conversations with NPCs, from the topic graphs `nvv-dialogue` cooks on the PC
//! (`cooked/dialogue/xx/<REF>.txt`): CROSS on an NPC in reach opens its greeting; the lines
//! are shown one at a time (CROSS), then its choices (up/down, CROSS); a choice leads to its
//! topic's node, GOODBYE (or CIRCLE) ends it. A topic not cooked (past the cooker's depth)
//! falls back to the greeting's choices.

use glam::Vec3;
use nvv_cooked::interiors::Place;
use nvv_render::actors::ActorSet;
use nvv_render::ui::Ui;
use std::collections::HashSet;
use std::path::Path;

/// An NPC can be talked to within this many units of the player's feet.
pub const TALK_REACH: f32 = 170.0;

#[derive(Clone, Debug)]
pub struct Choice {
    pub topic: String,
    pub goodbye: bool,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub topic: String,
    pub lines: Vec<String>,
    /// Each line's voice file (relative to the cooked folder), when it has one.
    pub voices: Vec<Option<String>>,
    pub choices: Vec<Choice>,
}

#[derive(Clone, Debug)]
pub struct Conversation {
    pub npc: u32,
    pub name: String,
    pub nodes: Vec<Node>,
}

impl Conversation {
    /// Parses a cooked conversation (see `nvv-dialogue`).
    pub fn parse(text: &str) -> Option<Conversation> {
        let mut conv: Option<Conversation> = None;
        for l in text.lines() {
            let (key, rest) = l.split_once(' ').unwrap_or((l, ""));
            match key {
                "npc" => {
                    let (r, name) = rest.split_once(' ').unwrap_or((rest, ""));
                    conv = Some(Conversation { npc: u32::from_str_radix(r, 16).ok()?, name: name.to_string(), nodes: Vec::new() });
                }
                "node" => conv.as_mut()?.nodes.push(Node { topic: rest.to_string(), lines: Vec::new(), voices: Vec::new(), choices: Vec::new() }),
                "say" => {
                    let (voice, text) = rest.split_once(' ').unwrap_or((rest, ""));
                    let n = conv.as_mut()?.nodes.last_mut()?;
                    n.lines.push(text.to_string());
                    n.voices.push((voice != "-").then(|| voice.to_string()));
                }
                "choice" => {
                    let mut f = rest.splitn(3, ' ');
                    let (topic, goodbye, text) = (f.next()?, f.next()?, f.next().unwrap_or(""));
                    conv.as_mut()?.nodes.last_mut()?.choices.push(Choice { topic: topic.to_string(), goodbye: goodbye == "1", text: text.to_string() });
                }
                _ => {}
            }
        }
        conv.filter(|c| !c.nodes.is_empty())
    }
}

/// The cooked conversation file of a reference.
pub fn file(dir: &Path, npc: u32) -> std::path::PathBuf {
    dir.join("dialogue").join(format!("{:02x}", npc & 0xFF)).join(format!("{npc:08X}.txt"))
}

/// The references that have a cooked conversation.
pub fn scan(dir: &Path) -> HashSet<u32> {
    let mut out = HashSet::new();
    let Ok(shards) = std::fs::read_dir(dir.join("dialogue")) else { return out };
    for s in shards.flatten() {
        let Ok(files) = std::fs::read_dir(s.path()) else { continue };
        for f in files.flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            if let Some(r) = name.strip_suffix(".txt").and_then(|h| u32::from_str_radix(h, 16).ok()) {
                out.insert(r);
            }
        }
    }
    out
}

/// What the box shows now.
pub enum View<'a> {
    Line(&'a str),
    Choices(&'a [Choice], usize),
}

/// A conversation under way.
pub struct Talk {
    pub conv: Conversation,
    /// The index of the NPC in the actor set.
    pub actor: usize,
    node: usize,
    line: usize,
    pub selected: usize,
}

impl Talk {
    pub fn new(conv: Conversation, actor: usize) -> Talk {
        let node = conv.nodes.iter().position(|n| n.topic == "GREETING").unwrap_or(0);
        Talk { conv, actor, node, line: 0, selected: 0 }
    }

    pub fn view(&self) -> Option<View<'_>> {
        let n = &self.conv.nodes[self.node];
        if let Some(l) = n.lines.get(self.line) {
            Some(View::Line(l))
        } else if !n.choices.is_empty() {
            Some(View::Choices(&n.choices, self.selected.min(n.choices.len() - 1)))
        } else {
            None
        }
    }

    /// The voice file of the line shown, and a number that changes with each line shown.
    pub fn voice(&self) -> (Option<&str>, usize) {
        let n = &self.conv.nodes[self.node];
        (n.voices.get(self.line).and_then(|v| v.as_deref()), self.node * 1000 + self.line)
    }

    /// Moves the choice selection by `d` (wrapping).
    pub fn select(&mut self, d: i32) {
        let n = self.conv.nodes[self.node].choices.len() as i32;
        if n > 0 && self.line >= self.conv.nodes[self.node].lines.len() {
            self.selected = (self.selected as i32 + d).rem_euclid(n) as usize;
        }
    }

    /// CROSS: the next line, or the selected choice. False when the conversation is over.
    pub fn advance(&mut self) -> bool {
        let n = &self.conv.nodes[self.node];
        if self.line < n.lines.len() {
            self.line += 1;
            return self.view().is_some();
        }
        let Some(c) = n.choices.get(self.selected) else { return false };
        if c.goodbye {
            return false;
        }
        match self.conv.nodes.iter().position(|x| x.topic == c.topic) {
            Some(i) => {
                self.node = i;
                self.line = 0;
            }
            None => {
                // Not cooked: back to the greeting's choices.
                self.node = self.conv.nodes.iter().position(|x| x.topic == "GREETING").unwrap_or(0);
                self.line = self.conv.nodes[self.node].lines.len();
            }
        }
        self.selected = 0;
        self.view().is_some()
    }
}

/// The living, non-hostile NPC of `place` nearest the player's feet within reach that has a
/// conversation, preferring the one looked at.
pub fn npc_in_reach(actors: &ActorSet, place: Place, feet: Vec3, dir: Vec3, talkers: &HashSet<u32>) -> Option<usize> {
    npc_in_reach_among(actors, 0..actors.placed.len(), place, feet, dir, talkers)
}

/// [`npc_in_reach`] among the actors `candidates` names (those near the player: the
/// search over every actor every frame cost the Vita milliseconds).
pub fn npc_in_reach_among(actors: &ActorSet, candidates: impl IntoIterator<Item = usize>, place: Place, feet: Vec3, dir: Vec3, talkers: &HashSet<u32>) -> Option<usize> {
    let flat = Vec3::new(dir.x, dir.y, 0.0).normalize_or_zero();
    candidates
        .into_iter()
        .filter(|&i| i < actors.placed.len())
        .filter(|&i| {
            let (p, s) = (&actors.placed[i], &actors.states[i]);
            p.place == place && !s.dead && !actors.hidden.contains(&i) && p.aggression == 0 && talkers.contains(&p.form_id)
        })
        .filter_map(|i| {
            let to = actors.states[i].pos - feet;
            let d = Vec3::new(to.x, to.y, 0.0).length();
            if d > TALK_REACH || to.z.abs() > 200.0 {
                return None;
            }
            // Cost: distance, halved when straight ahead.
            let ahead = Vec3::new(to.x, to.y, 0.0).normalize_or_zero().dot(flat).max(0.0);
            Some((i, d * (1.0 - 0.5 * ahead)))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// Splits `text` into lines no wider than `width` in `font` at `scale`.
/// At the spaces, and between Chinese characters (their text has none).
pub fn wrap(ui: &Ui, font: u32, scale: f32, width: f32, text: &str) -> Vec<String> {
    nvv_cooked::text::wrap(text, width, |s| ui.measure(font, scale, s))
}

/// What a conversation box shows: a line, or the choices (text, chosen before) with the
/// one selected.
pub enum Shown {
    Line(String),
    Choices(Vec<(String, bool)>, usize),
    Nothing,
}

/// Draws the conversation box (queued in `ui`).
pub fn draw_box(ui: &mut Ui, talk: &Talk, subtitles: bool) {
    let shown = match talk.view() {
        Some(View::Line(l)) => Shown::Line(if subtitles || talk.voice().0.is_none() { l.to_string() } else { String::new() }),
        Some(View::Choices(cs, sel)) => Shown::Choices(cs.iter().map(|c| (c.text.clone(), false)).collect(), sel),
        None => Shown::Nothing,
    };
    draw_shown(ui, &talk.conv.name, &shown);
}

/// A line said outside a conversation: the original's subtitle at the bottom middle of
/// the HUD, without the speaker's name (`menus::draw_subtitle`).
pub fn draw_subtitle(ui: &mut Ui, _name: &str, text: &str) {
    crate::menus::draw_subtitle(ui, text, 1.0);
}

/// Draws a conversation as the original's dialogue menu (`menus::draw_talk_line`,
/// `menus::draw_talk_choices`): the actor's line on the band while it is said, the
/// choices in their list after it. Returns the touch zones (screen rectangles, each with
/// its choice's index; the band while a line is said).
pub fn draw_shown(ui: &mut Ui, name: &str, shown: &Shown) -> Vec<([f32; 4], usize)> {
    match shown {
        Shown::Line(l) => vec![(crate::menus::draw_talk_line(ui, name, l), 0)],
        Shown::Choices(cs, sel) => crate::menus::draw_talk_choices(ui, name, cs, *sel),
        Shown::Nothing => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PETE: &str = "npc 00104C80 Easy Pete\nnode GREETING\nsay voice/aa/1.ogg Howdy.\nchoice T0 0 Why Easy Pete?\nchoice T9 0 Uncooked\nchoice GOODBYE 1 Bye.\nnode T0\nsay - Line one.\nsay - Line two.\nchoice GOODBYE 1 Bye.\n";

    #[test]
    fn walks_a_conversation() {
        let c = Conversation::parse(PETE).unwrap();
        assert_eq!((c.npc, c.name.as_str(), c.nodes.len()), (0x104C80, "Easy Pete", 2));
        let mut t = Talk::new(c, 0);
        assert!(matches!(t.view(), Some(View::Line("Howdy."))));
        assert_eq!(t.voice().0, Some("voice/aa/1.ogg"));
        assert!(t.advance());
        assert!(matches!(t.view(), Some(View::Choices(cs, 0)) if cs.len() == 3));
        t.select(1);
        assert!(t.advance()); // uncooked: back to the greeting's choices
        assert!(matches!(t.view(), Some(View::Choices(_, 0))));
        assert!(t.advance()); // T0
        assert!(matches!(t.view(), Some(View::Line("Line one."))));
        assert!(t.advance());
        assert!(t.advance());
        assert!(matches!(t.view(), Some(View::Choices(cs, 0)) if cs[0].goodbye));
        assert!(!t.advance());
    }
}
