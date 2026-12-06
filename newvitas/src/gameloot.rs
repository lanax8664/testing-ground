//! The container menu: a container or a body opened shows what it holds beside what the
//! player carries, and items move one way or the other in NVForever's inventories, as the
//! game's own container menu (its two lists, take, put, take all) [documented: the
//! original's ContainerMenu; NVForever engine/nvf-play/src/menu.rs]. Worn and held items
//! and quest items stay with the player. Drawn as the original lays it out
//! (`nvv_game::menus`): the player's half at the left, the container's at the right.

use crate::gamelayer::GameLayer;
use fnv_sim::FormId;
use std::cell::Cell;

const CAPS: FormId = FormId(0x0000_000F);

/// A container (or a body) open: its reference and name, which list is picked (0 the
/// container's, 1 the player's), the row picked, each list's category (0 all) and scroll,
/// the last message, what moved.
pub struct LootSession {
    pub container: u32,
    pub name: String,
    pub side: usize,
    pub sel: usize,
    pub cat: [usize; 2],
    pub scroll: [Cell<f32>; 2],
    pub msg: String,
    pub moved: Vec<(String, i32)>,
    /// Pickpocketing: the container is an actor's pockets, every take or placement a try.
    pub steal: bool,
}

impl LootSession {
    pub fn new(container: u32, name: &str) -> LootSession {
        LootSession { container, name: name.to_string(), side: 0, sel: 0, cat: [0; 2], scroll: Default::default(), msg: String::new(), moved: Vec::new(), steal: false }
    }
}

/// One row: an item, its name, how many, its Pip-Boy page (0 weapons .. 4 ammunition),
/// the weight and value of one.
#[derive(Clone)]
pub struct Row {
    pub id: u32,
    pub name: String,
    pub count: i32,
    pub tab: usize,
    pub weight: f32,
    pub value: i32,
}

/// Both lists, and the player's carried weight and the most they can carry.
pub struct LootView {
    pub container: Vec<Row>,
    pub player: Vec<Row>,
    pub carried: (f32, f32),
}

impl LootView {
    /// A side's rows (0 the container's, 1 the player's) under category `cat`.
    pub fn rows(&self, side: usize, cat: usize) -> Vec<&Row> {
        let all = if side == 0 { &self.container } else { &self.player };
        all.iter().filter(|r| nvv_game::menus::in_category(cat, r.tab)).collect()
    }
}

/// What the item card shows of one item: its page, damage (weapons, all of a shot's
/// projectiles) or damage threshold (armour), the strength it asks, the weight and value
/// of one, the condition of the one its owner would use, the ammunition it takes (its
/// name and how many the owner has).
#[derive(Clone, Debug, Default)]
pub struct ItemFacts {
    pub tab: usize,
    pub damage: Option<f32>,
    pub threshold: Option<f32>,
    pub strength: Option<u32>,
    pub weight: f32,
    pub value: i32,
    pub condition: Option<f32>,
    pub ammo: Option<(String, i32)>,
}

impl ItemFacts {
    /// The card the container and barter menus draw [NVForever barter-menu.md §2, §5:
    /// DAM or DT at the left, WG at the second third, VAL at the third, STR over VAL, the
    /// condition's bar and the ammunition in the second row].
    pub fn card(&self, icon: Option<usize>) -> nvv_game::menus::Card {
        use nvv_game::menus::{Card, Tile};
        let mut tiles = Vec::new();
        if let Some(d) = self.damage {
            tiles.push(Tile { col: 0, row: 0, title: "DAM".into(), value: format!("{}", d.round() as i32) });
        } else if let Some(t) = self.threshold {
            tiles.push(Tile { col: 0, row: 0, title: "DT".into(), value: figure(t) });
        }
        tiles.push(Tile { col: 1, row: 0, title: "WG".into(), value: if self.weight > 0.0 { figure(self.weight) } else { "--".into() } });
        tiles.push(Tile { col: 2, row: 0, title: "VAL".into(), value: if self.value > 0 { self.value.to_string() } else { "--".into() } });
        if let Some(s) = self.strength.filter(|s| *s > 0) {
            tiles.push(Tile { col: 2, row: -1, title: "STR".into(), value: s.to_string() });
        }
        let wide = self.ammo.as_ref().map(|(n, k)| format!("{n} ({k})"));
        Card { icon, tiles, condition: self.condition, wide }
    }
}

/// A figure as the game writes it: whole, else up to two decimals without trailing zeros.
pub fn figure(w: f32) -> String {
    let s = format!("{w:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_string()
}

impl GameLayer {
    /// What the container holds and what the player can put in it (not worn or held, not
    /// quest items), each by name (caps first), and the player's carried weight.
    pub fn loot_view(&mut self, container: u32, steal: bool) -> LootView {
        let GameLayer::Running(g, ..) = self else { return LootView { container: Vec::new(), player: Vec::new(), carried: (0.0, 0.0) } };
        let forms = g.world.forms;
        let list = |g: &mut fnv_game::Game<'static>, from: FormId, keep_worn: bool| -> Vec<Row> {
            let Ok(inv) = g.world.inventory_mut(from) else { return Vec::new() };
            let worn = if keep_worn { inv.equipped() } else { Vec::new() };
            let mut rows: Vec<Row> = Vec::new();
            for (id, n) in inv.iter() {
                if n <= 0 || worn.contains(&id) || (keep_worn && forms.is_quest_item(id)) {
                    continue;
                }
                let Some(item) = forms.item(id).filter(|i| !i.non_playable) else { continue };
                if let Some(r) = rows.iter_mut().find(|r| r.id == id.0) {
                    r.count += n;
                    continue;
                }
                let name = forms.get(id).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| g.data.name(id));
                let tab = crate::gameitems::tab_of(item.kind).unwrap_or(3);
                rows.push(Row { id: id.0, name, count: n, tab, weight: item.weight.unwrap_or(0.0), value: item.value.unwrap_or(0) });
            }
            // By name in byte order, as the original sorts [observed: NVForever
            // barter-menu.md §3], caps first.
            rows.sort_by(|a, b| (a.id != CAPS.0).cmp(&(b.id != CAPS.0)).then_with(|| a.name.cmp(&b.name)));
            rows
        };
        // Pockets: what is worn or held stays on the victim [NVForever pickpocket.rs: the
        // equipped items listed only with SetPlayerCanPickpocketEquippedItems].
        let worn_too = steal && g.pickpocket_worn(FormId(container));
        let container_rows = list(g, FormId(container), steal && !worn_too);
        let player_rows = list(g, FormId::PLAYER_REF, true);
        let carried = Self::carried_of(g);
        LootView { container: container_rows, player: player_rows, carried }
    }

    /// The player's carried weight and the most they can carry.
    pub fn carried(&mut self) -> (f32, f32) {
        let GameLayer::Running(g, ..) = self else { return (0.0, 0.0) };
        Self::carried_of(g)
    }

    /// The damage threshold of what the player wears, each piece at its condition, and
    /// their own (the Pip-Boy's ITEMS heading) [NVForever pipboy.md §5].
    pub fn player_dt(&mut self) -> f32 {
        let GameLayer::Running(g, ..) = self else { return 0.0 };
        let Some(d) = crate::gamecombat::data() else { return 0.0 };
        crate::gamecombat::target_armor(g, &d.forms, FormId::PLAYER_REF).0
    }

    /// The player's carried weight and the most they can carry (Carry Weight).
    fn carried_of(g: &mut fnv_game::Game<'static>) -> (f32, f32) {
        let hardcore = g.hardcore();
        let forms = g.world.forms;
        let weight = g.world.inventory_mut(FormId::PLAYER_REF).map(|inv| inv.totals(forms, hardcore).weight as f32).unwrap_or(0.0);
        let most = g.actor_value_now(FormId::PLAYER_REF, fnv_game::actor_values::CARRY_WEIGHT) as f32;
        (weight, most)
    }

    /// The item card's facts of `item` as `owner` holds it.
    pub fn item_facts(&mut self, owner: u32, item: u32) -> Option<ItemFacts> {
        let GameLayer::Running(g, ..) = self else { return None };
        let forms = g.world.forms;
        let it = forms.item(FormId(item))?;
        let mut f = ItemFacts { tab: crate::gameitems::tab_of(it.kind).unwrap_or(3), weight: it.weight.unwrap_or(0.0), value: it.value.unwrap_or(0), ..ItemFacts::default() };
        let rules = crate::gamecombat::data();
        let inv = g.world.inventory_mut(FormId(owner)).ok();
        let condition = inv.as_ref().and_then(|i| i.condition_in_use(FormId(item)));
        match it.kind {
            fnv_sim::forms::ItemKind::Weapon => {
                f.condition = Some(condition.unwrap_or(1.0));
                if let Some(w) = rules.and_then(|d| d.forms.weapons.get(&FormId(item))) {
                    f.damage = Some(w.base_damage as f32 * w.projectile_count.max(1) as f32);
                    f.strength = Some(w.strength_req);
                    let ammo = w.ammo.and_then(|a| match rules.and_then(|d| d.forms.form_lists.get(&a)) {
                        Some(list) => list.first().copied(),
                        None => Some(a),
                    });
                    if let Some(a) = ammo {
                        let name = forms.get(a).and_then(|f| f.name.clone()).unwrap_or_default();
                        let have = g.world.inventory_mut(FormId::PLAYER_REF).map(|i| i.count(a)).unwrap_or(0);
                        if !name.is_empty() {
                            f.ammo = Some((name, have));
                        }
                    }
                }
            }
            fnv_sim::forms::ItemKind::Armor => {
                f.condition = it.health.map(|_| condition.unwrap_or(1.0));
                f.threshold = rules.and_then(|d| d.forms.armor.get(&FormId(item))).map(|a| a.dt).filter(|t| *t > 0.0);
            }
            _ => {}
        }
        Some(f)
    }

    /// Moves `n` of `item` from `from` to `to`; how many moved.
    pub fn loot_move(&mut self, from: u32, to: u32, item: u32, n: i32) -> i32 {
        let GameLayer::Running(g, ..) = self else { return 0 };
        crate::gamecrime::loot_move(g, FormId(from), FormId(to), FormId(item), n)
    }
}

/// Draws the menu: the player's half at the left (its weight carried in the heading),
/// the container's at the right, the picked item's picture and card, the arrow showing
/// where it would go, the buttons, the last message under the menu.
pub fn draw(ui: &mut nvv_render::ui::Ui, art: &nvv_game::hud::HudArt, s: &LootSession, v: &LootView, card: Option<&nvv_game::menus::Card>, chances: &std::collections::HashMap<(usize, u32), i32>) {
    with_menu(ui, s, v, card, chances, |ui, m| nvv_game::menus::draw_item_menu(ui, art, m));
}

/// Hit-tests a front touch `(px, py)` against [`draw`]'s layout.
pub fn touch(ui: &mut nvv_render::ui::Ui, s: &LootSession, v: &LootView, px: f32, py: f32) -> Option<nvv_game::menus::ItemTouch> {
    let empty = std::collections::HashMap::new();
    with_menu(ui, s, v, None, &empty, |ui, m| nvv_game::menus::item_menu_touch(ui, m, px, py))
}

fn with_menu<R>(
    ui: &mut nvv_render::ui::Ui,
    s: &LootSession,
    v: &LootView,
    card: Option<&nvv_game::menus::Card>,
    chances: &std::collections::HashMap<(usize, u32), i32>,
    f: impl FnOnce(&mut nvv_render::ui::Ui, &nvv_game::menus::ItemMenu) -> R,
) -> R {
    use nvv_game::menus::{Flow, Half, ItemMenu, Pad, Row as MRow, CATEGORIES};
    let rows = |side: usize| -> Vec<MRow> {
        v.rows(side, s.cat[side])
            .into_iter()
            .map(|r| {
                let name = match chances.get(&(side, r.id)) {
                    Some(c) if s.steal => format!("{} {c}%", r.name),
                    _ => r.name.clone(),
                };
                MRow { name, count: r.count, ..MRow::default() }
            })
            .collect()
    };
    let (player, container) = (rows(1), rows(0));
    let word = |key: &str, default: &str| -> String {
        let w = ui.string(key).trim().to_string();
        if w.is_empty() || w == key { default.to_string() } else { w }
    };
    let items = word("sInventoryItems", "Items").to_uppercase();
    let title = |side: usize, all: &str| -> String { if s.cat[side] == 0 { all.to_string() } else { CATEGORIES[s.cat[side]].to_uppercase() } };
    let left_title = title(1, &items);
    let right_title = title(0, &s.name);
    let weight = format!("{}   {}/{}", word("sInventoryWeight", "Wg"), v.carried.0.floor() as i32, v.carried.1.round() as i32);
    let picked = if s.side == 0 { container.get(s.sel) } else { player.get(s.sel) };
    let take_all = word("sTakeAll", "Take All");
    let exit = word("sExit", "Exit");
    let m = ItemMenu {
        barter: false,
        left: Half { title: &left_title, figure: &weight, rows: &player, sel: (s.side == 1).then_some(s.sel), scroll: &s.scroll[1] },
        right: Half { title: &right_title, figure: "", rows: &container, sel: (s.side == 0).then_some(s.sel), scroll: &s.scroll[0] },
        focus: if s.side == 1 { 0 } else { 1 },
        card: picked.and(card),
        flow: if picked.is_some() { Flow::Item { to_player: s.side == 0 } } else { Flow::None },
        buttons: [(&take_all, Pad::Square, !v.container.is_empty() && !s.steal), (&exit, Pad::Circle, true)],
        subtitle: &s.msg,
    };
    f(ui, &m)
}
