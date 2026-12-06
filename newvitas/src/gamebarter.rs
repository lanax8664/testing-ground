//! Phase 9: trading. A merchant's dialogue calls ShowBarterMenu: NVForever records the
//! request (`Game::barter_requests`) and opens its barter menu; New Vitas draws it. The
//! merchant's wares are its merchant container's (ACHR `XMRC`, cooked by `nvv-actors --loot`
//! into `actors/vendors.txt`), the prices NVForever's formula on the game's settings
//! (`fBarterBuyBase` + Barter x `fBarterBuyMult` / 100, at least 1, to buy;
//! `fBarterSellBase` + Barter x `fBarterSellMult` / 100, at most 1, to sell; the request's
//! discount lowers the one and raises the other), and every item and cap moves in
//! NVForever's inventories.
//!
//! As the original's barter menu [NVForever barter-menu.md §3, §4, §9]: choosing a row
//! offers it (it leaves its owner's list and stands first in the other's, with an open
//! square); choosing an offered row takes it back; the caps the trade moves show between
//! the halves; Accept makes the trade (refused when the player is short; a merchant short
//! of caps pays what it has); leaving drops the offers. Stacks of more than five ask how
//! many [NVForever barter-menu.md §7, its owner's threshold].

use crate::gamelayer::GameLayer;
use fnv_sim::FormId;
use std::cell::Cell;

const CAPS: FormId = FormId(0x0000_000F);

pub use nvv_game::barter::{price_text, BarterView, Offer, Quantity, Ware, ASK_OVER};

/// A trade under way: the merchant, its container, the discount, which half is picked
/// (0 the merchant's, 1 the player's), the row picked, each half's category and scroll,
/// what is offered, the open quantity prompt, the last message.
pub struct BarterSession {
    pub merchant: u32,
    pub name: String,
    pub container: u32,
    pub discount: i32,
    pub side: usize,
    pub sel: usize,
    pub cat: [usize; 2],
    pub scroll: [Cell<f32>; 2],
    pub offers: Vec<Offer>,
    pub quantity: Option<Quantity>,
    pub msg: String,
}

impl BarterSession {
    pub fn new(merchant: u32, name: String, container: u32, discount: i32) -> BarterSession {
        BarterSession { merchant, name, container, discount, side: 0, sel: 0, cat: [0; 2], scroll: Default::default(), offers: Vec::new(), quantity: None, msg: String::new() }
    }

    /// Offers `n` more of `id` (from the player's inventory, or the merchant's), or takes
    /// `n` back when `n` is negative.
    pub fn offer(&mut self, id: u32, from_player: bool, n: i32) {
        nvv_game::barter::offer(&mut self.offers, id, from_player, n);
    }
}

impl GameLayer {
    /// The barter request a script made (ShowBarterMenu), if any: merchant and discount.
    pub fn take_barter(&mut self) -> Option<(u32, i32)> {
        let GameLayer::Running(g, ..) = self else { return None };
        if g.barter_requests.is_empty() {
            return None;
        }
        let r = g.barter_requests.remove(0);
        Some((r.merchant.0, r.discount))
    }

    /// Where `merchant`'s goods are, as NVForever has it now: SetMerchantContainer's
    /// container, else the reference's own (XMRC, from game.snap).
    pub fn merchant_container(&self, merchant: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.merchant_container(FormId(merchant)).map(|c| c.0)
    }

    /// NVForever's barter menu is open (a request was made for it).
    pub fn barter_menu_open(&self) -> bool {
        matches!(self, GameLayer::Running(g, ..) if g.menu == Some(fnv_game::game::menus::BARTER))
    }

    /// The display name of a reference's base.
    pub fn ref_name(&self, r: u32) -> String {
        let GameLayer::Running(g, ..) = self else { return String::new() };
        g.world.peek(FormId(r)).and_then(|s| g.world.forms.get(s.base)).and_then(|f| f.name.clone()).unwrap_or_else(|| g.data.name(FormId(r)))
    }

    /// The price multipliers (to buy, to sell) for the player now.
    fn barter_mults(g: &mut fnv_game::Game<'static>, discount: i32) -> (f64, f64) {
        let skill = g.actor_value_now(FormId::PLAYER_REF, fnv_game::actor_values::BARTER);
        let buy = (g.setting_number("fBarterBuyBase", 1.55) + skill * g.setting_number("fBarterBuyMult", -0.45) / 100.0).max(1.0);
        let sell = (g.setting_number("fBarterSellBase", 0.45) + skill * g.setting_number("fBarterSellMult", 0.45) / 100.0).min(1.0);
        let d = f64::from(discount) / 100.0;
        (buy * (1.0 - d), sell * (1.0 + d))
    }

    /// What both sides offer: the merchant's container and the player's inventory (not what
    /// the player wears or holds, not quest items, not keys, not caps), each with its price.
    pub fn barter_view(&mut self, s: &BarterSession) -> BarterView {
        let GameLayer::Running(g, ..) = self else { return BarterView { merchant: Vec::new(), player: Vec::new(), merchant_caps: 0, player_caps: 0 } };
        let (buy, sell) = Self::barter_mults(g, s.discount);
        let forms = g.world.forms;
        let list = |g: &mut fnv_game::Game<'static>, from: FormId, mult: f64, skip_worn: bool| -> (Vec<Ware>, i32) {
            let Ok(inv) = g.world.inventory_mut(from) else { return (Vec::new(), 0) };
            let worn = if skip_worn { inv.equipped() } else { Vec::new() };
            let mut rows: Vec<Ware> = Vec::new();
            let mut caps = 0;
            for (id, n) in inv.iter() {
                if n <= 0 {
                    continue;
                }
                if id == CAPS {
                    caps += n;
                    continue;
                }
                if worn.contains(&id) || forms.is_quest_item(id) {
                    continue;
                }
                let Some(item) = forms.item(id).filter(|i| !i.non_playable) else { continue };
                // Keys are not listed on either side [NVForever barter-menu.md §4].
                if item.kind == fnv_sim::forms::ItemKind::Key {
                    continue;
                }
                if let Some(w) = rows.iter_mut().find(|w| w.id == id.0) {
                    w.count += n;
                    continue;
                }
                let name = forms.get(id).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| g.data.name(id));
                let price = ((item.value.unwrap_or(0) as f64) * mult).round().max(if mult > 1.0 { 1.0 } else { 0.0 }) as i32;
                let tab = crate::gameitems::tab_of(item.kind).unwrap_or(3);
                rows.push(Ware { id: id.0, name, count: n, price, tab });
            }
            rows.sort_by(|a, b| a.name.cmp(&b.name));
            (rows, caps)
        };
        let (merchant, merchant_caps) = list(g, FormId(s.container), buy, false);
        let (player, player_caps) = list(g, FormId::PLAYER_REF, sell, true);
        BarterView { merchant, player, merchant_caps, player_caps }
    }

    /// Makes the trade offered: every offered item changes hands, and the balance in caps
    /// (a merchant short of caps pays what it has). Refused when the player has too few
    /// caps. A line for the log.
    pub fn barter_accept(&mut self, s: &BarterSession) -> Result<String, String> {
        let v = self.barter_view(s);
        let balance = v.balance(&s.offers);
        if balance > v.player_caps {
            return Err("You don't have enough caps.".to_string());
        }
        let GameLayer::Running(g, ..) = self else { return Err(String::new()) };
        let (container, me) = (FormId(s.container), FormId::PLAYER_REF);
        let mut moved = Vec::new();
        for o in &s.offers {
            let (from, to) = if o.from_player { (me, container) } else { (container, me) };
            let k = g.world.remove_item(from, FormId(o.id), o.count).unwrap_or(0);
            if k > 0 {
                let _ = g.world.add_item(to, FormId(o.id), k);
                let name = v.ware(o.id, o.from_player).map_or_else(String::new, |w| w.name.clone());
                moved.push(format!("{} {name} x{k}", if o.from_player { "sold" } else { "bought" }));
            }
        }
        let paid = if balance > 0 {
            let k = g.world.remove_item(me, CAPS, balance).unwrap_or(0);
            if k > 0 {
                let _ = g.world.add_item(container, CAPS, k);
            }
            -k
        } else if balance < 0 {
            let k = g.world.remove_item(container, CAPS, (-balance).min(v.merchant_caps)).unwrap_or(0);
            if k > 0 {
                let _ = g.world.add_item(me, CAPS, k);
            }
            k
        } else {
            0
        };
        Ok(format!("{}; the player's caps {paid:+}", moved.join(", ")))
    }

    /// The trade is over: NVForever's barter menu closes.
    pub fn barter_close(&mut self) {
        if let GameLayer::Running(g, ..) = self {
            if g.menu == Some(fnv_game::game::menus::BARTER) {
                g.close_menu();
            }
        }
    }
}
