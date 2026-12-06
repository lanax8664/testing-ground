//! Weapons knocked out of NPCs' hands and taken up again (NVForever crippled-limbs.md §3,
//! combat-rules.md §17, `fnv_game::rearm`):
//!
//! - **Disarmed**: a hit that cripples an arm of an actor other than the player makes it
//!   drop the weapon in its hand [observed: FalloutNV.esm MESG `HelpCrippling`, "Enemies
//!   will be disarmed at the moment their arm is crippled"]. A weapon with "Can't Drop"
//!   stays in the hand.
//! - **Shot in the hand**: a V.A.T.S. shot at an actor's held weapon takes the hit's damage
//!   off the weapon's condition and leaves the actor unhurt; at 0 the weapon falls as a
//!   disarmed one does [NVForever: the owner's rule; New Vegas offers the weapon as a
//!   V.A.T.S. target].
//! - **Taking one up**: a disarmed actor first holds the best weapon it carries
//!   (`Game::take_up_best_carried`), else it runs for the weapon it dropped, or another
//!   lying near, stands for the pick-up, takes it (`Game::take_leg`) and holds it
//!   (`Game::take_up_fetched`).

use crate::gamelayer::GameLayer;
use fnv_sim::FormId;

/// The disarms the hits of this frame caused (actor references), for the world to carry
/// out (`gamecombat::rules_hit_inner` cannot reach the world's lists).
static DISARMS: std::sync::Mutex<Vec<(u32, &'static str)>> = std::sync::Mutex::new(Vec::new());

/// Called on a hit that crippled limb `code` of `target`: an arm of an actor other than
/// the player disarms it.
pub fn note_cripple(target: FormId, code: u16) {
    if target != FormId::PLAYER_REF && (code == fnv_game::combat::LEFT_ARM || code == fnv_game::combat::RIGHT_ARM) {
        if let Ok(mut d) = DISARMS.lock() {
            d.push((target.0, "its arm crippled"));
        }
    }
}

/// The weapon in `target`'s hand broke from a shot at it: it falls.
pub fn note_broken(target: u32) {
    if let Ok(mut d) = DISARMS.lock() {
        d.push((target, "its weapon shot to pieces"));
    }
}

/// The disarms noted since the last call, with why.
pub fn take_disarms() -> Vec<(u32, &'static str)> {
    DISARMS.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default()
}

/// A weapon that fell from an actor's hand: the new reference lying in the world.
#[derive(Clone, Debug)]
pub struct Dropped {
    pub reference: u32,
    pub base: u32,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub name: String,
}

impl GameLayer {
    /// `actor` drops `item`, the weapon in its hand, in front of it (out of its inventory).
    /// None when it can't be dropped (kept in the hand) or nothing could be dropped.
    pub fn npc_drop_weapon(&mut self, actor: u32, item: u32) -> Option<Dropped> {
        let GameLayer::Running(g, ..) = self else { return None };
        let (actor, item) = (FormId(actor), FormId(item));
        let name = g.data.name(item);
        if g.world.forms.item(item).is_some_and(|it| it.cant_drop) {
            crate::info!("Disarm: {actor}'s {name} can't be dropped and stays in its hand");
            return None;
        }
        // The weapon New Vitas drew in its hand; the inventory, rolled on its own, may lack it.
        if g.world.inventory_mut(actor).is_ok_and(|i| i.count(item) == 0) {
            let _ = g.world.add_item(actor, item, 1);
        }
        let refs = match g.world.drop_equipped(actor, item) {
            Ok(r) if !r.is_empty() => r,
            _ => g.world.drop_item(actor, item, 1).ok()?,
        };
        let r = *refs.first()?;
        let s = g.world.peek(r)?;
        Some(Dropped { reference: r.0, base: item.0, pos: s.pos, rot: s.rot, name })
    }

    /// A shot at the weapon in `actor`'s hand: `points` off its condition (the actor is not
    /// hurt). Its condition before and after, and whether it broke.
    pub fn npc_weapon_hit(&mut self, actor: u32, item: u32, points: f32) -> Option<(f32, f32, bool)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let data = crate::gamecombat::data()?;
        let (actor, item) = (FormId(actor), FormId(item));
        // A creature's body weapon is part of it (NVForever combat-ai.md §19).
        if data.forms.weapons.get(&item).is_some_and(|w| w.embedded) {
            return None;
        }
        if g.world.inventory_mut(actor).is_ok_and(|i| i.count(item) == 0) {
            let _ = g.world.add_item(actor, item, 1);
        }
        let health = data.forms.item_health(item);
        let w = fnv_combat::condition::wear_item(g.world.inventory_mut(actor).ok()?, item, points, health)?;
        if w.broke {
            // Its owner says WeaponBroke (NVForever combat-dialogue.md).
            g.combat_line(actor, None, "WeaponBroke");
        }
        Some((w.before, w.after, w.broke))
    }

    /// Whether `actor` takes up weapons in a fight (NPCs; super mutants among creatures).
    pub fn rearms(&self, actor: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.rearms(FormId(actor))
    }

    /// `actor`, with nothing usable in its hand, holds the best weapon it carries.
    pub fn take_up_best_carried(&mut self, actor: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.take_up_best_carried(FormId(actor)).map(|w| w.0)
    }

    /// Whether weapon reference `r` (base `item`) is still lying there for `actor` to take.
    pub fn weapon_lies(&self, actor: u32, r: u32, item: u32, at: [f32; 3]) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let leg = fnv_game::rearm::Leg { from: FormId(r), item: FormId(item), take: fnv_game::rearm::Take::Ground, at };
        g.leg_open(FormId(actor), &leg)
    }

    /// `actor` stands at weapon reference `r`: it picks it up and holds it. Whether it did.
    pub fn pick_up_weapon(&mut self, actor: u32, r: u32, item: u32, at: [f32; 3]) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let leg = fnv_game::rearm::Leg { from: FormId(r), item: FormId(item), take: fnv_game::rearm::Take::Ground, at };
        if !g.take_leg(FormId(actor), &leg) {
            return false;
        }
        let _ = g.take_up_fetched(FormId(actor), FormId(item));
        true
    }

    /// Whether `actor` may take weapon reference `r` lying in the world: not flagged No AI
    /// Acquire, and unowned or its own or its faction's [NVForever `fnv_ai::rearm`].
    pub fn may_take(&self, actor: u32, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let (actor, r) = (FormId(actor), FormId(r));
        if g.world.placed.get(r).is_some_and(|p| p.no_ai_acquire()) {
            return false;
        }
        let Some(s) = g.world.peek(r) else { return false };
        let owner = s.extra.owner.or_else(|| g.world.placed.get(r).and_then(|p| p.owner));
        let base = g.world.placed.get(actor).map(|p| p.base);
        owner.is_none_or(|o| Some(o) == base || fnv_game::functions::faction_rank(g, actor, o) >= 0)
    }

    /// Whether base `item` is a weapon (not a creature's body weapon).
    pub fn is_weapon_item(&self, item: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.world.forms.item(FormId(item)).is_some_and(|i| i.kind == fnv_sim::forms::ItemKind::Weapon)
            && !crate::gamecombat::data().is_some_and(|d| d.forms.weapons.get(&FormId(item)).is_some_and(|w| w.embedded))
    }
}
