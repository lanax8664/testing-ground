//! The casinos' games from NVForever's rules (`fnv_game::blackjack`, `roulette`, `slots`,
//! `casino`; NVForever docs/spec-notes/blackjack.md, roulette.md, slots.md): a table's or a
//! machine's script asks for its menu (ShowBlackJackMenuParams, ShowRouletteMenuParams,
//! ShowSlotMachineMenuParams); the player plays with the casino's chips; each round's net
//! goes into the player's chips and the casino's earnings (the winnings levels its scripts
//! read, the ban at the max winnings).
//!
//! Drawn for the Vita's screen in the interface's amber: the cards, the wheel's felt, the
//! reels as the rules give them [design: the original's 3D tables are not drawn].

use crate::gamelayer::GameLayer;
use fnv_game::{blackjack as bj, casino, roulette as rl, slots as sl};
use fnv_sim::FormId;
use nvv_render::ui::{Align, Ui, AMBER};
use rand_chacha::ChaCha8Rng;
use rand_core::SeedableRng;

pub enum Kind {
    Blackjack(bj::Table),
    Roulette { table: rl::Table, point: String, last: Option<u8> },
    Slots { limits: sl::Limits, reel: Vec<u8>, stops: [usize; sl::REELS], win: Option<u32> },
}

pub struct CasinoSession {
    pub casino: u32,
    pub name: String,
    pub chip: u32,
    pub max_winnings: u32,
    pub bet: u32,
    pub kind: Kind,
    pub msg: String,
    rng: ChaCha8Rng,
}

/// What a press came to.
pub enum Step {
    Stay,
    /// The player leaves (or is shown out: banned).
    Leave(String),
}

impl CasinoSession {
    pub fn title(&self) -> &'static str {
        match self.kind {
            Kind::Blackjack(_) => "BLACKJACK",
            Kind::Roulette { .. } => "ROULETTE",
            Kind::Slots { .. } => "SLOTS",
        }
    }
}

impl GameLayer {
    /// A casino game a script asked for, opened (or why not, as a line).
    pub fn take_casino(&mut self) -> Option<Result<CasinoSession, String>> {
        let GameLayer::Running(g, ..) = self else { return None };
        let (casino_id, min_bet, max_bet, max_w, kind) = if let Some(r) = (!g.blackjack_requests.is_empty()).then(|| g.blackjack_requests.remove(0)) {
            (r.casino, r.min_bet, r.max_bet, r.max_winnings, 0)
        } else if let Some(r) = (!g.roulette_requests.is_empty()).then(|| g.roulette_requests.remove(0)) {
            (r.casino, r.min_bet, r.max_bet, r.max_winnings, 1)
        } else if let Some(r) = (!g.slots_requests.is_empty()).then(|| g.slots_requests.remove(0)) {
            (r.casino, r.min_bet, r.max_bet, r.max_winnings, 2)
        } else {
            return None;
        };
        let def = g.data.casinos.get(&casino_id).cloned().unwrap_or_default();
        let chip = casino::chip(g, casino_id);
        let chips = chip.and_then(|c| g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).map(|i| i.count(c))).unwrap_or(0).max(0) as u32;
        let max = casino::max_winnings(g, casino_id, max_w);
        let name = if def.name.trim().is_empty() { g.data.name(casino_id) } else { def.name.clone() };
        if let Err(c) = casino::opening(g, casino_id, chips, max) {
            return Some(Err(casino::closed_line(c, &name)));
        }
        let seed = (g.time * 1000.0) as u64 ^ casino_id.0 as u64;
        let rng = ChaCha8Rng::seed_from_u64(seed);
        let (min_bet, max_bet) = (min_bet.max(1), max_bet.max(min_bet.max(1)));
        let kind = match kind {
            0 => {
                let rules = bj::Rules { min_bet, max_bet, payout: if def.payout > 0.0 { def.payout } else { 1.5 }, stay_soft17: def.stay_soft17 };
                let table_rng = ChaCha8Rng::seed_from_u64(seed.rotate_left(17));
                Kind::Blackjack(bj::Table::new(rules, def.decks.max(1), if def.shuffle_share > 0.0 { def.shuffle_share } else { 0.7 }, table_rng))
            }
            1 => Kind::Roulette { table: rl::Table::new(min_bet, max_bet), point: "B10".into(), last: None },
            _ => Kind::Slots { limits: sl::Limits::new(min_bet, max_bet), reel: sl::reel(&def.reel_stops), stops: [0; sl::REELS], win: None },
        };
        Some(Ok(CasinoSession { casino: casino_id.0, name, chip: chip.map_or(0, |c| c.0), max_winnings: max, bet: min_bet, kind, msg: String::new(), rng }))
    }

    /// The player's chips of the session's casino.
    pub fn casino_chips(&self, s: &CasinoSession) -> u32 {
        let GameLayer::Running(g, ..) = self else { return 0 };
        g.world.peek(FormId::PLAYER_REF).and_then(|p| p.inventory.as_ref()).map_or(0, |i| i.count(FormId(s.chip)).max(0) as u32)
    }

    /// A round's net into the player's chips and the casino's earnings; whether the casino
    /// now shows the player out (the max winnings reached).
    fn casino_settle(&mut self, s: &CasinoSession, net: i64) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let chip = FormId(s.chip);
        if net > 0 {
            let _ = g.world.add_item(FormId::PLAYER_REF, chip, net as i32);
        } else if net < 0 {
            let _ = g.world.remove_item(FormId::PLAYER_REF, chip, (-net) as i32);
        }
        casino::add_earnings(g, FormId(s.casino), net, s.max_winnings);
        let chips = g.world.peek(FormId::PLAYER_REF).and_then(|p| p.inventory.as_ref()).map_or(0, |i| i.count(chip).max(0) as u32);
        casino::opening(g, FormId(s.casino), chips.max(1), s.max_winnings).is_err()
    }

    /// One frame's presses at the table (`left`/`right` … the pad's, `l`/`r` the shoulders).
    #[allow(clippy::too_many_arguments)]
    pub fn casino_input(&mut self, s: &mut CasinoSession, up: bool, down: bool, left: bool, right: bool, cross: bool, square: bool, triangle: bool, l: bool, r: bool, circle: bool) -> Step {
        let chips = self.casino_chips(s);
        let mut net: Option<i64> = None;
        match &mut s.kind {
            Kind::Blackjack(t) => {
                use bj::{Action, Phase};
                let playing = t.phase == Phase::Playing;
                if circle && !playing {
                    return Step::Leave(format!("Left the {} table", s.name));
                }
                if !playing {
                    if left || right {
                        s.bet = t.step_bet(s.bet, right, chips);
                    }
                    if cross {
                        s.bet = t.clamp_bet(s.bet, chips);
                        match t.deal(s.bet, chips) {
                            Ok(ev) => {
                                s.msg = String::new();
                                net = settled(&ev);
                            }
                            Err(e) => s.msg = format!("No deal ({e:?})"),
                        }
                    }
                } else {
                    let legal = t.legal(chips);
                    let action = if cross {
                        Some(Action::Hit)
                    } else if square {
                        Some(Action::Stay)
                    } else if triangle {
                        Some(Action::Double)
                    } else if l {
                        Some(Action::Split)
                    } else if r {
                        Some(Action::Surrender)
                    } else if up || down {
                        Some(Action::Switch)
                    } else {
                        None
                    };
                    if let Some(a) = action.filter(|a| legal.allows(*a)) {
                        match t.act(a, chips) {
                            Ok(ev) => net = settled(&ev),
                            Err(e) => s.msg = format!("Not now ({e:?})"),
                        }
                    }
                }
                if let Some(n) = net {
                    s.msg = match n {
                        n if n > 0 => format!("You win {n}"),
                        0 => "Push".into(),
                        n => format!("You lose {}", -n),
                    };
                }
            }
            Kind::Roulette { table, point, last } => {
                if circle {
                    if table.total() == 0 {
                        return Step::Leave(format!("Left the {} roulette table", s.name));
                    }
                    s.msg = "Take your chips off ([]) or spin (TRIANGLE) first".into();
                }
                let step = |p: &str, dx: f32, dy: f32| rl::neighbour(p, dx, dy);
                let moved = if left {
                    step(point, -1.0, 0.0)
                } else if right {
                    step(point, 1.0, 0.0)
                } else if up {
                    step(point, 0.0, 1.0)
                } else if down {
                    step(point, 0.0, -1.0)
                } else {
                    None
                };
                if let Some(p) = moved {
                    *point = p;
                }
                if l || r {
                    s.bet = table.step_bet(s.bet, r);
                }
                if cross {
                    match table.place(point, s.bet, chips) {
                        Ok(on) => s.msg = format!("{on} on {}", rl::spot(point).map_or(point.clone(), |sp| sp.label())),
                        Err(e) => s.msg = format!("Not placed ({e:?})"),
                    }
                }
                if square {
                    if let Ok(back) = table.remove(point) {
                        s.msg = format!("{back} taken back");
                    }
                }
                if triangle && table.total() > 0 {
                    let pocket = rl::spin(&mut s.rng);
                    let (_, n) = table.settle(pocket);
                    *last = Some(pocket);
                    let colour = rl::colour(pocket).name();
                    s.msg = format!("{} {colour}: {}", rl::pocket_name(pocket), if n > 0 { format!("you win {n}") } else if n == 0 { "even".into() } else { format!("you lose {}", -n) });
                    net = Some(n);
                }
            }
            Kind::Slots { limits, reel, stops, win } => {
                if circle {
                    return Step::Leave(format!("Left the {} slot machine", s.name));
                }
                if left || right {
                    s.bet = limits.step(s.bet, right, chips);
                }
                if cross {
                    let bet = limits.clamp(s.bet, chips);
                    if bet > chips || chips == 0 {
                        s.msg = "Not enough chips".into();
                    } else {
                        *stops = sl::spin(&mut s.rng, reel.len().max(1));
                        let line = stops.map(|k| reel.get(k).copied().unwrap_or(0));
                        let m = sl::multiple(line);
                        *win = Some(m);
                        let n = bet as i64 * m as i64 - bet as i64;
                        s.msg = match sl::win_name(line) {
                            Some(w) if m > 0 => format!("{w}! You win {}", bet as i64 * m as i64),
                            _ => format!("You lose {bet}"),
                        };
                        net = Some(n);
                    }
                }
            }
        }
        if let Some(n) = net {
            if self.casino_settle(s, n) {
                return Step::Leave(format!("{} has asked you to leave: you have won too much", s.name));
            }
        }
        Step::Stay
    }
}

/// The net of a round that settled, if one did.
fn settled(ev: &[bj::Event]) -> Option<i64> {
    ev.iter().find_map(|e| match e {
        bj::Event::Settled { net, .. } => Some(*net),
        _ => None,
    })
}

fn card_text(c: bj::Card) -> (String, bool) {
    let r = match c.rank() {
        1 => "A".to_string(),
        11 => "J".into(),
        12 => "Q".into(),
        13 => "K".into(),
        n => n.to_string(),
    };
    let suit = ["C", "D", "H", "S"][c.suit() as usize];
    (format!("{r}{suit}"), matches!(c.suit(), 1 | 2))
}

/// A card at (`x`, `y`): a pale face with its rank and suit (red for hearts and diamonds),
/// or its back.
fn draw_card(ui: &mut Ui, x: f32, y: f32, card: Option<bj::Card>) {
    let (w, h) = (56.0, 80.0);
    match card {
        Some(c) => {
            ui.rect(x, y, w, h, [0.93, 0.9, 0.82, 1.0]);
            let (t, red) = card_text(c);
            let col = if red { [0.75, 0.1, 0.08, 1.0] } else { [0.08, 0.08, 0.08, 1.0] };
            ui.text(3, x + w * 0.5, y + h * 0.5 - 14.0, 1.3, col, Align::Center, &t);
        }
        None => {
            ui.rect(x, y, w, h, [0.35, 0.12, 0.08, 1.0]);
            ui.rect(x + 4.0, y + 4.0, w - 8.0, h - 8.0, [0.55, 0.2, 0.12, 1.0]);
        }
    }
}

/// Draws the game over the view.
pub fn draw(ui: &mut Ui, s: &CasinoSession, chips: u32) {
    let dim = [AMBER[0], AMBER[1], AMBER[2], 0.55];
    ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 0.85]);
    ui.text(7, 480.0, 18.0, 1.0, AMBER, Align::Center, &format!("{} - {}", s.name.to_uppercase(), s.title()));
    ui.text(3, 920.0, 20.0, 1.0, AMBER, Align::Right, &format!("Chips {chips}"));
    ui.text(3, 920.0, 46.0, 1.0, AMBER, Align::Right, &format!("Bet {}", s.bet));
    let hints: String;
    match &s.kind {
        Kind::Blackjack(t) => {
            use bj::Phase;
            ui.text(3, 80.0, 80.0, 1.0, AMBER, Align::Left, "Dealer");
            for (k, c) in t.dealer.iter().enumerate() {
                let up = k != 1 || t.hole_shown || t.phase != Phase::Playing;
                draw_card(ui, 80.0 + k as f32 * 66.0, 110.0, up.then_some(*c));
            }
            if t.hole_shown || t.phase != Phase::Playing {
                if !t.dealer.is_empty() {
                    ui.text(3, 80.0 + t.dealer.len() as f32 * 66.0 + 20.0, 140.0, 1.1, AMBER, Align::Left, &format!("{}", bj::total(&t.dealer).0));
                }
            }
            for (h, hand) in t.hands.iter().enumerate() {
                let y = 260.0 + h as f32 * 110.0;
                let active = h == t.active && t.phase == Phase::Playing;
                let (tot, soft) = hand.total();
                let state = hand.outcome.map_or(String::new(), |o| format!(" - {}", o.name()));
                ui.text(3, 80.0, y - 30.0, 1.0, if active { AMBER } else { dim }, Align::Left, &format!("Hand {} ({}{}), bet {}{state}", h + 1, tot, if soft { " soft" } else { "" }, hand.bet));
                for (k, c) in hand.cards.iter().enumerate() {
                    draw_card(ui, 80.0 + k as f32 * 66.0, y, Some(*c));
                }
            }
            hints = if t.phase == Phase::Playing { "X) Hit  []) Stay  TRIANGLE) Double  L) Split  R) Surrender".into() } else { "LEFT/RIGHT) Bet  X) Deal  O) Leave".into() };
        }
        Kind::Roulette { table, point, last } => {
            // The felt: every bet point where the table puts it, the numbers in their
            // colours, the chosen point boxed, the chips on each.
            let (cx, cy, k) = (480.0, 250.0, 15.5);
            let at = |p: &str| rl::place(p).map(|(x, y)| (cx + x * k, cy - y * k));
            for p in rl::points() {
                let Some((x, y)) = at(&p) else { continue };
                let Some(spot) = rl::spot(&p) else { continue };
                let straight = spot.numbers.len() == 1 && !p.starts_with('S');
                if straight {
                    let n = spot.numbers[0];
                    let red = rl::REDS.contains(&n);
                    ui.rect(x - 14.0, y - 18.0, 28.0, 36.0, if red { [0.55, 0.08, 0.06, 1.0] } else { [0.12, 0.12, 0.12, 1.0] });
                    ui.text(3, x, y - 10.0, 0.75, [1.0, 1.0, 1.0, 1.0], Align::Center, &rl::pocket_name(n));
                } else if p.starts_with('S') {
                    ui.rect(x - 26.0, y - 14.0, 52.0, 28.0, [0.05, 0.25, 0.1, 1.0]);
                    let label = spot.label();
                    let short: String = label.chars().take(7).collect();
                    ui.text(3, x, y - 8.0, 0.6, [1.0, 1.0, 1.0, 1.0], Align::Center, &short);
                }
                let on = table.on(&p);
                if on > 0 {
                    ui.rect(x - 9.0, y - 9.0, 18.0, 18.0, AMBER);
                    ui.text(3, x, y - 7.0, 0.55, [0.0, 0.0, 0.0, 1.0], Align::Center, &on.to_string());
                }
            }
            if let Some((x, y)) = at(point) {
                for (rx, ry, rw, rh) in [(x - 16.0, y - 20.0, 32.0, 2.0), (x - 16.0, y + 18.0, 32.0, 2.0), (x - 16.0, y - 20.0, 2.0, 40.0), (x + 14.0, y - 20.0, 2.0, 40.0)] {
                    ui.rect(rx, ry, rw, rh, AMBER);
                }
            }
            let label = rl::spot(point).map_or(point.clone(), |sp| format!("{} (pays {} to 1)", sp.label(), sp.payout()));
            ui.text(3, 480.0, 428.0, 1.0, AMBER, Align::Center, &label);
            ui.text(3, 80.0, 46.0, 1.0, AMBER, Align::Left, &format!("On the table {}", table.total()));
            if let Some(p) = last {
                ui.text(3, 80.0, 20.0, 1.0, AMBER, Align::Left, &format!("Last: {} {}", rl::pocket_name(*p), rl::colour(*p).name()));
            }
            hints = "PAD) Point  L/R) Bet  X) Place  []) Take back  TRIANGLE) Spin  O) Leave".into();
        }
        Kind::Slots { reel, stops, win, .. } => {
            for (k, &stop) in stops.iter().enumerate() {
                let x = 240.0 + k as f32 * 170.0;
                ui.rect(x, 170.0, 150.0, 150.0, [0.1, 0.08, 0.04, 1.0]);
                for (rx, ry, rw, rh) in [(x, 170.0, 150.0, 3.0), (x, 317.0, 150.0, 3.0), (x, 170.0, 3.0, 150.0), (x + 147.0, 170.0, 3.0, 150.0)] {
                    ui.rect(rx, ry, rw, rh, AMBER);
                }
                let sym = reel.get(stop).copied().unwrap_or(0);
                ui.text(3, x + 75.0, 230.0, 1.3, AMBER, Align::Center, sl::NAMES.get(sym as usize).copied().unwrap_or("?"));
            }
            if let Some(m) = win.filter(|m| *m > 0) {
                ui.text(3, 480.0, 350.0, 1.2, AMBER, Align::Center, &format!("x{m}"));
            }
            hints = "LEFT/RIGHT) Bet  X) Spin  O) Leave".into();
        }
    }
    if !s.msg.is_empty() {
        ui.text(3, 480.0, 460.0, 1.1, AMBER, Align::Center, &s.msg);
    }
    ui.text(3, 480.0, 505.0, 0.9, dim, Align::Center, &hints);
}
