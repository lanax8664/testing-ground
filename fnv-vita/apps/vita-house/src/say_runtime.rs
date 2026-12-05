//! c-294: SayTo / Say lines (script `ref.SayTo target topic`): the speaker plays one INFO of the
//! topic without the dialogue menu. The game stays in GameMode. The INFO's Begin result runs when
//! the line starts and its End result runs when the last response page finishes (e.g. VCG01
//! stage 3 `DocMitchellREF.SayTo player VCG01Intro` → INFO 00104BEE End → `SetStage VCG01 5`).
//! Response timing is the dialogue timing (voice clip, else fDialogSpeechDelaySeconds /
//! fNoticeTextTimePerCharacter). The subtitle is drawn at the HUD `Subtitles` rect position from
//! HUDMainMenu create_info_subtitles (exe 0076d6xx): centred, above the Info box.

use crate::camera_dialogue::DialogueCache;
use game::dialogue_timer::{DialogueLineAdvance, DialogueLineTimer};

pub(crate) struct SayLine {
    pub(crate) dialogue_index: usize,
    pub(crate) info_idx: usize,
    pub(crate) info_id: u32,
    pub(crate) speaker_ref: u32,
    page: usize,
    page_started: bool,
}

pub(crate) struct SayRuntime {
    pub(crate) session: game::dialogue::DialogueSession,
    pub(crate) line: Option<SayLine>,
    timer: DialogueLineTimer,
}

/// What the caller must do this frame.
pub(crate) enum SayStep<'a> {
    Idle,
    /// Play this voice file (once, when the page starts) and show `text`.
    Show { voice_path: Option<String>, text: &'a str },
    /// The last page ended: run the End result of this INFO for this speaker.
    Finished { info_id: u32, speaker_ref: u32 },
}

impl SayRuntime {
    pub(crate) fn new(speech_delay_seconds: f32, seconds_per_character: f32) -> Self {
        Self {
            session: game::dialogue::DialogueSession::new(),
            line: None,
            timer: DialogueLineTimer::new(speech_delay_seconds, seconds_per_character),
        }
    }

    pub(crate) fn busy(&self) -> bool { self.line.is_some() }

    pub(crate) fn begin(&mut self, dialogue_index: usize, info_idx: usize, info_id: u32, speaker_ref: u32) {
        self.timer.cancel();
        self.line = Some(SayLine { dialogue_index, info_idx, info_id, speaker_ref, page: 0, page_started: false });
    }

    pub(crate) fn cancel(&mut self) {
        self.timer.cancel();
        self.line = None;
    }

    /// Advance one frame. `voice_seconds` is called with the voice path when a page starts and
    /// answers the clip length (None = no clip).
    pub(crate) fn step<'c>(
        &mut self,
        cache: &'c DialogueCache,
        dt: f32,
        mut play_voice: impl FnMut(&str) -> Option<f32>,
    ) -> SayStep<'c> {
        let Some(line) = self.line.as_mut() else { return SayStep::Idle };
        let Some(table) = cache.entries.get(line.dialogue_index).map(|entry| &entry.table) else {
            let (info_id, speaker_ref) = (line.info_id, line.speaker_ref);
            self.line = None;
            return SayStep::Finished { info_id, speaker_ref };
        };
        let Some(info) = table.infos.get(line.info_idx).copied() else {
            let (info_id, speaker_ref) = (line.info_id, line.speaker_ref);
            self.line = None;
            return SayStep::Finished { info_id, speaker_ref };
        };
        let pages = info.resp_count as usize;
        if pages == 0 {
            let (info_id, speaker_ref) = (line.info_id, line.speaker_ref);
            self.line = None;
            return SayStep::Finished { info_id, speaker_ref };
        }
        let response = table.responses.get(info.resp_start as usize + line.page.min(pages - 1));
        let text = response.map_or("", |response| table.response_text(response));
        let mut voice_path = None;
        if !line.page_started {
            line.page_started = true;
            let path = format!("ux0:data/fnvhouse/voice/{:08X}_{}.pcm", info.form_id, line.page + 1);
            let seconds = play_voice(&path);
            self.timer.start(seconds, text.chars().count());
            voice_path = Some(path);
        }
        let has_next = line.page + 1 < pages;
        match self.timer.tick(dt, has_next) {
            Some(DialogueLineAdvance::NextResponse) => {
                line.page += 1;
                line.page_started = false;
            }
            Some(DialogueLineAdvance::TopicList) => {
                let (info_id, speaker_ref) = (line.info_id, line.speaker_ref);
                self.line = None;
                return SayStep::Finished { info_id, speaker_ref };
            }
            None => {}
        }
        SayStep::Show { voice_path, text }
    }
}
