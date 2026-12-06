//! Hostile actors and their guns (`actors/arms.txt`, made by `nvv-hostility` and `nvv-actors
//! --arms`): who attacks the player at the start of a new game by NVForever's rules
//! (Aggression against the faction relation…), and the ranged weapon each fights with.

use std::collections::HashMap;
use std::path::Path;

/// A carried weapon with a committed attack instead of the firearm aim/fire cycle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Attack {
    Melee { reach: f32 },
    Throw { min: f32, max: f32 },
}

#[derive(Clone, Copy, Debug)]
pub struct TimedAttack {
    pub kind: Attack,
    pub contact: f32,
    pub duration: f32,
}

impl TimedAttack {
    pub fn new(kind: Attack, contact: Option<f32>, duration: f32) -> Self {
        let duration = duration.max(0.25);
        let contact = contact.filter(|t| *t > 0.0).unwrap_or(duration * 0.5);
        Self { kind, contact: contact.min(duration), duration }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NpcGun {
    /// One-bone model in `actors/models`, held at the skeleton's `Weapon` node.
    pub model: String,
    pub damage: f32,
    pub delay: f32,
    /// The spread cone's median angle (degrees).
    pub spread: f32,
    /// How far it is fired from.
    pub range: f32,
    /// The shot's 3D sound: attenuation distances and takes under `sound/`.
    pub min: f32,
    pub max: f32,
    pub files: Vec<String>,
    /// The weapon type's clips on the human skeleton: holding it out, firing, running with
    /// it (`clips` lines; None where missing).
    pub aim_clip: Option<String>,
    pub attack_clip: Option<String>,
    pub run_clip: Option<String>,
    /// How an NPC paces its shots, from the weapon's record once the game's rules have
    /// it (`paced`): automatic weapons fire in bursts at `fire_rate`; after a
    /// semi-automatic shot the NPC waits the weapon's Semi-Automatic Fire Delay
    /// (min, max) besides `delay` [NVForever combat-rules.md §4.1, `npc_combat`].
    pub paced: bool,
    pub automatic: bool,
    pub fire_rate: f32,
    pub semi_delay: [f32; 2],
}

#[derive(Default)]
pub struct Arms {
    pub guns: HashMap<u32, NpcGun>,
    pub attacks: HashMap<u32, TimedAttack>,
    /// Hostile actors by reference, with their gun (None: they fight up close).
    pub hostile: HashMap<u32, Option<u32>>,
}

impl Arms {
    pub fn parse(text: &str) -> Arms {
        let mut a = Arms::default();
        let hex = |s: &str| u32::from_str_radix(s, 16).ok();
        let mut last = None;
        for l in text.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            match f.first().copied() {
                Some("weapon") if f.len() >= 10 => {
                    let n = |i: usize| f[i].parse::<f32>().unwrap_or(0.0);
                    if let Some(id) = hex(f[1]) {
                        let files = if f[9] == "-" { Vec::new() } else { f[9].split(',').map(|s| format!("sound/{s}")).collect() };
                        a.guns.insert(id, NpcGun { model: f[2].to_string(), damage: n(3).max(1.0), delay: n(4).max(0.05), spread: n(5), range: n(6).max(300.0), min: n(7), max: n(8).max(1.0), files, aim_clip: None, attack_clip: None, run_clip: None, paced: false, automatic: false, fire_rate: 0.0, semi_delay: [0.0; 2] });
                        last = Some(id);
                    }
                }
                // The clips of the weapon on the line before.
                Some("clips") if f.len() >= 4 => {
                    let c = |i: usize| (f[i] != "-").then(|| f[i].to_string());
                    if let Some(g) = last.and_then(|id| a.guns.get_mut(&id)) {
                        g.aim_clip = c(1);
                        g.attack_clip = c(2);
                        g.run_clip = c(3);
                    }
                }
                Some("hostile") if f.len() >= 3 => {
                    if let Some(r) = hex(f[1]) {
                        a.hostile.insert(r, hex(f[2]));
                    }
                }
                _ => {}
            }
        }
        a
    }

    pub fn load(dir: &Path) -> Arms {
        Arms::parse(&std::fs::read_to_string(dir.join("actors").join("arms.txt")).unwrap_or_default())
    }

    /// The gun actor `form_id` fights with, if it is hostile and has one.
    pub fn gun_of(&self, form_id: u32) -> Option<&NpcGun> {
        self.guns.get(&(*self.hostile.get(&form_id)?)?)
    }
}

/// The chance that a shot from `dist` away hits the player [hypothesis: the game rolls the
/// spread cone, widened by the shooter's skill, against the player's body; here: closer and
/// steadier hits more].
pub fn hit_chance(gun: &NpcGun, dist: f32) -> f32 {
    (0.6 - dist / gun.range * 0.4 - gun.spread * 0.05).clamp(0.1, 0.65)
}

/// A gunman's shot does this part of its gun's damage [hypothesis: the guns actors carry are
/// worn (their condition lowers the damage) and the player's armour takes some].
pub const NPC_DAMAGE: f32 = 0.75;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_guns_and_hostiles() {
        let a = Arms::parse("weapon 0008F21A abc.nvm 40 0.500 0.30 2000 255 2400 x.wav,y.wav\nhostile 000F36F2 0008F21A\nhostile 00012345 -\n");
        let g = a.gun_of(0x000F_36F2).expect("a gun");
        assert_eq!((g.damage, g.range, g.files.len()), (40.0, 2000.0, 2));
        assert!(a.hostile.contains_key(&0x0001_2345) && a.gun_of(0x0001_2345).is_none());
        assert!(hit_chance(g, 300.0) > hit_chance(g, 1800.0));
    }
}
