//! Mines the player lays (and any actor throws): a mine thrown comes to rest where it lands
//! (`fnv_combat::projectile::ProjEvent::Settled`), then waits there. An actor that comes
//! within its trigger radius starts its fuse (`fnv_combat::mine`: NVForever combat-rules.md
//! §11a), which burns down whoever stays, and it goes off at its end through the flight it
//! was thrown as (its blast, fireball and sound, credited to who threw it). A mine the
//! player laid is never set off by the player or the player's friends; one an actor threw
//! is set off by the player.
//!
//! The mines the plugins place in the world (PGRE, about 300: [`MapMine`]) are NVForever's
//! references; they are drawn where the game has them, set off by whoever comes near (a live
//! actor within the trigger radius, the fuse its Explosives skill gives), by a shot or a
//! blast, and the player's activation disarms them (the game makes them a loose item).
//! A C-4 charge waits for the detonator (`DetonatePlacedExplosives`). Thrown mines are not
//! kept in saves.

use fnv_combat::mine::{is_mine, Fuse, FuseStep, FUSE_BASE};
use glam::{Mat4, Vec3};
use nvv_cooked::interiors::Place;
use nvv_game::projectiles::Flight;

/// The most mines lying about at once (the oldest goes first).
pub const MAX_MINES: usize = 24;

/// The skill whose fuse a mine burns: the actors' and, until the player's Explosives is read,
/// the player's [design].
const SKILL: f32 = 50.0;

pub struct Mine {
    /// The flight it was thrown as: its model, blast, sound and thrower.
    pub flight: Flight,
    pub place: Place,
    pub pos: Vec3,
    pub normal: Vec3,
    fuse: Option<Fuse>,
}

impl Mine {
    pub fn new(flight: Flight, place: Place, pos: Vec3, normal: Vec3) -> Mine {
        let normal = if normal.length_squared() > 0.01 { normal.normalize() } else { Vec3::Z };
        Mine { flight, place, pos, normal, fuse: None }
    }

    /// Where its model is drawn: lying on the surface it came to rest on.
    pub fn matrix(&self) -> Mat4 {
        let up = self.normal;
        let r = Vec3::Y.cross(up).normalize_or(Vec3::X);
        let f = up.cross(r);
        Mat4::from_cols(r.extend(0.0), f.extend(0.0), up.extend(0.0), self.pos.extend(1.0))
    }

    /// Whether the player's side laid it (nobody threw it but the player).
    pub fn players(&self) -> bool {
        self.flight.shooter.is_none()
    }

    /// Whether its fuse burns.
    pub fn lit(&self) -> bool {
        self.fuse.is_some()
    }

    /// Whether `actor` laid it (the player is 0x14).
    pub fn laid_by(&self, actor: u32) -> bool {
        self.flight.shooter.unwrap_or(0x14) == actor
    }

    /// A charge that waits for its detonator (C-4), not a mine.
    pub fn charge(&self) -> bool {
        self.flight.p.detonates
    }

    /// The detonator: it goes off at once.
    pub fn blow(&mut self) {
        self.fuse.get_or_insert_with(|| Fuse::new(0.0));
    }

    /// One step: `foes` are the actors that set it off, `player` where the player stands when
    /// the player does: whether it ticks (its countdown sound) or goes off.
    pub fn step(&mut self, dt: f32, outside: bool, foes: &[Vec3], player: Option<Vec3>) -> MineStep {
        if self.fuse.is_none() && !self.charge() {
            // Out of doors the radius is 1.6 times the PROJ's [NVForever fMineExteriorRadiusMult].
            let radius = self.flight.p.proximity * if outside { 1.6 } else { 1.0 };
            if foes.iter().copied().chain(player).any(|p| p.distance(self.pos) < radius) {
                let secs = (self.flight.p.timer * (FUSE_BASE + (1.0 - FUSE_BASE) * SKILL / 100.0)).max(0.2);
                self.fuse = Some(Fuse::new(secs));
            }
        }
        match self.fuse.as_mut().map(|f| f.step(dt)) {
            Some(FuseStep::Done) => MineStep::Off,
            Some(FuseStep::Tick) => MineStep::Tick,
            _ => MineStep::Quiet,
        }
    }
}

pub use nvv_game::mines::{MapMine, MineStep, NEAR};

impl crate::gamelayer::GameLayer {
    /// The mines the plugins placed: references whose base is a mine's PROJ, in the cells
    /// the game knows (not those it already took away).
    pub fn placed_mines(&mut self, forms: &fnv_combat::CombatForms) -> Vec<MapMine> {
        let Some(g) = self.game_mut() else { return Vec::new() };
        let mut out = Vec::new();
        for r in g.world.placed.refs.values() {
            if &r.sig != b"PGRE" {
                continue;
            }
            let Some(p) = forms.projectiles.get(&r.base).filter(|p| is_mine(p)) else { continue };
            let Some(cell) = r.cell else { continue };
            let place = match g.world.placed.world_of(cell) {
                Some(w) => Place::Exterior(w.0),
                None => Place::Interior(cell.0),
            };
            let name = p.default_weapon.and_then(|w| forms.weapons.get(&w)).and_then(|w| w.name.clone()).or_else(|| p.name.clone()).unwrap_or_else(|| "Mine".into());
            out.push(MapMine::new(r.id.0, r.base.0, place, Vec3::from(r.pos), r.rot, name.trim().to_string()));
        }
        out
    }

    /// Whether the game has reference `r` in the world (not taken, not disabled).
    pub fn mine_present(&self, r: u32) -> bool {
        match self {
            crate::gamelayer::GameLayer::Running(g, ..) => g.present(fnv_sim::FormId(r)),
            _ => true,
        }
    }

    /// A mine that went off or was put out: gone for good (its own enable flag counts from
    /// now on, as NVForever does it).
    pub fn put_out_mine(&mut self, r: u32) {
        let Some(g) = self.game_mut() else { return };
        g.world.keep_own_enable(fnv_sim::FormId(r));
        let _ = g.world.set_enabled(fnv_sim::FormId(r), false);
    }

    /// How many times DisableAllMines has been called.
    pub fn mines_disabled(&self) -> u64 {
        match self {
            crate::gamelayer::GameLayer::Running(g, ..) => g.ui.mines_disabled,
            _ => 0,
        }
    }

    /// Whether `actor`'s perks keep a mine from going off under them (Light Step: the
    /// chance to set one off is 0).
    pub fn mine_spared(&mut self, actor: u32) -> bool {
        let Some(g) = self.game_mut() else { return false };
        g.entry_point(fnv_sim::FormId(actor), fnv_game::perks::CALCULATE_MINE_EXPLODE_CHANCE, 1.0).0 <= 0.0
    }

    /// The things the game created that are of `bases` and in the world near `pos`:
    /// (reference, base, name), for the item a disarm leaves.
    pub fn created_near(&mut self, bases: &std::collections::HashSet<u32>, pos: Vec3, within: f32) -> Vec<(u32, u32)> {
        let Some(g) = self.game_mut() else { return Vec::new() };
        g.world.created().filter(|(_, s)| bases.contains(&s.base.0) && !s.deleted() && s.enabled() && Vec3::from(s.pos).distance(pos) < within).map(|(id, s)| (id.0, s.base.0)).collect()
    }
}
