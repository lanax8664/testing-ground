//! Small catalogue of strikes sampled from the installed game's creature rigs.

use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Copy)]
pub struct NaturalAttack {
    pub damage: f32,
    pub reach: f32,
    /// Standing power attack chance, 0..1.
    pub power_chance: f32,
}

pub struct Strike {
    pub clip: String,
    pub duration: f32,
    pub hit: f32,
    pub power: bool,
}

#[derive(Default)]
pub struct Catalogue {
    pub rigs: HashMap<String, Vec<Strike>>,
}

impl Catalogue {
    pub fn load(cooked: &Path) -> Self {
        let text = std::fs::read_to_string(cooked.join("actors").join("creature_attacks.txt")).unwrap_or_default();
        Self::parse(&text)
    }

    fn parse(text: &str) -> Self {
        let mut catalogue = Self::default();
        for line in text.lines() {
            let mut parts = line.split_whitespace();
            let (Some(rig), Some(clip), Some(duration), Some(hit), Some(kind)) = (parts.next(), parts.next(), parts.next(), parts.next(), parts.next()) else { continue };
            let (Ok(duration), Ok(hit)) = (duration.parse::<f32>(), hit.parse::<f32>()) else { continue };
            if !duration.is_finite() || !(0.0 < hit && hit <= duration) || !matches!(kind, "strike" | "power") {
                continue;
            }
            catalogue.rigs.entry(rig.to_string()).or_default().push(Strike { clip: clip.to_string(), duration, hit, power: kind == "power" });
        }
        catalogue
    }
}

#[derive(Default)]
pub(crate) struct Swing {
    pub active: Option<(usize, f32)>,
    next: usize,
}

impl Swing {
    pub fn begin(&mut self, strikes: &[Strike], try_power: bool) {
        let power = try_power.then(|| strikes.iter().position(|s| s.power)).flatten();
        let choice = power.or_else(|| {
            for index in (self.next..strikes.len()).chain(0..self.next) {
                if !strikes[index].power {
                    self.next = (index + 1) % strikes.len();
                    return Some(index);
                }
            }
            strikes.iter().position(|s| s.power)
        });
        self.active = choice.map(|index| (index, 0.0));
    }

    /// Current clip, sample time, and whether this frame crossed the impact key.
    pub fn step(&mut self, strikes: &[Strike], dt: f32) -> Option<(usize, f32, bool)> {
        let (index, before) = self.active?;
        let strike = strikes.get(index)?;
        let now = before + dt;
        self.active = (now < strike.duration).then_some((index, now));
        Some((index, now.min((strike.duration - 0.001).max(0.0)), before < strike.hit && now >= strike.hit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swings_alternate_and_only_land_on_the_selected_clips_key() {
        let data = Catalogue::parse("rig a.nvk 1.1 0.30 strike\nrig p.nvk 1.6 1.25 power\nrig b.nvk 1.2 0.65 strike\nrig invalid.nvk 0.1 0.2 strike\n");
        let strikes = &data.rigs["rig"];
        assert_eq!(strikes.len(), 3);
        let mut state = Swing::default();
        state.begin(strikes, false);
        assert!(!state.step(strikes, 0.24).unwrap().2);
        assert!(state.step(strikes, 0.07).unwrap().2);
        assert!(!state.step(strikes, 2.0).unwrap().2);
        assert!(state.active.is_none());
        state.begin(strikes, true);
        assert_eq!(state.active.unwrap().0, 1);
        assert!(state.step(strikes, 1.6).unwrap().2);
        state.begin(strikes, false);
        assert_eq!(state.active.unwrap().0, 2);
        assert!(!state.step(strikes, 0.50).unwrap().2);
        assert!(state.step(strikes, 0.20).unwrap().2);
    }
}
