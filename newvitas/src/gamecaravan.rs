//! Caravan, the card game, from NVForever's rules (`fnv_game::caravan`; NVForever
//! docs/spec-notes/caravan.md): a dialogue line's ShowCaravanMenu asks for it, the player
//! bets against the speaker, plays three caravans against theirs with a hand of eight, and
//! the pot goes to the winner (the record, the statistics and the caps in NVForever's game).
//!
//! Made for the Vita's pad: the bet screen, the deck builder (the cards owned in a grid, X
//! adds or takes one out, at least 30 in the deck), the game and the results, as the original's.
//! Each side bets its caps and its NCR dollars and Legion coins at their value (the ante is
//! paid in caps first, then the least valued notes, the change in caps), the help messages come
//! up once each over the screen they explain, and a card is put down by choosing it and then
//! stepping through the places it can go.

use crate::gamelayer::GameLayer;
use fnv_game::caravan::{self as car, Bet, Card, End, Event, Game as Table, Help, Move, Phase, Record, CAPS, MIN_DECK, OPPONENT, PLAYER, TRACKS};
use nvv_game::caravan::{page_start, pay_plan, step_cursor, wrap, Payment, Purse, CURRENCY};
use fnv_sim::FormId;
use nvv_render::ui::{Align, Ui, AMBER};
use rand_chacha::ChaCha8Rng;
use rand_core::SeedableRng;

/// Seconds the opponent takes over a move.
const THINK: f32 = 1.0;

/// The deck builder's grid: cards across and rows down a page.
const DECK_COLS: usize = 8;
const DECK_ROWS: usize = 6;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    Bet,
    Deck,
    Play,
    Results,
}

/// What the pad is doing in the game.
#[derive(Clone, PartialEq, Debug)]
pub enum Pick {
    /// Choosing a card of the hand.
    Hand,
    /// Stepping through the places the chosen card can go (the legal moves, the one shown).
    Target(Vec<Move>, usize),
    /// Choosing a caravan of the player's own to throw away.
    Track(usize),
}

pub struct CaravanSession {
    pub opponent: u32,
    pub name: String,
    pub stage: Stage,
    pub bet: Bet,
    pub record: Record,
    pub game: Option<Table>,
    pub hand: usize,
    pub pick: Pick,
    pub status: String,
    forfeit_armed: bool,
    /// The deck builder: the cards owned (each once) and the cursor on them.
    owned: Vec<FormId>,
    owned_cards: Vec<Card>,
    cursor: usize,
    /// A help message up over the screen (title, text), and the next one to show.
    pub help: Option<(String, String)>,
    pending_help: Option<Help>,
    think: f32,
    staked: bool,
    settled: bool,
    skill: f32,
    opp_deck: Vec<Card>,
    player_deck: Vec<FormId>,
    stock: Option<FormId>,
    rng: ChaCha8Rng,
}

fn caps_of(g: &mut fnv_game::Game<'static>, holder: FormId) -> u32 {
    g.world.item_count(holder, CAPS).unwrap_or(0).max(0) as u32
}

/// The caps and currency `holders` carry (an actor and its merchant container).
fn purse_of(g: &mut fnv_game::Game<'static>, holders: &[FormId]) -> Purse {
    let mut count = |g: &mut fnv_game::Game<'static>, h: FormId, i: FormId| g.world.item_count(h, i).unwrap_or(0).max(0) as u32;
    let caps = holders.iter().map(|&h| count(g, h, CAPS)).sum();
    let mut notes = Vec::new();
    for c in CURRENCY {
        let n: u32 = holders.iter().map(|&h| count(g, h, c)).sum();
        let v = g.world.forms.item(c).and_then(|it| it.worth()).unwrap_or(0).max(0) as u32;
        if n > 0 && v > 0 {
            notes.push((c, n, v));
        }
    }
    Purse { caps, notes }
}

/// Takes `amount` from `holders` (in that order) by `pay_plan`; the change in caps goes to the
/// first. What was paid back for the log.
fn pay(g: &mut fnv_game::Game<'static>, holders: &[FormId], amount: u32) -> Payment {
    let plan = pay_plan(&purse_of(g, holders), amount);
    let mut take = |g: &mut fnv_game::Game<'static>, item: FormId, mut n: u32| {
        for &h in holders {
            let have = g.world.item_count(h, item).unwrap_or(0).max(0) as u32;
            let k = have.min(n);
            if k > 0 {
                let _ = g.world.remove_item(h, item, k as i32);
                n -= k;
            }
        }
    };
    take(g, CAPS, plan.caps);
    for &(id, n) in &plan.notes {
        take(g, id, n);
    }
    if plan.change > 0 {
        if let Some(&first) = holders.first() {
            let _ = g.world.add_item(first, CAPS, plan.change as i32);
        }
    }
    plan
}

impl GameLayer {
    /// A Caravan game a dialogue asked for, opened (or why not, as a line).
    pub fn take_caravan(&mut self) -> Option<Result<CaravanSession, String>> {
        let req = {
            let g = self.game_mut()?;
            if g.caravan_requests.is_empty() {
                return None;
            }
            g.caravan_requests.remove(0)
        };
        let name = self.ref_name(req.opponent.0);
        let g = self.game_mut()?;
        let Some(def) = g.data.caravan_decks.get(&req.deck).cloned() else {
            return Some(Err(format!("{name} has no Caravan deck.")));
        };
        let owned = car::owned(g);
        if owned.len() < MIN_DECK {
            return Some(Err(format!("You need at least {MIN_DECK} Caravan cards to play (you have {}).", owned.len())));
        }
        let mut rng = ChaCha8Rng::seed_from_u64((g.time * 1000.0) as u64 ^ u64::from(req.opponent.0));
        let opp_deck = car::cards_of(g, &def.cards);
        if opp_deck.len() < MIN_DECK.min(10) {
            return Some(Err(format!("{name} has no cards to play with.")));
        }
        let skill = car::skill(&opp_deck);
        // The deck: the one last built, else a random one (kept for the next game).
        let mut deck = car::saved_deck(g);
        if deck.len() < MIN_DECK {
            deck = car::randomize(&owned, &mut rng);
            g.player.caravan.deck = deck.clone();
        }
        let stock = g.world.placed.get(req.opponent).and_then(|p| p.merchant_container);
        let funds = purse_of(g, &[FormId::PLAYER_REF]).worth();
        let opp_holders: Vec<FormId> = std::iter::once(req.opponent).chain(stock).collect();
        let opp_funds = purse_of(g, &opp_holders).worth();
        let mut bet = Bet::new(funds, opp_funds, req.max_bet_share);
        bet.auto_match();
        let record = g.player.caravan.records.get(&req.opponent).copied().unwrap_or_default();
        g.open_menu(car::MENU_CODE);
        let help = car::first_help(g, Help::Betting);
        crate::info!("Caravan: against {name} ({}): its deck {} cards (skill {skill:.2}), yours {} of {} owned; bid {} of {opp_funds} caps, you have {funds}", req.opponent, opp_deck.len(), deck.len(), owned.len(), bet.bid);
        Some(Ok(CaravanSession {
            opponent: req.opponent.0,
            name,
            stage: Stage::Bet,
            bet,
            record,
            game: None,
            hand: 0,
            pick: Pick::Hand,
            status: String::new(),
            forfeit_armed: false,
            owned: Vec::new(),
            owned_cards: Vec::new(),
            cursor: 0,
            help,
            pending_help: None,
            think: THINK,
            staked: false,
            settled: false,
            skill,
            opp_deck,
            player_deck: deck,
            stock,
            rng,
        }))
    }

    /// What the player can bet now: caps and the NCR dollars and Legion coins at their value.
    pub fn caravan_caps(&mut self) -> u32 {
        let Some(g) = self.game_mut() else { return 0 };
        purse_of(g, &[FormId::PLAYER_REF]).worth()
    }

    /// The help message `which` comes up over the screen, the first time only.
    fn caravan_help(&mut self, s: &mut CaravanSession, which: Help) {
        if let Some(g) = self.game_mut() {
            if let Some(h) = car::first_help(g, which) {
                s.help = Some(h);
            }
        }
    }

    /// The bet is taken: the deck builder opens with the cards owned.
    fn caravan_deck(&mut self, s: &mut CaravanSession) {
        let Some(g) = self.game_mut() else { return };
        s.owned = car::owned(g);
        s.owned_cards = car::cards_of(g, &s.owned);
        s.player_deck.retain(|d| s.owned.contains(d));
        s.cursor = 0;
        s.stage = Stage::Deck;
        crate::info!("Caravan: the deck builder: {} cards owned, {} in the deck", s.owned.len(), s.player_deck.len());
        self.caravan_help(s, Help::Deck);
    }

    /// The game begins: the ante leaves the player's purse, the deck is kept, the cards are dealt.
    fn caravan_begin(&mut self, s: &mut CaravanSession) {
        let Some(g) = self.game_mut() else { return };
        let ante = s.bet.ante;
        g.player.caravan.deck = s.player_deck.clone();
        if ante > 0 {
            let paid = pay(g, &[FormId::PLAYER_REF], ante);
            crate::info!("Caravan: the ante {ante} paid with {} caps, {} kinds of notes or coins (change {})", paid.caps, paid.notes.len(), paid.change);
        }
        let mine = car::cards_of(g, &s.player_deck);
        s.game = Some(Table::new(mine, s.opp_deck.clone(), &mut s.rng));
        s.stage = Stage::Play;
        s.staked = true;
        s.think = THINK;
        s.hand = 0;
        s.pick = Pick::Hand;
        s.status = "The opponent goes first.".into();
        crate::info!("Caravan: game {} against {}: ante {ante}", s.record.won + s.record.lost + 1, s.name);
        self.caravan_help(s, Help::Starting);
    }

    /// The pot to the winner, the record and the statistics [NVForever caravan.md §3, §7].
    fn caravan_settle(&mut self, s: &mut CaravanSession, winner: usize, end: End) {
        if s.settled {
            return;
        }
        s.settled = true;
        let ante = s.bet.ante;
        let opponent = FormId(s.opponent);
        let Some(g) = self.game_mut() else { return };
        if winner == PLAYER {
            let _ = g.world.add_item(FormId::PLAYER_REF, CAPS, (ante * 2) as i32);
            // The opponent's ante: its merchant container's first, then its own (caps, then the
            // notes and coins it holds).
            let holders: Vec<FormId> = s.stock.into_iter().chain(std::iter::once(opponent)).collect();
            pay(g, &holders, ante);
        } else {
            let _ = g.world.add_item(s.stock.unwrap_or(opponent), CAPS, ante as i32);
        }
        let mut record = g.player.caravan.records.get(&opponent).copied().unwrap_or_default();
        if winner == PLAYER {
            record.won += 1;
            record.winnings += u64::from(ante);
            record.biggest_pot = record.biggest_pot.max(ante);
            g.count_stat(fnv_game::misc_stats::CARAVAN_GAMES_WON, 1.0);
        } else {
            record.lost += 1;
            record.losses += u64::from(ante);
            g.count_stat(fnv_game::misc_stats::CARAVAN_GAMES_LOST, 1.0);
        }
        g.player.caravan.records.insert(opponent, record);
        s.record = record;
        s.stage = Stage::Results;
        s.pick = Pick::Hand;
        s.status = match (winner, end) {
            (PLAYER, End::Sold) => format!("You sold two of three caravans and win {ante} caps."),
            (PLAYER, End::OutOfCards) => format!("Your opponent is out of cards. You win {ante} caps."),
            (PLAYER, End::Forfeit) => format!("Your opponent gives up. You win {ante} caps."),
            (_, End::Sold) => format!("Your opponent sold two of three caravans. You lose {ante} caps."),
            (_, End::OutOfCards) => format!("You are out of cards. You lose {ante} caps."),
            (_, End::Forfeit) => format!("You forfeit. You lose {ante} caps."),
        };
        crate::info!("Caravan: {} wins ({end:?}); ante {ante}; record {}/{} against {}, net {}", if winner == PLAYER { "the player" } else { s.name.as_str() }, record.won, record.lost, s.name, record.net());
    }

    /// The screen closes: a game left in the middle is forfeited; the menu is let go.
    pub fn caravan_close(&mut self, s: &mut CaravanSession) {
        if s.staked && !s.settled {
            if let Some(t) = s.game.as_mut() {
                t.forfeit(PLAYER);
            }
            self.caravan_settle(s, OPPONENT, End::Forfeit);
        }
        if let Some(g) = self.game_mut() {
            if g.menu == Some(car::MENU_CODE) {
                g.close_menu();
            }
        }
        crate::info!("Caravan: closed against {}: record {}/{}, net {}", s.name, s.record.won, s.record.lost, s.record.net());
    }

    /// One move made (by the player or the opponent): what it did, and the winner if it
    /// ended the game.
    fn caravan_apply(s: &mut CaravanSession, by: usize, m: Move) -> Option<(usize, End)> {
        let who = if by == PLAYER { "You" } else { s.name.as_str() }.to_string();
        let t = s.game.as_mut()?;
        match t.apply(by, m) {
            Ok(events) => {
                let mut over = None;
                let mut line = String::new();
                for e in events {
                    match e {
                        Event::Played { card, side, track, .. } => line = format!("{who} played {} on {} caravan {}.", card.short(), if side == PLAYER { "your" } else { "their" }, track + 1),
                        Event::Discarded { .. } => line = format!("{who} discarded a card."),
                        Event::TrackDiscarded { track, .. } => line = format!("{who} threw away caravan {}.", track + 1),
                        Event::Removed { cards, .. } => line += &format!(" {} cards left the table.", cards.len()),
                        Event::OpeningOver => {
                            line += " The opening is over: the contract war begins.";
                            s.pending_help = Some(Help::War);
                        }
                        Event::Over { winner, end } => over = Some((winner, end)),
                        Event::Drew { .. } => {}
                    }
                }
                if !line.is_empty() {
                    s.status = line;
                }
                over
            }
            Err(e) => {
                s.status = format!("Not allowed ({e:?}).");
                None
            }
        }
    }

    /// One frame at the table; true when the player leaves.
    #[allow(clippy::too_many_arguments)]
    pub fn caravan_input(&mut self, s: &mut CaravanSession, dt: f32, pad: [bool; 4], cross: bool, square: bool, triangle: bool, circle: bool) -> bool {
        let [mut left, mut right, up, down] = pad;
        // A help message is read first: X or O puts it away.
        if let Some(h) = s.pending_help.take() {
            self.caravan_help(s, h);
        }
        if s.help.is_some() {
            if cross || circle {
                s.help = None;
            }
            return false;
        }
        if s.stage != Stage::Deck {
            left |= up;
            right |= down;
        }
        match s.stage {
            Stage::Bet => {
                if circle {
                    return true;
                }
                if square {
                    s.bet.auto_match();
                }
                if right && s.bet.can_raise() {
                    s.bet.raise();
                }
                if left {
                    s.bet.ante = s.bet.ante.saturating_sub(s.bet.step());
                }
                if cross && s.bet.can_accept() {
                    self.caravan_deck(s);
                }
                false
            }
            Stage::Deck => {
                if circle {
                    s.stage = Stage::Bet;
                    return false;
                }
                let total = s.owned.len();
                let dx = right as i32 - left as i32;
                let dy = down as i32 - up as i32;
                if (dx != 0 || dy != 0) && total > 0 {
                    s.cursor = step_cursor(s.cursor, dx, dy, DECK_COLS, total);
                }
                if cross {
                    if let Some(&f) = s.owned.get(s.cursor) {
                        if s.player_deck.contains(&f) {
                            s.player_deck.retain(|&d| d != f);
                        } else {
                            s.player_deck.push(f);
                            s.cursor = step_cursor(s.cursor, 1, 0, DECK_COLS, total);
                        }
                    }
                }
                if square {
                    s.player_deck = car::randomize(&s.owned, &mut s.rng);
                    s.status = format!("A random deck of {} cards.", s.player_deck.len());
                }
                if triangle {
                    if s.player_deck.len() < MIN_DECK {
                        s.status = format!("Your Caravan deck needs at least {MIN_DECK} cards.");
                    } else {
                        s.status.clear();
                        self.caravan_begin(s);
                    }
                }
                false
            }
            Stage::Results => cross || circle,
            Stage::Play => {
                let Some(t) = s.game.as_ref() else { return true };
                let turn = t.turn;
                if turn == OPPONENT && t.phase != Phase::Over {
                    s.think -= dt;
                    if s.think <= 0.0 {
                        s.think = THINK;
                        let m = car::choose(t, OPPONENT, s.skill, &mut s.rng);
                        let over = match m {
                            Some(m) => Self::caravan_apply(s, OPPONENT, m),
                            None => {
                                // Nothing to play: it gives up.
                                let t = s.game.as_mut().unwrap();
                                t.forfeit(OPPONENT);
                                Some((PLAYER, End::Forfeit))
                            }
                        };
                        if let Some((w, e)) = over {
                            self.caravan_settle(s, w, e);
                        }
                    }
                    // The player may still give up.
                    if circle {
                        self.caravan_forfeit_press(s);
                    }
                    return false;
                }
                if circle {
                    if self.caravan_forfeit_press(s) {
                        return false;
                    }
                    if s.pick != Pick::Hand {
                        s.pick = Pick::Hand;
                    }
                    return false;
                }
                s.forfeit_armed = false;
                let Some(t) = s.game.as_ref() else { return true };
                let hand_n = t.sides[PLAYER].hand.len();
                if hand_n == 0 {
                    return false;
                }
                s.hand = s.hand.min(hand_n - 1);
                let step = |i: usize, n: usize, back: bool| if back { (i + n - 1) % n } else { (i + 1) % n };
                match s.pick.clone() {
                    Pick::Hand => {
                        if left || right {
                            s.hand = step(s.hand, hand_n, left);
                        }
                        if cross {
                            let targets: Vec<Move> = t.moves_for(PLAYER).into_iter().filter(|m| matches!(m, Move::Play { card, .. } if *card == s.hand)).collect();
                            if targets.is_empty() {
                                s.status = "That card cannot go anywhere now.".into();
                            } else {
                                s.pick = Pick::Target(targets, 0);
                            }
                        } else if square {
                            let over = Self::caravan_apply(s, PLAYER, Move::Discard { card: s.hand });
                            if let Some((w, e)) = over {
                                self.caravan_settle(s, w, e);
                            }
                        } else if triangle {
                            let first = (0..TRACKS).find(|&k| t.legal(PLAYER, Move::DiscardTrack { track: k }).is_ok());
                            match first {
                                Some(k) => s.pick = Pick::Track(k),
                                None => s.status = "No caravan can be thrown away now.".into(),
                            }
                        }
                    }
                    Pick::Target(list, i) => {
                        let n = list.len().max(1);
                        if left || right {
                            s.pick = Pick::Target(list.clone(), step(i, n, left));
                        }
                        if cross {
                            let m = list[i.min(list.len() - 1)];
                            s.pick = Pick::Hand;
                            if let Some((w, e)) = Self::caravan_apply(s, PLAYER, m) {
                                self.caravan_settle(s, w, e);
                            }
                        }
                    }
                    Pick::Track(k) => {
                        if left || right {
                            let ok: Vec<usize> = (0..TRACKS).filter(|&x| t.legal(PLAYER, Move::DiscardTrack { track: x }).is_ok()).collect();
                            if let Some(p) = ok.iter().position(|&x| x == k) {
                                s.pick = Pick::Track(ok[step(p, ok.len(), left)]);
                            }
                        }
                        if cross {
                            s.pick = Pick::Hand;
                            if let Some((w, e)) = Self::caravan_apply(s, PLAYER, Move::DiscardTrack { track: k }) {
                                self.caravan_settle(s, w, e);
                            }
                        }
                    }
                }
                false
            }
        }
    }

    /// CIRCLE in the game: the first press asks, the second gives up. True when it did.
    fn caravan_forfeit_press(&mut self, s: &mut CaravanSession) -> bool {
        if !s.forfeit_armed {
            s.forfeit_armed = true;
            s.status = "Press O again to forfeit the game.".into();
            return true;
        }
        if let Some(t) = s.game.as_mut() {
            t.forfeit(PLAYER);
        }
        self.caravan_settle(s, OPPONENT, End::Forfeit);
        true
    }
}

fn suit_red(c: &Card) -> bool {
    matches!(c.suit, car::Suit::Hearts | car::Suit::Diamonds)
}

fn card_box(ui: &mut Ui, x: f32, y: f32, w: f32, h: f32, c: &Card, lit: bool) {
    ui.rect(x, y, w, h, [0.93, 0.9, 0.82, 1.0]);
    if lit {
        for (rx, ry, rw, rh) in [(x - 3.0, y - 3.0, w + 6.0, 3.0), (x - 3.0, y + h, w + 6.0, 3.0), (x - 3.0, y, 3.0, h), (x + w, y, 3.0, h)] {
            ui.rect(rx, ry, rw, rh, AMBER);
        }
    }
    let col = if suit_red(c) { [0.75, 0.1, 0.08, 1.0] } else { [0.08, 0.08, 0.08, 1.0] };
    ui.text(3, x + w * 0.5, y + h * 0.5 - 12.0, 1.2, col, Align::Center, &c.short());
}

/// The screen.
pub fn draw(ui: &mut Ui, s: &CaravanSession, caps: u32) {
    let dim = [AMBER[0], AMBER[1], AMBER[2], 0.55];
    ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 0.88]);
    ui.text(7, 480.0, 12.0, 1.0, AMBER, Align::Center, &format!("CARAVAN - {}", s.name.to_uppercase()));
    ui.text(3, 920.0, 16.0, 0.9, AMBER, Align::Right, &format!("Caps and money {caps}"));
    ui.text(3, 40.0, 16.0, 0.9, dim, Align::Left, &format!("Won {}  Lost {}  Net {}", s.record.won, s.record.lost, s.record.net()));
    match s.stage {
        Stage::Bet => {
            ui.text(3, 480.0, 120.0, 1.1, AMBER, Align::Center, &format!("{} bids {} caps", s.name, s.bet.bid));
            ui.text(3, 480.0, 170.0, 1.1, AMBER, Align::Center, &format!("Your ante: {} caps", s.bet.ante));
            ui.text(3, 480.0, 210.0, 1.0, dim, Align::Center, &format!("The pot: {} caps", s.bet.pot()));
            ui.text(3, 480.0, 270.0, 0.9, dim, Align::Center, &format!("Your deck: {} cards   Theirs: {} cards", s.player_deck.len(), s.opp_deck.len()));
            let accept = if s.bet.can_accept() { "X) Play Caravan" } else { "(raise the ante to play)" };
            ui.text(3, 480.0, 490.0, 0.85, AMBER, Align::Center, &format!("LEFT/RIGHT) Ante  []) Auto match  {accept}  O) Leave"));
        }
        Stage::Deck => {
            let in_deck = s.player_deck.len();
            ui.text(3, 480.0, 56.0, 1.0, if in_deck >= MIN_DECK { AMBER } else { [1.0, 0.5, 0.4, 1.0] }, Align::Center, &format!("YOUR DECK: {in_deck} cards (at least {MIN_DECK}), {} owned", s.owned.len()));
            let first = page_start(s.cursor, DECK_COLS, DECK_ROWS, s.owned.len());
            for k in 0..DECK_COLS * DECK_ROWS {
                let i = first + k;
                let Some(c) = s.owned_cards.get(i) else { break };
                let (col, row) = (k % DECK_COLS, k / DECK_COLS);
                let (x, y) = (40.0 + col as f32 * 110.0, 86.0 + row as f32 * 56.0);
                let used = s.owned.get(i).is_some_and(|f| s.player_deck.contains(f));
                card_box(ui, x, y, 100.0, 46.0, c, i == s.cursor);
                if !used {
                    ui.rect(x, y, 100.0, 46.0, [0.0, 0.0, 0.0, 0.62]);
                } else {
                    ui.rect(x, y, 100.0, 4.0, AMBER);
                }
            }
            let pages = s.owned.len().div_ceil(DECK_COLS * DECK_ROWS).max(1);
            ui.text(3, 920.0, 56.0, 0.8, dim, Align::Right, &format!("Page {} of {pages}", first / (DECK_COLS * DECK_ROWS) + 1));
            ui.text(3, 480.0, 436.0, 0.9, AMBER, Align::Center, &s.status);
            ui.text(3, 480.0, 490.0, 0.8, AMBER, Align::Center, "D-PAD) Move  X) Add / take out  []) Random deck  TRIANGLE) Play Caravan  O) Back");
        }
        Stage::Results => {
            ui.text(3, 480.0, 180.0, 1.1, AMBER, Align::Center, &s.status);
            ui.text(3, 480.0, 240.0, 1.0, dim, Align::Center, &format!("Record against {}: won {}, lost {}, caps won {}, caps lost {}, biggest pot {}", s.name, s.record.won, s.record.lost, s.record.winnings, s.record.losses, s.record.biggest_pot));
            ui.text(3, 480.0, 490.0, 0.85, AMBER, Align::Center, "X) Continue");
        }
        Stage::Play => {
            let Some(t) = s.game.as_ref() else { return };
            // The place the chosen card would go: its side, caravan and (a face card) card.
            let target = match &s.pick {
                Pick::Target(list, i) => list.get(*i).copied(),
                _ => None,
            };
            let aimed = match &s.pick {
                Pick::Track(k) => Some((PLAYER, *k, None)),
                _ => match target {
                    Some(Move::Play { side, track, on, .. }) => Some((side, track, on)),
                    _ => None,
                },
            };
            for (side, base_y) in [(OPPONENT, 44.0f32), (PLAYER, 236.0f32)] {
                for k in 0..TRACKS {
                    let x = 30.0 + k as f32 * 300.0;
                    let c = &t.sides[side].caravans[k];
                    let won = t.track_winner(k) == Some(side);
                    let here = aimed.is_some_and(|(sd, tk, _)| sd == side && tk == k);
                    ui.rect(x, base_y, 280.0, 180.0, [0.1, 0.09, 0.06, 0.9]);
                    ui.rect(x, base_y, 280.0, 2.0, if here || won { AMBER } else { dim });
                    let tag = if c.sold() { " SOLD" } else if c.over() { " OVER" } else { "" };
                    ui.text(3, x + 8.0, base_y + 6.0, 0.9, if here { AMBER } else { dim }, Align::Left, &format!("{} {}: {}{tag}", if side == PLAYER { "Yours" } else { "Theirs" }, k + 1, c.value()));
                    // The last cards that fit, the aimed one among them.
                    let n = c.cards.len();
                    let rows = 6usize;
                    let start = match aimed {
                        Some((sd, tk, Some(on))) if sd == side && tk == k && on + 1 < n.saturating_sub(rows) + 1 => on,
                        _ => n.saturating_sub(rows),
                    };
                    for (j, p) in c.cards.iter().enumerate().skip(start).take(rows) {
                        let y = base_y + 32.0 + (j - start) as f32 * 24.0;
                        let hit = matches!(aimed, Some((sd, tk, Some(on))) if sd == side && tk == k && on == j);
                        if hit {
                            ui.rect(x + 4.0, y - 2.0, 272.0, 24.0, [AMBER[0], AMBER[1], AMBER[2], 0.3]);
                        }
                        let faces: String = p.faces.iter().map(|f| format!(" +{}", f.short())).collect();
                        ui.text(3, x + 10.0, y, 0.9, if suit_red(&p.card) { [1.0, 0.45, 0.4, 1.0] } else { [0.95, 0.95, 0.9, 1.0] }, Align::Left, &format!("{}{faces}", p.card.short()));
                    }
                }
            }
            ui.text(3, 30.0, 424.0, 0.9, dim, Align::Left, &format!("Decks: yours {}  theirs {}", t.sides[PLAYER].deck.len(), t.sides[OPPONENT].deck.len()));
            ui.text(3, 930.0, 424.0, 0.9, AMBER, Align::Right, &if t.turn == OPPONENT { format!("{} is thinking...", s.name) } else if t.phase == Phase::Opening { "Your turn: start your caravans".to_string() } else { "Your turn".to_string() });
            ui.text(3, 480.0, 446.0, 0.9, AMBER, Align::Center, &s.status);
            for (i, c) in t.sides[PLAYER].hand.iter().enumerate() {
                card_box(ui, 36.0 + i as f32 * 112.0, 470.0, 100.0, 44.0, c, i == s.hand);
            }
            ui.text(3, 480.0, 520.0, 0.7, dim, Align::Center, "X) Choose / place  []) Discard card  TRIANGLE) Throw away a caravan  O) Back (twice: forfeit)");
        }
    }
    // A help message, once, over the screen it explains.
    if let Some((title, text)) = s.help.as_ref() {
        ui.rect(120.0, 80.0, 720.0, 380.0, [0.04, 0.035, 0.02, 0.97]);
        for (rx, ry, rw, rh) in [(120.0, 80.0, 720.0, 2.0), (120.0, 458.0, 720.0, 2.0), (120.0, 80.0, 2.0, 380.0), (838.0, 80.0, 2.0, 380.0)] {
            ui.rect(rx, ry, rw, rh, AMBER);
        }
        ui.text(7, 480.0, 96.0, 1.0, AMBER, Align::Center, title);
        for (i, line) in wrap(text, 66).iter().take(15).enumerate() {
            ui.text(3, 150.0, 140.0 + i as f32 * 20.0, 0.8, [0.95, 0.92, 0.8, 1.0], Align::Left, line);
        }
        ui.text(3, 480.0, 432.0, 0.8, AMBER, Align::Center, "X) Close");
    }
}
