//! Experience and levels (`actors/xp.txt`, made by `nvv-hostility` from NVForever's game
//! layer): what each kill is worth (`Game::kill_xp`: the target's level picks the reward
//! class), the total experience each level needs (`experience::xp_for_level`, up to the
//! cap), and the player's health (`Game::max_health` at the start, plus
//! `fAVDHealthLevelMult` a level).
//!
//! Not yet: skill points and perks at a level up.

use std::collections::HashMap;
use std::path::Path;

pub struct XpRules {
    worth: HashMap<u32, u32>,
    /// Total experience for levels 2, 3, ….
    totals: Vec<u32>,
    pub base_health: f32,
    pub health_per_level: f32,
    /// The player's S.P.E.C.I.A.L. and skills at the start (none read: empty).
    pub special: Vec<u32>,
    pub skills: Vec<(String, u32)>,
}

impl Default for XpRules {
    fn default() -> XpRules {
        XpRules { worth: HashMap::new(), totals: Vec::new(), base_health: 100.0, health_per_level: 5.0, special: Vec::new(), skills: Vec::new() }
    }
}

/// The player's experience and level.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    pub xp: u32,
    pub level: u32,
    /// Skill points not yet spent.
    pub points: u32,
}

/// Skill points a level brings: 10 + Intelligence / 2 [documented: Fallout wiki "Skills
/// (Fallout: New Vegas)"; the Educated perk and the rest left out].
pub fn points_per_level(intelligence: u32) -> u32 {
    10 + intelligence / 2
}

impl Default for Progress {
    fn default() -> Progress {
        Progress { xp: 0, level: 1, points: 0 }
    }
}

impl XpRules {
    pub fn parse(text: &str) -> XpRules {
        let mut r = XpRules::default();
        let mut levels: Vec<(u32, u32)> = Vec::new();
        for l in text.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            match f.as_slice() {
                ["health", base, per] => {
                    r.base_health = base.parse().unwrap_or(100.0);
                    r.health_per_level = per.parse().unwrap_or(5.0);
                }
                ["special", rest @ ..] if rest.len() == 7 => r.special = rest.iter().filter_map(|v| v.parse().ok()).collect(),
                ["skill", name, v] => {
                    if let Ok(v) = v.parse() {
                        r.skills.push((name.replace('_', " "), v));
                    }
                }
                ["level", n, total] => {
                    if let (Ok(n), Ok(t)) = (n.parse(), total.parse()) {
                        levels.push((n, t));
                    }
                }
                [id, xp] => {
                    if let (Ok(id), Ok(xp)) = (u32::from_str_radix(id, 16), xp.parse()) {
                        r.worth.insert(id, xp);
                    }
                }
                _ => {}
            }
        }
        levels.sort();
        r.totals = levels.into_iter().map(|l| l.1).collect();
        r
    }

    pub fn load(dir: &Path) -> XpRules {
        XpRules::parse(&std::fs::read_to_string(dir.join("actors").join("xp.txt")).unwrap_or_default())
    }

    pub fn cap(&self) -> u32 {
        self.totals.len() as u32 + 1
    }

    /// Experience for killing actor `form_id`.
    pub fn worth(&self, form_id: u32) -> u32 {
        self.worth.get(&form_id).copied().unwrap_or(0)
    }

    /// Total experience to reach `level` (0 for level 1).
    pub fn total(&self, level: u32) -> u32 {
        if level <= 1 {
            0
        } else {
            self.totals.get(level as usize - 2).copied().unwrap_or(u32::MAX)
        }
    }

    pub fn max_health(&self, level: u32) -> f32 {
        self.base_health + (level.max(1) - 1) as f32 * self.health_per_level
    }

    /// Adds `xp`; returns the levels gained.
    pub fn gain(&self, p: &mut Progress, xp: u32) -> u32 {
        p.xp = p.xp.saturating_add(xp);
        let mut up = 0;
        while p.level < self.cap() && p.xp >= self.total(p.level + 1) {
            p.level += 1;
            up += 1;
        }
        up
    }

    /// How far along the current level, 0 to 1.
    pub fn fraction(&self, p: &Progress) -> f32 {
        let (a, b) = (self.total(p.level), self.total(p.level + 1));
        if b == u32::MAX || b <= a {
            return 1.0;
        }
        (p.xp.saturating_sub(a)) as f32 / (b - a) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "health 200 5.0\nlevel 2 200\nlevel 3 550\nlevel 4 1050\n0008267F 25\nspecial 5 5 5 5 5 5 5\nskill Energy_Weapons 15\n";

    #[test]
    fn kills_level_the_player_up() {
        let r = XpRules::parse(TEXT);
        assert_eq!((r.cap(), r.worth(0x0008_267F), r.worth(1)), (4, 25, 0));
        let mut p = Progress::default();
        assert_eq!(r.gain(&mut p, 150), 0);
        assert!((r.fraction(&p) - 0.75).abs() < 1e-6);
        assert_eq!(r.gain(&mut p, 450), 2, "600 XP: levels 2 and 3");
        assert_eq!(p.level, 3);
        assert_eq!(r.max_health(3), 210.0);
        assert_eq!(r.gain(&mut p, 10_000), 1);
        assert_eq!(p.level, 4, "the cap");
        assert_eq!(r.fraction(&p), 1.0);
        assert_eq!(r.special, vec![5; 7]);
        assert_eq!(r.skills, vec![("Energy Weapons".to_string(), 15)]);
    }
}
