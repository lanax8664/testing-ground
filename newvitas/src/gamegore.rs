//! What the game side of dismemberment and gore needs (`nvv_game::gore` has the rules and
//! the meshes; `World` the events, the pieces' physics and drawing): the facts of NVForever's
//! game about parts gone (`RefExtra::limbs_gone`, saved with the game), the weapon's On Hit,
//! Bloody Mess, and what is thrown about.

use crate::gamelayer::GameLayer;
use fnv_combat::dismember::OnHit;
use fnv_sim::FormId;
use glam::{Mat4, Vec3};
use nvv_cooked::interiors::Place;

/// The most gore pieces (severed limbs, bits of an exploded part) kept in the world; the
/// oldest goes first [NVForever dismemberment.md §6: 64].
pub const MAX_BITS: usize = 48;

/// A hit or a kill that may take a part: whose body, which part, how.
#[derive(Clone, Debug)]
pub struct GoreEvent {
    pub actor: usize,
    /// The name of the part struck (the cooked body part files'), if known.
    pub part: Option<String>,
    /// Else the skeleton bone struck.
    pub bone: Option<usize>,
    /// The body was already dead (a shot corpse).
    pub corpse: bool,
    pub on_hit: OnHit,
    /// The way the blow went.
    pub dir: Vec3,
    /// A script's KillActor / DismemberLimb: the location and whether to explode (None: the
    /// part's own way).
    pub scripted: Option<(i32, Option<bool>)>,
    pub by_player: bool,
}

/// A gore piece in the world: moving (`World::gore_phys`) or lying where it came to rest.
pub struct GoreBit {
    pub id: u32,
    pub model: String,
    pub place: Place,
    pub scale: f32,
    pub rest: Option<Mat4>,
    /// A model made for it (a severed limb): let go when the piece goes.
    pub made: bool,
    /// The actor it came off: the crosshair on it names that body, and X searches it.
    pub owner: Option<usize>,
    /// How far from its middle the crosshair counts as on it.
    pub reach: f32,
}

impl GameLayer {
    /// The base of reference `r` in NVForever's world.
    pub fn ref_base(&self, r: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.peek(FormId(r)).map(|s| s.base.0)
    }

    /// The parts of `r` that are gone (location, exploded).
    pub fn limbs_gone(&self, r: u32) -> Vec<(i32, bool)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.limbs_gone(FormId(r))
    }

    /// The last hit `r` took (its weapon, 0 for none, and GetHitLocation's location, -1
    /// for none) and whether the player dealt it [NVForever combat.rs, `LastHit`].
    pub fn last_hit(&self, r: u32) -> Option<(u32, i32, bool)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let h = g.extra.get(&FormId(r))?.last_hit?;
        Some((h.weapon.map_or(0, |w| w.0), h.location, h.attacker == Some(FormId::PLAYER_REF)))
    }

    /// `parts` (location, exploded) of `r` go, by the player's hit or not; those newly gone.
    pub fn dismember(&mut self, r: u32, parts: &[(i32, bool)], by_player: bool) -> Vec<(i32, bool)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.dismember(FormId(r), parts, by_player.then_some(FormId::PLAYER_REF))
    }

    /// Whether the player has Bloody Mess.
    pub fn player_bloody_mess(&mut self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.has_bloody_mess(FormId::PLAYER_REF)
    }
}

/// A weapon's On Hit choice (WEAP DNAM) from the cooked combat data.
pub fn weapon_on_hit(id: u32) -> OnHit {
    let w = crate::gamecombat::data().and_then(|d| d.forms.weapons.get(&FormId(id)));
    OnHit::from_label(w.and_then(|w| w.on_hit.as_deref()))
}
