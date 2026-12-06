//! c-267: moved from main.rs in the cleanup pass (no behaviour change).
#![allow(unused_imports)]
use super::*;

pub(crate) fn ini_f32_in_section(text: &str, section: &str, key: &str) -> Option<f32> {
    let mut current_section = "";
    for raw_line in text.lines() {
        let line = raw_line.split(';').next().unwrap_or("").trim();
        if line.is_empty() { continue; }
        if line.starts_with('[') && line.ends_with(']') {
            current_section = &line[1..line.len() - 1];
            continue;
        }
        if !current_section.eq_ignore_ascii_case(section) { continue; }
        let Some((name, value)) = line.split_once('=') else { continue; };
        if name.trim().eq_ignore_ascii_case(key) {
            return value.trim().parse::<f32>().ok();
        }
    }
    None
}
// ---------------------------------------------------------------------------
// Opening sidecars (.items, .dialogue, quests.qst) + look-at + world adapter
// ---------------------------------------------------------------------------
pub(crate) const CHUNK_ITEM: u8 = 4;
pub(crate) const LOOK_MAX_DIST: f32 = 160.0;
pub(crate) const LOOK_COS_20_DEG: f32 = 0.9396926; // cos(20 deg)

#[derive(Clone, Debug)]
pub(crate) struct PlacedItem {
    pub(crate) form_id: u32,
    pub(crate) base_fid: u32,
    pub(crate) kind_code: u8,
    pub(crate) pos: [f32; 3],
    pub(crate) value: i32,
    pub(crate) weight: f32,
    pub(crate) name: String,
    pub(crate) picked: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct NpcTarget {
    pub(crate) form_id: u32,
    pub(crate) pos: [f32; 3],
    pub(crate) edid: String,
    pub(crate) name: String,
    pub(crate) actor_index: Option<usize>,
    pub(crate) pick_initial_position: [f32; 3],
    pub(crate) pick_current_position: [f32; 3],
    pub(crate) pick_initial_rotation: [f32; 3],
    pub(crate) pick_current_rotation: [f32; 3],
    pub(crate) pick_transform_valid: bool,
}
/// Parse one NPC sidecar row. NPCS2 stores `EDID x y z<TAB>display name`;
/// legacy rows contain only `EDID x y z` and use the EDID as the display name.
pub(crate) fn parse_npc_sidecar_line(line: &str, version2: bool) -> Option<(String, String, [f32; 3])> {
    let (coordinates, display_name) = if version2 {
        line.split_once('\t').unwrap_or((line, ""))
    } else {
        (line, "")
    };
    let mut fields = coordinates.split_whitespace();
    let edid = fields.next()?;
    let x = fields.next()?.parse::<f32>().ok()?;
    let y = fields.next()?.parse::<f32>().ok()?;
    let z = fields.next()?.parse::<f32>().ok()?;
    let name = if version2 && !display_name.trim().is_empty() {
        display_name.trim().to_owned()
    } else {
        edid.to_owned()
    };
    Some((edid.to_owned(), name, [x, y, z]))
}
/// c-076: `<cell>.npcs` → current-cell talk targets; accepts NPCS2 and legacy rows.
/// DLG1 is checked for existence here, but parsed only when the player starts talking.
pub(crate) fn load_cell_npcs(cell_name: &str) -> Vec<NpcTarget> {
    let mut out = Vec::new();
    let Ok(txt) = cells::read_string(&cells::cell_dir(DATA_DIR, &cell_name).join(format!("{cell_name}.npcs"))) else { return out };
    let mut lines = txt.lines();
    let version2 = lines.next() == Some("NPCS2");
    if !version2 { lines = txt.lines(); }
    for line in lines {
        let Some((edid, name, [x, y, z])) = parse_npc_sidecar_line(line, version2) else { continue };
        if !cells::file_exists(&Path::new(DATA_DIR).join(format!("{edid}.dialogue"))) { // c-309: archive-aware (cells.<part>.vca)
            log_line(&format!("npc {edid}: no dialogue"));
            continue;
        }
        out.push(NpcTarget {
            form_id: 0,
            pos: [x, y, z + 90.0],
            edid,
            name,
            actor_index: None,
            pick_initial_position: [x, y, z],
            pick_current_position: [x, y, z],
            pick_initial_rotation: [0.0; 3],
            pick_current_rotation: [0.0; 3],
            pick_transform_valid: false,
        });
    }
    out
}
#[cfg(test)]
mod npc_sidecar_tests {
    use super::parse_npc_sidecar_line;

    #[test]
    fn npcs2_keeps_dialogue_edid_separate_from_display_name() {
        let (edid, name, pos) = parse_npc_sidecar_line("GSChet 1.0 2.0 3.0\tChet of Goodsprings", true).unwrap();
        assert_eq!(edid, "GSChet");
        assert_eq!(name, "Chet of Goodsprings");
        assert_eq!(pos, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn legacy_npcs_rows_keep_using_the_edid_for_display() {
        let (edid, name, pos) = parse_npc_sidecar_line("GSChet 1.0 2.0 3.0", false).unwrap();
        assert_eq!(edid, "GSChet");
        assert_eq!(name, "GSChet");
        assert_eq!(pos, [1.0, 2.0, 3.0]);
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum LookTarget<'a> {
    Item(usize),
    Container(usize),
    Npc(usize),
    Door(&'a cells::Door),
    /// c-298: scripted activator (`Begin OnActivate`), from the pick cache's `.acti` rows.
    Activator(&'a pick::Activator),
}
/// c-355: the player's chosen race/sex (RaceSexMenu); 0 = not chosen yet (base NPC_ data answers).
pub(crate) static PLAYER_RACE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub(crate) static PLAYER_FEMALE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn is_player(who: u32) -> bool { who == 0x14 || who == 0x07 }
pub(crate) struct VitaGameWorld<'a> {
    pub(crate) quests: &'a QuestLog,
    pub(crate) inv: &'a Inventory,
    pub(crate) cell_id: u32,
    /// c-276: actor base data (actor_base.abt1) for sex/voice/race/class/faction conditions.
    pub(crate) bases: Option<&'a game::actor_base::ActorBaseTable>,
}

impl<'a> GameWorld for VitaGameWorld<'a> {
    fn quest_stage(&self, quest_id: u32) -> u8 {
        self.quests.get_stage(quest_id).min(255) as u8
    }
    fn quest_var(&self, quest_id: u32, var_index: u32) -> f32 {
        self.quests
            .get(quest_id)
            .map(|q| q.get_var(var_index as usize))
            .unwrap_or(0.0)
    }
    fn actor_value(&self, _who: u32, _av_code: u32) -> f32 {
        5.0
    }
    fn item_count(&self, _who: u32, item_id: u32) -> i32 {
        self.inv
            .slots[..self.inv.slot_count]
            .iter()
            .find(|s| s.item_id == item_id)
            .map(|s| s.count)
            .unwrap_or(0)
    }
    fn is_sex(&self, who: u32) -> u8 {
        if is_player(who) && PLAYER_RACE.load(std::sync::atomic::Ordering::Relaxed) != 0 { return PLAYER_FEMALE.load(std::sync::atomic::Ordering::Relaxed) as u8; }
        self.bases.is_some_and(|b| b.is_female(who)) as u8
    }
    fn in_cell(&self, _who: u32, cell_id: u32) -> bool {
        self.cell_id == cell_id
    }
    fn is_dead(&self, _who: u32) -> bool {
        false
    }
    fn is_in_faction(&self, who: u32, faction_id: u32) -> bool {
        self.faction_rank(who, faction_id) >= 0
    }
    fn voice_type(&self, who: u32) -> u32 { self.bases.and_then(|b| b.actor(who)).map_or(0, |a| a.voice) }
    fn race(&self, who: u32) -> u32 { let r = PLAYER_RACE.load(std::sync::atomic::Ordering::Relaxed); if is_player(who) && r != 0 { return r; } self.bases.and_then(|b| b.actor(who)).map_or(0, |a| a.race) }
    fn class(&self, who: u32) -> u32 { self.bases.and_then(|b| b.actor(who)).map_or(0, |a| a.class) }
    fn faction_rank(&self, who: u32, faction_id: u32) -> i32 { self.bases.map_or(-1, |b| b.faction_rank(who, faction_id)) }
    fn form_list_contains(&self, list_id: u32, form_id: u32) -> bool { self.bases.is_some_and(|b| b.list_contains(list_id, form_id)) }
    fn random_percent(&self) -> f32 {
        50.0
    }
}
pub(crate) fn parse_items_sidecar(path: &Path) -> Vec<PlacedItem> {
    let Ok(bytes) = cells::read_file(path) else { return Vec::new() };
    if bytes.len() < 16 || &bytes[0..4] != b"ITM1" {
        return Vec::new();
    }
    let body_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if 12 + body_len > bytes.len() {
        return Vec::new();
    }
    let body = &bytes[12..12 + body_len];
    let n = u32::from_le_bytes([body[0], body[1], body[2], body[3]]) as usize;
    let entries_start = 4usize;
    let entries_bytes = n.saturating_mul(48);
    if entries_start + entries_bytes + 8 > body.len() {
        return Vec::new();
    }
    let cont_count = u32::from_le_bytes([
        body[entries_start + entries_bytes],
        body[entries_start + entries_bytes + 1],
        body[entries_start + entries_bytes + 2],
        body[entries_start + entries_bytes + 3],
    ]) as usize;
    let str_len_off = entries_start + entries_bytes + 4 + cont_count.saturating_mul(12);
    if str_len_off + 4 > body.len() {
        return Vec::new();
    }
    let str_len = u32::from_le_bytes([
        body[str_len_off],
        body[str_len_off + 1],
        body[str_len_off + 2],
        body[str_len_off + 3],
    ]) as usize;
    let str_off = str_len_off + 4;
    if str_off + str_len > body.len() {
        return Vec::new();
    }
    let strings = &body[str_off..str_off + str_len];
    let mut out = Vec::with_capacity(n.min(256));
    for i in 0..n.min(256) {
        let o = entries_start + i * 48;
        let form_id = u32::from_le_bytes([body[o], body[o + 1], body[o + 2], body[o + 3]]);
        let base_fid = u32::from_le_bytes([body[o + 4], body[o + 5], body[o + 6], body[o + 7]]);
        let kind_code = body[o + 8];
        let px = f32::from_le_bytes([body[o + 12], body[o + 13], body[o + 14], body[o + 15]]);
        let py = f32::from_le_bytes([body[o + 16], body[o + 17], body[o + 18], body[o + 19]]);
        let pz = f32::from_le_bytes([body[o + 20], body[o + 21], body[o + 22], body[o + 23]]);
        let value = i32::from_le_bytes([body[o + 24], body[o + 25], body[o + 26], body[o + 27]]);
        let weight = f32::from_le_bytes([body[o + 28], body[o + 29], body[o + 30], body[o + 31]]);
        let noff = u32::from_le_bytes([body[o + 32], body[o + 33], body[o + 34], body[o + 35]]) as usize;
        let nlen = u32::from_le_bytes([body[o + 36], body[o + 37], body[o + 38], body[o + 39]]) as usize;
        let name = strings.get(noff..noff.saturating_add(nlen)).and_then(|s| std::str::from_utf8(s).ok()).unwrap_or("ITEM").to_string();
        out.push(PlacedItem { form_id, base_fid, kind_code, pos: [px, py, pz], value, weight, name, picked: false });
    }
    out
}
pub(crate) fn parse_container_sidecar(path: &Path) -> game::containers::ContainerTable {
    let Ok(bytes) = cells::read_file(path) else { return game::containers::ContainerTable::default() };
    match game::containers::ContainerTable::parse(&bytes) {
        Ok(table) => table,
        Err(error) => { log_line(&format!("containers sidecar {}: {error}", path.display())); game::containers::ContainerTable::default() }
    }
}
pub(crate) fn remove_active_corpse_container(
    table: &mut game::containers::ContainerTable,
    active_corpse_ref: &mut Option<u32>,
) {
    let Some(reference_id) = active_corpse_ref.take() else { return; };
    if let Some(index) = table.containers.iter().position(|row| row.ref_form_id == reference_id) {
        table.containers.remove(index);
    }
}
pub(crate) const LOOK_OCCLUSION_CANDIDATES: usize = 4;
pub(crate) fn push_look_candidate<'a>(
    candidates: &mut [Option<(f32, LookTarget<'a>)>; LOOK_OCCLUSION_CANDIDATES],
    dist: f32,
    target: LookTarget<'a>,
) {
    let insert_at = candidates
        .iter()
        .position(|entry| (*entry).map_or(true, |(existing, _)| dist < existing));
    let Some(insert_at) = insert_at else { return; };
    for index in (insert_at + 1..LOOK_OCCLUSION_CANDIDATES).rev() {
        candidates[index] = candidates[index - 1];
    }
    candidates[insert_at] = Some((dist, target));
}

pub(crate) fn find_look_target<'a>(
    cam: &Camera,
    world: Option<&collide::World>,
    items: &[PlacedItem],
    containers: &[game::containers::ContainerRecord],
    npcs: &[NpcTarget],
    doors: &'a [cells::Door],
    pick_table: Option<&pick::PickTable>,
    activators: &'a [pick::Activator],
    pick_present: bool,
    pick_length: f32,
) -> Option<LookTarget<'a>> {
    if pick_present {
        let table = pick_table?;
        let direction = cam.forward();
        let hit = table.raycast_map_where(cam.pos, direction, pick_length, |bounds| {
            let index = bounds.index as usize;
            match bounds.kind {
                pick::PICK_KIND_ITEM => items.get(index)
                    .filter(|item| !item.picked && item.kind_code != 9).map(|_| *bounds),
                pick::PICK_KIND_CONTAINER => containers.get(index)
                    .filter(|container| !container.disabled).map(|_| *bounds),
                pick::PICK_KIND_ACTOR => npcs.get(index).map(|target| {
                    if target.pick_transform_valid {
                        pick::transform_actor_box(
                            *bounds,
                            target.pick_initial_position,
                            target.pick_current_position,
                            target.pick_initial_rotation,
                            target.pick_current_rotation,
                        ).unwrap_or(*bounds)
                    } else {
                        *bounds
                    }
                }),
                pick::PICK_KIND_DOOR => doors.get(index).map(|_| *bounds),
                // c-298: a nameless activator shows no prompt and cannot be targeted (CHOICE: Gamebryo convention).
                pick::PICK_KIND_ACTIVATOR => activators.get(index).filter(|a| !a.name.is_empty()).map(|_| *bounds),
                _ => None,
            }
        })?;
        let index = hit.index as usize;
        let target = match hit.kind {
            pick::PICK_KIND_ITEM => Some(LookTarget::Item(index)),
            pick::PICK_KIND_CONTAINER => Some(LookTarget::Container(index)),
            pick::PICK_KIND_ACTOR => Some(LookTarget::Npc(index)),
            pick::PICK_KIND_DOOR => doors.get(index).map(LookTarget::Door),
            pick::PICK_KIND_ACTIVATOR => activators.get(index).map(LookTarget::Activator),
            _ => None,
        }?;
        let endpoint = [
            hit.point[0] - direction[0] * 2.0,
            hit.point[1] - direction[1] * 2.0,
            hit.point[2] - direction[2] * 2.0,
        ];
        if hit.distance <= 2.0 || world.map_or(true, |collision| !collision.segment_occluded(cam.pos, endpoint)) {
            return Some(target);
        }
        return None;
    }
    let fwd = cam.forward();
    let mut candidates: [Option<(f32, LookTarget<'a>)>; LOOK_OCCLUSION_CANDIDATES] =
        [None; LOOK_OCCLUSION_CANDIDATES];
    for (i, it) in items.iter().enumerate() {
        if it.picked || it.kind_code == 9 { continue; }
        let dx = it.pos[0] - cam.pos[0];
        let dy = it.pos[1] - cam.pos[1];
        let dz = it.pos[2] - cam.pos[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        if dist > 1.0 && dist <= LOOK_MAX_DIST {
            let cos_a = (dx * fwd[0] + dy * fwd[1] + dz * fwd[2]) / dist;
            if cos_a >= LOOK_COS_20_DEG {
                push_look_candidate(&mut candidates, dist, LookTarget::Item(i));
            }
        }
    }
    for (i, container) in containers.iter().enumerate() {
        if container.disabled { continue; }
        let dx = container.pos[0] - cam.pos[0];
        let dy = container.pos[1] - cam.pos[1];
        let dz = container.pos[2] - cam.pos[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        if dist > 1.0 && dist <= LOOK_MAX_DIST {
            let cos_a = (dx * fwd[0] + dy * fwd[1] + dz * fwd[2]) / dist;
            if cos_a >= LOOK_COS_20_DEG {
                push_look_candidate(&mut candidates, dist, LookTarget::Container(i));
            }
        }
    }
    for (i, npc) in npcs.iter().enumerate() {
        let dx = npc.pos[0] - cam.pos[0];
        let dy = npc.pos[1] - cam.pos[1];
        let dz = (npc.pos[2] + 15.0) - cam.pos[2]; // c-134: feet + 90 + 15 = shoulder (~105 u; was +64 = above the head)
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        if dist > 1.0 && dist <= LOOK_MAX_DIST {
            let cos_a = (dx * fwd[0] + dy * fwd[1] + dz * fwd[2]) / dist;
            if cos_a >= LOOK_COS_20_DEG {
                push_look_candidate(&mut candidates, dist, LookTarget::Npc(i));
            }
        }
    }
    for door in doors {
        // c-242: the door marker sits at floor level; aim at the door's middle (≈ chest height) and allow its radius
        // as extra reach, otherwise it was never inside the 20° cone (v84/v85: doors could not be used at all).
        let dx = door.pos[0] - cam.pos[0];
        let dy = door.pos[1] - cam.pos[1];
        let dz = (door.pos[2] + 90.0) - cam.pos[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        if dist > 1.0 && dist <= LOOK_MAX_DIST + door.radius.max(0.0) {
            let cos_a = (dx * fwd[0] + dy * fwd[1] + dz * fwd[2]) / dist;
            if cos_a >= LOOK_COS_20_DEG {
                push_look_candidate(&mut candidates, dist, LookTarget::Door(door));
            }
        }
    }
    for (_, target) in candidates.into_iter().flatten() {
        let endpoint = match target {
            LookTarget::Item(i) => items[i].pos,
            LookTarget::Container(i) => containers[i].pos,
            LookTarget::Npc(i) => [npcs[i].pos[0], npcs[i].pos[1], npcs[i].pos[2] + 15.0],
            LookTarget::Door(door) => [door.pos[0], door.pos[1], door.pos[2] + 90.0],
            LookTarget::Activator(_) => continue, // only reachable through the pick table
        };
        // c-245: stop short of the target so its own collision (box lid, door panel, counter) does not hide it (v88: doors and
        // containers stopped working after the occlusion test was added). Margin by kind: doors 70, containers 45, NPCs 30, items 12.
        let margin = match target { LookTarget::Door(_) => 70.0, LookTarget::Container(_) => 45.0, LookTarget::Npc(_) => 30.0, LookTarget::Item(_) | LookTarget::Activator(_) => 12.0 };
        let d = [endpoint[0] - cam.pos[0], endpoint[1] - cam.pos[1], endpoint[2] - cam.pos[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let keep = if len > margin { (len - margin) / len } else { 0.0 };
        let endpoint = [cam.pos[0] + d[0] * keep, cam.pos[1] + d[1] * keep, cam.pos[2] + d[2] * keep];
        if keep == 0.0 || world.map_or(true, |collision| !collision.segment_occluded(cam.pos, endpoint)) {
            return Some(target);
        }
    }
    None
}
pub(crate) fn door_prompt_text(verb: &str, door: &cells::Door) -> String {
    hud_menu::reticle_prompt_text(verb, &door.dest_name)
}
/// Ensure every loaded ACT1 NPC has a record-derived GameState reference.
/// Existing references are updated in place, preserving inventory, actor-value
/// damage, and the dead flag across streaming/cell reloads.
pub(crate) fn register_loaded_npc_references(
    state: &mut game::host::GameState<'_, '_>,
    actors: &npc_runtime::ActorSet,
    actor_base_table: Option<&game::actor_values::ActorBaseTable<'_>>,
    actor_value_settings: Option<&game::actor_values::ActorValueSettings>,
) {
    for actor in &actors.actors {
        let reference_id = actor.reference_form_id;
        if reference_id == 0 || actor.base_form_id == 0 {
            continue;
        }
        let cell_id = current_cell_form_id(state.world.refs.cells(), actor.owner_cell.as_str())
            .unwrap_or(state.player_cell_id);
        let position = game::host::Vec3::new(
            actor.position[0], actor.position[1], actor.position[2],
        );
        if !state.register_reference(reference_id, actor.base_form_id, cell_id, position) {
            log_line(&format!(
                "npc reference: GameState capacity rejected {} ({reference_id:08X})",
                actor.base_edid,
            ));
            continue;
        }
        if state.dead_reference(reference_id).is_some()
            || state.reference(reference_id)
                .and_then(|reference| reference.actor_value_layers.base_value(game::actor_values::AV_HEALTH))
                .is_some_and(|health| health.is_finite() && health > 0.0)
        {
            continue;
        }
        let Some(record) = actor_base_table.and_then(|table| table.get(actor.base_form_id)) else {
            log_line(&format!(
                "npc actor values: {} ({reference_id:08X}) missing actors.av1 base {:08X}",
                actor.base_edid, actor.base_form_id,
            ));
            continue;
        };
        let Some(settings) = actor_value_settings else {
            log_line(&format!(
                "npc actor values: {} ({reference_id:08X}) GMST settings unavailable",
                actor.base_edid,
            ));
            continue;
        };
        let values = game::actor_values::derive_base_values(&record, settings);
        if !state.install_actor_base_values(reference_id, actor.base_form_id, &values) {
            log_line(&format!(
                "npc actor values: GameState rejected {} ({reference_id:08X})",
                actor.base_edid,
            ));
        }
    }
}
#[cfg(test)]
mod door_prompt_tests {
    use super::door_prompt_text;

    #[test]
    fn door_prompt_uses_the_destination_full_name() {
        let door = cells::Door {
            form_id: 0x0000_1234,
            pos: [0.0, 0.0, 0.0],
            radius: 80.0,
            dest_cell: "GoodspringsSaloon".to_owned(),
            dest_name: "Goodsprings Saloon".to_owned(),
            dest_pos: [1.0, 2.0, 3.0],
            dest_yaw: 0.0,
        };
        assert_eq!(door_prompt_text("Open", &door), "Open Goodsprings Saloon");
    }
}

/// c-314: outdoors the items and containers of every ring cell (same order as the NPC ring), with the
/// start offset of each cell's rows. Pick rows (`<cell>.pick`, row index = sidecar row) and item
/// chunks (`far_group` = sidecar row) are rebased by these offsets. Was: only the door-entry cell, so
/// loot in every other outdoor cell could not be taken and streamed cells hid the wrong item chunks.
pub(crate) struct RingLoot {
    pub items: Vec<PlacedItem>,
    pub containers: game::containers::ContainerTable,
    /// (cell name, item offset, container offset) in ring order.
    pub offsets: Vec<(String, usize, usize)>,
}

pub(crate) fn load_ring_loot(names: &[String]) -> RingLoot {
    let mut loot = RingLoot { items: Vec::new(), containers: game::containers::ContainerTable::default(), offsets: Vec::new() };
    for name in names {
        let dir = cells::cell_dir(DATA_DIR, name);
        loot.offsets.push((name.clone(), loot.items.len(), loot.containers.containers.len()));
        loot.items.extend(parse_items_sidecar(&dir.join(format!("{name}.items"))));
        let table = parse_container_sidecar(&dir.join(format!("{name}.containers")));
        loot.containers.containers.extend(table.containers);
        loot.containers.leveled_lists.extend(table.leveled_lists);
    }
    loot
}
