//! The parts of the Caravan screens that are plain arithmetic (NVForever docs/spec-notes/
//! caravan.md, `nvf-play`'s caravan module): what a bet may be paid with, and the pages of the
//! deck builder.

use fnv_sim::FormId;

/// The currencies other than caps a bet may use [documented: `HelpCaravanBetting`, "players may
/// also offer NCR dollars or Legion coins"; the FalloutNV.esm MISC records NCRMoney5, 20 and 100,
/// LegionMoney1 (the denarius) and LegionMoney25 (the aureus), and the caravan money records of
/// the same notes and coins, the ones the world's inventories hold, as NVForever lists them].
pub const CURRENCY: [FormId; 10] = [
    FormId(0x0013_A4D6),
    FormId(0x0013_A4D7),
    FormId(0x0013_A4D8),
    FormId(0x0013_7B9D),
    FormId(0x0013_A4D9),
    FormId(0x0017_6AC6),
    FormId(0x0017_6AC8),
    FormId(0x0017_6AC9),
    FormId(0x0017_6AC4),
    FormId(0x0017_6AC7),
];

/// What one side holds to bet: its caps, and each currency it carries as (item, count, value
/// in caps).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Purse {
    pub caps: u32,
    pub notes: Vec<(FormId, u32, u32)>,
}

impl Purse {
    /// Caps and the notes' and coins' worth.
    pub fn worth(&self) -> u32 {
        self.caps.saturating_add(self.notes.iter().map(|&(_, n, v)| n.saturating_mul(v)).sum::<u32>())
    }
}

/// How an amount is paid from a purse.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Payment {
    pub caps: u32,
    pub notes: Vec<(FormId, u32)>,
    /// Caps given back for the last note's or coin's overpay.
    pub change: u32,
    /// What could not be paid (the purse was short).
    pub short: u32,
}

/// Pay `amount` from `purse`: caps first, then notes and coins from the least valued up, as
/// many of each as the rest needs; the overpay of the last comes back as change [design:
/// NVForever's rule].
pub fn pay_plan(purse: &Purse, amount: u32) -> Payment {
    let caps = purse.caps.min(amount);
    let mut rest = amount - caps;
    let mut notes: Vec<(FormId, u32, u32)> = purse.notes.iter().filter(|n| n.1 > 0 && n.2 > 0).copied().collect();
    notes.sort_by_key(|&(id, _, v)| (v, id.0));
    let mut out = Payment { caps, ..Default::default() };
    for (id, count, value) in notes {
        if rest == 0 {
            break;
        }
        let n = count.min(rest.div_ceil(value));
        out.notes.push((id, n));
        let paid = n * value;
        if paid >= rest {
            out.change = paid - rest;
            rest = 0;
        } else {
            rest -= paid;
        }
    }
    out.short = rest;
    out
}

/// The first card shown of a page of `rows` x `cols` cells when the cursor is on `cursor` of
/// `total`: the page the cursor is on.
pub fn page_start(cursor: usize, cols: usize, rows: usize, total: usize) -> usize {
    let per = (cols * rows).max(1);
    (cursor.min(total.saturating_sub(1)) / per) * per
}

/// Moves a grid cursor by `dx` cells and `dy` rows, wrapping within `total` cards.
pub fn step_cursor(cursor: usize, dx: i32, dy: i32, cols: usize, total: usize) -> usize {
    if total == 0 {
        return 0;
    }
    let by = i64::from(dx) + i64::from(dy) * cols as i64;
    (cursor as i64 + by).rem_euclid(total as i64) as usize
}

/// Breaks `text` into lines of at most `width` characters at the spaces (a newline in the
/// text breaks a line too).
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for para in text.replace('\r', "").split('\n') {
        // Between Chinese characters too (each two wide).
        let wide = |s: &str| s.chars().map(|c| if nvv_cooked::text::breaks_alone(c) { 2.0 } else { 1.0 }).sum::<f32>();
        let lines = nvv_cooked::text::wrap(para, width as f32, wide);
        if lines.is_empty() {
            out.push(String::new());
        }
        out.extend(lines);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_first_then_notes_from_the_least_valued() {
        let (ncr5, ncr20) = (FormId(1), FormId(2));
        let purse = Purse { caps: 10, notes: vec![(ncr20, 3, 20), (ncr5, 4, 5)] };
        assert_eq!(pay_plan(&purse, 7), Payment { caps: 7, ..Default::default() });
        assert_eq!(pay_plan(&purse, 15), Payment { caps: 10, notes: vec![(ncr5, 1)], change: 0, short: 0 });
        let p = pay_plan(&purse, 41);
        assert_eq!((p.caps, p.short), (10, 0));
        assert_eq!(p.notes, vec![(ncr5, 4), (ncr20, 1)]);
        assert_eq!(p.change, 9);
        assert_eq!(pay_plan(&Purse { caps: 3, notes: vec![] }, 5).short, 2);
        assert_eq!(purse.worth(), 90);
    }

    #[test]
    fn the_cursor_wraps_and_pages() {
        assert_eq!(step_cursor(0, -1, 0, 8, 30), 29);
        assert_eq!(step_cursor(29, 1, 0, 8, 30), 0);
        assert_eq!(step_cursor(3, 0, 1, 8, 30), 11);
        assert_eq!(page_start(47, 8, 6, 100), 0);
        assert_eq!(page_start(48, 8, 6, 100), 48);
    }

    #[test]
    fn wrapping_keeps_words_whole() {
        let l = wrap("Place a card on a caravan.\nThe aces count one.", 16);
        assert_eq!(l, vec!["Place a card on", "a caravan.", "The aces count", "one."]);
    }
}
