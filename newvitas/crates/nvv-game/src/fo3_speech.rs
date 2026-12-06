//! Adopted from helper answer F3 (judged 2026-12-06): GMST names/values and form IDs verified against Fallout3.esm.
//! UNSURE: chance formula inputs (Charisma/Karma folded into disposition) and the failure penalty are not exe-verified (CHOICE inside).
//! Fallout 3 speech-challenge chance and resolution.
//! Public formula reference: https://geckwiki.com/index.php?title=Speech_Formula_(Fallout_3)

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gmst {
    pub disp_base: f32,
    pub disp_mult: f32,
    pub challenge_mult: f32,
    pub fail_base: f32,
    pub fail_mult: f32,
    pub auto_success: f32,
    pub diff: [i32; 5], // VeryEasy..VeryHard
}

impl Gmst {
    /// Returns the supplied Fallout3.esm speech GMST values.
    ///
    /// Source: https://geckwiki.com/index.php?title=Speech_Formula_(Fallout_3)
    pub fn fo3() -> Gmst {
        Gmst {
            disp_base: 30.0,
            disp_mult: 1.0,
            challenge_mult: 2.0,
            fail_base: 5.0,
            fail_mult: 20.0,
            auto_success: 0.9,
            diff: [10, 40, 55, 70, 80],
        }
    }
}

/// Success chance in percent, clamped to 0..=100.
///
/// Source: https://geckwiki.com/index.php?title=Speech_Formula_(Fallout_3)
/// Formula: ((Disposition - fSpeechChallengeDispositionBase)
/// * fSpeechChallengeDispositionMultiplier / 100 + 1)
/// * ((Speech - 50) * fSpeechChallengeMultiplier / 100 + 1)
/// * ((100 - difficulty_value) / 100).
///
/// `disposition` is the effective actor-disposition input. The full engine
/// formula also folds player Charisma, Karma, and weapon-drawn state into it;
/// those inputs are not present in this requested function signature.
pub fn challenge_chance(g: &Gmst, difficulty: u8, disposition: f32, speech: f32) -> f32 {
    let index = usize::from(difficulty.min(4));
    let disposition = disposition.clamp(0.0, 100.0);
    let speech = speech.clamp(0.0, 100.0);

    let disposition_value =
        ((disposition - g.disp_base) * g.disp_mult / 100.0) + 1.0;
    let speech_value =
        ((speech - 50.0) * g.challenge_mult / 100.0) + 1.0;
    let difficulty_value = (100.0 - g.diff[index] as f32) / 100.0;

    (disposition_value * speech_value * difficulty_value * 100.0).clamp(0.0, 100.0)
}

/// True when the chance fraction reaches the auto-success threshold.
///
/// Source: https://geckwiki.com/index.php?title=Speech_Formula_(Fallout_3)
/// The GMST is a fraction (0.9); the API chance is a percentage (90.0).
pub fn auto_success(g: &Gmst, chance_percent: f32) -> bool {
    chance_percent.clamp(0.0, 100.0) / 100.0 >= g.auto_success
}

/// Resolves a roll in 0.0..=1.0; failure returns the disposition penalty.
///
/// Source: https://geckwiki.com/index.php?title=Speech_Formula_(Fallout_3)
/// CHOICE: the public formula page documents the failure GMSTs but does not
/// publish an unambiguous equation for the disposition loss. Model the loss
/// as fail_base + fail_mult * (1 - chance_fraction); replace if verified
/// against Fallout3.exe or an authoritative script/disassembly.
pub fn resolve(g: &Gmst, chance_percent: f32, roll: f32) -> Result<(), f32> {
    let chance = chance_percent.clamp(0.0, 100.0);
    let roll = roll.clamp(0.0, 1.0);

    if auto_success(g, chance) || roll < chance / 100.0 {
        Ok(())
    } else {
        let penalty = g.fail_base + g.fail_mult * (1.0 - chance / 100.0);
        Err(penalty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_real() {
        let g = Gmst::fo3();
        assert_eq!(g.disp_base, 30.0);
        assert_eq!(g.diff[2], 55);
    }

    #[test]
    fn chance_is_percent() {
        let c = challenge_chance(&Gmst::fo3(), 2, 50.0, 50.0);
        assert!((0.0..=100.0).contains(&c));
    }

    #[test]
    fn difficulty_order_and_auto_success() {
        let g = Gmst::fo3();
        // GECK lists the difficulty GMSTs in this order:
        // Very Easy=10, Easy=40, Average=55, Hard=70, Very Hard=80.
        assert_eq!(g.diff, [10, 40, 55, 70, 80]);
        // 90.0 percent is 0.9 as a fraction and reaches the supplied threshold.
        assert!(auto_success(&g, 90.0));
        assert_eq!(resolve(&g, 50.0, 0.75), Err(15.0));
    }
}
