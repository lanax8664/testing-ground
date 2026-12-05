use crate::bake::{norm_mesh, ArchiveSet};
use crate::cell::{euler_matrix, CellData};
use crate::pick::{from_local_aabb, PickBox};
use esm::{FormId, FourCC, Plugin};
use std::collections::BTreeMap;
use std::path::Path;

const ITEM_KIND: u8 = 1;
const CONTAINER_KIND: u8 = 2;
const ACTOR_KIND: u8 = 3;
const DOOR_KIND: u8 = 4;
/// c-298: scripted activators (REFR of an ACTI with SCRI); rows in the cell's `.acti` sidecar.
const ACTIVATOR_KIND: u8 = 5;
/// M2 (c-318): placed terminal references; rows in the cell's `.term` sidecar.
const TERMINAL_KIND: u8 = 6;
const RUNTIME_ITEM_LIMIT: usize = 256;

#[derive(Clone, Copy, Debug)]
struct Aabb {
    min: [f32; 3],
    max: [f32; 3],
}

impl Aabb {
    fn empty() -> Self {
        Self { min: [f32::INFINITY; 3], max: [f32::NEG_INFINITY; 3] }
    }

    fn include(&mut self, point: [f32; 3]) {
        if point.iter().any(|value| !value.is_finite()) { return; }
        for axis in 0..3 {
            self.min[axis] = self.min[axis].min(point[axis]);
            self.max[axis] = self.max[axis].max(point[axis]);
        }
    }

    fn valid(self) -> Option<Self> {
        if self.min.iter().chain(self.max.iter()).any(|value| !value.is_finite())
            || (0..3).any(|axis| self.max[axis] - self.min[axis] <= 1.0e-5)
        {
            None
        } else {
            Some(self)
        }
    }
}

fn bounds_from_points<I>(points: I) -> Option<Aabb>
where
    I: IntoIterator<Item = [f32; 3]>,
{
    let mut bounds = Aabb::empty();
    for point in points { bounds.include(point); }
    bounds.valid()
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PickStats {
    pub item_rows: usize,
    pub container_rows: usize,
    pub actor_rows: usize,
    pub door_rows: usize,
    pub activator_rows: usize,
    pub terminal_rows: usize,
    pub boxes_written: usize,
    pub missing_bounds: usize,
}

/// Builds PCK1 rows while retaining the exact source-table index for each kind.
/// The cache is PC-baker-only; the Vita runtime only reads the finished sidecar.
pub struct PickBuilder<'a> {
    archives: &'a ArchiveSet,
    euler: &'a str,
    bounds_cache: BTreeMap<String, Option<Aabb>>,
    boxes: Vec<PickBox>,
    stats: PickStats,
}

impl<'a> PickBuilder<'a> {
    pub fn new(archives: &'a ArchiveSet, euler: &'a str) -> Self {
        Self {
            archives,
            euler,
            bounds_cache: BTreeMap::new(),
            boxes: Vec::new(),
            stats: PickStats::default(),
        }
    }

    /// Append the rows represented by the existing `.items` and `.containers`
    /// sidecars. Item indices count kind 9 rows too because the runtime's
    /// `PlacedItem` vector retains them (the picker filters them afterwards).
    pub fn append_cell_rows(
        &mut self,
        plugin: &Plugin,
        cell: &CellData,
        cell_key: &str,
    ) -> Result<(), String> {
        let mut item_index = 0usize;
        for reference in &cell.refs {
            let Some(kind_code) = item_kind_code(&reference.base_kind) else { continue };
            self.stats.item_rows += 1;
            if kind_code != 9 && item_index < RUNTIME_ITEM_LIMIT {
                self.push_model(
                    ITEM_KIND,
                    item_index as u32,
                    &reference.modl,
                    reference.pos,
                    reference.rot,
                    reference.scale,
                );
            }
            item_index += 1;
        }

        // Reuse the canonical CNT1 builder, then map its table rows back to the
        // same RefInstance transform/model without changing CNT1 or CELL data.
        let (container_bytes, _) = crate::containers::bake_cell_containers(plugin, cell_key)?;
        let table = game::containers::ContainerTable::parse(&container_bytes)?;
        self.stats.container_rows = table.containers.len();
        for (index, container) in table.containers.iter().enumerate() {
            let Some(reference) = cell.refs.iter().find(|row| row.form_id.0 == container.ref_form_id) else {
                continue;
            };
            self.push_model(
                CONTAINER_KIND,
                index as u32,
                &reference.modl,
                container.pos,
                reference.rot,
                reference.scale,
            );
        }
        Ok(())
    }

    /// Append actor hitboxes in the exact order that `load_cell_npcs` will
    /// retain: each NPCS2 row with an existing `<EDID>.dialogue` file.
    /// `ActorBake.shapes` vertices are already in the actor's local pose space.
    pub fn append_talkable_actors(
        &mut self,
        actors: &[crate::actors::ActorBake],
        output_dir: &Path,
    ) {
        let talkable: Vec<bool> = actors.iter().map(|actor| {
            output_dir.join(format!("{}.dialogue", actor.base_edid)).exists()
        }).collect();
        let indices = filtered_actor_indices(&talkable);
        for (actor, index) in actors.iter().zip(indices) {
            let Some(index) = index else { continue };
            self.stats.actor_rows += 1;
            let points = actor.shapes.iter().flat_map(|(_, _, vertices)| {
                vertices.iter().map(|vertex| vertex.0)
            });
            let Some(local) = bounds_from_points(points) else {
                self.stats.missing_bounds += 1;
                continue;
            };
            self.push_bounds(
                ACTOR_KIND,
                index,
                local,
                actor.pos,
                euler_matrix(actor.rot, self.euler),
                1.0,
            );
        }
    }

    /// Append doors using the same row eligibility and iteration order as
    /// `doors_text_where` / runtime `parse_doors`. The `keep` predicate is the
    /// same interior-cell or exterior-block selector used for the `.doors` file.
    pub fn append_doors(
        &mut self,
        plugin: &Plugin,
        keep: &dyn Fn(&esm::RecordEntry, [f32; 3]) -> bool,
    ) {
        let mut door_index = 0u32;
        for entry in plugin.records() {
            if entry.header.kind != FourCC::new(b"REFR") || entry.header.flags & 0x20 != 0 {
                continue;
            }
            let Ok(reference) = plugin.record(entry) else { continue };
            let Some(xtel) = reference.get(FourCC::new(b"XTEL")) else { continue };
            let Some(data) = reference.get(FourCC::new(b"DATA")) else { continue };
            if data.data.len() < 12 { continue; }
            let src_pos = [f32_at(&data.data, 0), f32_at(&data.data, 4), f32_at(&data.data, 8)];
            if !keep(entry, src_pos) { continue; }

            let Some(base_id) = reference.get(FourCC::new(b"NAME"))
                .filter(|sub| sub.data.len() >= 4)
                .map(|sub| u32_at(&sub.data, 0))
            else { continue };
            let Some(base_entry) = plugin.get(FormId(base_id)) else { continue };
            if base_entry.header.kind != FourCC::new(b"DOOR") { continue; }
            if xtel.data.len() < 28 { continue; }

            let dest_ref = FormId(u32_at(&xtel.data, 0));
            let dest_pos = [f32_at(&xtel.data, 4), f32_at(&xtel.data, 8), f32_at(&xtel.data, 12)];
            let dest_yaw = f32_at(&xtel.data, 24);
            if src_pos.iter().chain(dest_pos.iter()).any(|value| !value.is_finite())
                || !dest_yaw.is_finite()
            {
                continue;
            }

            let Some(dest_entry) = plugin.get(dest_ref) else { continue };
            let dest_cell = dest_entry.cell
                .and_then(|cell_id| plugin.get(cell_id))
                .and_then(|cell_entry| plugin.record(cell_entry).ok())
                .and_then(|record| record.editor_id())
                .filter(|name| !name.trim().is_empty());
            let dest_world = dest_entry.world
                .and_then(|world_id| plugin.get(world_id))
                .and_then(|world_entry| plugin.editor_id_of(world_entry).ok().flatten())
                .filter(|name| !name.trim().is_empty());
            if dest_cell.is_none() && dest_world.is_none() { continue; }

            // Count every valid `.doors` row, even when its model cannot provide
            // a usable 3D bound, so following door indices never shift.
            let index = door_index;
            door_index = door_index.saturating_add(1);
            self.stats.door_rows += 1;
            let Ok(base_record) = plugin.record(base_entry) else {
                self.stats.missing_bounds += 1;
                continue;
            };
            let Some(model) = base_record.get(FourCC::new(b"MODL"))
                .map(|sub| zstring(&sub.data))
                .filter(|path| !path.is_empty())
            else {
                self.stats.missing_bounds += 1;
                continue;
            };
            let rot = if data.data.len() >= 24 {
                [f32_at(&data.data, 12), f32_at(&data.data, 16), f32_at(&data.data, 20)]
            } else {
                [0.0; 3]
            };
            let scale = reference.get(FourCC::new(b"XSCL"))
                .filter(|sub| sub.data.len() >= 4)
                .map(|sub| f32_at(&sub.data, 0))
                .unwrap_or(1.0);
            self.push_model(DOOR_KIND, index, &model, src_pos, rot, scale);
        }
    }

    /// c-298: scripted activators (REFR of an ACTI whose SCRI is set), e.g. the Vit-o-matic
    /// Vigor Tester (`Begin OnActivate`). Returns the `.acti` sidecar text; row N = pick index N.
    /// Bounds come from the model (OBND is often zero for activators).
    pub fn append_activators(
        &mut self,
        plugin: &Plugin,
        keep: &dyn Fn(&esm::RecordEntry, [f32; 3]) -> bool,
    ) -> String {
        let mut text = String::from("# c-298 scripted activators: ref script base name\n");
        let mut index = 0u32;
        for entry in plugin.records() {
            if entry.header.kind != FourCC::new(b"REFR") || entry.header.flags & 0x20 != 0 { continue; }
            let Ok(reference) = plugin.record(entry) else { continue };
            if reference.get(FourCC::new(b"XPRM")).is_some() { continue; } // trigger volumes: triggers.txt
            let Some(data) = reference.get(FourCC::new(b"DATA")) else { continue };
            if data.data.len() < 24 { continue; }
            let position = [f32_at(&data.data, 0), f32_at(&data.data, 4), f32_at(&data.data, 8)];
            if !keep(entry, position) { continue; }
            let Some(base_id) = reference.get(FourCC::new(b"NAME"))
                .filter(|sub| sub.data.len() >= 4).map(|sub| u32_at(&sub.data, 0)) else { continue };
            let Some(base_entry) = plugin.get(FormId(base_id)) else { continue };
            if base_entry.header.kind != FourCC::new(b"ACTI") { continue; }
            let Ok(base) = plugin.record(base_entry) else { continue };
            let Some(script_id) = base.get(FourCC::new(b"SCRI"))
                .filter(|sub| sub.data.len() >= 4).map(|sub| u32_at(&sub.data, 0)).filter(|id| *id != 0) else { continue };
            let name = base.get(FourCC::new(b"FULL")).map(|sub| zstring(&sub.data)).unwrap_or_default();
            let Some(model) = base.get(FourCC::new(b"MODL")).map(|sub| zstring(&sub.data)).filter(|path| !path.is_empty()) else { continue };
            let rotation = [f32_at(&data.data, 12), f32_at(&data.data, 16), f32_at(&data.data, 20)];
            let scale = reference.get(FourCC::new(b"XSCL"))
                .filter(|sub| sub.data.len() >= 4).map(|sub| f32_at(&sub.data, 0)).unwrap_or(1.0);
            let clean: String = name.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).collect();
            text.push_str(&format!("{:08X} {script_id:08X} {base_id:08X} {clean}\n", entry.header.form_id.0));
            self.stats.activator_rows += 1;
            self.push_model(ACTIVATOR_KIND, index, &model, position, rotation, scale);
            index += 1;
        }
        text
    }

    /// M2 (c-318): every non-deleted REFR whose NAME resolves to a TERM record.
    /// The zero-based `.term` row index is also stored in the kind-6 pick box.
    pub fn append_terminals(
        &mut self,
        plugin: &Plugin,
        keep: &dyn Fn(&esm::RecordEntry, [f32; 3]) -> bool,
    ) -> String {
        let mut text = String::new();
        let mut index = 0u32;
        for entry in plugin.records() {
            if entry.header.kind != FourCC::new(b"REFR") || entry.header.flags & 0x20 != 0 {
                continue;
            }
            let Ok(reference) = plugin.record(entry) else { continue };
            let Some(data) = reference.get(FourCC::new(b"DATA")) else { continue };
            if data.data.len() < 24 { continue; }
            let position = [f32_at(&data.data, 0), f32_at(&data.data, 4), f32_at(&data.data, 8)];
            if !keep(entry, position) { continue; }
            let Some(base_id) = reference.get(FourCC::new(b"NAME"))
                .filter(|sub| sub.data.len() >= 4)
                .map(|sub| u32_at(&sub.data, 0))
            else { continue };
            let Some(base_entry) = plugin.get(FormId(base_id)) else { continue };
            if base_entry.header.kind != FourCC::new(b"TERM") { continue; }
            let Ok(base) = plugin.record(base_entry) else { continue };
            // Record::full_name uses Subrecord::zstring, which decodes CP1252.
            let name = base.full_name().unwrap_or_default();
            let model = base.get(FourCC::new(b"MODL"))
                .map(|sub| sub.zstring())
                .unwrap_or_default();
            let rotation = [f32_at(&data.data, 12), f32_at(&data.data, 16), f32_at(&data.data, 20)];
            let scale = reference.get(FourCC::new(b"XSCL"))
                .filter(|sub| sub.data.len() >= 4)
                .map(|sub| f32_at(&sub.data, 0))
                .unwrap_or(1.0);
            let clean: String = name.chars()
                .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
                .collect();
            text.push_str(&format!("{:08X} {:08X} {clean}\n", entry.header.form_id.0, base_id));
            self.stats.terminal_rows += 1;
            // Keep the sidecar row even if the model/bounds are unavailable:
            // following terminal indices must never shift.
            self.push_model(TERMINAL_KIND, index, &model, position, rotation, scale);
            index = index.saturating_add(1);
        }
        text
    }
    pub fn finish(mut self) -> (Vec<PickBox>, PickStats) {
        self.stats.boxes_written = self.boxes.len();
        (self.boxes, self.stats)
    }

    fn push_model(
        &mut self,
        kind: u8,
        index: u32,
        model: &str,
        position: [f32; 3],
        rotation: [f32; 3],
        scale: f32,
    ) {
        let key = norm_mesh(model);
        let local = *self.bounds_cache.entry(key.clone())
            .or_insert_with(|| load_nif_bounds(self.archives, &key));
        let Some(local) = local else {
            self.stats.missing_bounds += 1;
            return;
        };
        self.push_bounds(kind, index, local, position, euler_matrix(rotation, self.euler), scale);
    }

    fn push_bounds(
        &mut self,
        kind: u8,
        index: u32,
        local: Aabb,
        position: [f32; 3],
        rotation: [[f32; 3]; 3],
        scale: f32,
    ) {
        if let Some(bounds) = from_local_aabb(kind, index, local.min, local.max, position, rotation, scale) {
            self.boxes.push(bounds);
        } else {
            self.stats.missing_bounds += 1;
        }
    }
}

fn load_nif_bounds(archives: &ArchiveSet, normalized_path: &str) -> Option<Aabb> {
    let (bytes, _) = archives.read(normalized_path)?;
    let parsed = nif::parse_header(&bytes).ok()?;
    let scene = nif::scene::parse_scene(&parsed, &bytes);
    let meshes = nif::scene::world_meshes(&parsed, &bytes, &scene);
    bounds_from_points(meshes.into_iter().flat_map(|(_, _, mesh)| mesh.positions))
}

fn item_kind_code(kind: &str) -> Option<u8> {
    match kind {
        "MISC" => Some(1),
        "WEAP" => Some(2),
        "AMMO" => Some(3),
        "ALCH" => Some(4),
        "BOOK" => Some(5),
        "NOTE" => Some(6),
        "KEYM" => Some(7),
        "ARMO" => Some(8),
        "CONT" => Some(9),
        _ => None,
    }
}

fn filtered_actor_indices(talkable: &[bool]) -> Vec<Option<u32>> {
    let mut next = 0u32;
    talkable.iter().map(|is_talkable| {
        if *is_talkable {
            let index = next;
            next = next.saturating_add(1);
            Some(index)
        } else {
            None
        }
    }).collect()
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([data[offset], data[offset + 1], data[offset + 2], data[offset + 3]])
}

fn f32_at(data: &[u8], offset: usize) -> f32 {
    f32::from_bits(u32_at(data, offset))
}

fn zstring(data: &[u8]) -> String {
    let end = data.iter().position(|byte| *byte == 0).unwrap_or(data.len());
    String::from_utf8_lossy(&data[..end]).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::{bounds_from_points, filtered_actor_indices};

    #[test]
    fn aabb_aggregates_vertices_across_shapes_and_ignores_empty_geometry() {
        let bounds = bounds_from_points([
            [-2.0, 1.0, 4.0],
            [3.0, -5.0, 2.0],
            [0.5, 2.0, 9.0],
        ]).unwrap();
        assert_eq!(bounds.min, [-2.0, -5.0, 2.0]);
        assert_eq!(bounds.max, [3.0, 2.0, 9.0]);
        assert!(bounds_from_points(Vec::<[f32; 3]>::new()).is_none());
    }

    #[test]
    fn actor_indices_match_npcs_rows_after_dialogue_file_filtering() {
        let talkable = [false, true, true, false, true];
        assert_eq!(
            filtered_actor_indices(&talkable),
            [None, Some(0), Some(1), None, Some(2)],
        );
    }
}
