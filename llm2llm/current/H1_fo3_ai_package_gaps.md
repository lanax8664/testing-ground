# H1 - FO3 AI package types still missing: Flee Not Combat, Use Item At, Use Weapon

Goal: explain what the three missing package types do and what each of their package fields and flags means, so our AI runner can execute them like the original.

Deliver ONE file named `fo3_ai_package_gaps.txt`, one row per field or flag, fields separated by `|`:
`package_type | field_or_flag | meaning (max 14 words) | effect_on_runtime (max 14 words) | source_url`

Rules: public docs only (GECK wiki Package pages, UESP, xEdit fopdoc); one source URL per row; no game text; never invent field names, numbers or IDs (use only the names below); unknown: leave meaning empty and write `?: reason` in the source field; empty file with a reason is allowed. Existing file with the other 13 types: newvitas/data/fo3/ai_packages.txt (same style).

Real data (decoded by us from Fallout3.esm + 5 DLC with `fnvtool ai`): type_code 10 = Flee Not Combat (9 packages, engine runtime code 18), 8 = Use Item At (56, runtime 16), 16 = Use Weapon (116, runtime 33).
General flags seen per type (name: number of packages):
```
Flee Not Combat: Always Run 5, Continue During Combat 3, Defensive Combat 1, Must Reach Location 1, No Combat Alert 1, Skip Fallout Behavior 3, Weapon Drawn 1, Weapons Unequipped 1
Use Item At: Always Run 13, Continue During Combat 11, Continue If PC Near 23, Defensive Combat 2, Head-Tracking Off 11, Must Complete 24, Must Reach Location 12, No Combat Alert 12, No Idle Anims 1, No Warn/Attack Behavior 1, Once Per Day 4, Pretend In Combat 5, Skip Fallout Behavior 37, Unlock Doors At Location 1, Unlock Doors At Package End 1, Unlock Doors At Package Start 1, Weapon Drawn 1, Weapons Unequipped 1
Use Weapon: Allow Swimming 3, Always Run 18, Always Sneak 10, Continue During Combat 25, Continue If PC Near 4, Head-Tracking Off 12, Must Complete 53, Must Reach Location 6, No Combat Alert 15, No Idle Anims 1, Once Per Day 10, Skip Fallout Behavior 82, Weapon Drawn 112
```
Target kinds: Flee: Specific Reference 6 (target is the thing to flee from, e.g. PlayerRef); Use Item At: object type Furniture (11) or none; Use Weapon: weapon object type "Weapons: None" 41, "Weapons: Any" 15, "Weapons: Ranged" 2, "Weapons: Melee" 5, or one weapon base (Object ID).
Use Weapon data block fields: always_hit, do_no_damage, crouch_to_reload, hold_fire_when_blocked, volley_fire, repeat_fire, bursts, shots_per_volley [min,max], pause_between_volleys [min,max] seconds. Example values: MQ11SniperALTFiringPKG (0x000762F4 family) always_hit=false do_no_damage=true repeat_fire=true bursts=1 shots_per_volley=[1,1] pause=[1.0,5.0], target WeapSniperRifle; RaiderRaceStarterUseWeap01 (0x000533A8) always_hit=true volley_fire=true pause=[1.0,2.0], target Weap32CaliberPistol.
Example packages: Flee: CG04ButchFlee 0x0002A331, MQ04ResidentFleeFromSlasher 0x0004DDC4, FFEU09MelFlee 0x00058A13. Use Item At: CG03DadSit 0x000210F1, Vault101StanleyDEMOSitChair 0x0002160F, MQ04DithersSitInChair9x4 0x0002CBE3. Use Weapon: MQ11SniperFiringPKG 0x0006025F, MQ11SniperALTFiringPKG03 0x0004C68F.

Template (2 rows; the first facts are from the data, the rest is the format):
```
Use Weapon | pause_between_volleys | (helper fills) | (helper fills) | (helper fills)
Flee Not Combat | Always Run | (helper fills) | (helper fills) | (helper fills)
```
Rows wanted: one per type summary (field `*`), then every flag above that is meaningful for that type, then every Use Weapon data field.
