//! Pure per-response timing for the Fallout: New Vegas dialogue menu.

/// GMST controlling the DialogMenu countdown before the next response/topic
/// screen.
pub const GMST_DIALOG_SPEECH_DELAY_SECONDS: &str = "fDialogSpeechDelaySeconds";
/// GMST used for the text-duration fallback when a response has no voice file.
pub const GMST_NOTICE_TEXT_TIME_PER_CHARACTER: &str = "fNoticeTextTimePerCharacter";

/// Fallout: New Vegas defaults from the GECK GameSettings list.
pub const DEFAULT_DIALOG_SPEECH_DELAY_SECONDS: f32 = 2.0;
pub const DEFAULT_NOTICE_TEXT_TIME_PER_CHARACTER: f32 = 0.08;

#[derive(Debug, Clone, Copy, PartialEq)]
enum DialogueLinePhase {
    Idle,
    /// Voice/text and the DialogMenu countdown are active concurrently.
    Speaking {
        voice_remaining_seconds: f32,
        countdown_remaining_seconds: f32,
    },
    /// The voice/text finished first; keep waiting for the countdown.
    Delay { remaining_seconds: f32 },
    /// The countdown finished first; keep waiting for the speaker.
    WaitForSpeaker { remaining_seconds: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogueLineAdvance {
    NextResponse,
    TopicList,
}

/// Bounded, allocation-free timing for one dialogue response.
///
/// A present voice clip supplies the speaker-ready duration. With no voice
/// clip, the response character count is multiplied by
/// `fNoticeTextTimePerCharacter` (best-effort fallback; see the patch notes).
/// The speaker-ready duration and `fDialogSpeechDelaySeconds` countdown run
/// concurrently, matching DialogMenu state 3: advance only after both finish.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DialogueLineTimer {
    phase: DialogueLinePhase,
    dialog_speech_delay_seconds: f32,
    notice_text_time_per_character: f32,
}

impl Default for DialogueLineTimer {
    fn default() -> Self {
        Self::new(
            DEFAULT_DIALOG_SPEECH_DELAY_SECONDS,
            DEFAULT_NOTICE_TEXT_TIME_PER_CHARACTER,
        )
    }
}

impl DialogueLineTimer {
    pub fn new(dialog_speech_delay_seconds: f32, notice_text_time_per_character: f32) -> Self {
        let dialog_speech_delay_seconds = if dialog_speech_delay_seconds.is_finite()
            && dialog_speech_delay_seconds >= 0.0
        {
            dialog_speech_delay_seconds
        } else {
            DEFAULT_DIALOG_SPEECH_DELAY_SECONDS
        };
        let notice_text_time_per_character = if notice_text_time_per_character.is_finite()
            && notice_text_time_per_character >= 0.0
        {
            notice_text_time_per_character
        } else {
            DEFAULT_NOTICE_TEXT_TIME_PER_CHARACTER
        };
        Self {
            phase: DialogueLinePhase::Idle,
            dialog_speech_delay_seconds,
            notice_text_time_per_character,
        }
    }

    /// Begin a response. `text_characters` is used only when `voice_seconds` is None.
    pub fn start(&mut self, voice_seconds: Option<f32>, text_characters: usize) {
        let speaking_seconds = match voice_seconds {
            Some(seconds) if seconds.is_finite() && seconds >= 0.0 => seconds,
            _ => text_characters as f32 * self.notice_text_time_per_character,
        };
        let countdown_seconds = self.dialog_speech_delay_seconds;
        self.phase = if speaking_seconds <= 0.0 && countdown_seconds <= 0.0 {
            DialogueLinePhase::Speaking {
                voice_remaining_seconds: 0.0,
                countdown_remaining_seconds: 0.0,
            }
        } else if speaking_seconds <= 0.0 {
            DialogueLinePhase::Delay {
                remaining_seconds: countdown_seconds,
            }
        } else if countdown_seconds <= 0.0 {
            DialogueLinePhase::WaitForSpeaker {
                remaining_seconds: speaking_seconds,
            }
        } else {
            DialogueLinePhase::Speaking {
                voice_remaining_seconds: speaking_seconds,
                countdown_remaining_seconds: countdown_seconds,
            }
        };
    }

    pub fn is_active(&self) -> bool {
        !matches!(self.phase, DialogueLinePhase::Idle)
    }

    pub fn cancel(&mut self) {
        self.phase = DialogueLinePhase::Idle;
    }

    /// Advance the active line by frame time. The speech and DialogMenu
    /// countdown gates run in parallel; the first to finish waits for the other.
    pub fn tick(
        &mut self,
        frame_seconds: f32,
        has_next_response: bool,
    ) -> Option<DialogueLineAdvance> {
        let elapsed = if frame_seconds.is_finite() && frame_seconds > 0.0 {
            frame_seconds
        } else {
            0.0
        };
        let finished = match self.phase {
            DialogueLinePhase::Idle => return None,
            DialogueLinePhase::Speaking {
                voice_remaining_seconds,
                countdown_remaining_seconds,
            } => {
                let voice_left = (voice_remaining_seconds - elapsed).max(0.0);
                let countdown_left = (countdown_remaining_seconds - elapsed).max(0.0);
                if voice_left <= 0.0 && countdown_left <= 0.0 {
                    true
                } else if voice_left <= 0.0 {
                    self.phase = DialogueLinePhase::Delay {
                        remaining_seconds: countdown_left,
                    };
                    false
                } else if countdown_left <= 0.0 {
                    self.phase = DialogueLinePhase::WaitForSpeaker {
                        remaining_seconds: voice_left,
                    };
                    false
                } else {
                    self.phase = DialogueLinePhase::Speaking {
                        voice_remaining_seconds: voice_left,
                        countdown_remaining_seconds: countdown_left,
                    };
                    false
                }
            }
            DialogueLinePhase::Delay { remaining_seconds } => {
                let left = (remaining_seconds - elapsed).max(0.0);
                if left <= 0.0 {
                    true
                } else {
                    self.phase = DialogueLinePhase::Delay {
                        remaining_seconds: left,
                    };
                    false
                }
            }
            DialogueLinePhase::WaitForSpeaker { remaining_seconds } => {
                let left = (remaining_seconds - elapsed).max(0.0);
                if left <= 0.0 {
                    true
                } else {
                    self.phase = DialogueLinePhase::WaitForSpeaker {
                        remaining_seconds: left,
                    };
                    false
                }
            }
        };
        if !finished {
            return None;
        }
        self.phase = DialogueLinePhase::Idle;
        Some(if has_next_response {
            DialogueLineAdvance::NextResponse
        } else {
            DialogueLineAdvance::TopicList
        })
    }

    /// Skip from any active waiting phase, preserving the same next-response
    /// versus topic-list decision as natural completion.
    pub fn skip(&mut self, has_next_response: bool) -> Option<DialogueLineAdvance> {
        if !self.is_active() {
            return None;
        }
        self.cancel();
        Some(if has_next_response {
            DialogueLineAdvance::NextResponse
        } else {
            DialogueLineAdvance::TopicList
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialogue_line_timer_waits_for_both_voice_and_countdown() {
        let mut timer = DialogueLineTimer::new(2.0, 0.08);
        // The 200-character text estimate is deliberately much longer than
        // the voice; a present voice clip must supply the speaking duration.
        timer.start(Some(3.0), 200);
        assert!(timer.is_active());
        assert_eq!(timer.tick(2.0, true), None); // delay elapsed; voice still active
        assert_eq!(timer.tick(1.0, true), Some(DialogueLineAdvance::NextResponse));
        assert!(!timer.is_active());
    }
    #[test]
    fn dialogue_line_timer_uses_text_length_when_voice_file_is_missing() {
        let mut timer = DialogueLineTimer::new(2.0, 0.08);
        timer.start(None, 40);
        assert_eq!(timer.tick(2.0, false), None); // delay elapsed; text remains
        assert_eq!(timer.tick(1.0, false), None);
        assert_eq!(timer.tick(0.25, false), Some(DialogueLineAdvance::TopicList));
        assert!(!timer.is_active());
    }
    #[test]
    fn dialogue_line_timer_skip_advances_or_reveals_topics_immediately() {
        let mut timer = DialogueLineTimer::default();
        timer.start(Some(10.0), 0);
        assert_eq!(
            timer.skip(true),
            Some(DialogueLineAdvance::NextResponse)
        );
        assert_eq!(timer.skip(false), None);
        timer.start(Some(1.0), 0);
        assert_eq!(timer.tick(1.0, false), None); // voice ended; still in countdown delay
        assert_eq!(
            timer.skip(false),
            Some(DialogueLineAdvance::TopicList)
        );
    }
}
