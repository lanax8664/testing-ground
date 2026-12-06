//! What NVForever's game tells the layer that draws it, and that New Vitas used to drop: cell
//! resets (the dead that respawn), race and sex changes by scripts, the choices the player's
//! perks add to activating something (Devour, Murder, Deactivate), the activation idle
//! (drinking from water), notes given to the player, and the notices meant for the log.
//!
//! The rules are NVForever's (`respawn`, `appearance`, `activate_choices`, `idles`); this takes
//! what they ask for and hands it to `World`.

use crate::gamelayer::GameLayer;
use fnv_game::activate_choices::Picked;
use fnv_game::game::menus;
use fnv_sim::FormId;
use glam::Vec3;
use nvv_cooked::interiors::Place;

/// A cell reset: which cell, how long it was left, the actors that came back, and how many
/// containers went back to their authored contents.
pub struct CellResetView {
    pub cell: u32,
    pub hours: f64,
    pub respawned: Vec<u32>,
    pub containers: usize,
}

/// What the player picked in the perks' choice list.
pub enum ActPick {
    /// A perk's choice (its label): its script ran.
    Choice(String),
    /// The default action of `target` (Talk, Search): the activation goes on as E does it.
    Default(u32),
    /// The list of a target with no default action was closed.
    Closed,
}

impl GameLayer {
    /// The cell resets since the last call.
    pub fn take_cell_resets(&mut self) -> Vec<CellResetView> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.take_cell_resets().into_iter().map(|r| CellResetView { cell: r.cell.0, hours: r.hours_away, respawned: r.respawned.iter().map(|x| x.0).collect(), containers: r.containers.len() }).collect()
    }

    /// Where NVForever's world has reference `r` now: its place, position and heading.
    pub fn ref_now(&self, r: u32) -> Option<(Place, Vec3, f32)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let s = g.world.peek(FormId(r))?;
        let c = s.cell?;
        let place = match g.world.placed.world_of(c) {
            Some(w) => Place::Exterior(w.0),
            None => Place::Interior(c.0),
        };
        Some((place, Vec3::from(s.pos), s.rot[2]))
    }

    /// The race and sex changes scripts made since the last call: the actor, and whether the
    /// player's face is to become the race's first starting face (SexChange's reset).
    pub fn take_appearance_changes(&mut self) -> Vec<(u32, bool)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.take_appearance_changes().into_iter().map(|c| (c.actor.0, c.reset)).collect()
    }

    /// Whether the player looks young (SetPCYoung: the race's own hair, no beard).
    pub fn player_young(&self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.player.young
    }

    /// The corner lines for the notes the player was given since the last call.
    pub fn take_note_notices(&mut self) -> Vec<String> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let notes = g.take_note_notices();
        notes.into_iter().map(|n| g.note_notice_text(n)).collect()
    }

    /// What magic and the packages did that is only worth a line of the log (a Paralysis took
    /// hold, a cure ended effects, doors locked by a package).
    pub fn take_world_news(&mut self) -> Vec<String> {
        use fnv_game::magic_archetypes::MagicNews;
        let (magic, doors) = {
            let GameLayer::Running(g, ..) = self else { return Vec::new() };
            (g.take_magic_news(), std::mem::take(&mut g.package_door_notes))
        };
        let mut out = Vec::new();
        for m in magic {
            out.push(match m {
                MagicNews::Paralyzed { actor, seconds, .. } => format!("Magic: {} is paralysed for {seconds:.0} s", self.ref_name(actor.0)),
                MagicNews::Cured { actor, what, count } => format!("Magic: {what} ended {count} effects on {}", self.ref_name(actor.0)),
                MagicNews::Concussed { actor, seconds } => format!("Magic: {} is concussed for {seconds:.0} s", self.ref_name(actor.0)),
                MagicNews::Palm { target } => format!("Magic: the player's palm strike paralysed {}", self.ref_name(target.0)),
            });
        }
        for (actor, _package, locks, n) in doors {
            out.push(format!("Door: {} {} {n} doors for its package", self.ref_name(actor.0), if locks { "locks" } else { "unlocks" }));
        }
        out
    }

    /// The actors (the player) whose activation asks the idle tree for an animation.
    pub fn take_activate_idles(&mut self) -> Vec<u32> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        std::mem::take(&mut g.activate_idles).into_iter().map(|a| a.0).collect()
    }

    /// The player activates `target` by hand: when perks offer choices, their labels (the
    /// list is open in the game; `pick_activate` or `cancel_activate` closes it).
    pub fn open_activate_choices(&mut self, target: u32, no_default: bool) -> Option<Vec<String>> {
        let GameLayer::Running(g, ..) = self else { return None };
        let id = FormId(target);
        let opened = if no_default { g.open_activate_menu_only(id) } else { g.open_activate_menu(id) };
        if !opened {
            return None;
        }
        g.activate_menu.as_ref().map(|m| m.choices.iter().map(|c| c.label.clone()).collect())
    }

    /// The player picks button `index` of the list (the choices, then the default action).
    pub fn pick_activate(&mut self, index: usize) -> Option<ActPick> {
        let GameLayer::Running(g, ..) = self else { return None };
        Some(match g.pick_activate_choice(index)? {
            Picked::Choice(c) => ActPick::Choice(c.label),
            Picked::Default(t) => ActPick::Default(t.0),
            Picked::Closed(_) => ActPick::Closed,
        })
    }

    /// The list is put away with nothing done.
    pub fn cancel_activate(&mut self) {
        let GameLayer::Running(g, ..) = self else { return };
        g.activate_menu = None;
        if g.menu == Some(menus::MESSAGE) && g.boxes.is_empty() {
            g.close_menu();
        }
    }
}
