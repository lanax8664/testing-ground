//! Clothes the game changes in play (`actors/outfits.txt`, `nvv-actors`: the people scripts
//! dress or undress and the player's teammates, cooked in layers): a person whose worn
//! armour (NVForever's inventory, what it has equipped) is not the cooked one is drawn from
//! its head, its bare body and hands where nothing covers them, and a layer for each armour
//! it wears (`ActorSet::layers`); the armour's skin shapes take its own skin.

use nvv_render::actors::Layers;
use std::collections::{BTreeSet, HashMap};

struct Person {
    head: String,
    hat: Option<String>,
    bald: Option<String>,
    body: Option<String>,
    hands: Option<String>,
    worn: BTreeSet<u32>,
    /// By armour: its layer, and what it covers (b body, h hands, t a hat, n no hair, x
    /// no head).
    wear: HashMap<u32, (Option<String>, String)>,
}

pub struct Outfits {
    people: HashMap<u32, Person>,
    /// What each person was last drawn wearing (when not as cooked).
    shown: HashMap<u32, BTreeSet<u32>>,
}

impl Outfits {
    pub fn load(cooked: &std::path::Path) -> Outfits {
        let mut people: HashMap<u32, Person> = HashMap::new();
        let text = std::fs::read_to_string(cooked.join("actors").join("outfits.txt")).unwrap_or_default();
        let opt = |s: &str| (s != "-").then(|| s.to_string());
        for l in text.lines() {
            let f: Vec<&str> = l.split(' ').collect();
            let hex = |k: usize| f.get(k).and_then(|v| u32::from_str_radix(v, 16).ok());
            match f.first().copied() {
                Some("npc") if f.len() >= 8 => {
                    let Some(r) = hex(1) else { continue };
                    let worn = if f[7] == "-" { BTreeSet::new() } else { f[7].split(',').filter_map(|w| u32::from_str_radix(w, 16).ok()).collect() };
                    people.insert(r, Person { head: f[2].to_string(), hat: opt(f[3]), bald: opt(f[4]), body: opt(f[5]), hands: opt(f[6]), worn, wear: HashMap::new() });
                }
                Some("wear") if f.len() >= 5 => {
                    let (Some(r), Some(a)) = (hex(1), hex(2)) else { continue };
                    if let Some(p) = people.get_mut(&r) {
                        p.wear.insert(a, (opt(f[3]), f[4].to_string()));
                    }
                }
                _ => {}
            }
        }
        Outfits { people, shown: HashMap::new() }
    }

    pub fn len(&self) -> usize {
        self.people.len()
    }

    pub fn has(&self, r: u32) -> bool {
        self.people.contains_key(&r)
    }

    /// Person `r` wears `armour` now (the game's equipped armour): its layers, or None to
    /// be drawn as cooked; and whether that changed since the last look (for the log).
    pub fn dress(&mut self, r: u32, armour: &[u32]) -> Option<(Option<Layers>, bool)> {
        let p = self.people.get(&r)?;
        let now: BTreeSet<u32> = armour.iter().copied().filter(|a| p.wear.contains_key(a) || p.worn.contains(a)).collect();
        let changed = self.shown.get(&r) != Some(&now);
        self.shown.insert(r, now.clone());
        if now == p.worn {
            return Some((None, changed));
        }
        let flags: String = now.iter().filter_map(|a| p.wear.get(a)).map(|(_, f)| f.as_str()).collect();
        let has = |c: char| flags.contains(c);
        let mut models = Vec::new();
        if !has('x') {
            let head = if has('n') { p.bald.clone() } else if has('t') { p.hat.clone() } else { None };
            models.push(head.unwrap_or_else(|| p.head.clone()));
        }
        if !has('b') {
            models.extend(p.body.clone());
        }
        if !has('h') {
            models.extend(p.hands.clone());
        }
        models.extend(now.iter().filter_map(|a| p.wear.get(a).and_then(|(m, _)| m.clone())));
        Some((Some(Layers { models, body: p.body.clone(), hands: p.hands.clone(), tints: Vec::new() }), changed))
    }
}
