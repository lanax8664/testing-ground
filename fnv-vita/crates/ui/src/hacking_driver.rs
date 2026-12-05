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
    /// Build a hacking session using terminal outputs, GMST values and the
    /// original executable's garbage-character table supplied by the caller.
    ///
    /// `rng(upper)` must return a value in `0..upper`, matching the native
    /// `RANDOM_BELOW` contract. The model keeps the callback for `select()`.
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

    // HackingMenu::Prepare shuffles the dictionary three times before its
    // timed selection loop; each pass then shuffles again. Fisher-Yates uses
    // the injected RANDOM_BELOW-compatible callback for reproducibility.
    for _ in 0..3 {
        shuffle(&mut candidates, rng);
    }

    let mut selected: Vec<String> = Vec::new();
    let mut limit = (target.wrapping_sub(2) / word_length as u32).wrapping_add(1);
    let mut rounds = 0u32;
    loop {
        selected.clear();
        let mut pass = candidates.clone();
        shuffle(&mut pass, rng);
        for candidate in pass {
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
                selected.push(candidate);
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

fn shuffle<T>(items: &mut [T], rng: &mut dyn FnMut(u32) -> u32) {
    for index in (1..items.len()).rev() {
        let other = random_below(rng, index as u32 + 1) as usize;
        items.swap(index, other);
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
