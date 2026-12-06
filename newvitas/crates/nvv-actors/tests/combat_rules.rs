//! The combat rules `--weapons` writes read back on the Vita's side (serde) and give the
//! documented damage. Skipped without the cooked folder.

use fnv_combat::damage::{self, Attacker, HitInput, HitPart, Target};
use fnv_combat::data::{ArmorStats, WeaponStats};
use fnv_combat::tuning::{CombatTuning, Rules};
use fnv_sim::FormId;

#[test]
fn cooked_rules_read_and_deal_the_formula() {
    let dir = std::path::Path::new("cooked/combat");
    if !dir.exists() {
        return;
    }
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("rules.json")).unwrap()).unwrap();
    let rules: Rules = serde_json::from_value(v["rules"].clone()).unwrap();
    let tuning: CombatTuning = serde_json::from_value(v["tuning"].clone()).unwrap();
    let mut weapons = std::collections::HashMap::new();
    for l in std::fs::read_to_string(dir.join("weapons.jsonl")).unwrap().lines() {
        let (id, j) = l.split_once(' ').unwrap();
        let w: WeaponStats = serde_json::from_str(j).unwrap_or_else(|e| panic!("{id}: {e}"));
        weapons.insert(u32::from_str_radix(id, 16).unwrap(), w);
    }
    let mut forms = fnv_combat::CombatForms::default();
    for l in std::fs::read_to_string(dir.join("armor.jsonl")).unwrap().lines() {
        let (id, j) = l.split_once(' ').unwrap();
        let a: ArmorStats = serde_json::from_str(j).unwrap_or_else(|e| panic!("{id}: {e}"));
        forms.armor.insert(FormId(u32::from_str_radix(id, 16).unwrap()), a);
    }
    let w = &weapons[&0x0000434F];
    let a = Attacker { skill: 15.0, strength: 5.0, luck: 5.0, ..Attacker::default() };
    let h = HitInput { weapon: w, projectiles: 1, condition: 1.0, ammo_effects: &[], part: HitPart::default(), power: 1.0 };
    let out = damage::hit(&rules, &tuning, &h, &a, &Target::default(), &damage::NoPerks, &damage::NoPerks, 0.99);
    assert!((out.dealt - 22.0 * 0.575).abs() < 0.01, "{out:?}");
    let worn = forms.worn_armor([FormId(0x0006B464)]);
    println!("leather armour worn {:?}: DT/DR {:?}", worn, forms.armor_values_worn(&worn.iter().map(|x| (*x, 1.0)).collect::<Vec<_>>()));
    let s = fnv_combat::spread::Stance { skill: 15.0, strength: 5.0, aiming_move_divisor: 1.0, ..Default::default() };
    let hip = fnv_combat::spread::cone_deg(fnv_combat::spread::actor_spread(&rules, &tuning, w, &s), 0.0, w, &[]);
    let aimed = fnv_combat::spread::cone_deg(fnv_combat::spread::actor_spread(&rules, &tuning, w, &fnv_combat::spread::Stance { aiming: true, ..s.clone() }), 0.0, w, &[]);
    println!("10mm at Guns 15: hip cone {hip:.2}, aimed {aimed:.2} degrees; {} weapons", weapons.len());
    assert!(hip > aimed && hip < 10.0);
}
