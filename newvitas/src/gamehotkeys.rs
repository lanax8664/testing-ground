//! The hotkeys menu's side of NVForever's game: the player's eight hotkeys are its own
//! table (`OtherState::hotkeys`, SetHotkeyItem's and GetHotkeyItem's), saved with its game
//! (`GameSnapshot::hotkeys`); which items can go in a key and each one's type icon.

use crate::gamelayer::GameLayer;
use fnv_sim::forms::ItemKind;
use fnv_sim::FormId;
use nvv_game::hotkeys::{Icon, PickRow, SLOTS};

/// The actor value codes of the weapons' skills [documented: NVForever `WeaponTraits::skill`,
/// "Barter 32 … Unarmed 45"].
const BIG_GUNS: u16 = 33;
const ENERGY_WEAPONS: u16 = 34;
const EXPLOSIVES: u16 = 35;
const MELEE_WEAPONS: u16 = 38;
const UNARMED: u16 = 45;

/// ARMO biped slots [documented: xEdit wbBMDT]: head, hair, headband, hat, eyeglasses,
/// mask; upper body; left and right hand.
const HEAD_SLOTS: u32 = 1 | 1 << 1 | 1 << 9 | 1 << 10 | 1 << 11 | 1 << 14;
const UPPER_BODY: u32 = 1 << 2;
const HAND_SLOTS: u32 = 1 << 3 | 1 << 4;

/// ALCH ETYP codes [documented: NVForever `IngestibleDef::equip_type`].
const ETYP_STIMPAK: i64 = 11;
const ETYP_FOOD: i64 = 12;
const ETYP_ALCOHOL: i64 = 13;

impl GameLayer {
    /// The player's hotkeys 1-8 as the game keeps them (None while it is not running).
    pub fn hotkeys(&self) -> Option<[Option<u32>; SLOTS]> {
        let GameLayer::Running(g, ..) = self else { return None };
        Some(g.other.hotkeys.map(|k| k.map(|f| f.0)))
    }

    /// Writes the hotkeys into the game's table (saved with its game, read by scripts).
    pub fn set_hotkeys(&mut self, keys: &[Option<u32>; SLOTS]) {
        if let GameLayer::Running(g, ..) = self {
            g.other.hotkeys = keys.map(|k| k.map(FormId));
        }
    }

    /// Whether an item can go in a hotkey: a playable weapon, apparel, aid item or book
    /// [documented: NVForever fos_convert keeps the original's hotkeys of these kinds].
    pub fn hotkeyable(&self, id: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.world.forms.item(FormId(id)).is_some_and(|i| !i.non_playable && matches!(i.kind, ItemKind::Weapon | ItemKind::Armor | ItemKind::Aid | ItemKind::Book))
    }

    /// An item's hotkey type icon [hypothesis: the original picks it from the item's equip
    /// type: a weapon's skill (an explosive placed as a mine, thrown, else launched), the
    /// apparel's body slots, the aid item's equip type].
    pub fn hotkey_icon(&self, id: u32) -> Icon {
        let GameLayer::Running(g, ..) = self else { return Icon::None };
        let item = FormId(id);
        let Some(def) = g.world.forms.item(item) else { return Icon::None };
        let edid = g.world.forms.get(item).and_then(|f| f.edid.clone()).unwrap_or_default().to_ascii_lowercase();
        match def.kind {
            ItemKind::Weapon => match def.weapon_traits.and_then(|t| t.skill) {
                Some(BIG_GUNS) => Icon::BigGuns,
                Some(ENERGY_WEAPONS) => Icon::EnergyWeapons,
                Some(MELEE_WEAPONS) => Icon::MeleeWeapons,
                Some(UNARMED) => Icon::UnarmedWeapons,
                Some(EXPLOSIVES) if edid.contains("mine") => Icon::Mine,
                Some(EXPLOSIVES) if edid.contains("launcher") || edid.contains("fatman") || edid.contains("rifle") => Icon::BigGuns,
                Some(EXPLOSIVES) => Icon::ThrowWeapons,
                _ => Icon::SmallGuns,
            },
            ItemKind::Armor => {
                let slots = def.slots.unwrap_or(0);
                if slots & UPPER_BODY == 0 && slots & HEAD_SLOTS != 0 {
                    Icon::HeadWear
                } else if slots & UPPER_BODY == 0 && slots & HAND_SLOTS != 0 {
                    Icon::HandWear
                } else {
                    Icon::BodyWear
                }
            }
            ItemKind::Aid => {
                if edid.contains("doctorsbag") {
                    return Icon::SurgeryKit;
                }
                if edid.contains("repairkit") {
                    return Icon::RepairKit;
                }
                match g.data.ingestibles.get(&item).map(|i| i.equip_type) {
                    Some(ETYP_STIMPAK) => Icon::Stimpack,
                    Some(ETYP_FOOD) => Icon::Food,
                    Some(ETYP_ALCOHOL) => Icon::Alcohol,
                    _ => Icon::Chems,
                }
            }
            ItemKind::Book => Icon::Books,
            _ => Icon::None,
        }
    }

    /// What the player carries that can go in a key, for the menu's list: weapons, apparel,
    /// aid, then books, each by name; `keys` marks the ones already in a key.
    pub fn hotkey_candidates(&self, keys: &[Option<u32>; SLOTS]) -> Vec<PickRow> {
        let mut rows: Vec<(usize, PickRow)> = self
            .inventory()
            .into_iter()
            .filter(|it| self.hotkeyable(it.id))
            .map(|it| {
                let key = keys.iter().position(|k| *k == Some(it.id));
                (it.tab, PickRow { id: it.id, icon: self.hotkey_icon(it.id), name: it.name, count: it.count, key })
            })
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
        rows.into_iter().map(|(_, r)| r).collect()
    }
}
