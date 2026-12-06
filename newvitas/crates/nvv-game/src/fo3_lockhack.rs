//! Fallout 3 lockpicking and terminal-hacking rules.
//!
//! This module deliberately separates door/container lock values from terminal
//! lock values: the same displayed difficulty is encoded differently by FO3.
//!
//! Sources:
//! - GECK, "Lock": door/container values 0, 25, 50, 75, 100, 255; terminal
//!   values 0..=5. https://geckwiki.com/index.php/Lock
//! - xEdit FO3 schema source (record-definition cross-check only):
//!   https://github.com/Sharlikran/xEdit/blob/master/wbDefinitionsFO3.pas
//! - xEdit fopdoc, Fallout 3 TERM record: DNAM Base Hacking Difficulty enum
//!   0..=5, with 5 = Requires Key.
//!   https://tes5edit.github.io/fopdoc/Fallout3/Records/TERM.html
//! - GECK, "Reference" and "Bethsoft Tutorial Non-NPC population": lockpick
//!   skill gates 0/25/50/75/100 and key-required locks.
//!   https://geckwiki.com/index.php/Reference
//!   https://geckwiki.com/index.php/Bethsoft_Tutorial_Non-NPC_population
//! - GECK, "Hacking Word Count": word-count equation and GMST names/defaults.
//!   https://geckwiki.com/index.php?title=Hacking_Word_Count
//! - GECK, "Complete List of GameSettings" and "Unused Game Settings": FO3 fLock* and iHacking* setting EDIDs/defaults; the fLockPickBreak*, fLockPickQuality*, fLockLevel*, and fLockSkillMult entries are listed as unused.
//!   https://geckwiki.com/index.php?title=Unused_Game_Settings
//!   https://geckwiki.com/index.php?title=Complete_List_of_GameSettings
//! - Fallout Wiki, "Fallout.ini (Gamebryo)": iSweetSpotLengthMin/Max values by
//!   lock difficulty; the page says these settings are not in the default INI.
//!   https://fallout.fandom.com/wiki/Fallout.ini_(Gamebryo)
//! - xEdit FAQ, explaining that default GMST values are hardcoded in the EXE
//!   and Fallout3.esm only contains GMST records explicitly overridden by the
//!   designers. https://tes5edit.github.io/docs/10-fo3edit-faq.html
//! - Fallout Wiki, "Lock (Fallout 3)" and "Hacking (Fallout 3)": minigame,
//!   pin consumption, 90-degree open, four guesses, Computer Whiz, and bracket
//!   side effects. https://fallout.fandom.com/wiki/Lock_(Fallout_3)
//!   https://fallout.fandom.com/wiki/Hacking_(Fallout_3)
//! - Fallout Wiki, "Fallout 3 skills", "Lockpick (Fallout 3)", and
//!   "Science (Fallout 3)": SPECIAL derivation, Lockpick/Science thresholds,
//!   and permanent skill modifiers (Tag!, books, bobbleheads, Thief, Daddy's
//!   Boy/Girl, Survival Expert, Covert Ops).
//!   https://fallout.fandom.com/wiki/Fallout_3_skills
//!   https://fallout.fandom.com/wiki/Lockpick_(Fallout_3)
//!   https://fallout.fandom.com/wiki/Science_(Fallout_3)
//! - Fallout Wiki, "Computer Whiz (Fallout 3)" and "Infiltrator": one full
//!   additional hack after lockout; one lock-pick retry after a broken lock.
//!   https://fallout.fandom.com/wiki/Computer_Whiz_(Fallout_3)
//!   https://fallout.fandom.com/wiki/Infiltrator_(perk)
//!
//! UNSURE: fLockPickBreak*, fLockPickQuality*, fLockLevel*, and fLockSkillMult
//! appear in GECK's unused-settings list. The sweet-spot base lengths are reported
//! by a secondary Fallout.ini reference and are explicitly not part of the default
//! INI. The width scaling and pin-break predicate below are models, not verified
//! Fallout3.exe formulas. Raw Fallout3.esm was not inspected: xEdit documents that
//! default GMST values are hardcoded in the EXE and only designer overrides need
//! GMST records in the master. The listed EDIDs are GECK GameSetting names, not
//! a verified inventory of records serialized in Fallout3.esm. UESP lockpicking
//! and hacking pages were not accessible during this source pass. No game data
//! is embedded in the tests.

/// Shared FO3 lock difficulty labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockLevel {
    VeryEasy,
    Easy,
    Average,
    Hard,
    VeryHard,
    RequiresKey,
}

impl LockLevel {
    /// Value stored in the door/container lock-level field.
    ///
    /// GECK `Lock` documents 0/25/50/75/100/255. In particular, RequiresKey
    /// is 255, not 5.
    pub const fn door_lock_value(self) -> u8 {
        match self {
            Self::VeryEasy => 0,
            Self::Easy => 25,
            Self::Average => 50,
            Self::Hard => 75,
            Self::VeryHard => 100,
            Self::RequiresKey => 255,
        }
    }

    /// Value stored by a terminal's lock-level field (TERM).
    ///
    /// fopdoc's Fallout3 TERM definition lists 0..=5, with 5 meaning
    /// Requires Key.
    pub const fn terminal_lock_value(self) -> u8 {
        match self {
            Self::VeryEasy => 0,
            Self::Easy => 1,
            Self::Average => 2,
            Self::Hard => 3,
            Self::VeryHard => 4,
            Self::RequiresKey => 5,
        }
    }

    /// `ShowLockPickMenu` console argument. It is one-based and does not
    /// accept a RequiresKey difficulty.
    pub const fn show_lockpick_menu_argument(self) -> Option<u8> {
        match self {
            Self::VeryEasy => Some(1),
            Self::Easy => Some(2),
            Self::Average => Some(3),
            Self::Hard => Some(4),
            Self::VeryHard => Some(5),
            Self::RequiresKey => None,
        }
    }

    /// Minimum Lockpick skill for door/container locks.
    pub const fn lockpick_requirement(self) -> Option<u32> {
        match self {
            Self::VeryEasy => Some(0),
            Self::Easy => Some(25),
            Self::Average => Some(50),
            Self::Hard => Some(75),
            Self::VeryHard => Some(100),
            Self::RequiresKey => None,
        }
    }

    /// Minimum Science skill for terminals.
    pub const fn science_requirement(self) -> Option<u32> {
        match self {
            Self::VeryEasy => Some(15),
            Self::Easy => Some(25),
            Self::Average => Some(50),
            Self::Hard => Some(75),
            Self::VeryHard => Some(100),
            Self::RequiresKey => None,
        }
    }

    /// Index used by `iXPLevelHackComputer*` and `word_count` (0..=4).
    pub const fn hacking_difficulty_index(self) -> Option<u8> {
        match self {
            Self::VeryEasy => Some(I_XP_LEVEL_HACK_COMPUTER_VERY_EASY),
            Self::Easy => Some(I_XP_LEVEL_HACK_COMPUTER_EASY),
            Self::Average => Some(I_XP_LEVEL_HACK_COMPUTER_AVERAGE),
            Self::Hard => Some(I_XP_LEVEL_HACK_COMPUTER_HARD),
            Self::VeryHard => Some(I_XP_LEVEL_HACK_COMPUTER_VERY_HARD),
            Self::RequiresKey => None,
        }
    }

    /// INI sweet-spot length setting for this lock level.
    /// Reported in internal length units (not degrees).
    /// UNSURE: the INI reference is secondary and labels these settings as not
    /// present in the default INI; values are kept as a tunable baseline only.
    const fn sweet_spot_base_length(self) -> Option<f32> {
        match self {
            Self::VeryEasy => Some(400.0),
            Self::Easy => Some(200.0),
            Self::Average => Some(100.0),
            Self::Hard => Some(50.0),
            Self::VeryHard => Some(25.0),
            Self::RequiresKey => None,
        }
    }
}

/// Vanilla door/container Lockpick gate; RequiresKey is never pickable.
pub fn can_attempt(skill: u32, lock: LockLevel) -> bool {
    match lock.lockpick_requirement() {
        Some(required) => skill >= required,
        None => false,
    }
}

/// Vanilla terminal Science gate. RequiresKey terminals need an access key.
pub fn can_hack_attempt(science: u32, lock: LockLevel) -> bool {
    match lock.science_requirement() {
        Some(required) => science >= required,
        None => false,
    }
}

// FO3 GameSetting defaults (GECK Complete List of GameSettings). The first
// group is exposed for reference; several entries are explicitly unused by GECK.
pub const F_LOCK_LEVEL_BASE: f32 = 0.0;
pub const F_LOCK_LEVEL_MULT: f32 = -1.0;
pub const F_LOCK_PICK_BREAK_BASE: f32 = 0.05;
pub const F_LOCK_PICK_BREAK_MULT: f32 = -0.001;
pub const F_LOCK_PICK_QUALITY_BASE: f32 = 1.0;
pub const F_LOCK_PICK_QUALITY_MULT: f32 = 0.02;
pub const F_LOCK_SKILL_BASE: f32 = 10.0;
pub const F_LOCK_SKILL_MULT: f32 = 1.0;
pub const F_LOCKPICK_BONUS_HEALTH: f32 = 0.01;
pub const F_LOCK_TRAP_GO_OFF_BASE: f32 = 0.02;
pub const F_LOCK_TRAP_GO_OFF_MULT: f32 = -0.002;

// UNSURE: secondary INI references report difficulty base lengths 400, 200,
// 100, 50, 25 in order from Very Easy to Very Hard, but exact setting names
// and shipped FO3 defaults were not checked against the original INI. Guides
// confirm that higher Lockpick widens the sweet spot. Applying
// fLockPickQualityBase +
// skill*fLockPickQualityMult as the scaling factor is an inference from the
// setting names/defaults; the exact exe expression is not documented.
/// Estimated sweet-spot width in the INI reference's internal length units.
/// UNSURE: skill scaling uses fLockPickQualityBase/Mult as a speculative
/// model even though GECK lists those GMSTs as unused.
pub fn sweet_spot_width(skill: u32, lock: LockLevel) -> f32 {
    let Some(base) = lock.sweet_spot_base_length() else {
        return 0.0;
    };
    let capped_skill = skill.min(100) as f32;
    let quality = F_LOCK_PICK_QUALITY_BASE + F_LOCK_PICK_QUALITY_MULT * capped_skill;
    base * quality.max(0.0)
}

/// Whether a completed torque cycle breaks the bobby pin. `pin_offset` is the
/// signed distance from the correct pin position, expressed in the same internal
/// units as `sweet_spot_width`. A pin outside the sweet spot breaks only after
/// sufficient torque has been applied. This is a gameplay predicate, not a
/// frame-by-frame simulation of the lock animation.
///
/// The sweet-spot width itself is approximate (see `sweet_spot_width`).
/// UNSURE: the manual/wiki describe repeated failed torque checks qualitatively;
/// they do not publish the engine's torque-duration or wear threshold. This
/// helper collapses those repeated checks into one offset-vs-width predicate.
pub fn pick_breaks(
    skill: u32,
    lock: LockLevel,
    pin_offset: f32,
    torque_held_to_break: bool,
) -> bool {
    if !torque_held_to_break || !pin_offset.is_finite() || !can_attempt(skill, lock) {
        return false;
    }
    let width = sweet_spot_width(skill, lock);
    width > 0.0 && pin_offset.abs() > width * 0.5
}

/// Number of bobby pins after one pin breaks.
pub const fn pins_after_break(pins: u32) -> u32 {
    pins.saturating_sub(1)
}

/// Infiltrator allows one additional pick attempt after a failed Force Lock
/// attempt has permanently broken the lock. This is separate from ordinary
/// bobby-pin breakage during the minigame. The retry needs a remaining pin;
/// callers track whether the perk retry was already consumed.
pub const fn can_retry_broken_lock(
    infiltrator: bool,
    retry_already_used: bool,
    bobby_pins: u32,
) -> bool {
    infiltrator && !retry_already_used && bobby_pins > 0
}

/// Whether a lockpicking minigame can be opened with the supplied inventory.
pub fn can_start_lockpick(skill: u32, lock: LockLevel, bobby_pins: u32) -> bool {
    bobby_pins > 0 && can_attempt(skill, lock)
}

/// Estimated chance of the separate Force Lock action, as a fraction 0..=1.
/// Published FO3 mechanics describe 10 + (Lockpick - lock requirement),
/// capped to 100%. GECK lists fLockSkillBase=10; fLockSkillMult is marked unused.
pub fn force_lock_chance(skill: u32, lock: LockLevel) -> f32 {
    let Some(required) = lock.lockpick_requirement() else {
        return 0.0;
    };
    if skill < required {
        return 0.0;
    }
    ((F_LOCK_SKILL_BASE + (skill - required) as f32) / 100.0).clamp(0.0, 1.0)
}

// Hacking GameSettings (GECK Hacking Word Count / Complete List):
pub const I_HACKING_MIN_WORDS: usize = 5;
pub const I_HACKING_MAX_WORDS: usize = 20;
pub const F_HACK_LEVEL_MULT: f32 = 0.25;
pub const I_XP_LEVEL_HACK_COMPUTER_VERY_EASY: u8 = 0;
pub const I_XP_LEVEL_HACK_COMPUTER_EASY: u8 = 1;
pub const I_XP_LEVEL_HACK_COMPUTER_AVERAGE: u8 = 2;
pub const I_XP_LEVEL_HACK_COMPUTER_HARD: u8 = 3;
pub const I_XP_LEVEL_HACK_COMPUTER_VERY_HARD: u8 = 4;
pub const HACK_ATTEMPTS: u8 = 4;
/// Computer Whiz grants one additional complete four-guess session after lockout.
pub const COMPUTER_WHIZ_EXTRA_SESSIONS: u8 = 1;
pub const COMPUTER_WHIZ_EXTRA_ATTEMPTS: u8 = HACK_ATTEMPTS;

/// Number of password candidates shown by the hacking minigame.
///
/// `difficulty` is the zero-based iXPLevelHackComputer index:
/// 0=VeryEasy, 1=Easy, 2=Average, 3=Hard, 4=VeryHard. The published GECK
/// equation returns a float; this implementation truncates toward zero to
/// an integer, matching the usual engine integer conversion convention.
/// UNSURE: the exact rounding instruction used by Fallout3.exe is not
/// directly confirmed by the GECK equation page.
pub fn word_count(science: u32, difficulty: u8) -> usize {
    if difficulty > 4 {
        return 0;
    }

    let lock_level = difficulty as f32 * F_HACK_LEVEL_MULT * 100.0;
    let lock_offset = 100.0 - lock_level;
    let science_offset = science.min(100) as f32 - lock_level;

    let ratio = if lock_offset == 0.0 {
        0.5
    } else {
        science_offset / lock_offset
    };
    let words = (1.0 - ratio) * (I_HACKING_MAX_WORDS - I_HACKING_MIN_WORDS) as f32
        + I_HACKING_MIN_WORDS as f32;
    words.floor().clamp(0.0, I_HACKING_MAX_WORDS as f32) as usize
}

/// Password word length range (characters), keyed by terminal difficulty.
/// This is distinct from `word_count`, which is the number of candidates.
pub const fn password_length_range(difficulty: u8) -> Option<(u8, u8)> {
    match difficulty {
        0 => Some((4, 5)),
        1 => Some((6, 8)),
        2 => Some((9, 10)),
        3 => Some((11, 12)),
        4 => Some((13, 15)),
        _ => None,
    }
}

/// Likeness: number of equal ASCII characters at the same position.
/// FO3 gives candidates of equal length; unequal lengths return zero here.
pub fn likeness(a: &str, b: &str) -> usize {
    if !a.is_ascii() || !b.is_ascii() || a.len() != b.len() {
        return 0;
    }
    a.bytes()
        .zip(b.bytes())
        .filter(|(left, right)| left.eq_ignore_ascii_case(right))
        .count()
}

/// Number of guesses in one hacking session. Computer Whiz does not add a
/// fifth guess; it permits one more complete session after lockout.
pub const fn attempts_allowed(_computer_whiz: bool) -> u8 {
    HACK_ATTEMPTS
}

/// Whether the Computer Whiz retry remains available for this terminal.
pub const fn can_retry_hack(computer_whiz: bool, retry_already_used: bool) -> bool {
    computer_whiz && !retry_already_used
}

/// A successful bracket-pair selection restores the four-guess session budget.
/// A selected bracket group can instead remove dud candidates; the game chooses
/// the effect, so this helper models only the replenish-attempts branch.
/// The original interface denies bracket actions while only one password remains.
pub const fn replenish_attempts(_remaining: u8) -> u8 {
    HACK_ATTEMPTS
}

/// Bracket groups have no effect when only the correct password remains.
pub const fn can_use_bracket_group(remaining_passwords: usize) -> bool {
    remaining_passwords > 1
}

/// True after all allowed guesses have been consumed without a correct word.
pub const fn is_locked_out(remaining_attempts: u8) -> bool {
    remaining_attempts == 0
}

/// Remove one known dud candidate while keeping the correct-password index valid.
/// Returns false for an out-of-range index or when the index is the solution.
pub fn remove_dud<T>(words: &mut Vec<T>, dud_index: usize, correct_index: &mut usize) -> bool {
    if dud_index >= words.len() || dud_index == *correct_index || *correct_index >= words.len() {
        return false;
    }
    words.remove(dud_index);
    if dud_index < *correct_index {
        *correct_index -= 1;
    }
    true
}

/// Byte ranges of selectable matching bracket groups in terminal memory.
/// Ranges include both bracket bytes. This helper identifies syntax only; the
/// game independently chooses whether selection removes duds or replenishes
/// attempts. Input is expected to be ASCII terminal memory.
pub fn bracketed_ranges(memory: &str) -> Vec<std::ops::Range<usize>> {
    let bytes = memory.as_bytes();
    let mut stack: Vec<(u8, usize)> = Vec::new();
    let mut ranges = Vec::new();

    for (index, byte) in bytes.iter().copied().enumerate() {
        if byte == b'\n' {
            stack.clear();
            continue;
        }
        if matches!(byte, b'(' | b'[' | b'{' | b'<') {
            stack.push((byte, index));
            continue;
        }
        let expected = match byte {
            b')' => Some(b'('),
            b']' => Some(b'['),
            b'}' => Some(b'{'),
            b'>' => Some(b'<'),
            _ => None,
        };
        if let Some(open) = expected {
            if let Some(position) = stack.iter().rposition(|(candidate, _)| *candidate == open) {
                let (_, start) = stack.remove(position);
                ranges.push(start..index + 1);
            }
        }
    }

    ranges.sort_by_key(|range| range.start);
    ranges
}

// FO3 skill/SPECIAL/perk modifiers. All bonuses are additive skill points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillKind {
    Lockpick,
    Science,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkillBonuses {
    pub tagged: bool,
    pub daddy_rank: u8,
    pub survival_expert_rank: u8,
    pub thief_rank: u8,
    pub bobblehead: bool,
    pub books_read: u8,
    pub comprehension: bool,
    /// Operation: Anchorage perk; adds +3 to Lockpick and Science.
    pub covert_ops: bool,
}

/// Initial FO3 skill value: 2 + 2*governing SPECIAL + ceil(Luck/2).
/// Lockpick is governed by Perception; Science is governed by Intelligence.
pub const fn initial_skill_value(governing_special: u32, luck: u32) -> u32 {
    2 + 2 * governing_special + (luck + 1) / 2
}

/// Skill points distributed at level-up: 10 + Intelligence, plus 3 from
/// Educated. Intelligence also governs Science's initial skill value above.
pub const fn skill_points_per_level(intelligence: u32, educated: bool) -> u32 {
    10 + if intelligence > 10 { 10 } else { intelligence } + if educated { 3 } else { 0 }
}

/// Additive bonuses from the character sheet and permanent progression.
/// `daddy_rank` applies +5 per rank to Science and is capped at three;
/// `survival_expert_rank` applies +2 per rank to Science and is capped at
/// three; `thief_rank` applies +5 per rank to Lockpick and is capped at three.
/// `covert_ops` contributes +3 to both Lockpick and Science.
pub fn skill_bonus(kind: SkillKind, bonuses: SkillBonuses) -> u32 {
    let mut total = 0;
    if bonuses.tagged {
        total += 15;
    }
    if kind == SkillKind::Science {
        total += bonuses.daddy_rank.min(3) as u32 * 5;
        total += bonuses.survival_expert_rank.min(3) as u32 * 2;
    }
    if kind == SkillKind::Lockpick {
        total += bonuses.thief_rank.min(3) as u32 * 5;
    }
    if bonuses.bobblehead {
        total += 10;
    }
    let per_book = if bonuses.comprehension { 2 } else { 1 };
    total += bonuses.books_read as u32 * per_book;
    if bonuses.covert_ops {
        total += 3;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn door_and_terminal_lock_numbers_are_not_conflated() {
        let levels = [
            (LockLevel::VeryEasy, 0, 0),
            (LockLevel::Easy, 25, 1),
            (LockLevel::Average, 50, 2),
            (LockLevel::Hard, 75, 3),
            (LockLevel::VeryHard, 100, 4),
            (LockLevel::RequiresKey, 255, 5),
        ];
        for (level, door_value, terminal_value) in levels {
            assert_eq!(level.door_lock_value(), door_value);
            assert_eq!(level.terminal_lock_value(), terminal_value);
        }
        assert_eq!(LockLevel::RequiresKey.show_lockpick_menu_argument(), None);
        assert_eq!(LockLevel::VeryEasy.show_lockpick_menu_argument(), Some(1));
        assert_eq!(LockLevel::VeryHard.show_lockpick_menu_argument(), Some(5));
    }

    #[test]
    fn lockpick_thresholds_cover_every_level() {
        assert!(can_attempt(0, LockLevel::VeryEasy));
        assert!(!can_attempt(24, LockLevel::Easy));
        assert!(can_attempt(25, LockLevel::Easy));
        assert!(!can_attempt(49, LockLevel::Average));
        assert!(can_attempt(50, LockLevel::Average));
        assert!(!can_attempt(74, LockLevel::Hard));
        assert!(can_attempt(75, LockLevel::Hard));
        assert!(!can_attempt(99, LockLevel::VeryHard));
        assert!(can_attempt(100, LockLevel::VeryHard));
        assert!(!can_attempt(100, LockLevel::RequiresKey));
    }

    #[test]
    fn science_thresholds_and_word_lengths_cover_every_terminal_level() {
        let levels = [
            (LockLevel::VeryEasy, 15),
            (LockLevel::Easy, 25),
            (LockLevel::Average, 50),
            (LockLevel::Hard, 75),
            (LockLevel::VeryHard, 100),
        ];
        for (level, required) in levels {
            assert!(!can_hack_attempt(required - 1, level));
            assert!(can_hack_attempt(required, level));
        }
        assert!(!can_hack_attempt(100, LockLevel::RequiresKey));
        assert_eq!(password_length_range(0), Some((4, 5)));
        assert_eq!(password_length_range(1), Some((6, 8)));
        assert_eq!(password_length_range(2), Some((9, 10)));
        assert_eq!(password_length_range(3), Some((11, 12)));
        assert_eq!(password_length_range(4), Some((13, 15)));
        assert_eq!(password_length_range(5), None);
    }

    #[test]
    fn sweet_spot_scales_by_skill_and_lock_level() {
        assert_eq!(sweet_spot_width(0, LockLevel::VeryEasy), 400.0);
        assert_eq!(sweet_spot_width(0, LockLevel::Easy), 200.0);
        assert_eq!(sweet_spot_width(0, LockLevel::Average), 100.0);
        assert_eq!(sweet_spot_width(0, LockLevel::Hard), 50.0);
        assert_eq!(sweet_spot_width(0, LockLevel::VeryHard), 25.0);
        assert_eq!(sweet_spot_width(0, LockLevel::RequiresKey), 0.0);
        assert!(sweet_spot_width(100, LockLevel::Average) > sweet_spot_width(0, LockLevel::Average));
        assert_eq!(sweet_spot_width(100, LockLevel::Average), 300.0);
        assert_eq!(sweet_spot_width(200, LockLevel::Average), 300.0);
    }

    #[test]
    fn pick_break_checks_and_pin_consumption_are_bounded() {
        for level in [
            LockLevel::VeryEasy,
            LockLevel::Easy,
            LockLevel::Average,
            LockLevel::Hard,
            LockLevel::VeryHard,
        ] {
            let required = level.lockpick_requirement().unwrap();
            let width = sweet_spot_width(required, level);
            assert!(!pick_breaks(required, level, 0.0, true));
            assert!(pick_breaks(required, level, width, true));
            assert!(!pick_breaks(required, level, width, false));
        }
        assert!(!pick_breaks(100, LockLevel::RequiresKey, 100.0, true));
        assert!(!pick_breaks(50, LockLevel::Average, f32::NAN, true));
        assert_eq!(pins_after_break(3), 2);
        assert_eq!(pins_after_break(0), 0);
        assert!(!can_start_lockpick(25, LockLevel::Easy, 0));
        assert!(can_start_lockpick(25, LockLevel::Easy, 1));
    }

    #[test]
    fn hacking_word_count_uses_geck_formula_and_caps() {
        assert_eq!(word_count(15, 0), 17);
        assert_eq!(word_count(100, 0), 5);
        assert_eq!(word_count(25, 1), 20);
        assert_eq!(word_count(100, 1), 5);
        assert_eq!(word_count(50, 2), 20);
        assert_eq!(word_count(100, 2), 5);
        assert_eq!(word_count(75, 3), 20);
        assert_eq!(word_count(100, 3), 5);
        assert_eq!(word_count(100, 4), 12);
        assert_eq!(word_count(0, 4), 12);
        assert_eq!(word_count(100, 5), 0);
    }

    #[test]
    fn likeness_counts_case_insensitive_matching_positions() {
        assert_eq!(likeness("BENIGN", "DESIGN"), 4);
        assert_eq!(likeness("secure", "SECURE"), 6);
        assert_eq!(likeness("ABCD", "AXCY"), 2);
        assert_eq!(likeness("AB", "ABC"), 0);
        assert_eq!(likeness("Aé", "Aé"), 0);
    }

    #[test]
    fn hacking_attempts_lockout_and_bracket_pairs() {
        assert_eq!(attempts_allowed(false), 4);
        assert_eq!(attempts_allowed(true), 4);
        assert_eq!(COMPUTER_WHIZ_EXTRA_SESSIONS, 1);
        assert_eq!(COMPUTER_WHIZ_EXTRA_ATTEMPTS, 4);
        assert!(can_retry_hack(true, false));
        assert!(!can_retry_hack(true, true));
        assert!(!can_retry_hack(false, false));
        assert_eq!(replenish_attempts(1), 4);
        assert_eq!(replenish_attempts(0), 4);
        assert!(!can_use_bracket_group(1));
        assert!(can_use_bracket_group(2));
        assert!(can_retry_broken_lock(true, false, 1));
        assert!(!can_retry_broken_lock(true, true, 1));
        assert!(!can_retry_broken_lock(false, false, 1));
        assert!(!can_retry_broken_lock(true, false, 0));
        assert!(!is_locked_out(1));
        assert!(is_locked_out(0));
        assert_eq!(bracketed_ranges("x[ab]y{cd}z"), vec![1..5, 6..10]);

        assert_eq!(bracketed_ranges("[ab\ncd]"), Vec::<std::ops::Range<usize>>::new());

        let mut words = vec!["AAA", "BBB", "CCC"];
        let mut solution = 2;
        assert!(remove_dud(&mut words, 0, &mut solution));
        assert_eq!(solution, 1);
        assert_eq!(words, vec!["BBB", "CCC"]);
        assert!(!remove_dud(&mut words, 1, &mut solution));
    }

    #[test]
    fn intelligence_and_perk_skill_bonuses_are_additive() {
        assert_eq!(initial_skill_value(5, 5), 15);
        assert_eq!(skill_points_per_level(10, false), 20);
        assert_eq!(skill_points_per_level(10, true), 23);

        let bonuses = SkillBonuses {
            tagged: true,
            daddy_rank: 3,
            survival_expert_rank: 3,
            thief_rank: 3,
            bobblehead: true,
            books_read: 2,
            comprehension: true,
            covert_ops: true,
        };
        assert_eq!(skill_bonus(SkillKind::Lockpick, bonuses), 47);
        assert_eq!(skill_bonus(SkillKind::Science, bonuses), 53);
    }

    #[test]
    fn lock_game_setting_constants_match_geck_reference() {
        assert_eq!(F_LOCK_LEVEL_BASE, 0.0);
        assert_eq!(F_LOCK_LEVEL_MULT, -1.0);
        assert_eq!(F_LOCK_PICK_BREAK_BASE, 0.05);
        assert_eq!(F_LOCK_PICK_BREAK_MULT, -0.001);
        assert_eq!(F_LOCK_PICK_QUALITY_BASE, 1.0);
        assert_eq!(F_LOCK_PICK_QUALITY_MULT, 0.02);
        assert_eq!(F_LOCK_SKILL_BASE, 10.0);
        assert_eq!(F_LOCK_SKILL_MULT, 1.0);
        assert_eq!(F_LOCKPICK_BONUS_HEALTH, 0.01);
        assert_eq!(F_LOCK_TRAP_GO_OFF_BASE, 0.02);
        assert_eq!(F_LOCK_TRAP_GO_OFF_MULT, -0.002);
        assert_eq!(I_HACKING_MIN_WORDS, 5);
        assert_eq!(I_HACKING_MAX_WORDS, 20);
        assert_eq!(F_HACK_LEVEL_MULT, 0.25);
    }

    #[test]
    fn force_lock_chance_uses_threshold_margin() {
        assert_eq!(force_lock_chance(0, LockLevel::VeryEasy), 0.10);
        assert_eq!(force_lock_chance(25, LockLevel::Easy), 0.10);
        assert_eq!(force_lock_chance(100, LockLevel::VeryEasy), 1.0);
        assert_eq!(force_lock_chance(0, LockLevel::Easy), 0.0);
        assert_eq!(force_lock_chance(100, LockLevel::RequiresKey), 0.0);
    }
}
