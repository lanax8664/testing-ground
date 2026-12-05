//! Renderer-free part 1 of the Fallout: New Vegas HackingMenu driver.
//!
//! The caller resolves the terminal-specific values and executable tables, then
//! supplies them through `HackingDifficulty`. In FalloutNV.exe 1.4.0.525,
//! `HackingMenu::Create` calls `BGSTerminal::GetHackMiniGameValue` and
//! `BGSTerminal::GetMinSkillRequiredToHack`; without a terminal, length is 12.
//! The terminal-returned length is clamped to 12. Their getter bodies are not
//! supplied by the HackingMenu unit, so this module does not guess them.
//!
//! The word pool is the contents of `Data\\Menus\\FalloutDict.txt`, filtered
//! by the native prepare routine to lines whose byte length equals the chosen
//! word length. It is not a TERM record field or a GMST.
//!
//! `science` is the player's clamped Science value after entry point 0x1e has
//! been applied, as it is when native `word_count` receives the value. The
//! minimum/maximum word settings and minimum skill are resolved by the caller
//! from the original game settings. `garbage_characters`, `open_brackets` and
//! `close_brackets` are the original executable tables (0x01072ae0,
//! 0x011a0104 and 0x011a0100), supplied without their trailing NULs.

use std::collections::HashMap;

pub const HACKING_FILE_CHARACTERS: usize = 0x198;
pub const HACKING_MAX_WORD_LENGTH: usize = 12;
pub const HACKING_MAX_WORDS: u32 = 20;

// The native OPEN_BRACKETS/CLOSE_BRACKETS tables are supplied by the caller.

/// Terminal-derived inputs and original game tables consumed by HackingMenu.
///
/// `word_length` is the result of `BGSTerminal::GetHackMiniGameValue`, already
/// capped to 12 as `HackingMenu::Create` does. `minimum_skill` is the result of
/// `BGSTerminal::GetMinSkillRequiredToHack`. `minimum_words` and `maximum_words`
/// are the `iHackingMinWords` and `iHackingMaxWords` settings.
/// Each executable string/table is supplied without its trailing NUL. The
/// menu samples the garbage string once per file position and pairs each
/// opener with the closer at the same index in the bracket tables.
#[derive(Clone, Copy, Debug)]
pub struct HackingDifficulty<'a> {
    pub word_length: u32,
    pub minimum_skill: f32,
    pub minimum_words: u32,
    pub maximum_words: u32,
    pub garbage_characters: &'a [u8],
    pub open_brackets: &'a [u8],
    pub close_brackets: &'a [u8],
}

impl<'a> HackingDifficulty<'a> {
    pub const fn new(
        word_length: u32,
        minimum_skill: f32,
        minimum_words: u32,
        maximum_words: u32,
        garbage_characters: &'a [u8],
        open_brackets: &'a [u8],
        close_brackets: &'a [u8],
    ) -> Self {
        Self {
            word_length,
            minimum_skill,
            minimum_words,
            maximum_words,
            garbage_characters,
            open_brackets,
            close_brackets,
        }
    }
}

/// Result of selecting a byte position in the native 408-character file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HackOutcome {
    Correct,
    Incorrect {
        likeness: usize,
        attempts_left: u32,
        locked_out: bool,
    },
    DudRemoved {
        words_remaining: usize,
    },
    AttemptsReset {
        attempts_left: u32,
    },
    EntryDenied,
    NoWords,
    AlreadyFinished,
    InvalidPosition,
}

#[derive(Clone, Debug)]
struct WordSlot {
    text: String,
    start: Option<usize>,
    active: bool,
}

/// Pure state for one native HackingMenu session.
///
/// The RNG is retained because native `DoClick` consumes it when a bracket
/// group is activated (1-in-4 chance to reset tries until that reset is used,
/// otherwise remove a random dud). The same seedable callback therefore drives
/// setup and subsequent selections.
pub struct HackingGame<'a> {
    word_length: usize,
    words: Vec<WordSlot>,
    password_index: Option<usize>,
    attempts_left: u32,
    total_attempts: u32,
    solved: bool,
    locked_out: bool,
    reset_used: bool,
    file: Vec<u8>,
    used_bonuses: Vec<bool>,
    open_brackets: &'a [u8],
    close_brackets: &'a [u8],
    rng: &'a mut dyn FnMut(u32) -> u32,
}

impl<'a> HackingGame<'a> {
    /// Build a hacking session using terminal outputs, the original dictionary,
    /// GMST values and the original executable's character tables.
    ///
    /// `word_pool` must be the lines read from the owner's
    /// `Data\\Menus\\FalloutDict.txt`. Native `HackingMenu::Prepare` accepts a
    /// non-empty line only when its C-string byte length equals the terminal's
    /// `iWordLength`; this function applies the same byte-length filter. The
    /// game-data dictionary must be supplied by the caller, never copied into
    /// this crate as a hand-written word list.
    ///
    /// `science` is the player's clamped Science value after entry point `0x1e`
    /// has been applied. `difficulty.word_length` is the terminal-provided
    /// value, capped to 12 by `HackingMenu::Create`. The word-count settings,
    /// minimum skill, garbage characters and bracket tables are resolved by
    /// the caller from the original game data and executable tables.
    ///
    /// `rng(upper)` must return a value in `0..upper`, matching the native
    /// `RANDOM_BELOW` contract. The callback is retained for later bracket
    /// selection and dud removal. The list-randomization stand-in and the
    /// native 100 ms selection window are documented on `choose_native_words`.
    pub fn new(
        difficulty: HackingDifficulty<'a>,
        science: f32,
        word_pool: &[&str],
        rng: &'a mut dyn FnMut(u32) -> u32,
    ) -> Self {
        let word_length = (difficulty.word_length as usize).min(HACKING_MAX_WORD_LENGTH);
        // Prepare computes `(count - 2) / iWordLength` before testing for zero;
        // a zero length therefore faults in the original executable.
        assert_ne!(
            word_length, 0,
            "native HackingMenu divides by zero for a zero word length"
        );
        let requested_words = native_word_count(
            science,
            difficulty.minimum_skill,
            difficulty.minimum_words,
            difficulty.maximum_words,
        );
        let selected = choose_native_words(word_pool, word_length, requested_words, rng);
        let mut words: Vec<WordSlot> = selected
            .into_iter()
            .map(|text| WordSlot {
                text,
                start: None,
                active: true,
            })
            .collect();
        let password_index = if words.is_empty() {
            None
        } else {
            Some(random_below(rng, words.len() as u32) as usize)
        };
        // The native attempt count is computed from the pairwise likeness grid
        // before MakePasswordFile lays out the words. It is then floored at 4.
        let total_attempts = if words.is_empty() {
            0
        } else {
            native_attempt_count(&words).max(4) as u32
        };
        let mut file = vec![0; HACKING_FILE_CHARACTERS];
        if !words.is_empty() && word_length != 0 && !difficulty.garbage_characters.is_empty() {
            place_words(
                &mut words,
                &mut file,
                difficulty.garbage_characters,
                rng,
            );
        }
        // Native removal can leave pPassword pointing at a freed word when
        // the selected password is in the unplaced suffix. Preserve its bytes
        // here so comparisons stay deterministic; actual allocator reuse is
        // not emulated, and remains a native dangling-pointer edge case.
        let ready = password_index.is_some()
            && words.iter().any(|word| word.active && word.start.is_some());
        Self {
            word_length,
            words,
            password_index: if ready { password_index } else { None },
            attempts_left: if ready { total_attempts } else { 0 },
            total_attempts: if ready { total_attempts } else { 0 },
            solved: false,
            locked_out: false,
            reset_used: false,
            file,
            used_bonuses: vec![false; HACKING_FILE_CHARACTERS],
            open_brackets: difficulty.open_brackets,
            close_brackets: difficulty.close_brackets,
            rng,
        }
    }

    pub const fn word_length(&self) -> usize {
        self.word_length
    }

    pub const fn attempts_left(&self) -> u32 {
        self.attempts_left
    }

    pub const fn total_attempts(&self) -> u32 {
        self.total_attempts
    }

    pub const fn is_solved(&self) -> bool {
        self.solved
    }

    pub const fn is_locked_out(&self) -> bool {
        self.locked_out
    }

    pub const fn has_used_reset(&self) -> bool {
        self.reset_used
    }

    /// The 408 bytes shown by the native password-file tiles.
    pub fn file_bytes(&self) -> &[u8] {
        &self.file
    }

    /// Active words and their byte offsets, for the later tile-writing part.
    pub fn active_words(&self) -> impl Iterator<Item = (&str, usize)> {
        self.words.iter().filter_map(|word| {
            if word.active {
                word.start.map(|start| (word.text.as_str(), start))
            } else {
                None
            }
        })
    }

    pub fn words_remaining(&self) -> usize {
        self.words.iter().filter(|word| word.active).count()
    }

    /// Select a byte offset in the native 408-character password file.
    ///
    /// Clicking any character of a word selects that complete word. A valid
    /// bracket group is handled before a one-character garbage selection. Any
    /// other single garbage character is a wrong one-character entry and costs
    /// one attempt, matching `HackingMenu::DoClick`'s `common_positions` path.
    pub fn select(&mut self, pos: usize) -> HackOutcome {
        if self.solved || self.locked_out {
            return HackOutcome::AlreadyFinished;
        }
        if pos >= self.file.len() {
            return HackOutcome::InvalidPosition;
        }
        let Some(password_index) = self.password_index else {
            return HackOutcome::NoWords;
        };

        if let Some(word_index) = self.word_index_at(pos) {
            if word_index == password_index {
                self.solved = true;
                return HackOutcome::Correct;
            }
            let likeness = common_positions(
                self.words[word_index].text.as_bytes(),
                self.words[password_index].text.as_bytes(),
            );
            return self.spend_attempt(likeness);
        }

        // The native menu stores the exact clicked offset in xUsedBonuses.
        // On a repeat click, fn_00769b50 uses that single character instead
        // of parsing the same bracket group again; DoClick then treats it as
        // a one-character wrong guess and spends an attempt.
        if !self.used_bonuses[pos] {
            if let Some(run_length) = self.garbage_run_length(pos) {
                if run_length > 1 {
                    if self.words_remaining() == 1 {
                        return HackOutcome::EntryDenied;
                    }
                    if self.reset_used || random_below(self.rng, 4) != 0 {
                        if self.remove_random_dud(password_index) {
                            self.used_bonuses[pos] = true;
                            return HackOutcome::DudRemoved {
                                words_remaining: self.words_remaining(),
                            };
                        }
                        return HackOutcome::EntryDenied;
                    }
                    self.attempts_left = self.total_attempts;
                    self.reset_used = true;
                    self.used_bonuses[pos] = true;
                    return HackOutcome::AttemptsReset {
                        attempts_left: self.attempts_left,
                    };
                }
            }
        }

        let likeness = common_positions(
            &self.file[pos..pos + 1],
            self.words[password_index].text.as_bytes(),
        );
        self.spend_attempt(likeness)
    }

    fn word_index_at(&self, pos: usize) -> Option<usize> {
        self.words.iter().position(|word| {
            word.active
                && word.start.is_some_and(|start| {
                    pos >= start && pos < start.saturating_add(word.text.len())
                })
        })
    }

    /// Native GetGarbageString scans only the current file-line string (12
    /// bytes), and abandons the group if it encounters a letter or line end
    /// before the matching closer.
    fn garbage_run_length(&self, pos: usize) -> Option<usize> {
        let first = *self.file.get(pos)?;
        let bracket_index = self.open_brackets.iter().position(|&open| open == first)?;
        let close = *self.close_brackets.get(bracket_index)?;
        let line_end = ((pos / 12) + 1) * 12;
        let end = line_end.min(self.file.len());
        for (offset, &byte) in self.file[pos + 1..end].iter().enumerate() {
            if byte == 0 || byte.is_ascii_alphabetic() {
                return Some(1);
            }
            if byte == close {
                return Some(offset + 2);
            }
        }
        Some(1)
    }

    fn spend_attempt(&mut self, likeness: usize) -> HackOutcome {
        self.attempts_left = self.attempts_left.saturating_sub(1);
        if self.attempts_left == 0 {
            self.locked_out = true;
        }
        HackOutcome::Incorrect {
            likeness,
            attempts_left: self.attempts_left,
            locked_out: self.locked_out,
        }
    }

    fn remove_random_dud(&mut self, password_index: usize) -> bool {
        let active_count = self.words_remaining();
        if active_count <= 1 {
            return false;
        }
        // Native fn_0076a730 draws from the full word count and repeats if the
        // chosen entry is the password, rather than drawing from a compacted
        // dud-only list.
        let chosen = loop {
            let ordinal = random_below(self.rng, active_count as u32) as usize;
            let Some(index) = self
                .words
                .iter()
                .enumerate()
                .filter(|(_, word)| word.active)
                .nth(ordinal)
                .map(|(index, _)| index)
            else {
                return false;
            };
            if index != password_index {
                break index;
            }
        };
        let word = &mut self.words[chosen];
        word.active = false;
        if let Some(start) = word.start {
            let end = start.saturating_add(word.text.len()).min(self.file.len());
            self.file[start..end].fill(b'.');
        }
        true
    }
}

fn random_below(rng: &mut dyn FnMut(u32) -> u32, upper: u32) -> u32 {
    if upper == 0 {
        0
    } else {
        rng(upper) % upper
    }
}

fn native_word_count(science: f32, required_skill: f32, minimum_words: u32, maximum_words: u32) -> u32 {
    // Mirrors word_count in nv-rs: min(maxGMST, 20), then min(minGMST, most).
    let most = maximum_words.min(HACKING_MAX_WORDS);
    let least = minimum_words.min(most);
    let required = required_skill.max(0.0).min(100.0);
    let above = (science - required).max(0.0);
    let range = 100.0 - required;
    let share = if range == 0.0 {
        0.5
    } else {
        1.0 - above / range
    };
    let spread = (most - least) as f32 * share;
    // RoundToMultiple(spread, 1) followed by the native signed FISTP result
    // cast to u32. The signed-to-unsigned cast deliberately retains wrapping.
    let extra = (spread.round() as i32) as u32;
    let count = least.wrapping_add(extra);
    if count > HACKING_MAX_WORDS {
        HACKING_MAX_WORDS
    } else {
        count
    }
}

/// Selects decoys from the original `FalloutDict.txt` lines using the
/// translated `HackingMenu::Prepare` likeness constraints.
///
/// Native Prepare randomizes the candidate list three times, then repeatedly
/// clears the selected list, randomizes the same candidate list, and accepts
/// candidates in that order. A candidate equal to a selected word is rejected.
/// Before the last word, each selected pair must share at least one position
/// unless `RANDOM_BELOW(10) < rounds`; for the last word, each likeness bucket
/// below 8 may occur no more than `limit` times. Every ten rounds raises the
/// limit until it exceeds `target / 2`. The selected list is randomized four
/// more times and the caller chooses the password uniformly from it.
///
/// Two native details cannot be reproduced exactly from the translated code:
/// `fn_007687b0` calls the untranslated list operation at `0x0083fd60` with a
/// random-sign callback, and Prepare repeats candidate passes for a 100 ms
/// game-time window before increasing `rounds`. This pure API has no game-clock
/// callback, so it performs one candidate pass per logical round and uses the
/// documented Fisher-Yates stand-in in `shuffle`. The result is deterministic
/// for the supplied RNG, but its exact permutation and RNG draw count are not
/// asserted to match the executable.
fn choose_native_words(
    word_pool: &[&str],
    word_length: usize,
    target: u32,
    rng: &mut dyn FnMut(u32) -> u32,
) -> Vec<String> {
    if word_length == 0 || target == 0 {
        return Vec::new();
    }
    let mut candidates: Vec<String> = word_pool
        .iter()
        .copied()
        .filter(|word| word.len() == word_length)
        .map(str::to_owned)
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    for _ in 0..3 {
        shuffle(&mut candidates, rng);
    }
    let mut selected: Vec<String> = Vec::new();
    let mut limit = (target.wrapping_sub(2) / word_length as u32).wrapping_add(1);
    let mut rounds = 0u32;
    loop {
        selected.clear();
        // Native shuffles the persistent candidate list, not a fresh copy of
        // its original ordering. Keep the permutation for the next pass.
        shuffle(&mut candidates, rng);
        for candidate in &candidates {
            if selected.len() >= target as usize {
                break;
            }
            let mut accepted = true;
            let mut shared = [0u32; 8];
            for taken in &selected {
                let common = common_positions(candidate.as_bytes(), taken.as_bytes());
                if common == word_length {
                    accepted = false;
                } else if selected.len() < target.saturating_sub(1) as usize {
                    accepted = common > 0 || random_below(rng, 10) < rounds;
                } else if common < 8 {
                    let slot = &mut shared[common];
                    *slot = slot.wrapping_add(1);
                    accepted = *slot <= limit;
                }
                if !accepted {
                    break;
                }
            }
            if accepted {
                selected.push((*candidate).clone());
            }
        }
        if selected.len() == target as usize {
            break;
        }
        rounds += 1;
        if rounds == 10 {
            rounds = 0;
            limit = limit.wrapping_add(1);
            if limit > target >> 1 {
                break;
            }
        }
    }
    for _ in 0..4 {
        shuffle(&mut selected, rng);
    }
    selected
}

/// c-340: the exe's list shuffle. `fn_007687b0` sorts the list with `BSSimpleList::Sort`
/// (0x0083fd60) and the comparator `fn_0076b2e0` = `RANDOM_BELOW(2) * 2 - 1`; Sort copies the
/// items to an array and runs `BSSimpleList_ShellSort` (0x007653f0, fnv_decomp
/// src/bscore/bssimplelist.cpp): gaps 1, 4, 13, … while gap <= (n-1)/9, insertion per gap,
/// one comparator call (= one RANDOM_BELOW(2)) per comparison, moving while it returns < 0.
fn shuffle<T>(items: &mut [T], rng: &mut dyn FnMut(u32) -> u32) {
    let count = items.len() as i32;
    let right = count - 1;
    let mut gap = 1;
    while gap <= right / 9 { gap = 3 * gap + 1; }
    while gap > 0 {
        let mut i = gap;
        while i <= right {
            let mut j = i;
            // Comparator ignores the values, so shifting the held item down equals swapping it down.
            while j >= gap && (random_below(rng, 2) as i32) * 2 - 1 < 0 {
                items.swap(j as usize, (j - gap) as usize);
                j -= gap;
            }
            i += 1;
        }
        gap /= 3;
    }
}

fn place_words(
    words: &mut [WordSlot],
    file: &mut [u8],
    garbage_characters: &[u8],
    rng: &mut dyn FnMut(u32) -> u32,
) {
    if garbage_characters.is_empty() || file.len() != HACKING_FILE_CHARACTERS {
        for word in words {
            word.active = false;
            word.start = None;
        }
        return;
    }
    for restart in 0..=4 {
        for byte in file.iter_mut() {
            *byte = garbage_characters[random_below(rng, garbage_characters.len() as u32) as usize];
        }
        for word in words.iter_mut() {
            word.start = None;
        }
        let mut placed = 0usize;
        let mut failed = false;
        for word in words.iter_mut() {
            let length = word.text.len();
            let bound = HACKING_FILE_CHARACTERS + 1 - length - 2;
            let mut failures = 0u32;
            while failures < 100 {
                let start = random_below(rng, bound as u32) as usize;
                let mut free = true;
                let mut delta = -2i32;
                while free && delta < length as i32 + 2 {
                    let index = start as i32 + delta;
                    if index >= 0 {
                        let character = file[index as usize];
                        free = !(b'A'..=b'Z').contains(&character);
                    }
                    delta += 1;
                }
                if free {
                    file[start..start + length].copy_from_slice(word.text.as_bytes());
                    word.start = Some(start);
                    break;
                }
                failures += 1;
            }
            if word.start.is_none() {
                failed = true;
                break;
            }
            placed += 1;
        }
        if !failed {
            return;
        }
        if restart == 4 {
            // Native MakePasswordFile gives up after four restarts and drops
            // the remaining words. Keep only the successfully placed prefix.
            for word in words.iter_mut().skip(placed) {
                word.active = false;
                word.start = None;
            }
            return;
        }
    }
}

fn common_positions(left: &[u8], right: &[u8]) -> usize {
    left.iter()
        .zip(right.iter())
        .filter(|(a, b)| a == b)
        .count()
}

fn native_attempt_count(words: &[WordSlot]) -> usize {
    let count = words.len();
    if count == 0 {
        return 0;
    }
    let mut grid = vec![vec![0xffu8; count]; count];
    for row in 0..count {
        for column in 0..count {
            if row != column {
                grid[row][column] = common_positions(
                    words[row].text.as_bytes(),
                    words[column].text.as_bytes(),
                ) as u8;
            }
        }
    }
    let full = if count >= 32 {
        u32::MAX
    } else {
        (1u32 << count) - 1
    };
    let mut memo = HashMap::new();
    native_attempt_measure(full, &grid, &mut memo)
}

/// Function 00769520's recursive measure over the shared-position grid.
fn native_attempt_measure(
    mask: u32,
    grid: &[Vec<u8>],
    memo: &mut HashMap<u32, usize>,
) -> usize {
    if mask == 0 {
        return 0;
    }
    if let Some(&cached) = memo.get(&mask) {
        return cached;
    }
    let indices: Vec<usize> = (0..grid.len())
        .filter(|&index| mask & (1u32 << index) != 0)
        .collect();
    let mut smallest = u8::MAX;
    let mut row_counts = Vec::with_capacity(indices.len());
    for &row in &indices {
        let mut counts = [0usize; 32];
        for &column in &indices {
            let value = grid[row][column];
            if value < 32 {
                counts[value as usize] += 1;
            }
        }
        let largest = *counts.iter().max().unwrap_or(&0) as u8;
        smallest = smallest.min(largest);
        row_counts.push((row, counts, largest));
    }
    if smallest == u8::MAX {
        memo.insert(mask, 0);
        return 0;
    }
    if smallest <= 2 {
        let result = smallest as usize + 1;
        memo.insert(mask, result);
        return result;
    }

    let mut best = indices.len();
    for (row, counts, largest) in row_counts {
        if largest != smallest {
            continue;
        }
        let mut deepest = 0usize;
        for value in 0..32 {
            if counts[value] != smallest as usize {
                continue;
            }
            let mut sub_mask = 0u32;
            for &column in &indices {
                if grid[row][column] as usize == value {
                    sub_mask |= 1u32 << column;
                }
            }
            if sub_mask.count_ones() == u32::from(smallest) {
                deepest = deepest.max(native_attempt_measure(sub_mask, grid, memo));
            }
        }
        if deepest != 0 {
            best = best.min(deepest);
        }
        if best <= 2 {
            let result = best + 1;
            memo.insert(mask, result);
            return result;
        }
    }
    let result = best + 1;
    memo.insert(mask, result);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const GARBAGE: &[u8] = b"!@#$%^&*_+-=([{<)]}>";
    const OPEN: &[u8] = b"([{<";
    const CLOSE: &[u8] = b")]}>";
    const WORDS: &[&str] = &["AAAA", "AAAB", "AABB", "ABBB", "BBBB"];

    fn difficulty<'a>(garbage: &'a [u8]) -> HackingDifficulty<'a> {
        HackingDifficulty::new(4, 50.0, 5, 5, garbage, OPEN, CLOSE)
    }

    #[test]
    fn constructor_caps_terminal_word_length_at_twelve() {
        let mut rng = |_upper: u32| 0;
        let difficulty = HackingDifficulty::new(15, 100.0, 5, 20, GARBAGE, OPEN, CLOSE);
        let game = HackingGame::new(difficulty, 100.0, &[], &mut rng);
        assert_eq!(game.word_length(), HACKING_MAX_WORD_LENGTH);
        assert_eq!(game.words_remaining(), 0);
    }

    #[test]
    fn word_count_matches_native_gmst_interpolation_and_caps() {
        assert_eq!(native_word_count(100.0, 50.0, 5, 20), 5);
        assert_eq!(native_word_count(75.0, 50.0, 5, 20), 13);
        assert_eq!(native_word_count(50.0, 50.0, 5, 20), 20);
        assert_eq!(native_word_count(0.0, 50.0, 25, 30), 20);
        assert_eq!(native_word_count(100.0, 100.0, 5, 20), 13);
    }

    #[test]
    fn constructor_filters_dictionary_lines_and_builds_a_408_byte_file() {
        let pool = ["AAAA", "AAAB", "AABB", "ABBB", "BBBB", "TOOLONG", "abc", "1234"];
        let mode = Cell::new(0u32);
        let mut placement = 0u32;
        let mut rng = |upper: u32| {
            if upper == 0 {
                return 0;
            }
            if upper == 403 {
                let value = placement;
                placement += 10;
                value % upper
            } else {
                mode.get() % upper
            }
        };
        let game = HackingGame::new(difficulty(GARBAGE), 100.0, &pool, &mut rng);
        assert_eq!(game.word_length(), 4);
        assert_eq!(game.file_bytes().len(), HACKING_FILE_CHARACTERS);
        assert_eq!(game.words_remaining(), 5);
        assert_eq!(game.active_words().count(), 5);
        assert_eq!(game.total_attempts(), 4);
        assert!(game.active_words().all(|(word, start)| {
            word.len() == 4 && &game.file_bytes()[start..start + 4] == word.as_bytes()
        }));
    }

    #[test]
    fn likeness_is_matching_positions_not_shared_letters() {
        assert_eq!(common_positions(b"WORD", b"WARM"), 2);
        assert_eq!(common_positions(b"WORD", b"DROW"), 0);
        assert_eq!(common_positions(b"W", b"WORD"), 1);
    }

    #[test]
    fn attempt_measure_includes_likeness_buckets_above_word_count() {
        let mut grid = vec![vec![0xffu8; 6]; 6];
        for row in 0..6 {
            for column in 0..6 {
                if row == column {
                    continue;
                }
                let same_group = row / 3 == column / 3;
                let value = if !same_group {
                    8
                } else {
                    match (row % 3, column % 3) {
                        (0, 1) | (1, 0) => 0,
                        (0, 2) | (2, 0) => 1,
                        _ => 2,
                    }
                };
                grid[row][column] = value;
            }
        }
        let mut memo = HashMap::new();
        assert_eq!(native_attempt_measure(0b11_1111, &grid, &mut memo), 3);
    }

    #[test]
    fn correct_guess_solves_and_wrong_guesses_spend_native_attempts() {
        let mode = Cell::new(0u32);
        let mut placement = 0u32;
        let mut rng = |upper: u32| {
            if upper == 0 {
                return 0;
            }
            if upper == 403 {
                let value = placement;
                placement += 10;
                value % upper
            } else {
                mode.get() % upper
            }
        };
        let mut game = HackingGame::new(difficulty(GARBAGE), 100.0, WORDS, &mut rng);
        let password = game.password_index.unwrap();
        let password_pos = game.words[password].start.unwrap();
        assert_eq!(game.select(password_pos), HackOutcome::Correct);
        assert!(game.is_solved());
        assert_eq!(game.select(password_pos), HackOutcome::AlreadyFinished);
    }

    #[test]
    fn bracket_group_removes_one_non_password_dud_and_marks_the_group_used() {
        let mode = Cell::new(0u32);
        let mut placement = 0u32;
        let mut rng = |upper: u32| {
            if upper == 0 {
                return 0;
            }
            if upper == 403 {
                let value = placement;
                placement += 10;
                value % upper
            } else if mode.get() == 0 {
                0
            } else if upper == 4 || upper == 5 {
                1
            } else {
                0
            }
        };
        let mut game = HackingGame::new(difficulty(GARBAGE), 100.0, WORDS, &mut rng);
        let password = game.password_index.unwrap();
        let before = game.words_remaining();
        let bracket_pos = game.file.iter().position(|byte| *byte == b'!').unwrap();
        game.file[bracket_pos..bracket_pos + 3].copy_from_slice(b"[!]");
        mode.set(1);
        assert_eq!(
            game.select(bracket_pos),
            HackOutcome::DudRemoved {
                words_remaining: before - 1
            }
        );
        assert!(game.words[password].active);
        assert!(game.used_bonuses[bracket_pos]);
        assert_eq!(
            game.select(bracket_pos),
            HackOutcome::Incorrect {
                likeness: 0,
                attempts_left: game.total_attempts() - 1,
                locked_out: false,
            }
        );
    }

    #[test]
    fn first_bracket_can_reset_attempts_once_then_later_bracket_removes_dud() {
        let mode = Cell::new(0u32);
        let mut placement = 0u32;
        let mut rng = |upper: u32| {
            if upper == 0 {
                return 0;
            }
            if upper == 403 {
                let value = placement;
                placement += 10;
                value % upper
            } else if mode.get() == 0 {
                0
            } else if upper == 5 {
                1
            } else {
                0
            }
        };
        let mut game = HackingGame::new(difficulty(GARBAGE), 100.0, WORDS, &mut rng);
        let first = game.file.iter().position(|byte| *byte == b'!').unwrap();
        let second = first + 12;
        game.file[first..first + 2].copy_from_slice(b"[]");
        game.file[second..second + 2].copy_from_slice(b"{}");
        let initial_attempts = game.total_attempts();
        game.attempts_left = 1;
        assert_eq!(
            game.select(first),
            HackOutcome::AttemptsReset {
                attempts_left: initial_attempts
            }
        );
        assert!(game.has_used_reset());
        mode.set(1);
        assert!(matches!(game.select(second), HackOutcome::DudRemoved { .. }));
    }

    #[test]
    fn bracket_with_one_active_word_is_denied_without_consuming_the_bonus() {
        let mode = Cell::new(0u32);
        let mut placement = 0u32;
        let mut rng = |upper: u32| {
            if upper == 0 {
                0
            } else if upper == 403 {
                let value = placement;
                placement += 10;
                value % upper
            } else {
                mode.get() % upper
            }
        };
        let mut game = HackingGame::new(difficulty(GARBAGE), 100.0, WORDS, &mut rng);
        let password = game.password_index.unwrap();
        for (index, word) in game.words.iter_mut().enumerate() {
            if index != password {
                word.active = false;
            }
        }
        let pos = (0..HACKING_FILE_CHARACTERS)
            .step_by(12)
            .find(|&pos| game.word_index_at(pos).is_none())
            .unwrap();
        game.file[pos..pos + 2].copy_from_slice(b"[]");
        let attempts = game.attempts_left();
        assert_eq!(game.select(pos), HackOutcome::EntryDenied);
        assert_eq!(game.attempts_left(), attempts);
        assert!(!game.used_bonuses[pos]);
    }

    #[test]
    fn seedable_rng_reproduces_the_same_words_and_password_file() {
        fn build(seed: u32) -> (Vec<u8>, Vec<(String, usize)>, u32) {
            let mut state = seed;
            let mut placement = 0u32;
            let mut rng = |upper: u32| {
                if upper == 0 {
                    return 0;
                }
                if upper == 403 {
                    let value = placement;
                    placement += 10;
                    return value % upper;
                }
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                state % upper
            };
            let game = HackingGame::new(difficulty(GARBAGE), 75.0, WORDS, &mut rng);
            let words = game
                .active_words()
                .map(|(word, start)| (word.to_owned(), start))
                .collect();
            (game.file_bytes().to_vec(), words, game.total_attempts())
        }

        assert_eq!(build(0x1234), build(0x1234));
        assert_ne!(build(0x1234), build(0x5678));
    }

    #[test]
    fn four_failed_guesses_lock_out_the_terminal() {
        let mode = Cell::new(0u32);
        let mut placement = 0u32;
        let mut rng = |upper: u32| {
            if upper == 0 {
                return 0;
            }
            if upper == 403 {
                let value = placement;
                placement += 10;
                value % upper
            } else {
                mode.get() % upper
            }
        };
        let mut game = HackingGame::new(difficulty(GARBAGE), 100.0, WORDS, &mut rng);
        let password = game.password_index.unwrap();
        let dud = (0..game.words.len()).find(|&index| index != password).unwrap();
        let dud_pos = game.words[dud].start.unwrap();
        assert_eq!(game.total_attempts(), 4);
        for remaining in (0..4).rev() {
            let outcome = game.select(dud_pos);
            assert!(matches!(
                outcome,
                HackOutcome::Incorrect {
                    attempts_left,
                    locked_out: _,
                    ..
                } if attempts_left == remaining
            ));
        }
        assert!(game.is_locked_out());
        assert_eq!(game.select(dud_pos), HackOutcome::AlreadyFinished);
    }
}

// ---------------------------------------------------------------------------
// Renderer-free HackingMenu tile construction and native tile updates.
// ---------------------------------------------------------------------------

use crate::menu_eval::{MenuEnvironment, MenuInstance, MenuValue};

const HACKING_MENU_ROOT: &str = "HackingMenu";
const HACKING_HEADER_PATH: &str = "HackingMenu/hacking_depth_rect/hacking_header_rect";
const HACKING_INTRO_PATH: &str = "HackingMenu/hacking_depth_rect/hacking_intro_rect";
const HACKING_FILE_PATH: &str = "HackingMenu/hacking_depth_rect/hacking_password_file_rect";
const HACKING_LOG_PATH: &str = "HackingMenu/hacking_depth_rect/hacking_password_log_rect";
const HACKING_CURSOR_PATH: &str = "HackingMenu/hacking_depth_rect/hacking_cursor";
const HACKING_ENTRY_PATH: &str = "HackingMenu/hacking_depth_rect/hacking_password_log_rect/hacking_password_entry";
const HACKING_LOCKED_LINE_ONE_PATH: &str = "HackingMenu/hacking_depth_rect/hacking_locked_message_rect/hacking_locked_message_text_1";
const HACKING_LOCKED_LINE_TWO_PATH: &str = "HackingMenu/hacking_depth_rect/hacking_locked_message_rect/hacking_locked_message_text_2";
const HACKING_INTRO_TEMPLATE: &str = "hacking_intro_template";
const HACKING_GUESS_TEMPLATE: &str = "hacking_guess_template";
const HACKING_FILE_TEMPLATE: &str = "hacking_password_file_template";
const HACKING_LOG_TEMPLATE: &str = "hacking_password_log_template";
const HACKING_GUESS_TILE_NAME: &str = "hacking_guess_block";
const HACKING_LOG_ROW_NAME: &str = "hacking_password_log_entry";
const HACKING_FILE_LINE_BYTES: usize = 12;
const HACKING_FILE_LINE_COUNT: usize = HACKING_FILE_CHARACTERS / HACKING_FILE_LINE_BYTES;
const HACKING_TILE_CHAR_WIDTH: i32 = 0x11;

/// Original `-sName` entities consumed by HackingMenu's static string writes.
/// The exact EditorIDs are not present in the decompiled unit; callers pass the
/// names recovered from the owner's GMST table rather than guessing them here.
#[derive(Clone, Copy, Debug)]
pub struct HackingMenuStringNames<'a> {
    pub lockout_messages: [&'a str; 2],
    pub header_settings: [&'a str; 2],
    pub guesses_label: &'a str,
}

/// Strings resolved from the owner's GameSettings table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedHackingMenuStrings {
    pub lockout_messages: [String; 2],
    pub header_settings: [String; 2],
    pub guesses_label: String,
}

impl ResolvedHackingMenuStrings {
    /// Form tile inputs after the caller applies the executable's GUESSES_FORMAT
    /// to the current count and `guesses_label`. `root_prompt` is the separate
    /// executable string constant `PROMPT_TEXT`, not a GameSetting.
    pub fn tile_text<'a>(
        &'a self,
        root_prompt: &'a str,
        formatted_guesses_line: &'a str,
        file_line_format: &'a str,
    ) -> HackingMenuText<'a> {
        HackingMenuText {
            root_prompt,
            lockout_messages: [
                self.lockout_messages[0].as_str(),
                self.lockout_messages[1].as_str(),
            ],
            header_lines: [
                self.header_settings[0].as_str(),
                self.header_settings[1].as_str(),
                formatted_guesses_line,
            ],
            file_line_format,
        }
    }
}

/// Resolve each original string entity through the same menu environment used
/// by XML `-sName` shortcuts. No strings are synthesized when a key is missing.
pub fn resolve_hacking_menu_strings(
    environment: &dyn MenuEnvironment,
    names: HackingMenuStringNames<'_>,
) -> Result<ResolvedHackingMenuStrings, String> {
    fn resolve(environment: &dyn MenuEnvironment, name: &str) -> Result<String, String> {
        if !name.starts_with("-s") || name.len() <= 2 {
            return Err(format!("HackingMenu string key '{name}' is not a -sName entity"));
        }
        environment
            .resolve_game_string(name)
            .ok_or_else(|| format!("HackingMenu string key '{name}' did not resolve"))
    }

    Ok(ResolvedHackingMenuStrings {
        lockout_messages: [
            resolve(environment, names.lockout_messages[0])?,
            resolve(environment, names.lockout_messages[1])?,
        ],
        header_settings: [
            resolve(environment, names.header_settings[0])?,
            resolve(environment, names.header_settings[1])?,
        ],
        guesses_label: resolve(environment, names.guesses_label)?,
    })
}

/// Already-resolved original strings for the static HackingMenu tile writes.
/// `header_lines` contains the two settings strings followed by the already
/// formatted guesses line (the executable's GUESSES_FORMAT plus its setting string).
/// `file_line_format` is the original two-string printf format at 0x01012058;
/// it is interpreted below rather than replaced with a hand-written label.
#[derive(Clone, Copy, Debug)]
pub struct HackingMenuText<'a> {
    /// Executable static `PROMPT_TEXT`, written to root trait `user0` on access.
    pub root_prompt: &'a str,
    pub lockout_messages: [&'a str; 2],
    pub header_lines: [&'a str; 3],
    pub file_line_format: &'a str,
}

/// Layout values copied from the terminal's native `iYStart`/`iYInterval`.
#[derive(Clone, Copy, Debug)]
pub struct HackingMenuLayout {
    pub y_start: i32,
    pub y_interval: i32,
}

/// Concrete XML tiles created or addressed by the HackingMenu driver.
#[derive(Clone, Debug)]
pub struct HackingMenuTiles {
    pub root: usize,
    pub intro: usize,
    pub header: usize,
    pub file: usize,
    pub log: usize,
    pub cursor: usize,
    pub entry: usize,
    pub locked_message_lines: [usize; 2],
    pub header_lines: Option<[usize; 3]>,
    pub guess_blocks: Vec<usize>,
    /// `hacking_password_file_target` template roots, in native line order.
    pub file_rows: Vec<usize>,
    /// Alias of `file_rows`: the native TerminalIO text tile is the file-template hotrect root.
    pub file_text_tiles: Vec<usize>,
}

fn required_hacking_tile(menu: &MenuInstance, path: &str) -> Result<usize, String> {
    menu.tile_index(path)
        .ok_or_else(|| format!("HackingMenu is missing required tile '{path}'"))
}

fn set_hacking_number(
    menu: &mut MenuInstance,
    tile: usize,
    trait_name: &str,
    value: f64,
) -> Result<(), String> {
    if menu.set_trait_index(tile, trait_name, MenuValue::Number(value)) {
        Ok(())
    } else {
        Err(format!("HackingMenu tile index {tile} rejected numeric trait '{trait_name}'"))
    }
}

fn set_hacking_text(
    menu: &mut MenuInstance,
    tile: usize,
    trait_name: &str,
    value: &str,
) -> Result<(), String> {
    if menu.set_trait_text_index(tile, trait_name, value) {
        Ok(())
    } else {
        Err(format!("HackingMenu tile index {tile} rejected text trait '{trait_name}'"))
    }
}

/// Interpret the original two-`%s` C format used by `STRING_SPRINTF`.
/// `%%` is supported; other conversions fail rather than silently changing
/// the game's file-line rendering.
fn format_native_file_line(format: &str, address: &str, bytes: &[u8]) -> Result<String, String> {
    let contents = String::from_utf8_lossy(bytes);
    let mut output = String::with_capacity(format.len() + address.len() + contents.len());
    let mut arguments = 0usize;
    let mut chars = format.chars();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            output.push(ch);
            continue;
        }
        match chars.next() {
            Some('%') => output.push('%'),
            Some('s') if arguments == 0 => {
                output.push_str(address);
                arguments += 1;
            }
            Some('s') if arguments == 1 => {
                output.push_str(&contents);
                arguments += 1;
            }
            Some(other) => {
                return Err(format!("unsupported conversion '%{other}' in FILE_LINE_FORMAT"));
            }
            None => return Err("FILE_LINE_FORMAT ends with an incomplete '%'".to_owned()),
        }
    }
    if arguments != 2 {
        return Err(format!("FILE_LINE_FORMAT used {arguments} of its required two %s arguments"));
    }
    Ok(output)
}

/// Build the native password-file phase of HackingMenu in the retained menu.
///
/// The caller supplies strings resolved from the original settings/executable,
/// the low 16 bits of the 408-byte buffer address, and native `iYStart` /
/// `iYInterval`. `terminal_locked_out` is the separate terminal-access result;
/// it is not the same state as a later failed guess in `HackingGame`.
pub fn create_hacking_menu_tiles(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    game: &HackingGame<'_>,
    text: HackingMenuText<'_>,
    layout: HackingMenuLayout,
    file_address_low: u16,
    terminal_locked_out: bool,
) -> Result<HackingMenuTiles, String> {
    let root = required_hacking_tile(menu, HACKING_MENU_ROOT)?;
    let intro = required_hacking_tile(menu, HACKING_INTRO_PATH)?;
    let header = required_hacking_tile(menu, HACKING_HEADER_PATH)?;
    let file = required_hacking_tile(menu, HACKING_FILE_PATH)?;
    let log = required_hacking_tile(menu, HACKING_LOG_PATH)?;
    let cursor = required_hacking_tile(menu, HACKING_CURSOR_PATH)?;
    let entry = required_hacking_tile(menu, HACKING_ENTRY_PATH)?;
    let locked_message_lines = [
        required_hacking_tile(menu, HACKING_LOCKED_LINE_ONE_PATH)?,
        required_hacking_tile(menu, HACKING_LOCKED_LINE_TWO_PATH)?,
    ];

    for template in [
        HACKING_INTRO_TEMPLATE,
        HACKING_GUESS_TEMPLATE,
        HACKING_FILE_TEMPLATE,
        HACKING_LOG_TEMPLATE,
    ] {
        if !menu.template_names().any(|name| name.eq_ignore_ascii_case(template)) {
            return Err(format!("HackingMenu is missing required template '{template}'"));
        }
    }

    set_hacking_text(menu, locked_message_lines[0], "string", text.lockout_messages[0])?;
    set_hacking_text(menu, locked_message_lines[1], "string", text.lockout_messages[1])?;
    if terminal_locked_out {
        set_hacking_number(menu, root, "user2", 1.0)?;
        set_hacking_number(menu, cursor, "visible", 0.0)?;
        menu.evaluate(environment);
        return Ok(HackingMenuTiles {
            root, intro, header, file, log, cursor, entry, locked_message_lines,
            header_lines: None, guess_blocks: Vec::new(), file_rows: Vec::new(), file_text_tiles: Vec::new(),
        });
    }
    // Create writes PROMPT_TEXT to the menu tile's 0x1004/user0 trait only
    // after terminal access succeeds. TerminalIO kind 0 takes its x offset
    // from root 0x1007/user3 and converts that value with _ftol2.
    set_hacking_text(menu, root, "user0", text.root_prompt)?;
    let root_x = menu
        .evaluate(environment)
        .get(root)
        .and_then(|tile| tile.traits.get("user3"))
        .and_then(MenuValue::as_number)
        .unwrap_or(0.0)
        .trunc() as i32;
    let header_y = [
        layout.y_start,
        layout.y_start.wrapping_add(layout.y_interval),
        layout.y_start.wrapping_add(layout.y_interval.wrapping_mul(3)),
    ];
    let mut header_lines = [0usize; 3];
    for index in 0..3 {
        let tile = menu.add_template_instance(HACKING_HEADER_PATH, HACKING_INTRO_TEMPLATE, None)?;
        set_hacking_text(menu, tile, "string", text.header_lines[index])?;
        set_hacking_number(menu, tile, "x", f64::from(root_x))?;
        set_hacking_number(menu, tile, "y", f64::from(header_y[index]))?;
        header_lines[index] = tile;
    }

    // Native listindex is the previous count (zero-based), while the
    // SetText suffix uses the count after the tile has been appended (one-based).
    let mut guess_blocks = Vec::with_capacity(game.total_attempts() as usize);
    for index in 0..game.total_attempts() as usize {
        let tile = menu.add_template_instance(HACKING_HEADER_PATH, HACKING_GUESS_TEMPLATE, None)?;
        set_hacking_number(menu, tile, "listindex", index as f64)?;
        let label = format!("{HACKING_GUESS_TILE_NAME}_{}", index + 1);
        // Native Tile::SetText writes the hotrect's text/string trait; it
        // does not replace the XML filename/texture asset.
        set_hacking_text(menu, tile, "string", &label)?;
        guess_blocks.push(tile);
    }

    let mut file_rows = Vec::new();
    let mut file_text_tiles = Vec::new();
    if game.words_remaining() != 0 {
        file_rows.reserve(HACKING_FILE_LINE_COUNT);
        file_text_tiles.reserve(HACKING_FILE_LINE_COUNT);
        let mut line_strings = Vec::with_capacity(HACKING_FILE_LINE_COUNT);
        for line_index in 0..HACKING_FILE_LINE_COUNT {
            let start = line_index * HACKING_FILE_LINE_BYTES;
            let end = start + HACKING_FILE_LINE_BYTES;
            let address = file_address_low.wrapping_add(start as u16);
            let address_text = format!("0x{address:04X}");
            line_strings.push(format_native_file_line(
                text.file_line_format,
                &address_text,
                &game.file_bytes()[start..end],
            )?);
        }
        for line_index in 0..HACKING_FILE_LINE_COUNT {
            let tile = menu.add_template_instance(HACKING_FILE_PATH, HACKING_FILE_TEMPLATE, None)?;
            let column = line_index % 17;
            let row = line_index / 17;
            // Native TerminalIO's returned template tile receives 0xfac/listindex,
            // 0x1004/user0 and the animated `string` value. It is the hotrect
            // root returned by RenderTemplate, not its nested decorative text node.
            set_hacking_number(menu, tile, "listindex", column as f64)?;
            set_hacking_number(menu, tile, "user0", row as f64)?;
            set_hacking_text(menu, tile, "string", &line_strings[line_index])?;
            file_rows.push(tile);
            file_text_tiles.push(tile);
        }
        // MakePasswordFile hides the intro only after a non-empty file was made.
        set_hacking_number(menu, intro, "visible", 0.0)?;
    }


    // The third header row's x/y determine the original user1/user2 cursor anchor.
    let evaluated = menu.evaluate(environment);
    let third = evaluated
        .get(header_lines[2])
        .ok_or_else(|| "third HackingMenu header line is outside the evaluated tree".to_owned())?;
    let left = third.x.as_ref().and_then(MenuValue::as_number).unwrap_or(0.0);
    let top = third.y.as_ref().and_then(MenuValue::as_number).unwrap_or(0.0);
    let guess_line_end = left + (text.header_lines[2].len() as f64 * f64::from(HACKING_TILE_CHAR_WIDTH));
    set_hacking_number(menu, header, "user1", guess_line_end)?;
    set_hacking_number(menu, header, "user2", top)?;
    menu.evaluate(environment);

    Ok(HackingMenuTiles {
        root,
        intro,
        header,
        file,
        log,
        cursor,
        entry,
        locked_message_lines,
        header_lines: Some(header_lines),
        guess_blocks,
        file_rows,
        file_text_tiles,
    })
}

/// Replace the dynamic third header line after a guess or an attempt reset.
/// The formatted string is supplied by the caller using the native GUESSES_FORMAT.
pub fn update_hacking_attempts_line(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    tiles: &HackingMenuTiles,
    formatted_line: &str,
) -> Result<(), String> {
    let line = tiles.header_lines.ok_or_else(|| "locked HackingMenu has no guesses header line".to_owned())?[2];
    set_hacking_text(menu, line, "string", formatted_line)?;
    let evaluated = menu.evaluate(environment);
    let left = evaluated
        .get(line)
        .and_then(|tile| tile.x.as_ref())
        .and_then(MenuValue::as_number)
        .unwrap_or(0.0);
    let top = evaluated
        .get(line)
        .and_then(|tile| tile.y.as_ref())
        .and_then(MenuValue::as_number)
        .unwrap_or(0.0);
    let end = left + (formatted_line.len() as f64 * f64::from(HACKING_TILE_CHAR_WIDTH));
    set_hacking_number(menu, tiles.header, "user1", end)?;
    set_hacking_number(menu, tiles.header, "user2", top)?;
    menu.evaluate(environment);
    Ok(())
}

/// Scroll existing log rows and append native `hacking_password_log_template` rows.
/// Existing listindex values move down by the number of new lines; new rows are
/// assigned `count - i - 1`, matching `HackingMenu::ScrollLog`.
pub fn append_hacking_log_lines(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    tiles: &HackingMenuTiles,
    lines: &[&str],
) -> Result<Vec<usize>, String> {
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let old_rows: Vec<(usize, f64)> = menu
        .evaluate(environment)
        .iter()
        .enumerate()
        .filter(|(_, tile)| {
            tile.parent_index == Some(tiles.log)
                && tile.name.as_deref().map_or(false, |name| name.eq_ignore_ascii_case(HACKING_LOG_ROW_NAME))
        })
        .map(|(index, tile)| {
            let list_index = tile.traits.get("listindex").and_then(MenuValue::as_number).unwrap_or(0.0);
            (index, list_index)
        })
        .collect();

    for (index, list_index) in old_rows {
        set_hacking_number(menu, index, "listindex", list_index + lines.len() as f64)?;
    }

    let mut created = Vec::with_capacity(lines.len());
    for (index, line) in lines.iter().enumerate() {
        let tile = menu.add_template_instance(HACKING_LOG_PATH, HACKING_LOG_TEMPLATE, None)?;
        set_hacking_number(menu, tile, "listindex", (lines.len() - index - 1) as f64)?;
        set_hacking_text(menu, tile, "string", line)?;
        created.push(tile);
    }
    menu.evaluate(environment);
    Ok(created)
}

/// Apply the native terminal-access lockout tile writes. This is separate from
/// `HackingGame::is_locked_out`, which represents a lockout caused by guesses.
pub fn set_hacking_menu_locked_out(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    tiles: &HackingMenuTiles,
) -> Result<(), String> {
    set_hacking_number(menu, tiles.root, "user2", 1.0)?;
    set_hacking_number(menu, tiles.cursor, "visible", 0.0)?;
    menu.evaluate(environment);
    Ok(())
}

fn evaluated_number(tile: &crate::menu_eval::EvaluatedTile, name: &str) -> i32 {
    tile.traits
        .get(name)
        .and_then(MenuValue::as_number)
        .unwrap_or(0.0)
        .trunc() as i32
}

fn ancestor_position(
    evaluated: &[crate::menu_eval::EvaluatedTile],
    mut parent: Option<usize>,
    stop_at: usize,
    mut x: i32,
    mut y: i32,
) -> Result<(i32, i32), String> {
    while let Some(index) = parent {
        if index == stop_at {
            return Ok((x, y));
        }
        let tile = evaluated
            .get(index)
            .ok_or_else(|| format!("HackingMenu ancestor index {index} is outside the evaluated tree"))?;
        x = x.wrapping_add(evaluated_number(tile, "x"));
        y = y.wrapping_add(evaluated_number(tile, "y"));
        parent = tile.parent_index;
    }
    Err("HackingMenu cursor parent is not an ancestor of the text tile".to_owned())
}

/// Put the cursor after the visible entry text, matching native
/// `HackingMenu::UpdateCursorPos` (0x0076ab40).
pub fn position_hacking_cursor_after_entry(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    tiles: &HackingMenuTiles,
) -> Result<(), String> {
    let evaluated = menu.evaluate(environment);
    let cursor_parent = evaluated
        .get(tiles.cursor)
        .and_then(|tile| tile.parent_index)
        .ok_or_else(|| "HackingMenu cursor has no parent tile".to_owned())?;
    let entry = evaluated
        .get(tiles.entry)
        .ok_or_else(|| "HackingMenu entry tile is outside the evaluated tree".to_owned())?;
    let visible = entry.visible.as_ref().map_or(false, MenuValue::is_true);
    let length = if visible {
        entry.string.as_ref().map(MenuValue::as_text).unwrap_or_default().len()
    } else {
        0
    };
    let (x, _) = ancestor_position(evaluated, Some(tiles.entry), cursor_parent, 0, 0)?;
    let x = x.wrapping_add((length as i32).wrapping_mul(HACKING_TILE_CHAR_WIDTH));
    set_hacking_number(menu, tiles.cursor, "x", f64::from(x))?;
    menu.evaluate(environment);
    Ok(())
}

/// Put the cursor after a terminal line's text, matching native
/// `HackingMenu::UpdateScrollingCursor` (0x0076ac10). A first-character space
/// gives a zero text length, as in the executable.
pub fn position_hacking_cursor_after_line(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    tiles: &HackingMenuTiles,
    text_tile_index: usize,
) -> Result<(), String> {
    let evaluated = menu.evaluate(environment);
    let cursor_parent = evaluated
        .get(tiles.cursor)
        .and_then(|tile| tile.parent_index)
        .ok_or_else(|| "HackingMenu cursor has no parent tile".to_owned())?;
    let text_tile = evaluated
        .get(text_tile_index)
        .ok_or_else(|| format!("terminal line tile {text_tile_index} is outside the evaluated tree"))?;
    let text = text_tile.string.as_ref().map(MenuValue::as_text).unwrap_or_default();
    let length = if text.as_bytes().first().copied() == Some(b' ') { 0 } else { text.len() };
    let local_x = text_tile.x.as_ref().and_then(MenuValue::as_number).unwrap_or(0.0);
    let local_y = text_tile.y.as_ref().and_then(MenuValue::as_number).unwrap_or(0.0);
    let x = (local_x + (length as f64 * f64::from(HACKING_TILE_CHAR_WIDTH))).trunc() as i32;
    let y = local_y.trunc() as i32;
    let (x, y) = ancestor_position(evaluated, text_tile.parent_index, cursor_parent, x, y)?;
    set_hacking_number(menu, tiles.cursor, "x", f64::from(x))?;
    set_hacking_number(menu, tiles.cursor, "y", f64::from(y))?;
    menu.evaluate(environment);
    Ok(())
}

#[cfg(test)]
mod tile_tests {
    use super::*;
    use crate::menu_eval::EmptyMenuEnvironment;

    const GARBAGE: &[u8] = b"!@#$%^&*_+-=([{<)]}>";
    const OPEN: &[u8] = b"([{<";
    const CLOSE: &[u8] = b")]}>";
    const WORDS: &[&str] = &["AAAA", "AAAB", "AABB", "ABBB", "BBBB"];

    const MENU_XML: &str = r#"
    <menu name="HackingMenu"><class>0</class><stackingtype>0</stackingtype><alpha>1</alpha><locus>0</locus><menufade>0</menufade><systemcolor>0</systemcolor><user1>0</user1><user2>0</user2><user3>0</user3>
      <image name="hacking_background"><id>0</id><filename>Interface\\Main\\main_background.dds</filename><target>0</target><width>960</width><height>544</height><zoom>1</zoom><depth>0</depth><alpha>1</alpha></image>
      <rect name="hacking_depth_rect"><id>1</id><depth>0</depth><locus>0</locus><width>960</width><height>544</height><x>10</x><y>20</y>
        <hotrect name="hacking_cursor"><id>2</id><font>1</font><filename></filename><texatlas>0</texatlas><alpha>1</alpha><height>16</height><width>2</width><_blink_interval>500</_blink_interval></hotrect>
        <rect name="hacking_intro_rect"><id>3</id><visible>1</visible><locus>0</locus><width>500</width><height>100</height></rect>
        <rect name="hacking_header_rect"><id>4</id><visible>1</visible><locus>0</locus><width>500</width><height>100</height><user1>0</user1><user2>0</user2></rect>
        <rect name="hacking_password_file_rect"><id>5</id><visible>1</visible><locus>0</locus><y>5</y><width>500</width><height>400</height><user1>0</user1><user2>0</user2><user3>0</user3><user4>0</user4><user5>0</user5><_start_col2>17</_start_col2>
          <hotrect name="hacking_floating_text_background"><locus>0</locus><target>0</target><depth>0</depth><visible>1</visible><alpha>1</alpha><x>0</x><y>0</y><height>10</height><width>10</width><_offset>0</_offset><filename></filename><texatlas>0</texatlas><text name="hacking_floating_text"><font>1</font><depth>0</depth><alpha>1</alpha><string>floating</string><y>0</y><red>1</red><green>1</green><blue>1</blue></text></hotrect>
          <hotrect name="hacking_floating_text2_background"><locus>0</locus><target>0</target><depth>0</depth><visible>1</visible><alpha>1</alpha><x>0</x><y>0</y><height>10</height><width>10</width><filename></filename><texatlas>0</texatlas><_offset>0</_offset><text name="hacking_floating_text_2"><font>1</font><depth>0</depth><string>floating2</string><y>0</y><alpha>1</alpha><red>1</red><green>1</green><blue>1</blue></text></hotrect>
        </rect>
        <rect name="hacking_password_log_rect"><id>6</id><visible>1</visible><locus>0</locus><x>1</x><y>2</y><width>300</width><height>120</height>
          <text name="hacking_password_prompt"><font>1</font><string>prompt</string><alpha>1</alpha><x>0</x><y>0</y></text>
          <text name="hacking_password_entry"><id>7</id><font>1</font><alpha>1</alpha><x>3</x><y>4</y></text>
        </rect>
        <rect name="hacking_locked_message_rect"><depth>0</depth><locus>0</locus><visible>0</visible><width>300</width><height>40</height>
          <text name="hacking_locked_message_text_1"><id>8</id><font>1</font><string>locked1</string><x>0</x><y>0</y></text>
          <text name="hacking_locked_message_text_2"><id>9</id><font>1</font><string>locked2</string><x>0</x><y>15</y></text>
        </rect>
      </rect>
      <template name="hacking_password_file_template">
        <hotrect name="hacking_password_file_target"><id>10</id><visible>1</visible><target>0</target><locus>0</locus><alpha>1</alpha><width>180</width><height>16</height><x>2</x><y>3</y><repeathorizontal>1</repeathorizontal><repeatvertical>1</repeatvertical>
          <text name="hacking_password_file_row"><font>1</font><string></string><alpha>1</alpha><x>6</x><y>7</y></text>
        </hotrect>
      </template>
      <template name="hacking_password_log_template"><text name="hacking_password_log_entry"><font>1</font><visible>1</visible><alpha>1</alpha><x>0</x><y>0</y></text></template>
      <template name="hacking_intro_template"><text name="hacking_intro_text"><visible>1</visible><font>1</font><alpha>1</alpha></text></template>
      <template name="hacking_guess_template"><hotrect name="hacking_guess_block"><visible>1</visible><x>0</x><y>0</y><height>16</height><width>16</width><alpha>1</alpha><filename></filename><texatlas>0</texatlas></hotrect></template>
    </menu>
    "#;

    pub(super) fn test_game<'a>(rng: &'a mut dyn FnMut(u32) -> u32) -> HackingGame<'a> {
        HackingGame::new(
            HackingDifficulty::new(4, 50.0, 5, 5, GARBAGE, OPEN, CLOSE),
            75.0,
            WORDS,
            rng,
        )
    }

    pub(super) fn test_menu() -> (MenuInstance, EmptyMenuEnvironment) {
        let environment = EmptyMenuEnvironment;
        let menu = MenuInstance::load(
            "menus\\hackingmenu.xml",
            960.0,
            544.0,
            |path| {
                if path.eq_ignore_ascii_case("menus\\hackingmenu.xml") {
                    Some((MENU_XML.as_bytes().to_vec(), "synthetic HackingMenu XML".to_owned()))
                } else {
                    None
                }
            },
            &environment,
        )
        .unwrap();
        (menu, environment)
    }

    pub(super) fn text_data() -> HackingMenuText<'static> {
        HackingMenuText {
            root_prompt: ">",
            lockout_messages: ["LOCKED ONE", "LOCKED TWO"],
            header_lines: ["header one", "header two", "guesses 4"],
            file_line_format: "%s %s",
        }
    }

    pub(super) fn rng_for_test() -> impl FnMut(u32) -> u32 {
        let mut placement = 0u32;
        move |upper| {
            if upper == 0 {
                0
            } else if upper == 403 {
                let result = placement;
                placement += 10;
                result % upper
            } else {
                0
            }
        }
    }

    struct SyntheticStringEnvironment;

    impl MenuEnvironment for SyntheticStringEnvironment {
        fn resolve_game_string(&self, entity: &str) -> Option<String> {
            let value = match entity {
                "-sHackLockOne" => "LOCK ONE",
                "-sHackLockTwo" => "LOCK TWO",
                "-sHackHeaderOne" => "HEADER ONE",
                "-sHackHeaderTwo" => "HEADER TWO",
                "-sHackGuesses" => "GUESSES",
                _ => return None,
            };
            Some(value.to_owned())
        }
    }

    #[test]
    fn resolves_hacking_strings_through_menu_environment() {
        let resolved = resolve_hacking_menu_strings(
            &SyntheticStringEnvironment,
            HackingMenuStringNames {
                lockout_messages: ["-sHackLockOne", "-sHackLockTwo"],
                header_settings: ["-sHackHeaderOne", "-sHackHeaderTwo"],
                guesses_label: "-sHackGuesses",
            },
        )
        .unwrap();
        assert_eq!(resolved.lockout_messages, [String::from("LOCK ONE"), String::from("LOCK TWO")]);
        assert_eq!(resolved.header_settings, [String::from("HEADER ONE"), String::from("HEADER TWO")]);
        assert_eq!(resolved.guesses_label, "GUESSES");
        let text = resolved.tile_text(">", "4 GUESSES", "%s %s");
        assert_eq!(text.header_lines, ["HEADER ONE", "HEADER TWO", "4 GUESSES"]);
    }

    #[test]
    fn rejects_non_game_string_keys_and_unresolved_names() {
        let bad_key = resolve_hacking_menu_strings(
            &SyntheticStringEnvironment,
            HackingMenuStringNames {
                lockout_messages: ["LockOne", "-sHackLockTwo"],
                header_settings: ["-sHackHeaderOne", "-sHackHeaderTwo"],
                guesses_label: "-sHackGuesses",
            },
        );
        assert!(bad_key.unwrap_err().contains("not a -sName entity"));

        let missing = resolve_hacking_menu_strings(
            &SyntheticStringEnvironment,
            HackingMenuStringNames {
                lockout_messages: ["-sMissing", "-sHackLockTwo"],
                header_settings: ["-sHackHeaderOne", "-sHackHeaderTwo"],
                guesses_label: "-sHackGuesses",
            },
        );
        assert!(missing.unwrap_err().contains("did not resolve"));
    }

    #[test]
    fn creates_native_header_guesses_and_all_thirty_four_file_rows() {
        let (mut menu, environment) = test_menu();
        let mut rng = rng_for_test();
        let game = test_game(&mut rng);
        let tiles = create_hacking_menu_tiles(
            &mut menu,
            &environment,
            &game,
            text_data(),
            HackingMenuLayout { y_start: 10, y_interval: 4 },
            0x1234,
            false,
        )
        .unwrap();

        assert_eq!(tiles.header_lines.unwrap().len(), 3);
        assert_eq!(tiles.guess_blocks.len(), game.total_attempts() as usize);
        assert_eq!(tiles.file_rows.len(), HACKING_FILE_LINE_COUNT);
        assert_eq!(tiles.file_text_tiles.len(), HACKING_FILE_LINE_COUNT);

        let evaluated = menu.evaluated_tiles();
        let first = &evaluated[tiles.file_text_tiles[0]];
        assert_eq!(first.string.as_ref().unwrap().as_text().len(), 19);
        assert!(first.string.as_ref().unwrap().as_text().starts_with("0x1234 "));
        let second_column_first_row = &evaluated[tiles.file_rows[16]];
        assert_eq!(second_column_first_row.traits.get("listindex").and_then(MenuValue::as_number), Some(16.0));
        assert_eq!(second_column_first_row.traits.get("user0").and_then(MenuValue::as_number), Some(0.0));
        let first_column_second_row = &evaluated[tiles.file_rows[17]];
        assert_eq!(first_column_second_row.traits.get("listindex").and_then(MenuValue::as_number), Some(0.0));
        assert_eq!(first_column_second_row.traits.get("user0").and_then(MenuValue::as_number), Some(1.0));

        let guess = &evaluated[tiles.guess_blocks[0]];
        assert_eq!(guess.traits.get("listindex").and_then(MenuValue::as_number), Some(0.0));
        assert_eq!(guess.string.as_ref().map(MenuValue::as_text).as_deref(), Some("hacking_guess_block_1"));
        assert_eq!(evaluated[tiles.header].traits.get("user1").and_then(MenuValue::as_number), Some(9.0 * 17.0));
        assert_eq!(evaluated[tiles.header].traits.get("user2").and_then(MenuValue::as_number), Some(22.0));
        assert_eq!(evaluated[tiles.intro].visible.as_ref().and_then(MenuValue::as_number), Some(0.0));
        assert_eq!(evaluated[tiles.root].traits.get("user0").map(MenuValue::as_text).as_deref(), Some(">"));
    }

    #[test]
    fn appends_log_rows_with_native_scroll_indices_and_updates_guess_text() {
        let (mut menu, environment) = test_menu();
        let mut rng = rng_for_test();
        let game = test_game(&mut rng);
        let tiles = create_hacking_menu_tiles(
            &mut menu,
            &environment,
            &game,
            text_data(),
            HackingMenuLayout { y_start: 10, y_interval: 4 },
            0x2345,
            false,
        )
        .unwrap();

        let first_batch = append_hacking_log_lines(&mut menu, &environment, &tiles, &["line one", "line two"]).unwrap();
        let second_batch = append_hacking_log_lines(&mut menu, &environment, &tiles, &["line three"]).unwrap();
        assert_eq!(first_batch.len(), 2);
        assert_eq!(second_batch.len(), 1);
        let evaluated = menu.evaluated_tiles();
        assert_eq!(evaluated[first_batch[0]].traits.get("listindex").and_then(MenuValue::as_number), Some(2.0));
        assert_eq!(evaluated[first_batch[1]].traits.get("listindex").and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(evaluated[second_batch[0]].traits.get("listindex").and_then(MenuValue::as_number), Some(0.0));
        update_hacking_attempts_line(&mut menu, &environment, &tiles, "guesses 3").unwrap();
        let evaluated = menu.evaluated_tiles();
        assert_eq!(evaluated[tiles.header_lines.unwrap()[2]].string.as_ref().unwrap().as_text(), "guesses 3");
        assert_eq!(evaluated[tiles.header].traits.get("user1").and_then(MenuValue::as_number), Some(9.0 * 17.0));
    }

    #[test]
    fn cursor_positions_follow_native_parent_walk_and_terminal_lockout_writes() {
        let (mut menu, environment) = test_menu();
        let mut rng = rng_for_test();
        let game = test_game(&mut rng);
        let tiles = create_hacking_menu_tiles(
            &mut menu,
            &environment,
            &game,
            text_data(),
            HackingMenuLayout { y_start: 10, y_interval: 4 },
            0x3456,
            false,
        )
        .unwrap();
        position_hacking_cursor_after_line(&mut menu, &environment, &tiles, tiles.file_text_tiles[0]).unwrap();
        let cursor = &menu.evaluated_tiles()[tiles.cursor];
        // The native TerminalIO tile is the file-template hotrect root (x/y 2/3);
        // its parent contributes file-rect x=0/y=5. Text length is byte-count * 17.
        assert_eq!(cursor.x.as_ref().and_then(MenuValue::as_number), Some(2.0 + 19.0 * 17.0));
        assert_eq!(cursor.y.as_ref().and_then(MenuValue::as_number), Some(3.0 + 5.0));

        menu.set_trait_index(tiles.entry, "visible", MenuValue::Number(1.0));
        menu.set_trait_text_index(tiles.entry, "string", "AB");
        position_hacking_cursor_after_entry(&mut menu, &environment, &tiles).unwrap();
        let cursor = &menu.evaluated_tiles()[tiles.cursor];
        // Entry x 3 + log rect x 1; two visible bytes add 34 pixels.
        assert_eq!(cursor.x.as_ref().and_then(MenuValue::as_number), Some(3.0 + 1.0 + 34.0));

        set_hacking_menu_locked_out(&mut menu, &environment, &tiles).unwrap();
        assert_eq!(menu.evaluated_tiles()[tiles.root].traits.get("user2").and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(menu.evaluated_tiles()[tiles.cursor].visible.as_ref().and_then(MenuValue::as_number), Some(0.0));
    }
    #[test]
    fn empty_password_pool_keeps_headers_and_intro_but_skips_file_rows() {
        let (mut menu, environment) = test_menu();
        let mut rng = rng_for_test();
        let game = HackingGame::new(
            HackingDifficulty::new(4, 50.0, 5, 5, GARBAGE, OPEN, CLOSE),
            75.0,
            &[],
            &mut rng,
        );
        let tiles = create_hacking_menu_tiles(
            &mut menu,
            &environment,
            &game,
            text_data(),
            HackingMenuLayout { y_start: 10, y_interval: 4 },
            0x5678,
            false,
        )
        .unwrap();

        assert_eq!(tiles.header_lines.unwrap().len(), 3);
        assert_eq!(tiles.guess_blocks.len(), game.total_attempts() as usize);
        assert!(tiles.file_rows.is_empty());
        assert!(tiles.file_text_tiles.is_empty());
        assert_eq!(menu.evaluated_tiles()[tiles.intro].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
    }
}

#[cfg(test)]
mod terminal_lockout_tests {
    use super::*;
    use super::tile_tests::{test_game, test_menu, text_data};

    #[test]
    fn initially_locked_terminal_does_not_create_guess_or_file_tiles() {
        let (mut menu, environment) = test_menu();
        let mut rng = super::tile_tests::rng_for_test();
        let game = test_game(&mut rng);
        let tiles = create_hacking_menu_tiles(
            &mut menu,
            &environment,
            &game,
            text_data(),
            HackingMenuLayout { y_start: 10, y_interval: 4 },
            0x4567,
            true,
        )
        .unwrap();

        let evaluated = menu.evaluated_tiles();
        assert_eq!(tiles.header_lines, None);
        assert!(tiles.guess_blocks.is_empty());
        assert!(tiles.file_rows.is_empty());
        assert_eq!(evaluated[tiles.root].traits.get("user2").and_then(MenuValue::as_number), Some(1.0));
        assert_eq!(evaluated[tiles.cursor].visible.as_ref().and_then(MenuValue::as_number), Some(0.0));
        assert_eq!(evaluated[tiles.root].traits.get("user0").map(MenuValue::as_text), None);
    }

        #[test]
        fn dictionary_selection_filters_fixture_lines_and_records_range_draws() {
            let pool = ["ABCD", "ABCE", "ABCF", "TOOLONG", "abc", "123"];
            let mut draws = Vec::new();
            let mut rng = |upper: u32| {
                draws.push(upper);
                0
            };
    
            let selected = choose_native_words(&pool, 4, 2, &mut rng);
    
            assert_eq!(selected, vec![String::from("ABCD"), String::from("ABCE")]);
            assert_eq!(
                draws,
                vec![2; 16] // c-340: native ShellSort 0x007653f0 draws RANDOM_BELOW(2) per comparison
            );
        }
}
