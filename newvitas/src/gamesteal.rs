//! Pickpocketing from NVForever's rules (`fnv_game::pickpocket`, NVForever docs/spec-notes/
//! pickpocket.md): sneaking, CROSS on an actor that allows it opens its pockets in the
//! container menu; each take (or placement) has its chance by the two Sneak skills and the
//! items' value; a failed one is caught (the victim turns on the player as on a seen theft
//! and will not be pickpocketed again).

use crate::gamelayer::GameLayer;
use fnv_sim::FormId;

/// What a pickpocket try came to.
pub enum Steal {
    /// Moved this many.
    Done(i32),
    /// The victim noticed: the menu closes.
    Caught(String),
    /// Nothing moved (no room, gone).
    Failed,
}

impl GameLayer {
    /// Whether the player may pickpocket `r` now (alive, present, not hostile, no teammate,
    /// a creature only when its record allows, not one that caught the player before).
    pub fn can_pickpocket(&mut self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.pickpocket_refusal(FormId(r)).is_none()
    }

    /// The chance (percent) of taking or placing `count` of `item` on `victim`.
    pub fn steal_chance(&mut self, victim: u32, item: u32, count: i32) -> i32 {
        let GameLayer::Running(g, ..) = self else { return 0 };
        let value = g.world.forms.item(FormId(item)).and_then(|i| i.value).unwrap_or(0).max(0) as f64 * count.max(1) as f64;
        g.pickpocket_chance(FormId(victim), value)
    }

    /// One try: `take` from the victim's pockets, else place in them; `roll` in [0, 1).
    pub fn steal(&mut self, victim: u32, item: u32, count: i32, take: bool, roll: f32) -> Steal {
        let chance = self.steal_chance(victim, item, count);
        let GameLayer::Running(g, ..) = self else { return Steal::Failed };
        let (v, i) = (FormId(victim), FormId(item));
        if (roll * 100.0) as i32 >= chance {
            let turned = g.pickpocket_caught(v);
            let name = g.world.peek(v).and_then(|s| g.world.forms.get(s.base)).and_then(|f| f.name.clone()).unwrap_or_else(|| g.data.name(v));
            return Steal::Caught(format!("{name} caught you{}", if turned { "" } else { " (no crime)" }));
        }
        let (from, to) = if take { (v, FormId::PLAYER_REF) } else { (FormId::PLAYER_REF, v) };
        let moved = g.world.remove_item(from, i, count.max(0)).unwrap_or(0);
        if moved > 0 && g.world.add_item(to, i, moved).is_err() {
            let _ = g.world.add_item(from, i, moved);
            return Steal::Failed;
        }
        if moved <= 0 {
            return Steal::Failed;
        }
        if take {
            g.pickpocket_took(v, i, moved);
        } else if let Some((explosion, blast)) = live_explosive(i) {
            // A live explosive (a grenade, a mine) placed in a pocket goes off there after
            // its fuse [NVForever pickpocket.md: `Game::plant_explosive`, one unit each];
            // not on a child or an essential actor, where it is an ordinary item.
            match (0..moved).find_map(|_| g.plant_explosive(v, i, blast).err()) {
                None => crate::info!("Pickpocket: planted {} x{moved} live on {} (explosion {:08X})", g.data.name(i), g.data.name(v), explosion.0),
                Some(why) => crate::info!("Pickpocket: {} placed on {}, not live ({why:?})", g.data.name(i), g.data.name(v)),
            }
        }
        Steal::Done(moved)
    }

    /// The planted explosives whose time is up [NVForever `Game::tick_planted`: the rules
    /// judge the victim and the witnesses]: each one's explosion and where its victim
    /// stands, to go off there, and a line for the log.
    pub fn planted_blasts(&mut self) -> Vec<(u32, [f32; 3], String)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        if g.pickpocket.planted.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for b in g.tick_planted() {
            let line = format!("Pickpocket: {} explodes in {}'s pocket: {}", g.data.name(b.item), g.data.name(b.victim), if b.killed { "it dies" } else { "it lives" });
            match (live_explosive(b.item), g.world.peek(b.victim).map(|s| s.pos)) {
                (Some((e, _)), Some(p)) => out.push((e.0, p, line)),
                _ => crate::info!("{line} (no explosion drawn)"),
            }
        }
        out
    }
}

/// The explosion `item` sets off once placed in a pocket, and what the rules need of its
/// blast: a weapon whose projectile explodes on its timer (Alt. Trigger: grenades,
/// dynamite, mines) [NVForever nvf-play pickpocket.rs `live_explosive`, `blast_of`].
fn live_explosive(item: FormId) -> Option<(FormId, fnv_game::pickpocket::Explosive)> {
    let c = crate::gamecombat::data()?;
    let w = c.forms.weapons.get(&item)?;
    let p = c.forms.projectiles.get(&w.projectile?)?;
    let explosion = p.explodes().filter(|_| p.has("Alt. Trigger"))?;
    let x = c.forms.explosions.get(&explosion);
    let resist = fnv_combat::damage::resistance_of(w).and_then(fnv_game::functions::av_by_name);
    Some((explosion, fnv_game::pickpocket::Explosive { damage: x.map_or(0.0, |x| f64::from(x.damage)), resist, enchantment: x.and_then(|x| x.enchantment) }))
}
