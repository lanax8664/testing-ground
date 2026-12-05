//! Allocation-free combat primitives for the first hitscan step.
//! The gameplay hook is intentionally separate until this commit has an
//! equipped-weapon/clip state and initialized mutable NPC actor values.

use crate::pick::{PickHit, PickTable, PICK_KIND_ACTOR};
use game::actor_values::{ActorValueLayers, AV_HEALTH};
use game::inventory::Inventory;
use game::items::WeaponInfo;

/// Return the nearest actor OBB hit, ignoring non-actor pick boxes.
pub(crate) fn hitscan_actor(
    table: &PickTable,
    origin: [f32; 3],
    direction: [f32; 3],
    max_distance: f32,
) -> Option<PickHit> {
    table.raycast_where(origin, direction, max_distance, |kind, _| kind == PICK_KIND_ACTOR)
}

/// Normal gun damage before target DR/DT, critical, sneak, perk, and ammo modifiers.
/// New Vegas' GECK formula uses `fDamageSkillBase + fDamageSkillMult * skill / 100`
/// and scales by `fDamageWeaponMult`. The gun-condition GMST pair is unused in FNV.
pub(crate) fn gun_damage(
    base_damage: i16,
    skill_value: f32,
    skill_base: f32,
    skill_mult: f32,
    weapon_mult: f32,
) -> Option<f32> {
    if base_damage <= 0
        || !skill_value.is_finite()
        || !skill_base.is_finite()
        || !skill_mult.is_finite()
        || !weapon_mult.is_finite()
    {
        return None;
    }
    let skill_bonus = skill_base + skill_mult * (skill_value / 100.0);
    let damage = base_damage as f32 * skill_bonus * weapon_mult;
    if !damage.is_finite() { return None; }
    Some(damage.max(0.0))
}

/// Apply direct health damage to an already initialized actor-value set.
/// Returns the resulting current Health value.
pub(crate) fn damage_health(layers: &mut ActorValueLayers, amount: f32) -> Option<f32> {
    if !amount.is_finite() || amount <= 0.0 || !health_is_initialized(layers) {
        return None;
    }
    if !layers.damage_actor_value(AV_HEALTH, amount) {
        return None;
    }
    layers.current_value(AV_HEALTH)
}
/// An empty host reference also reads as zero Health. Do not interpret that
/// default as an actor death until record-derived Health has been installed.
pub(crate) fn health_is_initialized(layers: &ActorValueLayers) -> bool {
    layers.base_value(AV_HEALTH)
        .is_some_and(|health| health.is_finite() && health > 0.0)
}
pub(crate) fn health_is_depleted(layers: &ActorValueLayers) -> bool {
    health_is_initialized(layers)
        && layers.current_value(AV_HEALTH)
            .is_some_and(|health| health.is_finite() && health <= 0.0)
}
/// Apply combat damage to a placed GameState reference and commit the engine's
/// one-shot death transition as soon as Health reaches zero.
pub(crate) fn damage_reference_health(
    state: &mut game::host::GameState<'_, '_>,
    reference_form_id: u32,
    amount: f32,
) -> Result<Option<(f32, bool)>, game::vm::VmError> {
    let health = {
        let Some(reference) = state.reference_mut(reference_form_id) else {
            return Err(game::vm::VmError::HostRejected);
        };
        if !health_is_initialized(&reference.actor_value_layers) {
            return Ok(None);
        }
        let Some(health) = damage_health(&mut reference.actor_value_layers, amount) else {
            return Ok(None);
        };
        reference.actor_values[AV_HEALTH] = health;
        health
    };
    let newly_dead = if health <= 0.0 {
        state.mark_reference_dead_if_health_depleted(reference_form_id)?
    } else {
        false
    };
    Ok(Some((health, newly_dead)))
}
/// A session-local loaded clip. Loading removes the clip's rounds from the
/// reserve stack; unloading returns only the rounds that were not fired.
/// Call this only after the selected catalog entry has been verified as WEAP.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EquippedWeapon {
    pub(crate) form_id: u32,
    ammo_form_id: u32,
    ammo_use: u8,
    clip_rounds: u8,
    ammo_unit_weight: f32,
    ammo_unit_value: i32,
}

impl EquippedWeapon {
    pub(crate) fn load_clip(
        inventory: &mut Inventory,
        form_id: u32,
        weapon: WeaponInfo,
    ) -> Option<Self> {
        if form_id == 0 || weapon.clip_size == 0 || weapon.ammo_use == 0 || weapon.ammo_form_id == 0 {
            return None;
        }
        let slot_count = inventory.slot_count.min(inventory.slots.len());
        let ammo_slot = inventory.slots[..slot_count]
            .iter()
            .find(|slot| slot.item_id == weapon.ammo_form_id && slot.count > 0)
            .copied()?;
        let rounds = (ammo_slot.count / i32::from(weapon.ammo_use))
            .min(i32::from(weapon.clip_size));
        if rounds <= 0 {
            return None;
        }
        let ammo_to_load = rounds.checked_mul(i32::from(weapon.ammo_use))?;
        if !inventory.remove_item(weapon.ammo_form_id, ammo_to_load) {
            return None;
        }
        Some(Self {
            form_id,
            ammo_form_id: weapon.ammo_form_id,
            ammo_use: weapon.ammo_use,
            clip_rounds: rounds as u8,
            ammo_unit_weight: ammo_slot.unit_weight,
            ammo_unit_value: ammo_slot.unit_value,
        })
    }

    pub(crate) fn rounds_remaining(&self) -> u8 {
        self.clip_rounds
    }

    /// Consume exactly one loaded shot. Reserve ammo is not touched here.
    pub(crate) fn consume_round(&mut self) -> bool {
        if self.clip_rounds == 0 {
            return false;
        }
        self.clip_rounds -= 1;
        true
    }

    /// Return unfired rounds to the reserve stack. On inventory-capacity
    /// failure the loaded clip is left untouched, so the caller can retry.
    pub(crate) fn unload(&mut self, inventory: &mut Inventory) -> bool {
        if self.clip_rounds == 0 {
            return true;
        }
        let units = i32::from(self.clip_rounds) * i32::from(self.ammo_use);
        if !inventory.add_item(self.ammo_form_id, units, self.ammo_unit_weight, self.ammo_unit_value) {
            return false;
        }
        self.clip_rounds = 0;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use game::actor_values::ACTOR_VALUE_COUNT;

    fn push_actor_box(out: &mut Vec<u8>, index: u32, x: f32) {
        out.push(PICK_KIND_ACTOR);
        out.extend_from_slice(&index.to_le_bytes());
        for value in [x, 0.0, 0.0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        for axis in [
            [1.0f32, 0.0, 0.0],
            [0.0f32, 1.0, 0.0],
            [0.0f32, 0.0, 1.0],
        ] {
            for value in axis {
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
    }

    fn pick_fixture() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"PCK1");
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&53u16.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        push_actor_box(&mut out, 41, 12.0);
        push_actor_box(&mut out, 42, 20.0);
        out
    }

    #[test]
    fn gun_damage_uses_weapon_skill_and_weapon_multiplier() {
        let damage = gun_damage(20, 50.0, 0.5, 0.5, 1.0).unwrap();
        assert!((damage - 15.0).abs() < 0.0001);
        let damage = gun_damage(20, 100.0, 0.5, 0.5, 1.25).unwrap();
        assert!((damage - 25.0).abs() < 0.0001);
        assert!(gun_damage(0, 100.0, 0.5, 0.5, 1.0).is_none());
    }

    #[test]
    fn hitscan_returns_nearest_actor_box() {
        let table = PickTable::parse(&pick_fixture()).unwrap();
        let hit = hitscan_actor(&table, [0.0; 3], [1.0, 0.0, 0.0], 100.0).unwrap();
        assert_eq!(hit.kind, PICK_KIND_ACTOR);
        assert_eq!(hit.index, 41);
        assert!((hit.distance - 11.0).abs() < 0.0001);
    }
    #[test]
    fn health_damage_updates_actor_value_layers() {
        let mut base = [0.0f32; ACTOR_VALUE_COUNT];
        base[AV_HEALTH] = 100.0;
        let mut layers = ActorValueLayers::from_base_values(&base);
        assert_eq!(damage_health(&mut layers, 15.0), Some(85.0));
        assert_eq!(layers.current_value(AV_HEALTH), Some(85.0));
    }
    #[test]
    fn empty_actor_value_state_is_not_mistaken_for_depleted_health() {
        let layers = ActorValueLayers::empty();
        assert!(!health_is_initialized(&layers));
        assert!(!health_is_depleted(&layers));
    }
    #[test]
    fn combat_damage_marks_game_reference_dead_once() {
        let ct1 = *b"CT1\0\x02\0\0\0\0\0\0\0\0\0\0\0";
        let table = game::params::CommandTable::parse(&ct1).unwrap();
        let mut evaluator = game::params::ImmediateOperandEvaluator;
        let mut state = game::host::GameState::new(table, 0x14, &mut evaluator);
        let reference_id = 0x0100_1234;
        let base_form_id = 0x0100_5678;
        assert!(state.register_reference(
            reference_id,
            base_form_id,
            1,
            game::host::Vec3::new(1.0, 2.0, 3.0),
        ));
        let mut base_values = [0.0f32; ACTOR_VALUE_COUNT];
        base_values[AV_HEALTH] = 10.0;
        assert!(state.install_actor_base_values(reference_id, base_form_id, &base_values));
        assert_eq!(
            damage_reference_health(&mut state, reference_id, 10.0).unwrap(),
            Some((0.0, true)),
        );
        assert!(state.dead_reference(reference_id).is_some());
        assert_eq!(state.actor_base_dead_count(base_form_id), 1);
        assert_eq!(
            damage_reference_health(&mut state, reference_id, 1.0).unwrap(),
            Some((0.0, false)),
        );
        assert_eq!(state.actor_base_dead_count(base_form_id), 1);
    }
    #[test]
    fn loaded_clip_consumes_reserve_and_unload_returns_only_unfired_rounds() {
        let ammo_id = 0x0100_1000;
        let mut inventory = Inventory::new();
        assert!(inventory.add_item(ammo_id, 13, 0.02, 1));
        let weapon = WeaponInfo {
            clip_size: 6,
            ammo_use: 2,
            ammo_form_id: ammo_id,
            ..WeaponInfo::default()
        };
        let mut equipped = EquippedWeapon::load_clip(&mut inventory, 0x0100_2000, weapon).unwrap();
        assert_eq!(equipped.rounds_remaining(), 6);
        assert_eq!(inventory.count_of(ammo_id), 1);
        assert!(equipped.consume_round());
        assert_eq!(equipped.rounds_remaining(), 5);
        assert!(equipped.unload(&mut inventory));
        assert_eq!(inventory.count_of(ammo_id), 11);
        assert_eq!(equipped.rounds_remaining(), 0);
        assert!(!equipped.consume_round());
    }

    #[test]
    fn clip_load_rejects_missing_ammo_without_mutating_inventory() {
        let ammo_id = 0x0100_1000;
        let mut inventory = Inventory::new();
        assert!(inventory.add_item(ammo_id, 1, 0.02, 1));
        let weapon = WeaponInfo {
            clip_size: 6,
            ammo_use: 2,
            ammo_form_id: ammo_id,
            ..WeaponInfo::default()
        };
        assert!(EquippedWeapon::load_clip(&mut inventory, 0x0100_2000, weapon).is_none());
        assert_eq!(inventory.count_of(ammo_id), 1);
    }
}
