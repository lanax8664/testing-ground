//! Weapon mods from the Pip-Boy (NVForever docs/spec-notes/weapon-mods.md; the figures are
//! `fnv_combat::data::WeaponStats::modded`): a weapon with mod slots lists the mods on it
//! and the carried mods that fit a free slot; attaching one uses the item up and puts the
//! slot's flag on the weapon's unit (`Extra::mods`, kept in the game's save), removing one
//! gives the item back [NVForever item_mod.rs: the owner's rule].

use crate::gamelayer::GameLayer;
use fnv_combat::data::mod_flag;
use fnv_sim::FormId;

/// A mod the weapon can take or has: its item, slot, name, how many are carried, whether
/// it is on, what it does.
#[derive(Clone, Debug)]
pub struct ModChoice {
    pub item: u32,
    pub slot: u8,
    pub name: String,
    pub count: i32,
    pub attached: bool,
    pub effect: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ModView {
    pub weapon: u32,
    pub name: String,
    pub choices: Vec<ModChoice>,
}

/// A mod's effect in words [NVForever item_mod.rs `effect_text`: its own words].
fn effect_text(effect: Option<&str>, a: f32) -> Option<String> {
    let n = |v: f32| {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    Some(match effect? {
        "Increase Weapon Damage" => format!("Damage + {}", n(a)),
        "Increase Clip Capacity" => format!("Ammunition capacity + {}", n(a)),
        "Decrease Spread" => format!("Spread - {}", n(a)),
        "Decrease Weight" => format!("Weight - {}", n(a)),
        "Increase Max. Condition" => format!("Maximum condition + {}", n(a)),
        "Increase Rate of Fire" => format!("Rate of fire + {}%", n(a * 100.0)),
        "Increase Zoom" => "Zoom increased".to_string(),
        "Split Beam" => format!("Beams + {}", n(a)),
        "Silence" | "Suppressor" => "Silenced".to_string(),
        "Increase Projectile Speed" => format!("Projectile speed x {}", n(a)),
        "Regenerate Ammo (shots)" => "Every fourth shot is free".to_string(),
        "Regenerate Ammo (seconds)" => format!("Recharge time + {} s", n(a)),
        _ => return None,
    })
}

impl GameLayer {
    /// The unit of `weapon` the menu mods: the one worn or held, else the first carried.
    fn mod_unit(inv: &fnv_sim::inventory::Inventory, weapon: FormId) -> Option<fnv_sim::inventory::Extra> {
        let groups: Vec<(fnv_sim::inventory::Extra, i32)> = inv.groups().filter(|(id, _, n)| *id == weapon && *n > 0).map(|(_, e, n)| (e, n)).collect();
        groups.iter().find(|(e, _)| e.equipped).or_else(|| groups.first()).map(|(e, _)| *e)
    }

    /// What `weapon` (carried) can take and has; None for a weapon without mod slots.
    pub fn mod_view(&mut self, weapon: u32) -> Option<ModView> {
        let cd = crate::gamecombat::data()?;
        let w = cd.forms.weapons.get(&FormId(weapon))?;
        if !w.mods.iter().any(|m| m.item.is_some() && mod_flag(m.slot) != 0) {
            return None;
        }
        let GameLayer::Running(g, ..) = self else { return None };
        let forms = g.world.forms;
        let inv = g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref())?;
        let unit = Self::mod_unit(inv, FormId(weapon))?;
        let name_of = |id: FormId| forms.get(id).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| g.data.name(id));
        let mut choices: Vec<ModChoice> = w
            .mods
            .iter()
            .filter(|m| mod_flag(m.slot) != 0)
            .filter_map(|m| {
                let id = m.item?;
                let count = inv.count(id);
                let attached = unit.mods & mod_flag(m.slot) != 0;
                (attached || count > 0).then(|| ModChoice { item: id.0, slot: m.slot, name: name_of(id), count, attached, effect: effect_text(m.effect.as_deref(), m.value_a) })
            })
            .collect();
        choices.sort_by(|a, b| a.name.cmp(&b.name).then(a.slot.cmp(&b.slot)));
        Some(ModView { weapon, name: name_of(FormId(weapon)), choices })
    }

    /// Attaches mod `item` to `weapon` (one used up), or removes it when it is on (one given
    /// back). The line to show.
    pub fn mod_toggle(&mut self, weapon: u32, item: u32) -> Option<String> {
        let cd = crate::gamecombat::data()?;
        let w = cd.forms.weapons.get(&FormId(weapon))?;
        let slot = w.mod_slot(FormId(item))?.slot;
        let flag = mod_flag(slot);
        let GameLayer::Running(g, ..) = self else { return None };
        let forms = g.world.forms;
        let name = forms.get(FormId(item)).and_then(|f| f.name.clone()).unwrap_or_else(|| g.data.name(FormId(item)));
        let inv = g.world.inventory_mut(FormId::PLAYER_REF).ok()?;
        let unit = Self::mod_unit(inv, FormId(weapon))?;
        if unit.mods & flag != 0 {
            if !inv.set_mods_one(FormId(weapon), unit, unit.mods & !flag) {
                return None;
            }
            inv.add(FormId(item), 1);
            Some(format!("{name} removed"))
        } else {
            if inv.count(FormId(item)) < 1 || !inv.set_mods_one(FormId(weapon), unit, unit.mods | flag) {
                return None;
            }
            inv.remove(FormId(item), 1);
            Some(format!("{name} attached"))
        }
    }

    /// The mods on the unit of `weapon` the player holds (or carries first).
    pub fn weapon_mods_on(&self, weapon: u32) -> u8 {
        let GameLayer::Running(g, ..) = self else { return 0 };
        let Some(inv) = g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()) else { return 0 };
        Self::mod_unit(inv, FormId(weapon)).map_or(0, |u| u.mods)
    }

    /// The held weapon's magazine with its mods on (Extended Magazines), when the rules
    /// have the weapon.
    pub fn modded_clip(&self, weapon: u32) -> Option<u32> {
        let cd = crate::gamecombat::data()?;
        let w = cd.forms.weapons.get(&FormId(weapon))?;
        let flags = self.weapon_mods_on(weapon);
        (flags != 0).then(|| w.modded(flags).clip_size).filter(|c| *c > 0)
    }
}
