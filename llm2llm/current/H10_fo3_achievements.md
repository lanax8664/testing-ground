# H10 - FO3 achievements: what each AddAchievement id means

Goal: map every achievement id the game scripts award to its meaning, so our runner can log, test and later surface achievements (the console build has none; we only need the trigger rules).

Deliver ONE file named `fo3_achievements.txt`, one row per achievement id, fields separated by `|`:
`id | trigger (max 12 words) | quest_or_script_edid_from_the_data (empty if none) | source_url`

Rules: public docs only (Steam/Xbox achievement lists on UESP, Fallout wiki, Steam community pages); one source URL per row; no game text beyond the public achievement title; never invent numbers; unknown: leave the trigger empty and write `?: reason` in the source field; partial is fine; empty file with a reason is allowed. Do not guess which id maps to which list entry unless the source shows the order.

Real data: `AddAchievement <id>` calls in quest-stage result scripts of Fallout3.esm and the 5 add-ons (decoded by us; quest edid, stage, id). Ids that no quest stage awards (set by object/NPC scripts or not at all; give their trigger if the docs show the id order): 20, 31-50, 58, 62-64, 68, 72 and up.
```
1 | CG02 st10
2 | CG03 st80
3 | CG04 st200
4 | MQ01 st175, MQ01 st200
5 | MQ02 st200
6 | MQ03 st200
7 | MQ04 st200
8 | MQ05 st200
9 | MQ06 st200
10 | MQ07 st200
11 | MQ08 st200
12 | MQ09 st200
13 | MS02 st210
14 | MS01 st50, MS03 st200
15 | MS02 st200
16 | MS03 st215, MS03 st225, MS03 st250
17 | MS04 st100
18 | MS05 st100
19 | MS06 st100, MS06 st110
21 | MS09 st100
22 | MS10 st100
23 | MS11 st200, MS11 st200, MS11 st210, MS11 st210
24 | MS12 st200
25 | MS13 st200
26 | MS14 st100
27 | MS15 st100
28 | MS16 st210, MS16 st230, MS16 st240
29 | MS17 st100, MS17 st150
30 | MS18 st100
51 | DLC02OA1 st200
52 | DLC02OA2 st200
53 | DLC02OA3 st200
54 | DLC02OA4 st200
55 | DLC01Quest01 st200
56 | DLC01Quest02 st200
57 | DLC01Quest03 st200, DLC01Quest03 st205
59 | DLC03BS1 st200
60 | DLC03BS2 st200
61 | DLC03BS3 st200
65 | DLC04MQ01 st200
66 | DLC04MQ02 st200
67 | DLC04MQ05a st200, DLC04MQ05a st201, DLC04MQ05b st200, DLC04MQ05b st201
69 | DLC05MZ1 st200
70 | DLC05MZ2 st200
71 | DLC05MZ3 st200
```
Template (2 rows; the quest links are real, the rest is the format):
```
51 | (helper fills) | DLC02OA1 st200 | (helper fills)
2 | (helper fills) | CG03 st80 | (helper fills)
```
