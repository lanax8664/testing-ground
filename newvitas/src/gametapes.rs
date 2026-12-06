//! Holotapes and radio conversations: the lines scripts and notes play that are not a
//! conversation with the player.
//!
//! - **Holotapes** (NVForever docs/spec-notes/holotapes.md): a Voice note plays one line of
//!   its topic in its speaker's voice, every response in order, its begin and end result
//!   scripts run on the player (`Game::holotape_script`: Dead Money's Dog command tape is
//!   its quest's only way on); a Sound note plays its sound.
//! - **Radio conversations** (radio.md, `StartRadioConversation`): the station says the
//!   topic's line (RadioHello without one), then the lines it links to, until one links
//!   nowhere; each line's begin and end result scripts run whether or not the player
//!   hears it (`Game::radio_line_begins`, `radio_line_ends`). Heard when the station is
//!   near the player or the Pip-Boy radio is tuned to it.

use crate::gamelayer::GameLayer;
use fnv_sim::FormId;

/// One response of a line: its voice file (cooked), its text, and its seconds.
#[derive(Clone, Debug)]
pub struct Said {
    pub voice: Option<String>,
    pub text: String,
    pub seconds: f32,
}

/// What a note plays.
pub enum TapeKind {
    Voice { speaker: String, lines: Vec<Said> },
    Sound(u32),
}

/// Seconds a response without a voice is shown: by its text [design: about the reading
/// pace of subtitles].
fn text_seconds(text: &str) -> f32 {
    (text.chars().count() as f32 / 14.0).clamp(2.0, 12.0)
}

impl GameLayer {
    /// The player's notes' FormIDs, in the order of [`GameLayer::notes`].
    pub fn note_ids(&self) -> Vec<u32> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.player.notes.iter().filter(|id| g.data.notes.contains_key(id)).map(|id| id.0).collect()
    }

    /// The responses of `info` said by `speaker` (a reference, or a base for a tape's
    /// speaker): their voice files (the speaker's voice, else the line's fixed speaker's),
    /// texts and lengths.
    fn responses(g: &fnv_game::Game<'static>, voices: &crate::gametalk::Voices, speaker: FormId, info: FormId) -> Vec<Said> {
        let view = g.dialogue_view();
        let Some(def) = view.info(&info) else { return Vec::new() };
        let vt = g.voice_type_of(speaker).or_else(|| g.data.actors.get(&speaker).and_then(|a| a.voice));
        let fixed = def.speaker.and_then(|s| g.data.actors.get(&s).and_then(|a| a.voice));
        def.response_order()
            .iter()
            .map(|&r| {
                let text = g.expand_codes(&def.responses[r].text);
                let voice = vt.and_then(|v| voices.file(info, r, v)).or_else(|| fixed.and_then(|v| voices.file(info, r, v)));
                let seconds = vt
                    .or(fixed)
                    .and_then(|v| fnv_game::voice::VoiceLengths::response_seconds_in_voice(voices, info, r, v))
                    .map(|s| s as f32 + 0.3)
                    .unwrap_or_else(|| text_seconds(&text));
                Said { voice, text, seconds }
            })
            .collect()
    }

    /// What note `note` plays, starting it (its begin result script runs); None for a note
    /// that plays nothing.
    pub fn tape_start(&mut self, note: u32) -> Option<TapeKind> {
        let GameLayer::Running(g, _, voices) = self else { return None };
        match g.note_tape(FormId(note))? {
            fnv_game::holotapes::Tape::Sound(s) => Some(TapeKind::Sound(s.0)),
            fnv_game::holotapes::Tape::Voice { speaker, .. } => {
                let info = g.holotape_script(FormId(note), 0)?;
                let lines = Self::responses(g, voices, speaker, info);
                Some(TapeKind::Voice { speaker: g.data.name(speaker), lines })
            }
        }
    }

    /// The tape `note` played to its end: the line's end result script runs.
    pub fn tape_end(&mut self, note: u32) {
        if let GameLayer::Running(g, ..) = self {
            let _ = g.holotape_script(FormId(note), 1);
        }
    }

    /// The radio conversations scripts started since the last call: (station, topic).
    pub fn take_radio_conversations(&mut self) -> Vec<(u32, Option<u32>)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.take_radio_conversations().into_iter().map(|(s, t)| (s.0, t.map(|t| t.0))).collect()
    }

    /// The first line of a conversation on `station` (from `topic`, else RadioHello), begun
    /// (its begin result script runs): the line and its responses. None: nothing to say.
    pub fn radio_begin(&mut self, station: u32, topic: Option<u32>) -> Option<(u32, Vec<Said>)> {
        let GameLayer::Running(g, _, voices) = self else { return None };
        let (_, info) = g.radio_start(FormId(station), topic.map(FormId))?;
        g.radio_line_begins(FormId(station), info);
        Some((info.0, Self::responses(g, voices, FormId(station), info)))
    }

    /// Line `info` of `station` is over (its end result script runs): the next line of the
    /// conversation, begun, or None when it ends.
    pub fn radio_after(&mut self, station: u32, info: u32) -> Option<(u32, Vec<Said>)> {
        let GameLayer::Running(g, _, voices) = self else { return None };
        g.radio_line_ends(FormId(station), FormId(info));
        let (_, next) = g.radio_follow(FormId(station), FormId(info))?;
        g.radio_line_begins(FormId(station), next);
        Some((next.0, Self::responses(g, voices, FormId(station), next)))
    }

    /// The next line of `station`'s continuous programme after `after` (None at the start),
    /// as the game picks it now (its conditions see the story as it stands: the news): the
    /// line before ends (its end result script runs), this one begins. A song comes back
    /// without responses (the radio plays its cooked file). None: nothing to say.
    pub fn radio_live_next(&mut self, station: u32, after: Option<u32>) -> Option<(u32, bool, Vec<Said>)> {
        let GameLayer::Running(g, _, voices) = self else { return None };
        if let Some(a) = after {
            g.radio_line_ends(FormId(station), FormId(a));
        }
        // A quiet station (no Continuous Broadcast, or SetBroadcastState 0: the NCR Emergency
        // Radio) says only the conversations its scripts start (radio.md §5).
        if !g.broadcasting(FormId(station)) {
            return None;
        }
        let (_, info) = g.radio_next(FormId(station), after.map(FormId))?;
        g.radio_line_begins(FormId(station), info);
        let song = g.dialogue_view().info(&info).and_then(|d| d.responses.first()).is_some_and(|r| r.sound.is_some());
        let said = if song { Vec::new() } else { Self::responses(g, voices, FormId(station), info) };
        Some((info.0, song, said))
    }

    /// The player tuned the Pip-Boy to `station` (None: off): the game's Pip-Boy radio
    /// follows (the conversations scripts start on the station are heard on it). The
    /// station is kept while off, as the game does.
    pub fn pipboy_tuned(&mut self, station: Option<u32>) {
        let GameLayer::Running(g, ..) = self else { return };
        let p = &mut g.radio.pipboy;
        p.on = station.is_some();
        if let Some(s) = station {
            p.station = Some(FormId(s));
        }
        p.tune = None;
    }

    /// The game's Pip-Boy radio as scripts left it (`PipBoyRadio 0|1|tune`,
    /// `PipBoyRadioOff`): on, its station, and a tuning asked for (taken: it is done once).
    pub fn pipboy_radio_wanted(&mut self) -> Option<(bool, Option<u32>, Option<u32>)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let p = &mut g.radio.pipboy;
        Some((p.on, p.station.map(|s| s.0), p.tune.take().map(|t| t.0)))
    }

    /// Whether the player hears `station`: the Pip-Boy radio on and tuned to it, or the
    /// station's reference within `reach` of the player.
    pub fn hears_station(&self, station: u32, reach: f32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let p = &g.radio.pipboy;
        if p.on && (p.station == Some(FormId(station)) || p.tune == Some(FormId(station))) {
            return true;
        }
        // Near the station in its own cell only: the stations wait in a holding interior, and
        // comparing places across cells heard them in any room near its coordinates
        // (2026-12-02).
        let (Some(a), Some(b)) = (g.world.peek(FormId(station)), g.world.peek(FormId::PLAYER_REF)) else { return false };
        a.cell.is_some() && a.cell == b.cell && ((a.pos[0] - b.pos[0]).powi(2) + (a.pos[1] - b.pos[1]).powi(2)).sqrt() < reach
    }
}
