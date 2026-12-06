//! V.A.T.S.: time stops, the player marks body parts of a target, each mark costing Action
//! Points, then the marked shots go off one after another in slow motion. The rules are
//! NVForever's (`fnv_combat::vats`, its own Dead Eye-style VATS, docs/design/vats-mode.md
//! there): a shot's AP cost from the weapon, the chance from the part's To Hit Chance, its
//! size and the spread of the shot at that distance, capped at the 95% display cap (`fo3_vats::HIT_CAP`; no such GMST). The
//! numbers come cooked (`weapon/vats.txt`, each weapon's `vats` line, each skeleton's
//! `actors/bodyparts/*.txt`).
//!
//! On the Vita: a tap on the rear touch pad enters; a tap on a part's
//! label on the front screen marks it; the buttons do the same (L/R target, UP/DOWN part,
//! CROSS mark, SQUARE unmark, TRIANGLE fire, CIRCLE leave).

use fnv_combat::vats::{AttackStyle, Refusal, Volley, VolleyEvent};

/// A body part of a skeleton (BPTD).
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub bone: usize,
    pub mult: f32,
    pub head: bool,
    pub name: String,
    /// The part's base VATS chance, percent.
    pub to_hit: f32,
    /// Its size against a torso's.
    pub size: f32,
}

/// A single target for actors without usable bone positions or a body-part table.
pub const WHOLE_BODY: usize = usize::MAX;

impl Part {
    pub fn whole_body() -> Self {
        Self { bone: WHOLE_BODY, mult: 1.0, head: false, name: "Torso".into(), to_hit: 75.0, size: 1.0 }
    }
}

/// Reads an `actors/bodyparts/*.txt` file.
pub fn parse_parts(text: &str) -> Vec<Part> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.first() != Some(&"part") || f.len() < 5 {
                return None;
            }
            Some(Part {
                bone: f[1].parse().ok()?,
                mult: f[2].parse().unwrap_or(1.0),
                head: f[3] == "1",
                name: f[4].replace('_', " "),
                to_hit: f.get(5).and_then(|x| x.parse().ok()).unwrap_or(50.0),
                size: f.get(6).and_then(|x| x.parse().ok()).unwrap_or(1.0),
            })
        })
        .collect()
}

/// The game's VATS settings (`weapon/vats.txt`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// `fActionPointsRestoreRate`: a share of the most AP a second [hypothesis: 0.06 makes
    /// 4.8 of 80 AP a second, full in about 17 s].
    pub ap_restore: f32,
    pub max_chance: f32,
    pub hit_mult: f32,
    pub spread_mult: f32,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { ap_restore: 0.06, max_chance: 95.0, hit_mult: 1.0, spread_mult: 1.1 }
    }
}

impl Settings {
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for l in text.lines() {
            let (k, v) = l.split_once(' ').unwrap_or((l, ""));
            let v: f32 = match v.trim().parse() {
                Ok(v) => v,
                Err(_) => continue,
            };
            match k {
                "ap_restore" => s.ap_restore = v,
                "max_chance" => s.max_chance = v,
                "hit_mult" => s.hit_mult = v,
                "spread_mult" => s.spread_mult = v,
                _ => {}
            }
        }
        s
    }
}

/// One part's odds before the cap, with its per-mark bonus if the perk applies.
#[derive(Clone, Copy, Debug)]
pub struct Odds {
    pub chance: f32,
    pub repeat_bonus: f32,
    pub cap: f32,
    /// Share of sampled aim points visible through cover.
    pub exposure: f32,
}

impl Odds {
    pub fn for_mark(self, earlier: usize) -> f32 {
        let clear_chance = (self.chance + self.repeat_bonus * earlier as f32).clamp(0.0, self.cap.max(0.0));
        clear_chance * self.exposure.clamp(0.0, 1.0)
    }
}

#[cfg(test)]
#[test]
fn cover_limits_the_odds_even_with_concentrated_fire() {
    let clear = Odds { chance: 80.0, repeat_bonus: 5.0, cap: 95.0, exposure: 1.0 };
    let partial = Odds { exposure: 0.4, ..clear };
    let hidden = Odds { exposure: 0.0, ..clear };
    assert_eq!(partial.for_mark(1), 34.0);
    assert_eq!(partial.for_mark(9), 38.0);
    assert_eq!(hidden.for_mark(9), 0.0);
}

/// The most AP: `fAVDActionPointsBase` + `fAVDActionPointsMult` × Agility (65 + 3 × A)
/// [documented: NVForever fnv-game actor_values].
pub fn max_ap(agility: u32) -> f32 {
    65.0 + 3.0 * agility as f32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    /// Time stopped, marking.
    Aiming,
    /// The marked shots going off.
    Firing,
}

/// Seconds between the marked shots, and after the last before leaving (real time)
/// [design].
pub const SHOT_INTERVAL: f32 = 0.55;
pub const AFTER_LAST: f32 = 0.8;
/// How fast the world runs while the shots go off [design: the slow motion, a quarter
/// speed as the masters' V.A.T.S. camera shots' Global time multipliers mostly are].
pub const SLOW: f32 = 0.25;
/// With no attack left to play on a living target, the mode ends this many real seconds
/// on [NVForever vats-classic.md §8.1: `AFTER_KILL`].
pub const AFTER_KILL: f32 = 2.0;
/// The most real seconds the attacks may take, a mark and in all, before the mode is left
/// whatever holds it (a melee run that cannot reach, a throw that never lets go) [design:
/// no softlock].
pub const MARK_TIMEOUT: f32 = 6.0;
pub const FIRING_SLACK: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub target: usize,
    pub part: usize,
}

/// How many whole attacks the loaded ammunition covers, including automatic bursts.
pub fn ammo_attacks(loaded: u32, ammo_use: u32, style: AttackStyle) -> u32 {
    if style == AttackStyle::Melee || ammo_use == 0 {
        u32::MAX
    } else {
        loaded / ammo_use.saturating_mul(style.shots_per_mark())
    }
}

pub fn ammo_reserved(marks: usize, ammo_use: u32, style: AttackStyle) -> u32 {
    if style == AttackStyle::Melee { 0 } else { (marks as u32).saturating_mul(ammo_use).saturating_mul(style.shots_per_mark()) }
}

pub struct Vats {
    pub mode: Mode,
    pub ap: f32,
    pub max_ap: f32,
    pub settings: Settings,
    /// The actor aimed at (index into the actor set).
    pub target: Option<usize>,
    pub marks: Vec<Mark>,
    /// The part the buttons are on.
    pub sel: usize,
    /// AP a shot costs with the weapon held.
    pub cost: f32,
    pub style: AttackStyle,
    windup: f32,
    volley: Option<Volley>,
    pub fired: usize,
    /// Targets that died while the attacks play: what is queued on them is dropped.
    dead: Vec<usize>,
    /// Real seconds the attacks have played, and the end after a kill.
    firing_for: f32,
    end_in: Option<f32>,
}

impl Vats {
    pub fn new(agility: u32, settings: Settings) -> Vats {
        let max_ap = max_ap(agility);
        Vats { mode: Mode::Off, ap: max_ap, max_ap, settings, target: None, marks: Vec::new(), sel: 0, cost: 20.0, style: AttackStyle::Single, windup: 0.0, volley: None, fired: 0, dead: Vec::new(), firing_for: 0.0, end_in: None }
    }

    /// AP left once the marks are paid for.
    pub fn ap_left(&self) -> f32 {
        if self.mode == Mode::Aiming { (self.ap - self.cost * self.marks.len() as f32).max(0.0) } else { self.ap }
    }

    /// Stops time on `target` with shots of `cost` AP.
    pub fn enter(&mut self, target: usize, cost: f32) {
        self.mode = Mode::Aiming;
        self.marks.clear();
        self.cost = cost.max(0.0);
        self.select_target(target);
    }

    pub fn select_target(&mut self, target: usize) {
        self.target = Some(target);
        self.sel = 0;
    }

    /// Leaves without firing (the marks cost nothing).
    pub fn cancel(&mut self) {
        self.mode = Mode::Off;
        self.marks.clear();
        self.target = None;
        self.volley = None;
        self.dead.clear();
        self.firing_for = 0.0;
        self.end_in = None;
    }

    /// The targets of the marks still to play.
    pub fn targets_ahead(&self) -> Vec<usize> {
        let mut t: Vec<usize> = self.marks.iter().skip(self.fired).map(|m| m.target).collect();
        t.sort_unstable();
        t.dedup();
        t
    }

    /// `target` died while the attacks play: its marks still to play are dropped (their AP
    /// back, a burst on it cut short), the others play on; with none left the mode ends
    /// [`AFTER_KILL`] seconds later [NVForever vats-classic.md §8.1].
    pub fn target_died(&mut self, target: usize) {
        if self.mode != Mode::Firing || self.dead.contains(&target) {
            return;
        }
        self.dead.push(target);
        if self.marks.iter().skip(self.fired).all(|m| self.dead.contains(&m.target)) {
            self.end_in = Some(self.end_in.map_or(AFTER_KILL, |e| e.min(AFTER_KILL)));
        }
    }

    /// Past the most time the queue may take ([`MARK_TIMEOUT`] a mark, [`FIRING_SLACK`]
    /// more): true once, the mode left.
    pub fn overdue(&mut self, dt: f32) -> bool {
        if self.mode != Mode::Firing {
            return false;
        }
        self.firing_for += dt;
        if self.firing_for > self.marks.len() as f32 * MARK_TIMEOUT + FIRING_SLACK {
            self.cancel();
            return true;
        }
        false
    }

    /// Marks part `p` if the AP and the loaded ammo allow another attack.
    pub fn mark(&mut self, p: usize, attacks: u32) -> Result<(), Refusal> {
        if self.mode != Mode::Aiming || self.ap_left() + 0.001 < self.cost {
            return Err(Refusal::ActionPoints);
        }
        if self.marks.len() as u32 >= attacks {
            return Err(Refusal::Rounds);
        }
        let Some(target) = self.target else { return Err(Refusal::ActionPoints) };
        self.marks.push(Mark { target, part: p });
        Ok(())
    }

    /// AP reserved for an attack that could not be fired.
    pub fn refund_shot(&mut self) {
        self.ap = (self.ap + self.cost).min(self.max_ap);
    }

    pub fn earlier_attacks_at(&self, index: usize) -> usize {
        let mark = self.marks[index];
        self.marks[..index].iter().filter(|&&m| m == mark).count()
    }

    pub fn unmark(&mut self) {
        self.marks.pop();
    }

    /// Fires the marks (nothing without any).
    pub fn execute(&mut self, style: AttackStyle) -> bool {
        if self.mode != Mode::Aiming || self.marks.is_empty() {
            return false;
        }
        self.ap = self.ap_left().max(0.0);
        self.mode = Mode::Firing;
        self.style = style;
        self.target = Some(self.marks[0].target);
        let interval = match style {
            AttackStyle::Burst { interval, .. } => interval / SLOW,
            _ => SHOT_INTERVAL,
        };
        self.volley = Some(Volley::bursts(self.marks.len(), style.shots_per_mark(), SHOT_INTERVAL, interval, AFTER_LAST));
        self.windup = SHOT_INTERVAL * 0.5;
        self.fired = 0;
        true
    }

    /// One frame of `dt` real seconds: AP coming back outside the mode; while firing, the
    /// mark whose shot goes off now, and the mode's end after the last.
    pub fn update(&mut self, dt: f32, regen_mult: f32) -> Option<(usize, u32, Mark)> {
        match self.mode {
            Mode::Off => {
                self.ap = (self.ap + self.max_ap * self.settings.ap_restore * regen_mult * dt).min(self.max_ap);
                None
            }
            Mode::Aiming => None,
            Mode::Firing => {
                if let Some(e) = self.end_in.as_mut() {
                    *e -= dt;
                    if *e <= 0.0 {
                        self.cancel();
                        return None;
                    }
                }
                self.windup -= dt;
                if self.windup > 0.0 {
                    return None;
                }
                match self.volley.as_mut()?.step(dt)? {
                    VolleyEvent::Shot { mark, round } => {
                        self.fired = mark + 1;
                        let p = self.marks[mark];
                        if self.dead.contains(&p.target) {
                            self.skip_attack(round);
                            return None;
                        }
                        self.target = Some(p.target);
                        Some((mark, round, p))
                    }
                    VolleyEvent::Done => {
                        self.cancel();
                        None
                    }
                }
            }
        }
    }

    /// A burst that started keeps its AP cost. A mark that never fired gets it back.
    pub fn skip_attack(&mut self, round: u32) {
        if round == 0 {
            self.refund_shot();
        }
        if let Some(volley) = self.volley.as_mut() {
            volley.cut_burst();
        }
    }
}

/// The most labels [`spread_labels`] sorts; more keep their places.
pub const MAX_LABELS: usize = 16;

/// Pushes the labels of one column apart so none stands within `gap` of the next, keeping
/// them inside `top..bottom`: a forward pass down the sorted column, then one back up from
/// the bottom. `ys[n]` is moved for each `n` with `column[n] == which`. Deterministic, no
/// allocation.
pub fn spread_labels(ys: &mut [f32], column: &[u8], which: u8, gap: f32, top: f32, bottom: f32) {
    let mut order = [0usize; MAX_LABELS];
    let mut len = 0;
    for n in 0..ys.len().min(column.len()).min(MAX_LABELS) {
        if column[n] != which {
            continue;
        }
        // Insertion by y (ties by index, so the result never depends on the sort).
        let mut at = len;
        while at > 0 && ys[order[at - 1]] > ys[n] {
            order[at] = order[at - 1];
            at -= 1;
        }
        order[at] = n;
        len += 1;
    }
    for j in 1..len {
        let floor = ys[order[j - 1]] + gap;
        if ys[order[j]] < floor {
            ys[order[j]] = floor;
        }
    }
    for j in (0..len).rev() {
        let ceiling = if j + 1 < len { ys[order[j + 1]] - gap } else { bottom };
        if ys[order[j]] > ceiling {
            ys[order[j]] = ceiling;
        }
        if ys[order[j]] < top {
            ys[order[j]] = top;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_of_a_column_are_pushed_apart_and_kept_on_screen() {
        let mut ys = [100.0, 105.0, 300.0, 102.0, 530.0];
        let column = [0, 0, 1, 0, 0];
        spread_labels(&mut ys, &column, 0, 40.0, 10.0, 520.0);
        assert_eq!(ys[0], 100.0);
        assert_eq!(ys[3], 140.0);
        assert_eq!(ys[1], 180.0);
        assert_eq!(ys[4], 520.0);
        assert_eq!(ys[2], 300.0, "another column is left alone");
    }

    #[test]
    fn a_target_that_dies_loses_its_marks_and_the_mode_ends_after() {
        let mut v = Vats::new(10, Settings::default());
        v.enter(3, 10.0);
        for _ in 0..3 {
            v.mark(0, 13).unwrap();
        }
        v.select_target(4);
        v.mark(0, 13).unwrap();
        assert!(v.execute(AttackStyle::Single));
        let ap = v.ap;
        let mut shots = Vec::new();
        let mut t = 0.0;
        while v.mode == Mode::Firing && t < 30.0 {
            if let Some((_, 0, m)) = v.update(0.05, 1.0) {
                shots.push(m.target);
                if shots.len() == 1 {
                    v.target_died(3);
                }
            }
            t += 0.05;
        }
        // The two marks left on 3 are dropped (AP back), the one on 4 plays.
        assert_eq!(shots, vec![3, 4]);
        assert!((v.ap - (ap + 20.0)).abs() < 0.01);
        assert_eq!(v.mode, Mode::Off);
        // All dead: the mode ends AFTER_KILL on, not at the volley's end.
        v.enter(3, 10.0);
        v.mark(0, 13).unwrap();
        v.mark(0, 13).unwrap();
        v.execute(AttackStyle::Single);
        v.target_died(3);
        let mut t = 0.0;
        while v.mode == Mode::Firing {
            v.update(0.05, 1.0);
            t += 0.05;
        }
        assert!(t <= AFTER_KILL + 0.06, "{t}");
    }

    #[test]
    fn a_queue_that_never_ends_is_left() {
        let mut v = Vats::new(10, Settings::default());
        v.enter(1, 10.0);
        v.mark(0, 13).unwrap();
        v.execute(AttackStyle::Melee);
        let mut t = 0.0;
        while !v.overdue(0.1) {
            t += 0.1;
            assert!(t < 60.0);
        }
        assert_eq!(v.mode, Mode::Off);
        assert!(t >= MARK_TIMEOUT + FIRING_SLACK - 0.2);
    }

    fn head() -> Part {
        Part { bone: 16, mult: 2.0, head: true, name: "Head".into(), to_hit: 30.0, size: 0.89 }
    }

    #[test]
    fn parses_the_cooked_parts() {
        let p = parse_parts("part 16 2.00 1 Head 30 0.89\npart 1 1.00 0 Torso 60 1.00\n");
        assert_eq!(p.len(), 2);
        assert_eq!(p[0], head());
        assert!(!p[1].head && p[1].name == "Torso");
    }

    #[test]
    fn repeated_marks_receive_the_bonus_up_to_the_cap() {
        let odds = Odds { chance: 80.0, repeat_bonus: 5.0, cap: 95.0, exposure: 1.0 };
        assert_eq!(odds.for_mark(0), 80.0);
        assert_eq!(odds.for_mark(1), 85.0);
        assert_eq!(odds.for_mark(7), 95.0);
    }

    #[test]
    fn marks_cost_ap_and_fire_in_order() {
        let mut v = Vats::new(5, Settings::default());
        assert_eq!(v.max_ap, 80.0);
        v.enter(3, 17.0);
        assert!(v.mark(0, 13).is_ok() && v.mark(1, 13).is_ok());
        v.select_target(5);
        assert!(v.mark(0, 13).is_ok());
        v.select_target(3);
        assert!(v.mark(0, 13).is_ok());
        assert_eq!(v.mark(0, 13), Err(Refusal::ActionPoints));
        assert!(v.execute(AttackStyle::Single));
        assert!((v.ap - 12.0).abs() < 0.01);
        let mut shots = Vec::new();
        for _ in 0..200 {
            if let Some((index, 0, p)) = v.update(0.05, 1.0) {
                assert_eq!(v.target, Some(p.target));
                shots.push((p.target, p.part, v.earlier_attacks_at(index)));
            }
        }
        assert_eq!(shots, vec![(3, 0, 0), (3, 1, 0), (5, 0, 0), (3, 0, 1)]);
        assert_eq!(v.mode, Mode::Off);
    }

    #[test]
    fn burst_reserves_all_rounds_and_refunds_only_unfired_attacks() {
        let style = AttackStyle::Burst { shots: 4, interval: 0.1 };
        assert_eq!(ammo_attacks(17, 2, style), 2);
        assert_eq!(ammo_attacks(17, 0, style), u32::MAX);
        assert_eq!(ammo_reserved(2, 2, style), 16);
        let mut v = Vats::new(5, Settings::default());
        v.enter(0, 20.0);
        assert!(v.mark(0, 2).is_ok());
        v.select_target(1);
        assert!(v.mark(0, 2).is_ok());
        assert_eq!(v.mark(0, 2), Err(Refusal::Rounds));
        assert!(v.execute(style));
        assert_eq!(v.ap_left(), 40.0, "playback must not subtract the reserved AP twice");
        let mut shots = Vec::new();
        while v.mode == Mode::Firing {
            if let Some((mark, round, _)) = v.update(0.05, 1.0) {
                shots.push((mark, round));
                if mark == 1 {
                    v.skip_attack(round);
                }
            }
        }
        assert_eq!(shots, vec![(0, 0), (0, 1), (0, 2), (0, 3), (1, 0)]);
        assert_eq!(v.ap, 60.0);
    }
}
