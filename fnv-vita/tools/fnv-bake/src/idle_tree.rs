//! c-365: the game's IDLE tree (IDLE records: ANAM = parent, previous sibling; CTDA conditions;
//! MODL = folder on group nodes, `.kf` on leaves), evaluated at bake time for the furniture loops.
//!
//! Picker (NVForever furniture.md §3 [observed tree shape], owner rule "first eligible from the
//! top"): siblings in their previous-sibling order; the first whose conditions hold is entered;
//! when it leads to no clip the next sibling is tried. An IDLE using a function this picker does
//! not know is not eligible. Functions known: GetSitting, GetSleeping, GetFurnitureMarkerID,
//! IsCurrentFurnitureObj, GetIsID, IsPC1stPerson, GetIsSex, IsChild, GetIsAlerted, GetAttacked,
//! GetRandomPercent (CHOICE: 50, so `< 0` never holds and others pick deterministically).
use esm::FourCC;
use std::collections::HashMap;

const CTDA_SIZE: usize = 28;

struct IdleNode {
    edid: String,
    model: String,
    ctda: Vec<[u8; CTDA_SIZE]>,
    parent: u32,
    previous: u32,
}

pub struct IdleTree {
    nodes: HashMap<u32, IdleNode>,
    /// Children per parent form id, in previous-sibling order.
    children: HashMap<u32, Vec<u32>>,
}

/// The actor state the furniture IDLEs test.
#[derive(Clone, Copy, Debug, Default)]
pub struct IdleContext {
    pub sitting: i32,
    pub sleeping: i32,
    pub marker_id: i32,
    pub furniture_base: u32,
    pub actor_base: u32,
    pub female: bool,
    pub child: bool,
}

impl IdleTree {
    pub fn load(plugin: &esm::Plugin) -> Self {
        let mut nodes = HashMap::new();
        for entry in plugin.records() {
            if entry.header.kind != FourCC::new(b"IDLE") { continue; }
            let Ok(rec) = plugin.record(entry) else { continue };
            let edid = rec.get(FourCC::new(b"EDID")).map(|s| s.zstring()).unwrap_or_default();
            let model = rec.get(FourCC::new(b"MODL")).map(|s| s.zstring()).unwrap_or_default();
            let ctda = rec.get_all(FourCC::new(b"CTDA")).filter(|s| s.data.len() >= CTDA_SIZE)
                .map(|s| { let mut r = [0u8; CTDA_SIZE]; r.copy_from_slice(&s.data[..CTDA_SIZE]); r }).collect();
            let (parent, previous) = rec.get(FourCC::new(b"ANAM")).filter(|s| s.data.len() >= 8)
                .map(|s| (u32_at(&s.data, 0), u32_at(&s.data, 4))).unwrap_or((0, 0));
            nodes.insert(entry.header.form_id.0, IdleNode { edid, model, ctda, parent, previous });
        }
        let mut by_parent: HashMap<u32, Vec<u32>> = HashMap::new();
        for (id, node) in &nodes { by_parent.entry(node.parent).or_default().push(*id); }
        let mut children = HashMap::new();
        for (parent, mut ids) in by_parent {
            ids.sort_unstable();
            // Chain by `previous`: first = the one whose previous is not a sibling; then each one's follower.
            let mut ordered = Vec::with_capacity(ids.len());
            let mut current = ids.iter().copied().find(|id| !ids.contains(&nodes[id].previous));
            while let Some(id) = current {
                if ordered.contains(&id) { break; }
                ordered.push(id);
                current = ids.iter().copied().find(|n| nodes[n].previous == id && !ordered.contains(n));
            }
            for id in ids { if !ordered.contains(&id) { ordered.push(id); } } // broken chains keep form order
            children.insert(parent, ordered);
        }
        IdleTree { nodes, children }
    }

    pub fn len(&self) -> usize { self.nodes.len() }

    /// The clip (`meshes\...kf`) the subtree rooted at the IDLE named `root_edid` gives for `ctx`.
    pub fn pick(&self, root_edid: &str, ctx: &IdleContext) -> Option<String> {
        let root = self.nodes.iter().find(|(_, n)| n.edid.eq_ignore_ascii_case(root_edid)).map(|(id, _)| *id)?;
        self.descend(root, ctx, 0)
    }

    fn descend(&self, id: u32, ctx: &IdleContext, depth: usize) -> Option<String> {
        let node = self.nodes.get(&id)?;
        if depth > 32 || !eligible(&node.ctda, ctx) { return None; }
        if node.model.to_ascii_lowercase().ends_with(".kf") {
            return Some(format!("meshes\\{}", node.model));
        }
        self.children.get(&id)?.iter().find_map(|child| self.descend(*child, ctx, depth + 1))
    }
}

/// OR binds tighter than AND (consecutive OR-flagged rows form one group), as conditions.rs.
fn eligible(rows: &[[u8; CTDA_SIZE]], ctx: &IdleContext) -> bool {
    let mut all = true;
    let mut group: Option<bool> = None;
    for row in rows {
        let Some(value) = eval_row(row, ctx) else { return false };
        let or = row[0] & 0x01 != 0;
        group = Some(group.unwrap_or(false) || value);
        if !or { all &= group.take().unwrap_or(true); }
    }
    if let Some(g) = group { all &= g; }
    all
}

fn eval_row(row: &[u8; CTDA_SIZE], ctx: &IdleContext) -> Option<bool> {
    if row[0] & 0x04 != 0 { return None; } // comparison against a global: not used by the furniture tree
    let op = row[0] >> 5;
    let rhs = f32::from_le_bytes([row[4], row[5], row[6], row[7]]);
    let function = u16::from_le_bytes([row[8], row[9]]);
    let p1 = u32_at(row, 12);
    let lhs: f32 = match function {
        159 => ctx.sitting as f32,                                  // GetSitting
        49 => ctx.sleeping as f32,                                  // GetSleeping
        160 => ctx.marker_id as f32,                                // GetFurnitureMarkerID
        163 => f32::from(u8::from(p1 == ctx.furniture_base)),       // IsCurrentFurnitureObj
        72 => f32::from(u8::from(p1 == ctx.actor_base)),            // GetIsID
        392 => 0.0,                                                 // IsPC1stPerson (NPCs)
        70 => f32::from(u8::from(p1 == u32::from(ctx.female))),     // GetIsSex (0 male, 1 female)
        365 => f32::from(u8::from(ctx.child)),                      // IsChild
        91 | 63 => 0.0,                                             // GetIsAlerted, GetAttacked
        77 => 50.0,                                                 // GetRandomPercent (CHOICE)
        _ => return None,
    };
    Some(match op {
        0 => lhs == rhs,
        1 => lhs != rhs,
        2 => lhs > rhs,
        3 => lhs >= rhs,
        4 => lhs < rhs,
        5 => lhs <= rhs,
        _ => return None,
    })
}

fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

/// c-365: extra ANM1 clip rows for an interior's actors: the IDLE tree's furniture loop for the cell's seats
/// (kind 1, the most common seat marker id 11..=20) and beds (kind 4, marker 1..=10), when the cell has them.
/// Sex from the base NPC_'s ACBS flag (templates not followed: CHOICE); IsChild false (CHOICE).
pub fn furniture_extra_clips(
    plugin: &esm::Plugin,
    cell_form_id: esm::FormId,
    archives: &crate::bake::ArchiveSet,
    actors: &[crate::actor_instances::ActorInstance],
) -> Vec<(u8, String, Option<String>, Vec<usize>)> {
    let mut seat_ids: HashMap<i32, usize> = HashMap::new();
    let mut bed_ids: HashMap<i32, usize> = HashMap::new();
    let mut cache: HashMap<String, Vec<[f32; 5]>> = HashMap::new();
    for entry in plugin.records() {
        if entry.header.kind != FourCC::new(b"REFR") || entry.cell != Some(cell_form_id) || entry.header.flags & 0x20 != 0 { continue; }
        let Ok(reference) = plugin.record(entry) else { continue };
        let Some(base_id) = reference.get(FourCC::new(b"NAME")).filter(|s| s.data.len() >= 4).map(|s| u32_at(&s.data, 0)) else { continue };
        let Some(base_entry) = plugin.get(esm::FormId(base_id)) else { continue };
        if base_entry.header.kind != FourCC::new(b"FURN") { continue; }
        let Ok(base) = plugin.record(base_entry) else { continue };
        let model = crate::bake::norm_mesh(&base.get(FourCC::new(b"MODL")).map(|s| s.zstring()).unwrap_or_default());
        let markers = cache.entry(model.clone()).or_insert_with(|| crate::pick_bake::load_furniture_markers(archives, &model));
        for m in markers.iter() {
            let id = m[4] as i32;
            if (11..=20).contains(&id) { *seat_ids.entry(id).or_default() += 1; } else if (1..=10).contains(&id) { *bed_ids.entry(id).or_default() += 1; }
        }
    }
    let common = |ids: &HashMap<i32, usize>| ids.iter().max_by_key(|(id, n)| (**n, -**id)).map(|(id, _)| *id);
    let (seat, bed) = (common(&seat_ids), common(&bed_ids));
    if seat.is_none() && bed.is_none() { return Vec::new(); }
    let tree = IdleTree::load(plugin);
    let mut groups: Vec<(u8, String, Option<String>, Vec<usize>)> = Vec::new();
    for (index, actor) in actors.iter().enumerate() {
        let female = plugin.get(esm::FormId(actor.base_form_id)).and_then(|e| plugin.record(e).ok())
            .and_then(|r| r.get(FourCC::new(b"ACBS")).filter(|s| s.data.len() >= 4).map(|s| u32_at(&s.data, 0) & 1 != 0))
            .unwrap_or(false);
        let base = IdleContext { actor_base: actor.base_form_id, female, ..Default::default() };
        let picks = [
            seat.and_then(|m| tree.pick("FurnitureIdles", &IdleContext { sitting: 1, marker_id: m, ..base })
                .map(|p| (1u8, p, tree.pick("FurnitureIdles", &IdleContext { sitting: 2, marker_id: m, ..base })))),
            bed.and_then(|m| tree.pick("FurnitureIdles", &IdleContext { sleeping: 1, marker_id: m, ..base })
                .map(|p| (4u8, p, tree.pick("FurnitureIdles", &IdleContext { sleeping: 2, marker_id: m, ..base })))),
        ];
        // c-368: the getting-on clips themselves (kind 3 seat, 5 bed), played once before the loop.
        let enters: Vec<(u8, String, Option<String>)> = picks.iter().flatten().filter_map(|(k, _, h)| h.clone().map(|h| (*k + 2, h, None))).collect();
        for (kind, path, hold) in picks.into_iter().flatten().chain(enters) {
            let path = crate::bake::norm_mesh(&path);
            let hold = hold.map(|h| crate::bake::norm_mesh(&h));
            match groups.iter_mut().find(|(k, p, h, _)| *k == kind && *p == path && *h == hold) {
                Some(group) => group.3.push(index),
                None => groups.push((kind, path, hold, vec![index])),
            }
        }
    }
    groups
}
