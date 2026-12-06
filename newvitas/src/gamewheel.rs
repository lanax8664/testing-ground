//! The companion wheel's rules from NVForever's game (`fnv_game::companion_wheel`,
//! NVForever docs/spec-notes/companion-wheel.md): activating a teammate opens it instead of
//! the conversation; its buttons' states, words and context lines; a command (said through
//! the companion's own VNPCFollowers lines, whose scripts do the work); the reply's words.

use crate::gamelayer::GameLayer;
use fnv_game::companion_wheel::{Command, Outcome};
use fnv_sim::FormId;
use nvv_game::wheel::Button;

/// What a command came to, for the wheel and the log.
pub enum WheelResult {
    /// The wheel stays up (a line said, a stimpak given, a step back).
    Stays(String),
    /// The wheel closed: the conversation began (Talk), or the inventory opens.
    Closed(String),
    /// Nothing happened, and why.
    Refused(String),
}

impl GameLayer {
    /// Whether activating `actor` opens its wheel (a living teammate).
    pub fn has_wheel(&self, actor: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.has_companion_wheel(FormId(actor))
    }

    /// Opens `actor`'s wheel; false when it has none or a menu is up.
    pub fn open_wheel(&mut self, actor: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.open_companion_wheel(FormId(actor))
    }

    pub fn close_wheel(&mut self) {
        if let GameLayer::Running(g, ..) = self {
            g.close_companion_wheel();
        }
    }

    /// Whether the wheel is still the game's open menu.
    pub fn wheel_up(&self) -> bool {
        matches!(self, GameLayer::Running(g, ..) if g.wheel_companion().is_some())
    }

    /// The open wheel's buttons, in the menu file's order.
    pub fn wheel_view(&mut self) -> Vec<Button> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let Some(c) = g.wheel_companion() else { return Vec::new() };
        let states = g.wheel_buttons(c);
        states
            .iter()
            .map(|s| Button { label: s.label.to_string(), alt: s.alt, enabled: s.enabled, context: s.context.clone(), reason: g.wheel_unavailable_reason_for(c, s) })
            .collect()
    }

    /// The player picks button `k` (the file's id).
    pub fn wheel_pick(&mut self, k: usize) -> WheelResult {
        let GameLayer::Running(g, ..) = self else { return WheelResult::Refused("no game".into()) };
        let Some(cmd) = Command::from_id(k) else { return WheelResult::Refused("no such button".into()) };
        let who = g.wheel_companion().map_or_else(String::new, |c| g.data.name(c));
        match g.wheel_command(cmd) {
            Ok(Outcome::Talk { .. }) => WheelResult::Closed(format!("{who}: talk")),
            Ok(Outcome::Said { info, .. }) if cmd == Command::OpenInventory => {
                // The inventory opens once the wheel is closed (`take_teammate_container`).
                g.close_companion_wheel();
                WheelResult::Closed(format!("{who}: inventory (line {:08X})", info.0))
            }
            Ok(Outcome::Said { info, .. }) => WheelResult::Stays(format!("{who}: {} (line {:08X})", cmd.name(), info.0)),
            Ok(Outcome::Stimpak { item, .. }) => WheelResult::Stays(format!("{who}: healed with {}", g.data.name(item))),
            Ok(Outcome::BackUp) => WheelResult::Stays(format!("{who}: steps back")),
            Ok(Outcome::NoLine { topic }) => WheelResult::Refused(format!("{who} has nothing to say to {topic}")),
            Ok(Outcome::Refused) => WheelResult::Refused(g.wheel_unavailable_reason(cmd).unwrap_or_else(|| "not now".into())),
            Err(e) => WheelResult::Refused(e),
        }
    }

    /// Where NVForever has each of the player's teammates now: reference, place (an
    /// interior, or a worldspace's open air) and feet. A load door brings them along with
    /// the player [NVForever followers.md: `Game::bring_teammates`].
    pub fn teammate_places(&self) -> Vec<(u32, nvv_cooked::interiors::Place, [f32; 3])> {
        use nvv_cooked::interiors::Place;
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.teammates()
            .into_iter()
            .filter_map(|t| {
                let s = g.world.peek(t)?;
                let cell = s.cell?;
                let place = match g.world.placed.world_of(cell) {
                    Some(w) => Place::Exterior(w.0),
                    None => Place::Interior(cell.0),
                };
                Some((t.0, place, s.pos))
            })
            .collect()
    }

    /// The words of the line the wheel's companion is saying, if any.
    pub fn wheel_line(&self) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let c = g.companions.wheel?;
        let s = g.speech.iter().find(|s| s.speaker == c)?;
        let view = g.dialogue_view();
        let def = view.info(&s.info)?;
        let r = *def.response_order().get(s.response)?;
        Some(g.expand_codes(&def.responses[r].text))
    }
}
