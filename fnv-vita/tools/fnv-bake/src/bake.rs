//! Core bake pipeline.

use crate::cell::{euler_matrix, load_cell, LightInstance};
use crate::dxt::{decode_mip0_rgba, strip_mips};
use crate::glb;
use crate::physics_scan::{DynamicBodyInfo, PhysicsShape};
use bsa::Archive;
use esm::Plugin;
use nif::scene::{material, parse_mesh, parse_scene, world_meshes, world_shapes, Transform};
use nif::{parse_bsx_flags, parse_header, block_bytes};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use vpak::assets::{AssetStore, AssetWriter};
use vpak::{fnv1a_hash, f16_from_f32, ChunkEntry, MaterialEntry, Pak, PakWriter};

struct DynBakeMesh {
    material: u32,
    vertices: Vec<u8>,
    indices: Vec<u8>,
    aabb_min: [f32; 3],
    aabb_max: [f32; 3],
}

struct DynBakeBody {
    reference_id: u32,
    base_form_id: u32,
    position: [f32; 3],
    rotation: [f32; 4],
    mass: f32,
    shape: Option<PhysicsShape>,
    meshes: Vec<DynBakeMesh>,
    bounds_min: [f32; 3],
    bounds_max: [f32; 3],
}

/// Write the actor sidecars used by every `run_bake` caller (interior and exterior).
/// `None` retains the existing valid-empty ANM1 fallback.
fn write_actor_cell_sidecars(
    out: &Path,
    editor_id: &str,
    actors: &[crate::actor_instances::ActorInstance],
    animation_bytes: Option<Vec<u8>>,
    idle_markers: &[crate::cell::IdleMarkerInstance],
) -> Result<(), String> {
    let actor_bytes = crate::actor_instances::encode(actors)?;
    fs::write(out.join(format!("{editor_id}.act1")), actor_bytes)
        .map_err(|error| error.to_string())?;

    let animation_bytes = animation_bytes.unwrap_or_else(crate::anim_bake::encode_empty);
    eprintln!(
        "actors animation: {} actor rows, {} bytes",
        actors.len(),
        animation_bytes.len(),
    );
    fs::write(out.join(format!("{editor_id}.anm1")), animation_bytes)
        .map_err(|error| error.to_string())?;

    let idle_marker_bytes = crate::cell::encode_idle_markers(idle_markers)?;
    fs::write(out.join(format!("{editor_id}.idm1")), idle_marker_bytes)
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// Write PCK1 or remove a stale pick sidecar when this cell has no valid boxes.
fn write_pick_cell_sidecar(
    out: &Path,
    editor_id: &str,
    pick_boxes: &[crate::pick::PickBox],
) -> Result<(), String> {
    let pick_path = out.join(format!("{editor_id}.pick"));
    if pick_boxes.is_empty() {
        if let Err(error) = fs::remove_file(&pick_path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("removing stale {}: {error}", pick_path.display()));
            }
        }
    } else {
        crate::pick::write_cell_sidecar(out, editor_id, pick_boxes)?;
    }
    Ok(())
}

fn grid_pick_bounds(grid_x: i32, grid_y: i32) -> ([f32; 2], [f32; 2]) {
    const CELL_SIZE: f32 = 4096.0;
    let min = [grid_x as f32 * CELL_SIZE, grid_y as f32 * CELL_SIZE];
    let max = [min[0] + CELL_SIZE, min[1] + CELL_SIZE];
    (min, max)
}

fn exterior_region_radius(
    bounds: ([f32; 2], [f32; 2]),
) -> Result<i32, String> {
    const CELL_SIZE: f32 = 4096.0;
    let (min, max) = bounds;
    if min.iter().chain(max.iter()).any(|value| !value.is_finite()) {
        return Err("non-finite exterior pick bounds".into());
    }
    let span_x = (max[0] - min[0]) / CELL_SIZE;
    let span_y = (max[1] - min[1]) / CELL_SIZE;
    if !span_x.is_finite() || !span_y.is_finite() || span_x < 1.0 || span_y < 1.0 {
        return Err(format!("invalid exterior pick bounds {min:?}..{max:?}"));
    }
    let cells_x = span_x.round();
    let cells_y = span_y.round();
    if (span_x - cells_x).abs() > 0.001
        || (span_y - cells_y).abs() > 0.001
        || (cells_x - cells_y).abs() > 0.001
        || cells_x > i32::MAX as f32
    {
        return Err(format!(
            "exterior pick bounds must cover a square integer number of 4096-unit cells: {min:?}..{max:?}"
        ));
    }
    Ok(cells_x as i32 - 1)
}

fn write_pick_outputs(
    out: &Path,
    editor_id: &str,
    activators: &str,
    terminals: &str,
    furniture: &str,
    pick_boxes: &[crate::pick::PickBox],
) -> Result<(), String> {
    // c-367: reference positions (written by the picks-only rebake too).
    let furniture_path = out.join(format!("{editor_id}.furn")); // c-361
    fs::write(&furniture_path, furniture).map_err(|error| format!("writing {}: {error}", furniture_path.display()))?;
    let activator_path = out.join(format!("{editor_id}.acti"));
    fs::write(&activator_path, activators)
        .map_err(|error| format!("writing {}: {error}", activator_path.display()))?;

    let terminal_path = out.join(format!("{editor_id}.term"));
    fs::write(&terminal_path, terminals)
        .map_err(|error| format!("writing {}: {error}", terminal_path.display()))?;

    // c-327: talkable-actor boxes (kind 3) come from the actor bake, which a picks-only
    // rebake does not run. Carry them over from the cell's existing PCK1 file unchanged
    // (each box carries its own `.npcs` row index, so order does not matter).
    const HEADER: usize = 12;
    const RECORD: usize = 53;
    const ACTOR_KIND: u8 = 3;
    let pick_path = out.join(format!("{editor_id}.pick"));
    let old = fs::read(&pick_path).ok();
    let (old_header, actor_records): (Vec<u8>, Vec<u8>) = match old.as_deref() {
        Some(bytes) if bytes.len() >= HEADER => {
            let count = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
            let mut kept = Vec::new();
            for row in 0..count {
                let at = HEADER + row * RECORD;
                if let Some(record) = bytes.get(at..at + RECORD) {
                    if record[0] == ACTOR_KIND { kept.extend_from_slice(record); }
                }
            }
            (bytes[..HEADER].to_vec(), kept)
        }
        _ => (Vec::new(), Vec::new()),
    };
    write_pick_cell_sidecar(out, editor_id, pick_boxes)?;
    if actor_records.is_empty() { return Ok(()); }
    let mut bytes = fs::read(&pick_path).unwrap_or_else(|_| {
        let mut header = old_header.clone();
        header[8..12].copy_from_slice(&0u32.to_le_bytes());
        header
    });
    let count = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) + (actor_records.len() / RECORD) as u32;
    bytes[8..12].copy_from_slice(&count.to_le_bytes());
    bytes.extend_from_slice(&actor_records);
    fs::write(&pick_path, &bytes).map_err(|error| format!("writing {}: {error}", pick_path.display()))
}

pub fn write_cell_picks(
    plugin: &Plugin,
    archives: &ArchiveSet,
    euler: &str,
    cell_form_id: esm::FormId,
    editor_id: &str,
    bounds: Option<([f32; 2], [f32; 2])>,
    out: &Path,
) -> Result<crate::pick_bake::PickStats, String> {
    fs::create_dir_all(out).map_err(|error| {
        format!("creating pick output directory {}: {error}", out.display())
    })?;

    // Interior: CELL-owned refs only. Exterior: reproduce load_exterior's
    // selected grid rectangle, including persistent-cell refs in that box.
    let cell = if let Some((min, max)) = bounds {
        let cell_entry = plugin
            .get(cell_form_id)
            .ok_or_else(|| format!("exterior CELL {cell_form_id} not found"))?;
        if cell_entry.header.kind != esm::sig::CELL {
            return Err(format!("form {cell_form_id} is not a CELL"));
        }
        let world_id = cell_entry
            .world
            .ok_or_else(|| format!("CELL {cell_form_id} has no parent WRLD"))?;
        let world_entry = plugin
            .get(world_id)
            .ok_or_else(|| format!("parent WRLD {world_id} for CELL {cell_form_id} not found"))?;
        let world_record = plugin
            .record(world_entry)
            .map_err(|error| format!("reading parent WRLD {world_id}: {error}"))?;
        let world_editor_id = world_record.editor_id().unwrap_or_default().to_string();
        if world_editor_id.is_empty() {
            return Err(format!("parent WRLD {world_id} has no EDID"));
        }
        let radius_cells = exterior_region_radius((min, max))?;
        let center_xy = [min[0] + 2048.0, min[1] + 2048.0];
        let (cell, _terrain) = crate::exterior::load_exterior(
            plugin,
            &world_editor_id,
            center_xy,
            radius_cells,
            editor_id,
        )?;
        if cell.form_id != cell_form_id {
            return Err(format!(
                "exterior bounds {min:?}..{max:?} resolve to CELL {}, expected {}",
                cell.form_id, cell_form_id
            ));
        }
        cell
    } else {
        let cell = load_cell(plugin, editor_id)?;
        if cell.form_id != cell_form_id {
            return Err(format!(
                "interior EDID {editor_id} resolves to CELL {}, expected {}",
                cell.form_id, cell_form_id
            ));
        }
        cell
    };

    let mut pick_builder = crate::pick_bake::PickBuilder::new(archives, euler);
    pick_builder.append_cell_rows(plugin, &cell, editor_id)?;

    // Preserve the full bake's FNV_ACTORS switch and actor ordering. Actor
    // pick indices are filtered against the already-written <base EDID>.dialogue
    // files by PickBuilder::append_talkable_actors.
    if std::env::var("FNV_ACTORS").as_deref() != Ok("0") {
        let found = if let Some((min, max)) = bounds {
            crate::actors::bake_actors_where(plugin, archives, &|entry, position| {
                entry.top_group == esm::sig::WRLD
                    && position[0] >= min[0]
                    && position[0] < max[0]
                    && position[1] >= min[1]
                    && position[1] < max[1]
            })
        } else {
            crate::actors::bake_actors(plugin, cell_form_id, archives)
        };
        match found {
            Ok(actors) => pick_builder.append_talkable_actors(&actors, out),
            Err(error) => eprintln!("actors: skipped ({error})"),
        }
    }

    match bounds {
        Some((min, max)) => {
            pick_builder.append_doors(plugin, &|entry, position| {
                entry.world.is_some()
                    && position[0] >= min[0]
                    && position[0] <= max[0]
                    && position[1] >= min[1]
                    && position[1] <= max[1]
            });
        }
        None => {
            pick_builder.append_doors(plugin, &|entry, _position| {
                entry.cell == Some(cell_form_id)
            });
        }
    }

    let activators = match bounds {
        Some((min, max)) => pick_builder.append_activators(plugin, &|entry, position| {
            entry.world.is_some()
                && position[0] >= min[0]
                && position[0] <= max[0]
                && position[1] >= min[1]
                && position[1] <= max[1]
        }),
        None => pick_builder.append_activators(plugin, &|entry, _position| {
            entry.cell == Some(cell_form_id)
        }),
    };

    let terminals = match bounds {
        Some((min, max)) => pick_builder.append_terminals(plugin, &|entry, position| {
            entry.world.is_some()
                && position[0] >= min[0]
                && position[0] <= max[0]
                && position[1] >= min[1]
                && position[1] <= max[1]
        }),
        None => pick_builder.append_terminals(plugin, &|entry, _position| {
            entry.cell == Some(cell_form_id)
        }),
    };

    // c-367: reference positions for package locations.
    let refs = match bounds {
        Some((min, max)) => crate::pick_bake::ref_positions_text(plugin, &|entry, p| entry.world.is_some() && p[0] >= min[0] && p[0] <= max[0] && p[1] >= min[1] && p[1] <= max[1]),
        None => crate::pick_bake::ref_positions_text(plugin, &|entry, _p| entry.cell == Some(cell_form_id)),
    };
    fs::write(out.join(format!("{editor_id}.refs")), &refs).map_err(|e| e.to_string())?;
    // c-361: furniture (pick kind 7, `.furn` rows).
    let furniture = match bounds {
        Some((min, max)) => pick_builder.append_furniture(plugin, &|entry, position| {
            entry.world.is_some() && position[0] >= min[0] && position[0] <= max[0] && position[1] >= min[1] && position[1] <= max[1]
        }),
        None => pick_builder.append_furniture(plugin, &|entry, _position| entry.cell == Some(cell_form_id)),
    };
    let (pick_boxes, pick_stats) = pick_builder.finish();
    write_pick_outputs(out, editor_id, &activators, &terminals, &furniture, &pick_boxes)?;
    Ok(pick_stats)
}

fn resolve_pick_cell_target(
    plugin: &Plugin,
    requested_editor_id: &str,
) -> Result<(String, esm::FormId, Option<([f32; 2], [f32; 2])>), String> {
    let entry = plugin
        .find_by_editor_id(requested_editor_id, Some(esm::sig::CELL))
        .map_err(|error| format!("find CELL {requested_editor_id}: {error}"))?
        .ok_or_else(|| format!("CELL {requested_editor_id} not found"))?;

    let Some(world_id) = entry.world else {
        return Ok((
            requested_editor_id.to_string(),
            entry.header.form_id,
            None,
        ));
    };

    let record = plugin
        .record(entry)
        .map_err(|error| format!("reading CELL {requested_editor_id}: {error}"))?;
    let xclc = record
        .get(esm::FourCC::new(b"XCLC"))
        .ok_or_else(|| format!("exterior CELL {requested_editor_id} has no XCLC"))?;
    if xclc.data.len() < 8 {
        return Err(format!(
            "exterior CELL {requested_editor_id} has truncated XCLC ({} bytes)",
            xclc.data.len()
        ));
    }
    let grid_x = i32::from_le_bytes(xclc.data[0..4].try_into().unwrap());
    let grid_y = i32::from_le_bytes(xclc.data[4..8].try_into().unwrap());
    let world_entry = plugin
        .get(world_id)
        .ok_or_else(|| format!("parent WRLD {world_id} for {requested_editor_id} not found"))?;
    let world_record = plugin
        .record(world_entry)
        .map_err(|error| format!("reading parent WRLD {world_id}: {error}"))?;
    let world_editor_id = world_record.editor_id().unwrap_or_default();
    if world_editor_id.is_empty() {
        return Err(format!("parent WRLD {world_id} has no EDID"));
    }

    Ok((
        format!("{world_editor_id}_{grid_x}_{grid_y}"),
        entry.header.form_id,
        Some(grid_pick_bounds(grid_x, grid_y)),
    ))
}

fn add_pick_stats(
    total: &mut crate::pick_bake::PickStats,
    next: crate::pick_bake::PickStats,
) {
    total.item_rows += next.item_rows;
    total.container_rows += next.container_rows;
    total.actor_rows += next.actor_rows;
    total.door_rows += next.door_rows;
    total.activator_rows += next.activator_rows;
    total.terminal_rows += next.terminal_rows;
    total.boxes_written += next.boxes_written;
    total.missing_bounds += next.missing_bounds;
}

pub fn run_pick_rebake(
    data: &Path,
    out: &Path,
    euler: &str,
    args: &[String],
) -> Result<(), String> {
    if args.is_empty() {
        return Err("usage: pick-rebake <CELL EDID...> | --interiors | --world <WorldEDID>".into());
    }

    let plugin = Plugin::open(crate::esm_path(data)).map_err(|error| error.to_string())?;
    let archives = ArchiveSet::open(
        data,
        &["Update.bsa", "Fallout - Meshes.bsa", "Fallout - Misc.bsa"],
    )?;
    fs::create_dir_all(out).map_err(|error| error.to_string())?;

    let mut targets: Vec<(
        String,
        esm::FormId,
        Option<([f32; 2], [f32; 2])>,
    )> = Vec::new();

    match args[0].as_str() {
        "--interiors" => {
            if args.len() != 1 {
                return Err("pick-rebake --interiors takes no additional arguments".into());
            }
            for entry in plugin.records().iter().filter(|entry| {
                entry.header.kind == esm::sig::CELL && entry.world.is_none()
            }) {
                let record = plugin
                    .record(entry)
                    .map_err(|error| format!("reading interior CELL {}: {error}", entry.header.form_id))?;
                let is_interior = record
                    .get(esm::FourCC::new(b"DATA"))
                    .and_then(|subrecord| subrecord.data.first().copied())
                    .is_some_and(|flags| flags & 1 != 0);
                if !is_interior {
                    continue;
                }
                let Some(editor_id) = record.editor_id().filter(|value| !value.is_empty()) else {
                    continue;
                };
                targets.push((
                    editor_id.to_string(),
                    entry.header.form_id,
                    None,
                ));
            }
        }
        "--world" => {
            if args.len() != 2 || args[1].is_empty() {
                return Err("usage: pick-rebake --world <WorldEDID>".into());
            }
            let world_editor_id = args[1].as_str();
            for cell in crate::world::enumerate_world_cells(&plugin, world_editor_id)? {
                let editor_id = format!(
                    "{}_{}_{}",
                    world_editor_id,
                    cell.grid_x,
                    cell.grid_y
                );
                targets.push((
                    editor_id,
                    cell.form_id,
                    Some(grid_pick_bounds(cell.grid_x, cell.grid_y)),
                ));
            }
        }
        _ => {
            if args.iter().any(|argument| argument.starts_with("--")) {
                return Err("use either CELL EditorIDs, --interiors, or --world <WorldEDID>".into());
            }
            for editor_id in args {
                targets.push(resolve_pick_cell_target(&plugin, editor_id)?);
            }
        }
    }

    if targets.is_empty() {
        return Err("pick-rebake selected no cells".into());
    }

    let mut total = crate::pick_bake::PickStats::default();
    let mut completed = 0usize;
    let mut failures = Vec::new();
    for (editor_id, cell_form_id, bounds) in &targets {
        match write_cell_picks(
            &plugin,
            &archives,
            euler,
            *cell_form_id,
            editor_id,
            *bounds,
            out,
        ) {
            Ok(stats) => {
                completed += 1;
                add_pick_stats(&mut total, stats);
                println!(
                    "{editor_id}: boxes={} item={} container={} actor={} door={} activator={} terminal={} missing={}",
                    stats.boxes_written,
                    stats.item_rows,
                    stats.container_rows,
                    stats.actor_rows,
                    stats.door_rows,
                    stats.activator_rows,
                    stats.terminal_rows,
                    stats.missing_bounds,
                );
            }
            Err(error) => {
                // c-369: two CELLs at one grid share the name World_x_y; the one load_exterior does not pick is covered by the other.
                if error.contains("resolve to CELL") && targets.iter().filter(|(name, _, _)| name == editor_id).count() > 1 {
                    println!("{editor_id}: duplicate grid CELL {cell_form_id}: covered by the selected one");
                    continue;
                }
                eprintln!("{editor_id}: FAILED: {error}");
                failures.push(format!("{editor_id}: {error}"));
            }
        }
    }

    println!(
        "pick-rebake total: cells={} completed={} failed={} boxes={} item={} container={} actor={} door={} activator={} terminal={} missing={}",
        targets.len(),
        completed,
        failures.len(),
        total.boxes_written,
        total.item_rows,
        total.container_rows,
        total.actor_rows,
        total.door_rows,
        total.activator_rows,
        total.terminal_rows,
        total.missing_bounds,
    );

    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "pick-rebake failed for {} cell(s): {}",
            failures.len(),
            failures.join("; ")
        ))
    }
}

fn mat3_to_quat(m: [[f32; 3]; 3]) -> [f32; 4] {
    let trace = m[0][0] + m[1][1] + m[2][2];
    let (x, y, z, w);
    if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        w = 0.25 * s;
        x = (m[2][1] - m[1][2]) / s;
        y = (m[0][2] - m[2][0]) / s;
        z = (m[1][0] - m[0][1]) / s;
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).max(0.0).sqrt() * 2.0;
        w = (m[2][1] - m[1][2]) / s;
        x = 0.25 * s;
        y = (m[0][1] + m[1][0]) / s;
        z = (m[0][2] + m[2][0]) / s;
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).max(0.0).sqrt() * 2.0;
        w = (m[0][2] - m[2][0]) / s;
        x = (m[0][1] + m[1][0]) / s;
        y = 0.25 * s;
        z = (m[1][2] + m[2][1]) / s;
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).max(0.0).sqrt() * 2.0;
        w = (m[1][0] - m[0][1]) / s;
        x = (m[0][2] + m[2][0]) / s;
        y = (m[1][2] + m[2][1]) / s;
        z = 0.25 * s;
    }
    let len = (x*x + y*y + z*z + w*w).sqrt().max(1.0e-8);
    [x / len, y / len, z / len, w / len]
}

fn scaled_shape(shape: PhysicsShape, scale: f32) -> PhysicsShape {
    let s = scale.abs().max(0.001);
    match shape {
        PhysicsShape::Sphere { radius } => PhysicsShape::Sphere { radius: radius * s },
        PhysicsShape::Box { half_extents } => PhysicsShape::Box {
            half_extents: half_extents.map(|v| v * s),
        },
        PhysicsShape::Hull { vertices } => PhysicsShape::Hull {
            vertices: vertices.into_iter().map(|v| [v[0] * scale, v[1] * scale, v[2] * scale]).collect(),
        },
    }
}

fn flush_dyn_mesh(
    body: &mut DynBakeBody,
    material: u32,
    vertices: &mut Vec<u8>,
    indices: &mut Vec<u8>,
    bounds_min: &mut [f32; 3],
    bounds_max: &mut [f32; 3],
) {
    if indices.is_empty() { return; }
    body.meshes.push(DynBakeMesh {
        material,
        vertices: std::mem::take(vertices),
        indices: std::mem::take(indices),
        aabb_min: *bounds_min,
        aabb_max: *bounds_max,
    });
    *bounds_min = [f32::INFINITY; 3];
    *bounds_max = [f32::NEG_INFINITY; 3];
}

fn push_dyn_u32(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_le_bytes()); }
fn push_dyn_f32(out: &mut Vec<u8>, value: f32) { out.extend_from_slice(&value.to_le_bytes()); }

fn write_dyn_sidecar(path: &Path, bodies: &[DynBakeBody]) -> Result<(), String> {
    let mut out = Vec::new();
    out.extend_from_slice(b"FDYN");
    push_dyn_u32(&mut out, 2);
    push_dyn_u32(&mut out, bodies.len() as u32);
    for body in bodies {
        push_dyn_u32(&mut out, body.reference_id);
        push_dyn_u32(&mut out, body.base_form_id);
        for value in body.position { push_dyn_f32(&mut out, value); }
        for value in body.rotation { push_dyn_f32(&mut out, value); }
        push_dyn_f32(&mut out, body.mass.max(0.01));
        match body.shape.as_ref().ok_or_else(|| "dynamic body has no supported/fallback shape".to_string())? {
            PhysicsShape::Sphere { radius } => {
                push_dyn_u32(&mut out, 0);
                push_dyn_f32(&mut out, *radius);
            }
            PhysicsShape::Box { half_extents } => {
                push_dyn_u32(&mut out, 1);
                for value in half_extents { push_dyn_f32(&mut out, *value); }
            }
            PhysicsShape::Hull { vertices } => {
                if vertices.len() < 4 || vertices.len() > 64 { return Err("dynamic hull vertex count outside 4..=64".into()); }
                push_dyn_u32(&mut out, 2);
                push_dyn_u32(&mut out, vertices.len() as u32);
                for vertex in vertices { for value in vertex { push_dyn_f32(&mut out, *value); } }
            }
        }
        push_dyn_u32(&mut out, body.meshes.len() as u32);
        for mesh in &body.meshes {
            push_dyn_u32(&mut out, mesh.material);
            push_dyn_u32(&mut out, (mesh.vertices.len() / 24) as u32);
            push_dyn_u32(&mut out, (mesh.indices.len() / 2) as u32);
            for value in mesh.aabb_min { push_dyn_f32(&mut out, value); }
            for value in mesh.aabb_max { push_dyn_f32(&mut out, value); }
            out.extend_from_slice(&mesh.vertices);
            out.extend_from_slice(&mesh.indices);
        }
    }
    fs::write(path, out).map_err(|e| format!("writing {}: {e}", path.display()))
}

pub struct ArchiveSet {
    pub archives: Vec<(String, Archive)>,
    /// c-054 test-mod overlay (owner 2026-11-28, non-release, see RELEASE_STRIP.md): lower-case `meshes\\…` path → loose file
    loose: BTreeMap<String, std::path::PathBuf>,
    /// every overlay file actually read (for RELEASE_STRIP.md / logs/bake/mods_used.txt)
    pub mods_used: std::sync::Mutex<std::collections::BTreeSet<String>>,
}

impl ArchiveSet {
    pub fn open(data: &Path, names: &[&str]) -> Result<Self, String> {
        let mut archives = Vec::new();
        // c-054: mods first (they win). Root: FNV_MODS or ../mods-test (one sub-folder per mod, Data layout inside;
        // folders sorted by name, a later folder wins). The game install itself is never written to (C-01).
        let mut loose = BTreeMap::new();
        let root = std::path::PathBuf::from(std::env::var("FNV_MODS").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../../mods-test").into()));
        if let Ok(rd) = fs::read_dir(&root) {
            let mut mods: Vec<std::path::PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            mods.sort();
            for m in mods.iter().rev() {
                if let Ok(rd2) = fs::read_dir(m) { for e in rd2.flatten() { let p = e.path(); if p.extension().map_or(false, |x| x.eq_ignore_ascii_case("bsa")) { if let Ok(a) = Archive::open(&p) { archives.push((format!("mod:{}", p.display()), a)); } } } }
            }
            for m in &mods { index_loose(m, m, &mut loose); } // later folders overwrite earlier ones
            if !loose.is_empty() || !archives.is_empty() { eprintln!("mod overlay {}: {} loose files, {} mod archives", root.display(), loose.len(), archives.len()); }
        }
        for n in names {
            let p = data.join(n);
            if p.exists() {
                if let Ok(a) = Archive::open(&p) {
                    archives.push((n.to_string(), a));
                }
            }
        }
        Ok(Self { archives, loose, mods_used: Default::default() })
    }
    pub fn read(&self, path: &str) -> Option<(Vec<u8>, String)> {
        let key = path.replace('/', "\\").to_lowercase();
        if let Some(f) = self.loose.get(&key) {
            if let Ok(b) = fs::read(f) { if let Ok(mut u) = self.mods_used.lock() { u.insert(f.display().to_string()); } return Some((b, format!("mod:{}", f.display()))); }
        }
        for (n, a) in &self.archives {
            if let Some(fe) = a.find(path) {
                if let Ok(b) = a.read(fe) {
                    if n.starts_with("mod:") { if let Ok(mut u) = self.mods_used.lock() { u.insert(format!("{n}::{path}")); } }
                    return Some((b, n.clone()));
                }
            }
        }
        None
    }
}

pub fn norm_mesh(m: &str) -> String {
    let mut s = m.replace('/', "\\").to_lowercase();
    if !s.starts_with("meshes\\") {
        s = format!("meshes\\{s}");
    }
    s
}
fn norm_tex(t: &str) -> String {
    let mut s = t.replace('/', "\\").to_lowercase();
    if s.starts_with("data\\") {
        s = s[5..].to_string();
    }
    if !s.starts_with("textures\\") {
        s = format!("textures\\{s}");
    }
    s
}

// material key → id (ids are assigned while collecting triangles; materials are written after the textures)
#[derive(Clone, Ord, PartialOrd, Eq, PartialEq)]
struct MatKey {
    diffuse: String,
    glow: String,
    flags: u16,
    alpha_ref: u8,
}

fn mat_id_for(map: &mut BTreeMap<MatKey, u32>, list: &mut Vec<MatKey>, k: MatKey) -> u32 {
    if let Some(&id) = map.get(&k) { return id; }
    let id = list.len() as u32;
    list.push(k.clone());
    map.insert(k, id);
    id
}

// Opaque chunks can share a material across spatial buckets. Keep LOD class,
// XL building group and far/near tier separate; translucent chunks retain
// their original spatial buckets for sorting and depth-order behaviour.
fn chunk_bucket_key(
    cx: i32,
    cy: i32,
    cz: i32,
    mat_id: u32,
    class: u8,
    group: u16,
    far: bool,
    translucent: bool,
    room_id: u32,
) -> (i32, i32, i32, u32, u8, u16, bool, u32) {
    if translucent {
        (cx, cy, cz, mat_id, class, group, far, room_id)
    } else {
        (0, 0, 0, mat_id, class, group, far, room_id)
    }
}

fn packed_chunk_class(material_flags: u16) -> u8 {
    if material_flags & 2 != 0 { 2 } else if material_flags & 1 != 0 { 1 } else { 0 }
}
/// Mirror PakWriter::build: blend class, material ID, then first vertex.
fn sort_chunk_room_rows(rows: &mut Vec<(u8, u32, u32, u32)>) {
    rows.sort_by_key(|row| (row.0, row.1, row.2));
}

#[cfg(test)]
mod room_chunk_bucket_tests {
    use super::{chunk_bucket_key, packed_chunk_class, sort_chunk_room_rows};
    #[test]
    fn identical_spatial_material_buckets_do_not_merge_across_rooms() {
        let a = chunk_bucket_key(1, 2, 3, 7, 0, u16::MAX, false, false, 0x1000);
        let b = chunk_bucket_key(1, 2, 3, 7, 0, u16::MAX, false, false, 0x2000);
        let unassigned = chunk_bucket_key(1, 2, 3, 7, 0, u16::MAX, false, false, crate::cell::UNASSIGNED_ROOM);
        assert_ne!(a, b);
        assert_ne!(a, unassigned);
        assert_eq!(a.0, 0);
        assert_eq!(a.7, 0x1000);
    }
    #[test]
    fn chunk_room_rows_match_final_vpak_chunk_sort() {
        let mut rows = vec![
            (packed_chunk_class(0), 0, 100, 0x1000),
            (packed_chunk_class(2), 0, 200, 0x2000),
            (packed_chunk_class(1), 0, 150, 0x3000),
            (packed_chunk_class(0), 1, 50, 0x4000),
        ];
        sort_chunk_room_rows(&mut rows);
        assert_eq!(rows.iter().map(|row| row.3).collect::<Vec<_>>(),
            vec![0x1000, 0x4000, 0x3000, 0x2000]);
    }
}

fn estimated_merged_chunk_count(
    chunks: &[ChunkEntry],
    materials: &[MaterialEntry],
) -> usize {
    let mut grouped = BTreeMap::<(u32, u8, u16, u8), usize>::new();
    let mut after = 0usize;
    for chunk in chunks {
        let flags = materials[chunk.material as usize].flags;
        if flags & (1 << 5) != 0 {
            after += 1;
            continue;
        }
        let key = (chunk.material, chunk.size_class, chunk.far_group, chunk.flags);
        *grouped.entry(key).or_default() += chunk.vertex_count as usize;
    }
    for vertices in grouped.values() {
        after += (vertices + 65_534) / 65_535;
    }
    after
}
#[derive(Debug, Default)]
struct MaterialChunkStats {
    material_id: usize,
    chunks: u32,
    triangles: u64,
    projected_bounds_px2: f64,
}

// Approximate one chunk by its AABB's bounding sphere at a fixed reference
// distance. Summing these areas intentionally does not claim to model overlap.
fn projected_chunk_bounds_px2(chunk: &ChunkEntry, distance: f32) -> f64 {
    let extent = [
        (chunk.aabb_max[0] - chunk.aabb_min[0]) as f64,
        (chunk.aabb_max[1] - chunk.aabb_min[1]) as f64,
        (chunk.aabb_max[2] - chunk.aabb_min[2]) as f64,
    ];
    if extent.iter().any(|v| !v.is_finite() || *v < 0.0) {
        return 0.0;
    }
    let radius = 0.5 * (extent[0] * extent[0] + extent[1] * extent[1] + extent[2] * extent[2]).sqrt();
    if !radius.is_finite() || radius <= 0.0 || !distance.is_finite() || distance <= 0.0 {
        return 0.0;
    }
    let focal_px = 544.0f64 / (2.0 * (35.0f64.to_radians()).tan());
    let radius_px = focal_px * radius / distance as f64;
    (std::f64::consts::PI * radius_px * radius_px).min((960.0 * 544.0) as f64)
}

fn collect_material_chunk_stats(pak: &Pak<'_>, distance: f32) -> Vec<MaterialChunkStats> {
    let mut rows: Vec<MaterialChunkStats> = (0..pak.materials.len())
        .map(|material_id| MaterialChunkStats { material_id, ..MaterialChunkStats::default() })
        .collect();
    for chunk in &pak.chunks {
        let Some(row) = rows.get_mut(chunk.material as usize) else { continue };
        row.chunks = row.chunks.saturating_add(1);
        row.triangles = row.triangles.saturating_add((chunk.index_count / 3) as u64);
        row.projected_bounds_px2 += projected_chunk_bounds_px2(chunk, distance);
    }
    rows.retain(|row| row.chunks != 0);
    rows.sort_by(|a, b| {
        b.projected_bounds_px2
            .partial_cmp(&a.projected_bounds_px2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.triangles.cmp(&a.triangles))
            .then_with(|| a.material_id.cmp(&b.material_id))
    });
    rows
}

fn texture_description(pak: &Pak<'_>, texture_id: u32) -> String {
    if texture_id == u32::MAX {
        return "none".to_string();
    }
    match pak.textures.get(texture_id as usize) {
        Some(texture) => format!(
            "{}x{} {} mips={} bytes={} hash={:016X}",
            texture.width,
            texture.height,
            std::str::from_utf8(&texture.fourcc).unwrap_or("????"),
            texture.mips,
            texture.data_len,
            texture.name_hash,
        ),
        None => format!("invalid-texture-{texture_id}"),
    }
}
fn parse_material_sources(text: &str) -> BTreeMap<u32, Vec<String>> {
    let mut grouped = BTreeMap::<u32, BTreeSet<String>>::new();
    for line in text.lines() {
        let Some((raw_id, raw_path)) = line.split_once('\t') else { continue };
        let Ok(material_id) = raw_id.parse::<u32>() else { continue };
        let path = raw_path.trim();
        if !path.is_empty() {
            grouped.entry(material_id).or_default().insert(path.to_string());
        }
    }
    grouped.into_iter().map(|(id, paths)| (id, paths.into_iter().collect())).collect()
}
fn load_material_sources(path: &Path) -> BTreeMap<u32, Vec<String>> {
    let Ok(text) = fs::read_to_string(path) else { return BTreeMap::new() };
    parse_material_sources(&text)
}

#[cfg(test)]
mod material_source_tests {
    use super::parse_material_sources;

    #[test]
    fn source_sidecar_groups_sorts_deduplicates_and_skips_bad_rows() {
        let parsed = parse_material_sources(
            "1\tmeshes\\effects\\smoke_b.nif\n0\tmeshes\\effects\\ray.nif\n1\tmeshes\\effects\\smoke_a.nif\n1\tmeshes\\effects\\smoke_b.nif\nbad\tignored.nif\n2\t  \n",
        );
        assert_eq!(parsed.get(&0).unwrap(), &vec!["meshes\\effects\\ray.nif".to_string()]);
        assert_eq!(
            parsed.get(&1).unwrap(),
            &vec![
                "meshes\\effects\\smoke_a.nif".to_string(),
                "meshes\\effects\\smoke_b.nif".to_string(),
            ]
        );
        assert!(!parsed.contains_key(&2));
    }
}

pub fn run_chunk_stats(path: &str, detail: bool) -> Result<(), String> {
    let bytes = fs::read(path).map_err(|e| format!("reading {path}: {e}"))?;
    let pak = Pak::parse(&bytes).map_err(|e| format!("parsing {path}: {e}"))?;
    let material_sources = load_material_sources(&Path::new(path).with_extension("mat-sources.txt"));
    let after = estimated_merged_chunk_count(&pak.chunks, &pak.materials);
    println!("pack: {path}");
    println!("chunks_before: {}", pak.chunks.len());
    println!("chunks_after_estimated: {after}");
    println!("draw_calls_saved_estimated: {}", pak.chunks.len().saturating_sub(after));
    if detail {
        let distance = std::env::var("FNV_CHUNK_STATS_DISTANCE")
            .ok()
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| value.is_finite() && *value > 0.0)
            .unwrap_or(500.0);
        let light_radius_sum: f64 = pak.lights.iter().map(|light| light.radius.max(0.0) as f64).sum();
        let max_light_radius = pak.lights.iter().map(|light| light.radius).fold(0.0f32, f32::max);
        println!("lights: count={} radius_sum={:.1} max_radius={:.1}", pak.lights.len(), light_radius_sum, max_light_radius);
        println!("area_estimate: sum of projected chunk bounding-sphere areas at {distance:.1}u; 960x544, 70deg vertical FOV; no overlap/occlusion removal");
        for row in collect_material_chunk_stats(&pak, distance) {
            let material = pak.materials[row.material_id];
            println!(
                "material {:4}: chunks={:4} tris={:7} bounds_px2~{:10.0} alpha_test={} alpha_blend={} translucent={} two_sided={} z_test={} z_write={} alpha_ref={:3} flags={:#06x} source_nifs=[{}] diffuse=[{}] glow=[{}]",
                row.material_id,
                row.chunks,
                row.triangles,
                row.projected_bounds_px2,
                material.flags & 1 != 0,
                material.flags & 2 != 0,
                material.flags & 32 != 0,
                material.flags & 4 != 0,
                material.flags & (1 << 6) == 0,
                material.flags & (1 << 7) == 0,
                material.alpha_ref,
                material.flags,
                material_sources.get(&(row.material_id as u32)).map(|paths| paths.join(" | ")).unwrap_or_else(|| "not recorded".to_string()),
                texture_description(&pak, material.diffuse_tex),
                texture_description(&pak, material.glow_tex),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod chunk_stats_detail_tests {
    use super::{collect_material_chunk_stats, texture_description};
    use vpak::{ChunkEntry, MaterialEntry, Pak, PakWriter};

    #[test]
    fn detail_stats_read_a_textured_vpak_with_alpha_test_and_translucent_materials() {
        let mut writer = PakWriter::new();
        let diffuse = writer.add_texture(*b"DXT1", 64, 64, 7, 0x1122, vec![0; 2744]);
        let glow = writer.add_texture(*b"DXT5", 32, 32, 6, 0x3344, vec![0; 1392]);
        writer.add_material(MaterialEntry {
            diffuse_tex: diffuse,
            glow_tex: glow,
            flags: 1,
            alpha_ref: 128,
        });
        writer.add_material(MaterialEntry {
            diffuse_tex: glow,
            glow_tex: u32::MAX,
            flags: 2 | 32,
            alpha_ref: 0,
        });
        writer.add_chunk(ChunkEntry {
            material: 0,
            first_index: 0,
            index_count: 3,
            first_vertex: 0,
            vertex_count: 3,
            aabb_min: [-5.0, -5.0, -5.0],
            aabb_max: [5.0, 5.0, 5.0],
            quant_origin: [0.0; 3],
            quant_scale: 1.0,
            lod1_first_index: 0,
            lod1_index_count: 3,
            size_class: 0,
            flags: 0,
            far_group: u16::MAX,
            group_center: [0.0; 3],
        });
        writer.add_chunk(ChunkEntry {
            material: 1,
            first_index: 3,
            index_count: 6,
            first_vertex: 3,
            vertex_count: 3,
            aabb_min: [-40.0, -20.0, -10.0],
            aabb_max: [40.0, 20.0, 10.0],
            quant_origin: [0.0; 3],
            quant_scale: 1.0,
            lod1_first_index: 3,
            lod1_index_count: 6,
            size_class: 1,
            flags: 0,
            far_group: u16::MAX,
            group_center: [0.0; 3],
        });
        writer.set_vertices(vec![0; 6 * 16]);
        let mut indices = Vec::new();
        for index in [0u16, 1, 2, 0, 1, 2, 2, 1, 0] {
            indices.extend_from_slice(&index.to_le_bytes());
        }
        writer.set_indices(indices);

        let bytes = writer.build();
        let pak = Pak::parse(&bytes).unwrap();
        let rows = collect_material_chunk_stats(&pak, 500.0);
        assert_eq!(rows.len(), 2);
        let cutout = rows.iter().find(|row| row.material_id == 0).unwrap();
        let translucent = rows.iter().find(|row| row.material_id == 1).unwrap();
        assert_eq!((cutout.chunks, cutout.triangles), (1, 1));
        assert_eq!((translucent.chunks, translucent.triangles), (1, 2));
        assert!(translucent.projected_bounds_px2 > cutout.projected_bounds_px2);
        assert_eq!(texture_description(&pak, diffuse), "64x64 DXT1 mips=7 bytes=2744 hash=0000000000001122");
        assert!(pak.materials[0].flags & 1 != 0);
        assert!(pak.materials[1].flags & 32 != 0);
    }
}

/// [c-022] texel density: world units covered by one UV unit, sqrt(world area / uv area) per triangle.
fn add_density(d: &mut BTreeMap<String, Vec<f32>>, path: &str, v: &[BakedVert; 3]) {
    if path.is_empty() { return; }
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let (e1, e2) = (sub(v[1].pos, v[0].pos), sub(v[2].pos, v[0].pos));
    let c = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
    let aw = 0.5 * (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
    let (u1, u2) = ([v[1].uv[0] - v[0].uv[0], v[1].uv[1] - v[0].uv[1]], [v[2].uv[0] - v[0].uv[0], v[2].uv[1] - v[0].uv[1]]);
    let auv = 0.5 * (u1[0] * u2[1] - u1[1] * u2[0]).abs();
    if auv > 1e-9 && aw > 1e-6 { d.entry(path.to_string()).or_default().push((aw / auv).sqrt()); }
}

/// Texture edge for one texture: the 90th-percentile density × screen pixels per world unit at TEX_DIST,
/// rounded up to a power of two, clamped to [min_cap, cap]. Owner (v11): walls pixelated at 128, objects fine
/// → big tiled surfaces get the max, small objects the min.
fn edge_for(d: Option<&Vec<f32>>, min_cap: u32, cap: u32) -> u32 {
    let dist: f32 = std::env::var("FNV_TEX_DIST").ok().and_then(|s| s.parse().ok()).unwrap_or(500.0); // 500: walls/floor/ceiling + large furniture → 256, rest 128 (house: 33 vs 116; 800 dropped the floor)
    let px_per_unit = 544.0 / (2.0 * dist * (35.0f32).to_radians().tan()); // 960×544, 70° vertical fov (app)
    let Some(d) = d.filter(|d| !d.is_empty()) else { return cap };
    let mut s = d.clone();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p90 = s[(s.len() * 9 / 10).min(s.len() - 1)];
    ((p90 * px_per_unit).max(1.0) as u32).next_power_of_two().clamp(min_cap, cap)
}

fn load_texture(tex_bsa: &ArchiveSet, writer: &mut PakWriter, path: &str, cap: u32) -> Option<u32> {
    let (tdata, _) = tex_bsa.read(path)?;
    if tdata.len() < 128 || &tdata[0..4] != b"DDS " { return None; }
    let height = u32::from_le_bytes([tdata[12], tdata[13], tdata[14], tdata[15]]);
    let width = u32::from_le_bytes([tdata[16], tdata[17], tdata[18], tdata[19]]);
    let mips = u32::from_le_bytes([tdata[28], tdata[29], tdata[30], tdata[31]]).max(1);
    let fourcc = std::str::from_utf8(&tdata[84..88]).unwrap_or("????").trim_end_matches('\0').to_string();
    let payload = &tdata[128..];
    let (ow, oh, om, stripped) = strip_mips(&fourcc, width, height, mips, payload, cap);
    let fcc = match fourcc.as_str() { "DXT1" => *b"DXT1", "DXT3" => *b"DXT3", "DXT5" => *b"DXT5", _ => *b"RGBA" };
    let data = if &fcc == b"RGBA" { decode_mip0_rgba(&fourcc, width, height, payload).unwrap_or(stripped) } else { stripped };
    Some(writer.add_texture(fcc, ow as u16, oh as u16, om as u16, fnv1a_hash(path), data))
}
/// Consolidate processed texture payloads from every VPAK in the output
/// directory. This is intentionally a post-bake step: existing cell packs and
/// the legacy run_bake path are left untouched.
pub fn run_asset_bake(out: &Path) -> Result<(), String> {
    fs::create_dir_all(out).map_err(|e| format!("creating {}: {e}", out.display()))?;
    let mut packs = Vec::new();
    for entry in fs::read_dir(out).map_err(|e| format!("listing {}: {e}", out.display()))? {
        let path = entry.map_err(|e| format!("reading output directory entry: {e}"))?.path();
        if path.extension().and_then(|s| s.to_str()).map_or(false, |s| s.eq_ignore_ascii_case("vpak")) {
            packs.push(path);
        }
    }
    packs.sort();
    if packs.is_empty() {
        return Err(format!("no .vpak cell packs found in {}", out.display()));
    }

    let mut writer = AssetWriter::new();
    let (mut texture_refs, mut duplicates) = (0usize, 0usize);
    for path in &packs {
        let bytes = fs::read(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
        let pak = Pak::parse(&bytes).map_err(|e| format!("parsing {}: {e}", path.display()))?;
        for (index, texture) in pak.textures.iter().enumerate() {
            let payload = pak.texture_data(index)
                .ok_or_else(|| format!("{} texture {index} has an invalid payload range", path.display()))?;
            let before = writer.len();
            writer.add_texture(
                texture.name_hash,
                texture.fourcc,
                texture.width,
                texture.height,
                texture.mips,
                payload.to_vec(),
            ).map_err(|e| format!("{} texture {index}: {e}", path.display()))?;
            if writer.len() == before { duplicates += 1; }
            texture_refs += 1;
        }
    }

    let unique_variants = writer.len();
    let bytes = writer.build().map_err(|e| format!("building VAST: {e}"))?;
    let path = out.join("assets.vast");
    fs::write(&path, &bytes).map_err(|e| format!("writing {}: {e}", path.display()))?;
    println!(
        "VAST {}: cell_packs={} texture_refs={} unique_variants={} duplicate_refs={} bytes={}",
        path.display(), packs.len(), texture_refs, unique_variants, duplicates, bytes.len()
    );
    Ok(())
}

/// Inspect a VAST file without copying its payloads beyond the input buffer.
pub fn run_asset_inspect(path: &Path) -> Result<(), String> {
    let bytes = fs::read(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let store = AssetStore::parse(&bytes).map_err(|e| format!("parsing {}: {e}", path.display()))?;
    let mut by_kind = BTreeMap::<String, usize>::new();
    let mut payload_bytes = 0u64;
    for entry in store.entries() {
        *by_kind.entry(String::from_utf8_lossy(&entry.kind).into_owned()).or_default() += 1;
        payload_bytes = payload_bytes.saturating_add(entry.data_len);
    }
    println!(
        "VAST v1: {} unique assets, {} payload bytes, {} file bytes, kinds {:?}",
        store.len(), payload_bytes, bytes.len(), by_kind
    );
    let limit = std::env::var("FNV_ASSET_INSPECT_LIMIT")
        .ok().and_then(|s| s.parse::<usize>().ok()).unwrap_or(200);
    for index in 0..store.len().min(limit) {
        let Some(entry) = store.entry(index) else { continue };
        println!(
            "  id={:016X} source={:016X} {:4} {:4} {:>5}x{:<5} mips={} bytes={} content={:016X}",
            entry.id, entry.source_hash, String::from_utf8_lossy(&entry.kind),
            String::from_utf8_lossy(&entry.format), entry.width, entry.height,
            entry.mips, entry.data_len, entry.content_hash
        );
    }
    if store.len() > limit {
        println!("  ... {} entries omitted (FNV_ASSET_INSPECT_LIMIT)", store.len() - limit);
    }
    Ok(())
}

#[derive(Copy)]
struct BakedVert {
    pos: [f32; 3],
    nrm: [f32; 3],
    uv: [f32; 2],
    color: [u8; 4],
    sun_visibility: u8, // c-340 S8: baked sun visibility (vertex byte 6)
}
const SHADOW_LEAF_TRIANGLES: usize = 8;
const SHADOW_RAY_EPSILON: f32 = 1.0e-3;
const SHADOW_ORIGIN_OFFSET: f32 = 2.0;
const SHADOW_DIRECTIONAL_DISTANCE: f32 = 1_000_000.0;
const SHADOW_INVALID_NODE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug)]
struct ShadowBvhTriangle {
    vertices: [[f32; 3]; 3],
    bounds_min: [f32; 3],
    bounds_max: [f32; 3],
    centroid: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
struct ShadowBvhNode {
    bounds_min: [f32; 3],
    bounds_max: [f32; 3],
    left: u32,
    right: u32,
    start: u32,
    count: u32,
}

/// Static CPU acceleration structure used only by the PC baker.
/// `order` stores triangle indices; leaf ranges are contiguous in that array.
/// The query path uses a fixed stack and does not allocate.
struct ShadowBvh {
    triangles: Vec<ShadowBvhTriangle>,
    order: Vec<u32>,
    nodes: Vec<ShadowBvhNode>,
}

impl ShadowBvh {
    /// Build a balanced BVH from world-space triangles. Degenerate and
    /// non-finite triangles are ignored rather than poisoning the hierarchy.
    fn build(input: impl IntoIterator<Item = [[f32; 3]; 3]>) -> Self {
        let mut triangles = Vec::new();
        for vertices in input {
            if vertices
                .iter()
                .flatten()
                .any(|value| !value.is_finite())
            {
                continue;
            }
            let edge_a = shadow_sub(vertices[1], vertices[0]);
            let edge_b = shadow_sub(vertices[2], vertices[0]);
            if shadow_length_squared(shadow_cross(edge_a, edge_b)) <= 1.0e-10 {
                continue;
            }
            let mut bounds_min = [f32::INFINITY; 3];
            let mut bounds_max = [f32::NEG_INFINITY; 3];
            for vertex in vertices {
                for axis in 0..3 {
                    bounds_min[axis] = bounds_min[axis].min(vertex[axis]);
                    bounds_max[axis] = bounds_max[axis].max(vertex[axis]);
                }
            }
            let centroid = [
                (vertices[0][0] + vertices[1][0] + vertices[2][0]) / 3.0,
                (vertices[0][1] + vertices[1][1] + vertices[2][1]) / 3.0,
                (vertices[0][2] + vertices[1][2] + vertices[2][2]) / 3.0,
            ];
            triangles.push(ShadowBvhTriangle {
                vertices,
                bounds_min,
                bounds_max,
                centroid,
            });
        }

        let mut bvh = Self {
            order: (0..triangles.len() as u32).collect(),
            triangles,
            nodes: Vec::new(),
        };
        if !bvh.triangles.is_empty() {
            let count = bvh.triangles.len();
            bvh.build_node(0, count);
        }
        bvh
    }

    /// Split at the median centroid on the longest bounds axis. Selection is
    /// linear on average, keeping construction near O(n log n) overall.
    fn build_node(&mut self, start: usize, end: usize) -> u32 {
        let mut bounds_min = [f32::INFINITY; 3];
        let mut bounds_max = [f32::NEG_INFINITY; 3];
        for order_index in start..end {
            let triangle = &self.triangles[self.order[order_index] as usize];
            for axis in 0..3 {
                bounds_min[axis] = bounds_min[axis].min(triangle.bounds_min[axis]);
                bounds_max[axis] = bounds_max[axis].max(triangle.bounds_max[axis]);
            }
        }

        let node_index = self.nodes.len() as u32;
        self.nodes.push(ShadowBvhNode {
            bounds_min,
            bounds_max,
            left: SHADOW_INVALID_NODE,
            right: SHADOW_INVALID_NODE,
            start: start as u32,
            count: (end - start) as u32,
        });

        if end - start <= SHADOW_LEAF_TRIANGLES {
            return node_index;
        }

        let extent = shadow_sub(bounds_max, bounds_min);
        let axis = if extent[0] >= extent[1] && extent[0] >= extent[2] {
            0
        } else if extent[1] >= extent[2] {
            1
        } else {
            2
        };
        let middle = start + (end - start) / 2;
        let triangles = &self.triangles;
        self.order[start..end].select_nth_unstable_by(middle - start, |left, right| {
            triangles[*left as usize].centroid[axis]
                .partial_cmp(&triangles[*right as usize].centroid[axis])
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let left = self.build_node(start, middle);
        let right = self.build_node(middle, end);
        let node = &mut self.nodes[node_index as usize];
        node.left = left;
        node.right = right;
        node.start = 0;
        node.count = 0;
        node_index
    }

    /// Return true when the finite ray segment intersects any triangle.
    /// `direction` need not be normalized; `max_distance` is measured in world
    /// units after normalization. A positive infinity max distance is allowed.
    fn occluded(&self, origin: [f32; 3], direction: [f32; 3], max_distance: f32) -> bool {
        if self.nodes.is_empty()
            || origin.iter().any(|value| !value.is_finite())
            || direction.iter().any(|value| !value.is_finite())
            || max_distance.is_nan()
            || max_distance <= SHADOW_RAY_EPSILON
        {
            return false;
        }
        let direction_length_squared = shadow_length_squared(direction);
        if !direction_length_squared.is_finite() || direction_length_squared <= 1.0e-12 {
            return false;
        }
        let inverse_length = direction_length_squared.sqrt().recip();
        let direction = shadow_scale(direction, inverse_length);
        let mut stack = [0u32; 64];
        let mut stack_len = 1usize;
        stack[0] = 0;

        while stack_len != 0 {
            stack_len -= 1;
            let node_index = stack[stack_len] as usize;
            let node = self.nodes[node_index];
            if !shadow_ray_aabb(
                origin,
                direction,
                max_distance,
                node.bounds_min,
                node.bounds_max,
            ) {
                continue;
            }

            if node.count != 0 {
                let end = node.start as usize + node.count as usize;
                for order_index in node.start as usize..end {
                    let triangle = &self.triangles[self.order[order_index] as usize];
                    if shadow_ray_triangle(
                        origin,
                        direction,
                        max_distance,
                        triangle.vertices,
                    ) {
                        return true;
                    }
                }
            } else {
                for child in [node.left, node.right] {
                    if child == SHADOW_INVALID_NODE {
                        continue;
                    }
                    let child_node = self.nodes[child as usize];
                    if !shadow_ray_aabb(
                        origin,
                        direction,
                        max_distance,
                        child_node.bounds_min,
                        child_node.bounds_max,
                    ) {
                        continue;
                    }
                    // A median-split BVH is balanced; 64 entries is far above
                    // the maximum pending depth for the supported bake sizes.
                    if stack_len == stack.len() {
                        return self.occluded_brute_force(origin, direction, max_distance);
                    }
                    stack[stack_len] = child;
                    stack_len += 1;
                }
            }
        }
        false
    }

    fn occluded_brute_force(
        &self,
        origin: [f32; 3],
        direction: [f32; 3],
        max_distance: f32,
    ) -> bool {
        self.triangles.iter().any(|triangle| {
            shadow_ray_triangle(origin, direction, max_distance, triangle.vertices)
        })
    }
}

fn shadow_dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn shadow_sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn shadow_scale(value: [f32; 3], scale: f32) -> [f32; 3] {
    [value[0] * scale, value[1] * scale, value[2] * scale]
}

fn shadow_cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn shadow_length_squared(value: [f32; 3]) -> f32 {
    shadow_dot(value, value)
}

fn shadow_offset_origin(position: [f32; 3], normal: [f32; 3]) -> Option<[f32; 3]> {
    if position.iter().chain(normal.iter()).any(|value| !value.is_finite()) {
        return None;
    }
    let normal_length_squared = shadow_length_squared(normal);
    if normal_length_squared <= 1.0e-12 {
        return None;
    }
    let unit_normal = shadow_scale(normal, normal_length_squared.sqrt().recip());
    Some(shadow_sub(
        position,
        shadow_scale(unit_normal, -SHADOW_ORIGIN_OFFSET),
    ))
}

/// Test a point-light ray from a surface. The origin is moved two world units
/// along the surface normal to avoid immediately hitting the source triangle.
fn shadowed_to_point(
    bvh: &ShadowBvh,
    position: [f32; 3],
    normal: [f32; 3],
    light_position: [f32; 3],
) -> bool {
    let Some(origin) = shadow_offset_origin(position, normal) else {
        return false;
    };
    let direction = shadow_sub(light_position, origin);
    let distance = shadow_length_squared(direction).sqrt();
    if !distance.is_finite() || distance <= SHADOW_RAY_EPSILON {
        return false;
    }
    bvh.occluded(origin, direction, distance)
}

/// Test a directional ray toward the sun. `direction_to_sun` points from the
/// shaded vertex toward the sun; the large finite limit covers the baked
/// exterior world bounds while keeping slab arithmetic finite.
fn shadowed_toward_sun(
    bvh: &ShadowBvh,
    position: [f32; 3],
    normal: [f32; 3],
    direction_to_sun: [f32; 3],
) -> bool {
    let Some(origin) = shadow_offset_origin(position, normal) else {
        return false;
    };
    bvh.occluded(origin, direction_to_sun, SHADOW_DIRECTIONAL_DISTANCE)
}

fn shadow_ray_aabb(
    origin: [f32; 3],
    direction: [f32; 3],
    max_distance: f32,
    bounds_min: [f32; 3],
    bounds_max: [f32; 3],
) -> bool {
    let mut near = 0.0f32;
    let mut far = max_distance;
    for axis in 0..3 {
        if direction[axis].abs() <= 1.0e-8 {
            if origin[axis] < bounds_min[axis] || origin[axis] > bounds_max[axis] {
                return false;
            }
            continue;
        }
        let inverse = direction[axis].recip();
        let mut first = (bounds_min[axis] - origin[axis]) * inverse;
        let mut second = (bounds_max[axis] - origin[axis]) * inverse;
        if first > second {
            std::mem::swap(&mut first, &mut second);
        }
        near = near.max(first);
        far = far.min(second);
        if far < near {
            return false;
        }
    }
    far >= SHADOW_RAY_EPSILON && near <= max_distance
}

fn shadow_ray_triangle(
    origin: [f32; 3],
    direction: [f32; 3],
    max_distance: f32,
    triangle: [[f32; 3]; 3],
) -> bool {
    let edge_a = shadow_sub(triangle[1], triangle[0]);
    let edge_b = shadow_sub(triangle[2], triangle[0]);
    let p = shadow_cross(direction, edge_b);
    let determinant = shadow_dot(edge_a, p);
    if determinant.abs() <= 1.0e-7 {
        return false;
    }
    let inverse_determinant = determinant.recip();
    let from_vertex = shadow_sub(origin, triangle[0]);
    let u = shadow_dot(from_vertex, p) * inverse_determinant;
    if !(-1.0e-6..=1.0 + 1.0e-6).contains(&u) {
        return false;
    }
    let q = shadow_cross(from_vertex, edge_a);
    let v = shadow_dot(direction, q) * inverse_determinant;
    if v < -1.0e-6 || u + v > 1.0 + 1.0e-6 {
        return false;
    }
    let distance = shadow_dot(edge_b, q) * inverse_determinant;
    distance > SHADOW_RAY_EPSILON && distance < max_distance - SHADOW_RAY_EPSILON
}

#[cfg(test)]
mod shadow_bvh_tests {
    use super::{shadowed_to_point, ShadowBvh};

    fn append_quad(
        triangles: &mut Vec<[[f32; 3]; 3]>,
        a: [f32; 3],
        b: [f32; 3],
        c: [f32; 3],
        d: [f32; 3],
    ) {
        triangles.push([a, b, c]);
        triangles.push([a, c, d]);
    }

    fn box_triangles() -> Vec<[[f32; 3]; 3]> {
        let x0 = -2.0;
        let x1 = 2.0;
        let y0 = -2.0;
        let y1 = 2.0;
        let z0 = 5.0;
        let z1 = 10.0;
        let mut triangles = Vec::with_capacity(12);
        append_quad(
            &mut triangles,
            [x0, y0, z0],
            [x1, y0, z0],
            [x1, y1, z0],
            [x0, y1, z0],
        );
        append_quad(
            &mut triangles,
            [x0, y0, z1],
            [x0, y1, z1],
            [x1, y1, z1],
            [x1, y0, z1],
        );
        append_quad(
            &mut triangles,
            [x0, y0, z0],
            [x0, y0, z1],
            [x1, y0, z1],
            [x1, y0, z0],
        );
        append_quad(
            &mut triangles,
            [x1, y0, z0],
            [x1, y0, z1],
            [x1, y1, z1],
            [x1, y1, z0],
        );
        append_quad(
            &mut triangles,
            [x1, y1, z0],
            [x1, y1, z1],
            [x0, y1, z1],
            [x0, y1, z0],
        );
        append_quad(
            &mut triangles,
            [x0, y1, z0],
            [x0, y1, z1],
            [x0, y0, z1],
            [x0, y0, z0],
        );
        triangles
    }

    #[test]
    fn vertex_under_box_is_shadowed_and_box_removed_is_lit() {
        let box_mesh = box_triangles();
        let blocked = ShadowBvh::build(box_mesh.iter().copied());
        let unblocked = ShadowBvh::build(std::iter::empty::<[[f32; 3]; 3]>());
        let vertex = [0.0, 0.0, 0.0];
        let normal = [0.0, 0.0, 1.0];
        let light = [0.0, 0.0, 20.0];

        assert!(shadowed_to_point(&blocked, vertex, normal, light));
        assert!(!shadowed_to_point(&unblocked, vertex, normal, light));
    }

    #[test]
    fn ignores_degenerate_and_non_finite_triangles() {
        let invalid = [
            [[0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [2.0, 0.0, 1.0]],
            [[0.0, 0.0, f32::NAN], [1.0, 0.0, 1.0], [0.0, 1.0, 1.0]],
        ];
        let bvh = ShadowBvh::build(invalid.into_iter());
        assert!(bvh.nodes.is_empty());
        assert!(!shadowed_to_point(
            &bvh,
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 20.0],
        ));
    }
}

fn bake_lighting(
    pos: [f32; 3],
    nrm: [f32; 3],
    vcol: [f32; 4],
    ambient: [f32; 3],
    directional: [f32; 3],
    lights: &[LightInstance],
) -> [u8; 4] {
    let mut c = ambient;
    // simple directional (assume -Z sun for interiors if non-zero)
    if directional[0] + directional[1] + directional[2] > 0.01 {
        let sun = [0.0f32, 0.0, 1.0];
        let nd = (nrm[0] * sun[0] + nrm[1] * sun[1] + nrm[2] * sun[2]).max(0.0);
        c[0] += directional[0] * nd;
        c[1] += directional[1] * nd;
        c[2] += directional[2] * nd;
    }
    for l in lights {
        let dx = l.pos[0] - pos[0];
        let dy = l.pos[1] - pos[1];
        let dz = l.pos[2] - pos[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        if dist >= l.radius || l.radius < 1e-3 {
            continue;
        }
        let inv = 1.0 / dist;
        let ld = [dx * inv, dy * inv, dz * inv];
        let ndl = (nrm[0] * ld[0] + nrm[1] * ld[1] + nrm[2] * ld[2]).max(0.0);
        let att = (1.0 - dist / l.radius).max(0.0).powf(l.falloff.max(0.01));
        let lr = l.color[0] as f32 / 255.0;
        let lg = l.color[1] as f32 / 255.0;
        let lb = l.color[2] as f32 / 255.0;
        c[0] += lr * ndl * att;
        c[1] += lg * ndl * att;
        c[2] += lb * ndl * att;
    }
    let r = (c[0] * vcol[0]).clamp(0.0, 1.0) * 255.0;
    let g = (c[1] * vcol[1]).clamp(0.0, 1.0) * 255.0;
    let b = (c[2] * vcol[2]).clamp(0.0, 1.0) * 255.0;
    let a = (vcol[3].clamp(0.0, 1.0) * 255.0) as u8;
    [r as u8, g as u8, b as u8, a]
}
/// The exact decomp-derived 13:00 direction is not yet verified.
/// Replace `None` with `Some([x, y, z])` only after tracing the game's
/// 13:00 sun update and converting its result to a normalised world-space
/// direction pointing FROM a shaded vertex TOWARD the sun.
/// This is deliberately not a guessed vector.
const EXTERIOR_SUN_DIRECTION_TO_SUN_1300: Option<[f32; 3]> = None;

/// Bake ambient and local point lights, shadowing every local light that
/// contributes at this vertex. Interior XCLL directional light deliberately
/// keeps the old +Z convention. Exterior sunlight is NOT folded into RGB;
/// its independent visibility byte is consumed with runtime sun colour.
fn bake_lighting_with_shadows(
    pos: [f32; 3],
    nrm: [f32; 3],
    vcol: [f32; 4],
    ambient: [f32; 3],
    directional: [f32; 3],
    lights: &[LightInstance],
    shadow_bvh: &ShadowBvh,
    is_exterior: bool,
    exterior_sun_direction_to_sun: Option<[f32; 3]>,
) -> ([u8; 4], u8, u64) {
    let mut c = ambient;
    let mut shadow_rays = 0u64;

    // Preserve the existing interior XCLL directional-light calculation.
    // Exterior directional colour is weather/time dependent and belongs to
    // the runtime; the bake stores only its visibility mask.
    if !is_exterior && directional[0] + directional[1] + directional[2] > 0.01 {
        let sun = [0.0f32, 0.0, 1.0];
        let nd = (nrm[0] * sun[0] + nrm[1] * sun[1] + nrm[2] * sun[2]).max(0.0);
        c[0] += directional[0] * nd;
        c[1] += directional[1] * nd;
        c[2] += directional[2] * nd;
    }

    // `lights` is the already-selected per-object list. Do not rank or
    // reorder it here: select_object_lights preserves CELL light-list order.
    for light in lights {
        let dx = light.pos[0] - pos[0];
        let dy = light.pos[1] - pos[1];
        let dz = light.pos[2] - pos[2];
        let distance = (dx * dx + dy * dy + dz * dz).sqrt();
        if !distance.is_finite() || distance <= 1.0e-5
            || distance >= light.radius || light.radius < 1.0e-3
        {
            continue;
        }

        let inverse_distance = 1.0 / distance;
        let light_direction = [dx * inverse_distance, dy * inverse_distance, dz * inverse_distance];
        let ndotl = (nrm[0] * light_direction[0]
            + nrm[1] * light_direction[1]
            + nrm[2] * light_direction[2])
            .max(0.0);
        let attenuation = (1.0 - distance / light.radius)
            .max(0.0)
            .powf(light.falloff.max(0.01));
        let lr = light.color[0] as f32 / 255.0;
        let lg = light.color[1] as f32 / 255.0;
        let lb = light.color[2] as f32 / 255.0;
        if ndotl <= 0.0 || attenuation <= 0.0 || lr + lg + lb <= 0.0 {
            continue;
        }

        // The helper offsets the origin two world units along the surface
        // normal and tests only the finite segment to this point light.
        shadow_rays += 1;
        if shadowed_to_point(shadow_bvh, pos, nrm, light.pos) {
            continue;
        }

        c[0] += lr * ndotl * attenuation;
        c[1] += lg * ndotl * attenuation;
        c[2] += lb * ndotl * attenuation;
    }

    // Visibility is deliberately binary at this stage (0 or 255). Do not
    // multiply it into `c`: the renderer needs the original vertex RGB and
    // the independently varying weather/time sun term.
    let sun_visibility = if is_exterior {
        match exterior_sun_direction_to_sun {
            Some(direction) => {
                shadow_rays += 1;
                if shadowed_toward_sun(shadow_bvh, pos, nrm, direction) {
                    0
                } else {
                    255
                }
            }
            // Fail open until the exact direction is supplied. This is a
            // deliberate staging state, not a claim that the sun is unshadowed.
            None => 255,
        }
    } else {
        255
    };

    let r = (c[0] * vcol[0]).clamp(0.0, 1.0) * 255.0;
    let g = (c[1] * vcol[1]).clamp(0.0, 1.0) * 255.0;
    let b = (c[2] * vcol[2]).clamp(0.0, 1.0) * 255.0;
    let a = (vcol[3].clamp(0.0, 1.0) * 255.0) as u8;
    ([r as u8, g as u8, b as u8, a], sun_visibility, shadow_rays)
}

fn collect_shadow_triangles(
    refs: &[crate::cell::RefInstance],
    terrain: &[crate::exterior::TerrainTri],
    meshes_bsa: &ArchiveSet,
    tex_bsa: &ArchiveSet,
    euler: &str,
    swaps: &BTreeMap<String, String>,
    alpha_cache: &mut BTreeMap<String, crate::blend::TextureAlphaStats>,
) -> Result<Vec<[[f32; 3]; 3]>, String> {
    let mut triangles = Vec::new();
    triangles.extend(terrain.iter().map(|triangle| triangle.pos));

    // This cache avoids re-parsing the same Havok bodies for every placed
    // instance of a common model in the same exterior ring.
    let mut dynamic_cache = BTreeMap::<String, bool>::new();

    for reference in refs {
        if reference.modl.is_empty() {
            continue;
        }

        let mut mesh_path = norm_mesh(&reference.modl);
        match swaps.get(&mesh_path).map(|replacement| replacement.as_str()) {
            Some("drop") => continue,
            Some(replacement) => mesh_path = norm_mesh(replacement),
            None => {}
        }

        if mesh_path.to_lowercase().starts_with("meshes\\effects\\")
            && std::env::var("FNV_EFFECTS").is_err()
        {
            continue;
        }

        let is_dynamic = if let Some(cached) = dynamic_cache.get(&mesh_path) {
            *cached
        } else {
            let dynamic = match crate::physics_scan::dynamic_body_for_model(meshes_bsa, &mesh_path) {
                Ok(Some(_)) => true,
                Ok(None) => false,
                Err(error) => {
                    // Match the ordinary bake's permissive physics scan: a
                    // bad/missing physics block does not discard render mesh.
                    eprintln!("SHADOW-PHYS-SCAN {mesh_path}: {error}");
                    false
                }
            };
            dynamic_cache.insert(mesh_path.clone(), dynamic);
            dynamic
        };
        if is_dynamic {
            continue;
        }

        let Some((nif_bytes, _archive_name)) = meshes_bsa.read(&mesh_path) else {
            continue;
        };
        let nif = match parse_header(&nif_bytes) {
            Ok(nif) => nif,
            Err(error) => {
                eprintln!("SHADOW-NIF {mesh_path}: {error:?}");
                continue;
            }
        };
        let scene = parse_scene(&nif, &nif_bytes);
        let shapes = world_meshes(&nif, &nif_bytes, &scene);
        let reference_transform = Transform {
            translation: reference.pos,
            rotation: euler_matrix(reference.rot, euler),
            scale: reference.scale,
        };

        for (shape_index, properties, mesh) in shapes {
            let Some(nif::scene::SceneNode::Shape(shape)) = scene.nodes.get(shape_index) else {
                continue;
            };
            if shape.data < 0 || shape.skin >= 0 {
                continue;
            }

            let mat = material(&nif, &nif_bytes, &properties);
            let no_texture = mat.textures.get(0).map_or(true, |texture| texture.is_empty());
            if no_texture
                && properties.iter().any(|&property| {
                    property >= 0
                        && nif.blocks.get(property as usize).map_or(false, |block| {
                            block.type_name == "BSShaderNoLightingProperty"
                        })
                })
            {
                continue;
            }

            let diffuse_name = mat.textures.get(0).cloned().unwrap_or_default();
            let diffuse = if diffuse_name.is_empty() {
                String::new()
            } else {
                norm_tex(&diffuse_name)
            };
            let (mut flags, _alpha_threshold) = crate::blend::blend_bits(&mat, mat.zbuf);
            if flags & 2 != 0 && !diffuse.is_empty() {
                let stats = *alpha_cache
                    .entry(diffuse.clone())
                    .or_insert_with(|| tex_alpha_stats(tex_bsa, &diffuse));
                flags = crate::blend::apply_texture_alpha_classification(
                    flags,
                    stats,
                    mat.alpha_mul,
                );
            }
            // Mirror the regular bake's rule: alpha-tested blended shapes
            // stay in the depth-writing pass; genuinely translucent shapes do not.
            if flags & 1 != 0 {
                flags &= !32;
            }
            if flags & 32 != 0 {
                continue;
            }

            for indices in &mesh.triangles {
                let Some(&a) = mesh.positions.get(indices[0] as usize) else { continue };
                let Some(&b) = mesh.positions.get(indices[1] as usize) else { continue };
                let Some(&c) = mesh.positions.get(indices[2] as usize) else { continue };
                triangles.push([
                    reference_transform.transform_point(a),
                    reference_transform.transform_point(b),
                    reference_transform.transform_point(c),
                ]);
            }
        }
    }

    Ok(triangles)
}

fn build_shadow_bvh_for_bake(
    plugin: &Plugin,
    meshes_bsa: &ArchiveSet,
    tex_bsa: &ArchiveSet,
    cell: &crate::cell::CellData,
    terrain: &[crate::exterior::TerrainTri],
    euler: &str,
    ext: Option<(&str, [f32; 2], i32)>,
    swaps: &BTreeMap<String, String>,
    alpha_cache: &mut BTreeMap<String, crate::blend::TextureAlphaStats>,
) -> Result<(ShadowBvh, usize, u128), String> {
    let build_started = std::time::Instant::now();
    let triangles = match ext {
        Some((world_edid, center_xy, radius_cells)) => {
            // load_exterior(radius + 1) gives the requested bake region plus
            // one complete cell ring. For a single-cell bake (radius 0), this
            // is the cell itself and its eight immediate neighbours.
            let shadow_radius = radius_cells
                .checked_add(1)
                .ok_or_else(|| "exterior shadow radius overflow".to_string())?;
            let shadow_name = format!("{}__shadow", cell.editor_id);
            let (shadow_cell, shadow_terrain) = crate::exterior::load_exterior(
                plugin,
                world_edid,
                center_xy,
                shadow_radius,
                &shadow_name,
            )?;
            collect_shadow_triangles(
                &shadow_cell.refs,
                &shadow_terrain,
                meshes_bsa,
                tex_bsa,
                euler,
                swaps,
                alpha_cache,
            )?
        }
        None => collect_shadow_triangles(
            &cell.refs,
            terrain,
            meshes_bsa,
            tex_bsa,
            euler,
            swaps,
            alpha_cache,
        )?,
    };

    let triangle_count = triangles.len();
    let bvh = ShadowBvh::build(triangles);
    Ok((bvh, triangle_count, build_started.elapsed().as_millis()))
}
// Vanilla FNV has one base/ambient shader slot plus three object-local lights.
// `bake_lighting` receives ambient/directional terms separately, so only these
// three local slots are passed through its per-vertex light loop.
const MAX_OBJECT_LOCAL_LIGHTS: usize = 3;
/// Select the first local lights whose influence spheres touch this object's
/// world-space bounds. Preserve the CELL light-list order; do not rank by distance.
pub(crate) fn select_object_lights(
    lights: &[LightInstance],
    positions: impl Iterator<Item = [f32; 3]>,
) -> Vec<LightInstance> {
    let mut bounds_min = [f32::INFINITY; 3];
    let mut bounds_max = [f32::NEG_INFINITY; 3];
    let mut has_position = false;
    for position in positions {
        if position.iter().any(|value| !value.is_finite()) {
            continue;
        }
        has_position = true;
        for axis in 0..3 {
            bounds_min[axis] = bounds_min[axis].min(position[axis]);
            bounds_max[axis] = bounds_max[axis].max(position[axis]);
        }
    }
    if !has_position {
        return Vec::new();
    }

    lights
        .iter()
        .filter(|light| {
            if !light.radius.is_finite()
                || light.radius < 1.0e-3
                || light.pos.iter().any(|value| !value.is_finite())
            {
                return false;
            }
            let mut distance_squared = 0.0;
            for axis in 0..3 {
                let nearest = light.pos[axis].clamp(bounds_min[axis], bounds_max[axis]);
                let delta = light.pos[axis] - nearest;
                distance_squared += delta * delta;
            }
            distance_squared <= light.radius * light.radius
        })
        .take(MAX_OBJECT_LOCAL_LIGHTS)
        .cloned()
        .collect()
}

#[cfg(test)]
mod object_light_limit_tests {
    use super::{select_object_lights, LightInstance};

    fn light(pos: [f32; 3], radius: f32) -> LightInstance {
        LightInstance { pos, radius, color: [255; 4], falloff: 1.0, flags: 0 }
    }

    #[test]
    fn selects_first_three_intersecting_lights_in_cell_order() {
        let lights = vec![
            light([30.0, 0.0, 0.0], 29.0),
            light([20.0, 1.0, 1.0], 18.5),
            light([0.0, 40.0, 0.0], 38.1),
            light([0.0, 0.0, 0.0], 1.0),
            light([100.0, 100.0, 100.0], 1.0),
        ];
        let selected = select_object_lights(
            &lights,
            [[0.0, 0.0, 0.0], [2.0, 2.0, 2.0]].into_iter(),
        );
        assert_eq!(selected.len(), 3);
        assert_eq!(
            selected.iter().map(|light| light.pos).collect::<Vec<_>>(),
            vec![[30.0, 0.0, 0.0], [20.0, 1.0, 1.0], [0.0, 40.0, 0.0]],
        );
    }

    #[test]
    fn rejects_non_finite_lights_and_empty_geometry() {
        let lights = vec![
            light([20.0, 0.0, 0.0], 1.0),
            light([f32::NAN, 0.0, 0.0], 100.0),
            light([1.0, 1.0, 1.0], 2.0),
        ];
        let selected = select_object_lights(
            &lights,
            [[0.0, 0.0, 0.0], [2.0, 2.0, 2.0]].into_iter(),
        );
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].pos, [1.0, 1.0, 1.0]);
        assert!(select_object_lights(&lights, std::iter::empty()).is_empty());
    }
}
pub fn run_bake(
    data: &Path,
    out: &Path,
    editor_id: &str,
    cap: u32,
    chunk_size: f32,
    euler: &str,
    ext: Option<(&str, [f32; 2], i32)>, // exterior: (worldspace EDID, centre xy, radius in cells); None = interior CELL
) -> Result<(), String> {
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let plugin = Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
    let (cell, terrain) = match ext {
        Some((w, c, r)) => crate::exterior::load_exterior(&plugin, w, c, r, editor_id)?,
        None => (load_cell(&plugin, editor_id)?, Vec::new()),
    };
    eprintln!("{editor_id}: {} refs, {} terrain tris", cell.refs.len(), terrain.len());
    let meshes_bsa = ArchiveSet::open(
        data,
        &["Update.bsa", "Fallout - Meshes.bsa", "Fallout - Misc.bsa"],
    )?;
    let mut pick_builder = crate::pick_bake::PickBuilder::new(&meshes_bsa, euler);
    pick_builder.append_cell_rows(&plugin, &cell, editor_id)?;
    let tex_bsa = ArchiveSet::open(
        data,
        &[
            "Update.bsa",
            "Fallout - Textures.bsa",
            "Fallout - Textures2.bsa",
            "Fallout - Misc.bsa",
        ],
    )?;

    let ambient = [
        cell.ambient[0] as f32 / 255.0,
        cell.ambient[1] as f32 / 255.0,
        cell.ambient[2] as f32 / 255.0,
    ];
    let directional = [
        cell.directional[0] as f32 / 255.0,
        cell.directional[1] as f32 / 255.0,
        cell.directional[2] as f32 / 255.0,
    ];

    let mut mat_map: BTreeMap<MatKey, u32> = BTreeMap::new();
    let mut alpha_cache: BTreeMap<String, crate::blend::TextureAlphaStats> = BTreeMap::new(); // c-040
    // c-046 (owner idea): per-model swap list, applied at bake. `model -> replacement` or `model -> drop` (also drops its
    // collision). Default file tools/fnv-bake/swaps.txt (override: FNV_SWAPS=<file>, FNV_SWAPS=off disables).
    let swaps = load_swaps();
    // c-340 S8: shadow BVH over this cell (+ ring) once; query-only afterwards
    let (shadow_bvh, shadow_triangle_count, shadow_build_ms) = build_shadow_bvh_for_bake(&plugin, &meshes_bsa, &tex_bsa, &cell, &terrain, euler, ext, &swaps, &mut alpha_cache)?;
    eprintln!("shadow BVH: {} occluder triangles, build={} ms", shadow_triangle_count, shadow_build_ms);
    let mut shadow_ray_count = 0u64;
    let shadow_geometry_started = std::time::Instant::now();
    let (mut crushed_before, mut crushed_after) = (0usize, 0usize); // c-048
    let mut lod_tris = [0usize; 2]; // c-053: source tris in LOD0 / LOD1
    let (mut swap_dropped, mut swap_replaced) = (0u32, 0u32);
    let mut mat_list: Vec<MatKey> = Vec::new(); // id → key (materials are written after the textures)
    let mut mat_sources: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    let mut density: BTreeMap<String, Vec<f32>> = BTreeMap::new(); // diffuse path → world units per UV unit, per triangle
    let mut tex_map: BTreeMap<String, u32> = BTreeMap::new(); // path → tex id
    let mut writer = PakWriter::new();

    // Collect world-space triangles. Opaque material groups are merged after
    // collection; translucent geometry keeps spatial chunk boundaries.
    struct Tri {
        verts: [BakedVert; 3],
        mat_id: u32,
        room_id: u32,
        // c-053 LOD: bit0 = in LOD0 (full), bit1 = in LOD1 (simplified); class 0..3 S/M/L/XL or 255; far tier + building group
        lod: u8,
        class: u8,
        group: u16,
        far: bool,
        center: [f32; 3],
        actor: bool, // c-067: NPC geometry and skinned static cloth (drawn, never collides, never occludes)
    }
    let mut all_tris: Vec<Tri> = Vec::new();
    let mut nif_errors = 0u32;
    let mut mesh_count = 0u32;
    let mut skinned_static_shapes = 0usize;
    let mut skinned_static_tris = 0usize;

    let mut untextured_skipped = 0u32;
    let mut tri_ref: Vec<u32> = Vec::new(); // source ref index per triangle (decal-fit debugging)
    // c-053: one near job per ref + one far job for XL buildings.
    // Far jobs always use game-authored geometry: _lod.nif when present,
    // otherwise the original full mesh. Never synthesize proxy geometry.
    // Exteriors only (interiors keep full detail: class 255). FNV_LOD=off disables the whole LOD bake.
    let lod_on = ext.is_some() && std::env::var("FNV_LOD").as_deref() != Ok("off");
    let lod_list = std::env::var("FNV_LOD_LIST").as_deref() == Ok("1");
    // Physics is enabled by default for the new sidecar; FNV_PHYS=0 preserves
    // the historical all-static bake byte-for-byte apart from stale sidecar removal.
    let physics_enabled = std::env::var("FNV_PHYS").as_deref() != Ok("0");
    let mut physics_cache: BTreeMap<String, Option<DynamicBodyInfo>> = BTreeMap::new();
    let mut dynamic_bodies: Vec<DynBakeBody> = Vec::new();
    let mut jobs: Vec<(usize, String, bool, u8, u16, Option<DynamicBodyInfo>)> = Vec::new();
    let mut next_group: u16 = 0;
    let mut lod_stats = [0usize; 6]; // refs per class S M L XL, far jobs, XL without _lod
    for (ref_i, ri) in cell.refs.iter().enumerate() {
        let mut mpath = norm_mesh(&ri.modl);
        match swaps.get(&mpath).map(|s| s.as_str()) {
            Some("drop") => { swap_dropped += 1; continue; }
            Some(rep) => { mpath = norm_mesh(rep); swap_replaced += 1; }
            None => {}
        }
        let dynamic_info = if physics_enabled {
            if let Some(cached) = physics_cache.get(&mpath) {
                cached.clone()
            } else {
                let info = match crate::physics_scan::dynamic_body_for_model(&meshes_bsa, &mpath) {
                    Ok(info) => info,
                    Err(error) => { eprintln!("PHYS-SCAN {}: {error}", mpath); None }
                };
                physics_cache.insert(mpath.clone(), info.clone());
                info
            }
        } else { None };
        if let Some(info) = dynamic_info.clone() {
            jobs.push((ref_i, mpath, false, vpak::CLASS_NONE, vpak::FAR_NONE, Some(info)));
            continue;
        }
        if !lod_on { jobs.push((ref_i, mpath, false, vpak::CLASS_NONE, vpak::FAR_NONE, None)); continue; }
        let r = ref_radius(&meshes_bsa, &mpath, ri.scale);
        let class = if r < 40.0 { 0 } else if r < 150.0 { 1 } else if r < 400.0 { 2 } else { 3 };
        lod_stats[class as usize] += 1;
        let mut group = vpak::FAR_NONE;
        if class == 3 {
            let lod_path = format!("{}_lod.nif", mpath.trim_end_matches(".nif"));
            let has_lod = meshes_bsa.read(&lod_path).is_some();
            let mut far_job = "none";
            if has_lod && next_group < 0xFFFE {
                group = next_group; next_group += 1; lod_stats[4] += 1;
                jobs.push((ref_i, lod_path.clone(), true, class, group, None));
                far_job = "lod";
            } else if !has_lod && next_group < 0xFFFE {
                // No artist-made LOD: reuse the original full mesh in the far range.
                group = next_group; next_group += 1; lod_stats[5] += 1;
                jobs.push((ref_i, mpath.clone(), true, class, group, None));
                far_job = "full";
            }
            if lod_list {
                eprintln!(
                    "LOD-REF {:08X} model={} has_lod={} jobs=near:{} far:{}",
                    ri.form_id.0, mpath, has_lod, mpath,
                    if far_job == "lod" { lod_path.as_str() } else if far_job == "full" { mpath.as_str() } else { "none" }
                );
            }
        }
        jobs.push((ref_i, mpath, false, class, group, None));
    }
    for (ref_i, mpath, job_far, job_class, job_group, job_dynamic) in jobs {
        let ri = &cell.refs[ref_i];
        let Some((nbytes, _)) = meshes_bsa.read(&mpath) else {
            eprintln!("MISSING mesh {mpath} (ref {:08X})", ri.form_id.0);
            continue;
        };
        let nif = match parse_header(&nbytes) {
            Ok(n) => n,
            Err(_) => {
                nif_errors += 1;
                continue;
            }
        };
        // skip editor-marker BSXFlags
        let mut skip = false;
        for (i, bi) in nif.blocks.iter().enumerate() {
            if bi.type_name == "BSXFlags" {
                if let Ok(v) = parse_bsx_flags(block_bytes(&nif, &nbytes, i)) {
                    // c-029 (round 14 S-4, 3/4 helpers + PyFFI/CommonLib: bit 5 = "EditorMarkers present", no bit means
                    // "do not render"): never skip a whole NIF for it; EditorMarker nodes are already skipped by name.
                    if v & 0x20 != 0 && std::env::var("FNV_BSX_SKIP").is_ok() {
                        skip = true;
                    }
                }
            }
        }
        if skip {
            eprintln!("BSX-SKIP {mpath}");
            continue;
        }
        // c-029: effect meshes (glow billboards, light rays) need alpha blending (round 14 S-5); drawn opaque they are
        // solid columns. Skip until the runtime honours NiAlphaProperty. FNV_EFFECTS=1 keeps them.
        if mpath.to_lowercase().starts_with("meshes\\effects\\") && std::env::var("FNV_EFFECTS").is_err() {
            eprintln!("FX-SKIP {mpath}");
            continue;
        }

        let scene = parse_scene(&nif, &nbytes);
        nif_errors += scene.errors.len() as u32;
        if std::env::var("FNV_MORPH_DEBUG").as_deref() == Ok("1") {
            for (shape_index, node) in scene.nodes.iter().enumerate() {
                if matches!(node, nif::scene::SceneNode::Shape(_)) {
                    if let Some(details) = nif::scene::geom_morph_debug_info(
                        &nif, &nbytes, &scene, shape_index,
                    ) {
                        eprintln!("MORPH {mpath} shape {shape_index} {details}");
                    }
                }
            }
        }
        if std::env::var("FNV_NODES").is_ok() { eprintln!("MESH {mpath}"); }
        // Bake NIF node/shape transforms and skin deformation into model-space geometry.
        // FNV_SKIP_SKINNED=1 makes world_meshes omit skinned shapes like the legacy walker.
        let shapes = world_meshes(&nif, &nbytes, &scene);
        if std::env::var("FNV_SHAPES").is_ok() {
            let total = nif.blocks.iter().filter(|b| b.type_name == "NiTriShape" || b.type_name == "NiTriStrips").count();
            if shapes.len() < total { let kinds: std::collections::BTreeSet<&str> = nif.blocks.iter().map(|b| b.type_name.as_str()).filter(|t| t.contains("Node") || t.contains("Switch") || t.contains("LOD")).collect(); eprintln!("SHAPES {mpath}: emitted {} of {total}; nodes {kinds:?}", shapes.len()); }
        }

        // ref transform
        let rot = euler_matrix(ri.rot, euler);
        let ref_xf = Transform {
            translation: ri.pos,
            rotation: rot,
            scale: ri.scale,
        };
        let mut dynamic_instance = job_dynamic.map(|info| DynBakeBody {
            reference_id: ri.form_id.0,
            base_form_id: ri.base_fid.0,
            position: ri.pos,
            rotation: mat3_to_quat(rot),
            mass: info.mass,
            shape: info.shape.map(|shape| scaled_shape(shape, ri.scale)),
            meshes: Vec::new(),
            bounds_min: [f32::INFINITY; 3],
            bounds_max: [f32::NEG_INFINITY; 3],
        });
        if let Ok(p) = std::env::var("FNV_COLCHECK") {
            if mpath.to_lowercase().contains(&p) {
                // colcheck consumes the legacy transform-only shape list.
                let legacy_shapes = world_shapes(&nif, &nbytes, &scene);
                colcheck(&nif, &nbytes, &scene, &legacy_shapes, &mpath);
            }
        }
        for (shape_idx, props, source_mesh) in &shapes {
            if let Ok(p) = std::env::var("FNV_XF") { if mpath.to_lowercase().contains(&p) { eprintln!("XF {mpath} ref={:08X} shape={shape_idx}: shape transform is baked into model-space vertices", ri.form_id.0); } }
            let sd = match &scene.nodes[*shape_idx] {
                nif::scene::SceneNode::Shape(s) => s,
                _ => continue,
            };
            if sd.data < 0 {
                continue;
            }
            // world_meshes has parsed the mesh and applied its local node/shape transforms.
            let mut mesh = source_mesh.clone();
            if ext.is_some() {
                if let Some(r) = std::env::var("FNV_CRUSH").ok().and_then(|s| s.parse::<f32>().ok()) {
                    crushed_before += mesh.triangles.len();
                    mesh.triangles = crush_tris(&mesh.positions, &mesh.triangles, r);
                    crushed_after += mesh.triangles.len();
                }
            }
            let mat = material(&nif, &nbytes, props);
            // c-025: BSShaderNoLightingProperty with an empty file name and no other texture = effect/backing planes
            // (window light planes, poster backs). Drawn untextured they showed as flat lavender walls (v13 screenshots).
            let no_tex = mat.textures.get(0).map_or(true, |t| t.is_empty());
            if no_tex && props.iter().any(|&p| p >= 0 && nif.blocks.get(p as usize).map_or(false, |b| b.type_name == "BSShaderNoLightingProperty")) {
                untextured_skipped += 1;
                continue;
            }
            if std::env::var("FNV_NOTEX").is_ok() && mat.textures.get(0).map_or(true, |t| t.is_empty()) {
                let pk: Vec<&str> = props.iter().filter_map(|&p| nif.blocks.get(p as usize).map(|b| b.type_name.as_str())).collect();
                eprintln!("NOTEX {mpath} props={pk:?}");
                for &p in props.iter() { if p >= 0 && nif.blocks[p as usize].type_name == "BSShaderNoLightingProperty" { let b = nif::block_bytes(&nif, &nbytes, p as usize); eprintln!("NOLIGHT len={} {:02x?}", b.len(), &b[..b.len().min(80)]); } }
            }
            // Shape/node transforms are already baked into the model-space mesh.
            let world = ref_xf;
            let geometry_lights = select_object_lights(
                &cell.lights,
                mesh.positions.iter().map(|&position| world.transform_point(position)),
            );
            // resolve textures
            let diffuse = mat
                .textures
                .get(0)
                .map(|t| norm_tex(t))
                .unwrap_or_default();
            let glow = if mat.glow {
                mat.textures
                    .get(2)
                    .map(|t| norm_tex(t))
                    .unwrap_or_default()
            } else {
                String::new()
            };

            // c-040 (round 16): bits 0-4 as before + bit 5 translucent pass + bits 8-15 src/dst blend factors
            let (flags, thresh) = crate::blend::blend_bits(&mat, mat.zbuf);
            // blend flag + texture alpha decides the pass: fractional alpha (or material alpha < 1) → sorted translucent pass,
            // binary 0/255 coverage → opaque pass (cut-outs handled by the shader discard)
            let flags = if flags & 2 != 0 && !diffuse.is_empty() {
                let st = *alpha_cache.entry(diffuse.clone()).or_insert_with(|| tex_alpha_stats(&tex_bsa, &diffuse));
                crate::blend::apply_texture_alpha_classification(flags, st, mat.alpha_mul)
            } else { flags };
            // alpha-tested + blended = soft-edged cut-out (plants, signs): stays in the depth-writing pass
            let flags = if flags & 1 != 0 { flags & !32 } else { flags };
            let alpha_ref = if flags & 1 != 0 { thresh } else { 0 };

            let mkey = MatKey {
                diffuse: diffuse.clone(),
                glow: glow.clone(),
                flags,
                alpha_ref,
            };
            let mat_id = mat_id_for(&mut mat_map, &mut mat_list, mkey);
            mat_sources.entry(mat_id).or_default().insert(mpath.clone());
            if let Some(body) = dynamic_instance.as_mut() {
                // Dynamic vertex positions remain model-local; the sidecar's
                // transform is applied on the Vita. Lighting is baked at the
                // placed reference location to reuse the existing material path.
                let mut vertices = Vec::new();
                let mut indices = Vec::new();
                let mut batch_min = [f32::INFINITY; 3];
                let mut batch_max = [f32::NEG_INFINITY; 3];
                for tri in &mesh.triangles {
                    if tri.iter().any(|&index| index as usize >= mesh.positions.len()) { continue; }
                    if indices.len() / 2 + 3 > u16::MAX as usize {
                        flush_dyn_mesh(body, mat_id, &mut vertices, &mut indices, &mut batch_min, &mut batch_max);
                    }
                    for &vertex_index in tri {
                        let vi = vertex_index as usize;
                        if vi >= mesh.positions.len() { continue; }
                        let p = mesh.positions[vi];
                        let n = mesh.normals.get(vi).copied().unwrap_or([0.0, 0.0, 1.0]);
                        let uv = mesh.uvs.get(vi).copied().unwrap_or([0.0; 2]);
                        let vc = mesh.colors.get(vi).copied().unwrap_or([1.0; 4]);
                        let world_pos = ref_xf.transform_point(p);
                        let world_nrm = ref_xf.transform_normal(n);
                        let color = bake_lighting(world_pos, world_nrm, vc, ambient, directional, &geometry_lights);
                        let local = [p[0] * ri.scale, p[1] * ri.scale, p[2] * ri.scale];
                        let local_index = (vertices.len() / 24) as u16;
                        for axis in 0..3 {
                            push_dyn_f32(&mut vertices, local[axis]);
                            batch_min[axis] = batch_min[axis].min(local[axis]);
                            batch_max[axis] = batch_max[axis].max(local[axis]);
                            body.bounds_min[axis] = body.bounds_min[axis].min(local[axis]);
                            body.bounds_max[axis] = body.bounds_max[axis].max(local[axis]);
                        }
                        for value in uv { push_dyn_f32(&mut vertices, value); }
                        vertices.extend_from_slice(&color);
                        indices.extend_from_slice(&local_index.to_le_bytes());
                    }
                }
                flush_dyn_mesh(body, mat_id, &mut vertices, &mut indices, &mut batch_min, &mut batch_max);
                mesh_count += 1;
                continue;
            }
            // c-053: LOD1 per shape (meshopt, class policy: S/M/L no border lock err 16 ratio 0.35; XL lock err 4 ratio 0.5).
            // Emit LOD0 ∪ LOD1 with membership bits; far jobs and unclassed refs emit their triangles as both.
            let canon = |t: [u32; 3]| { let m = if t[0] <= t[1] && t[0] <= t[2] { 0 } else if t[1] <= t[2] { 1 } else { 2 }; [t[m], t[(m + 1) % 3], t[(m + 2) % 3]] };
            let lod0: Vec<[u32; 3]> = mesh.triangles.iter().map(|t| [t[0] as u32, t[1] as u32, t[2] as u32]).collect();
            let lod1: Vec<[u32; 3]> = if lod_on && !job_far && job_class <= 3 && !lod0.is_empty() {
                let n = mesh.positions.len();
                let uvs: Vec<[f32; 2]> = if mesh.uvs.len() == n { mesh.uvs.clone() } else { vec![[0.0; 2]; n] };
                let nrm: Vec<[f32; 3]> = if mesh.normals.len() == n { mesh.normals.clone() } else { vec![[0.0, 0.0, 1.0]; n] };
                let (ratio, err, lock) = if job_class == 3 { (0.5, 4.0, true) } else { (0.35, 16.0, false) };
                // c-058 (round 21): foliage (alpha-tested plant / tree cards) keeps whole cards by area instead of edge collapses
                let lm = mpath.to_lowercase();
                if flags & 1 != 0 && (lm.contains("creosote") || lm.contains("\\plants\\") || lm.contains("\\trees\\")) {
                    crate::foliage::thin_alpha_cards(&mesh.positions, &uvs, &lod0, 0.35)
                } else {
                    meshopt_lod_with(&mesh.positions, &uvs, &nrm, &lod0, ratio, err, lock)
                }
            } else { lod0.clone() };
            let set1: std::collections::HashSet<[u32; 3]> = lod1.iter().map(|t| canon(*t)).collect();
            let set0: std::collections::HashSet<[u32; 3]> = lod0.iter().map(|t| canon(*t)).collect();
            let mut emit: Vec<([u32; 3], u8)> = lod0.iter().map(|t| (*t, if set1.contains(&canon(*t)) { 3u8 } else { 1u8 })).collect();
            emit.extend(lod1.iter().filter(|t| !set0.contains(&canon(**t))).map(|t| (*t, 2u8)));
            lod_tris[0] += lod0.len(); lod_tris[1] += lod1.len();
            if sd.skin >= 0 {
                skinned_static_shapes += 1; if std::env::var_os("FNV_SKINNED_LIST").is_some() { eprintln!("SKINNED-STATIC {mpath} shape {shape_idx} tex {diffuse}"); }
                skinned_static_tris += emit.len();
            }
            for (tri, lod_bits) in &emit {
                let mut bv = [BakedVert {
                    pos: [0.0; 3],
                    nrm: [0.0, 1.0, 0.0],
                    uv: [0.0; 2],
                    color: [255; 4],
                    sun_visibility: 255,
                }; 3];
                for k in 0..3 {
                    let vi = tri[k] as usize;
                    let p = mesh.positions.get(vi).copied().unwrap_or([0.0; 3]);
                    let n = mesh.normals.get(vi).copied().unwrap_or([0.0, 1.0, 0.0]);
                    let uv = mesh.uvs.get(vi).copied().unwrap_or([0.0; 2]);
                    let vc = mesh.colors.get(vi).copied().unwrap_or([1.0; 4]);
                    let wp = world.transform_point(p);
                    let wn = world.transform_normal(n);
                    let (col, sun_visibility, rays) = bake_lighting_with_shadows(wp, wn, vc, ambient, directional, &geometry_lights, &shadow_bvh, ext.is_some(), EXTERIOR_SUN_DIRECTION_TO_SUN_1300);
                    shadow_ray_count += rays;
                    bv[k] = BakedVert {
                        pos: wp,
                        nrm: wn,
                        uv,
                        color: col,
                        sun_visibility,
                    };
                }
                add_density(&mut density, &diffuse, &bv);
                tri_ref.push(ref_i as u32);
                all_tris.push(Tri {
                    verts: bv,
                    mat_id,
                    room_id: ri.room_id.unwrap_or(crate::cell::UNASSIGNED_ROOM),
                    lod: *lod_bits,
                    class: job_class,
                    group: job_group,
                    far: job_far,
                    center: ri.pos,
                    // Reuse the actor exclusion flag: bind-pose cloth is render-only.
                    actor: sd.skin >= 0,
                });
            }
            mesh_count += 1;
        }
        if let Some(mut body) = dynamic_instance {
            if body.meshes.is_empty() {
                eprintln!("PHYS-SKIP {:08X} {}: no renderable shape", ri.form_id.0, mpath);
                continue;
            }
            if body.shape.is_none() {
                let half = [
                    ((body.bounds_max[0] - body.bounds_min[0]) * 0.5).max(0.05),
                    ((body.bounds_max[1] - body.bounds_min[1]) * 0.5).max(0.05),
                    ((body.bounds_max[2] - body.bounds_min[2]) * 0.5).max(0.05),
                ];
                body.shape = Some(PhysicsShape::Box { half_extents: half });
                eprintln!("PHYS-APPROX {:08X} {}: unsupported Havok shape, using model AABB", ri.form_id.0, mpath);
            }
            dynamic_bodies.push(body);
        }
    }
    eprintln!("skinned static shapes: {skinned_static_shapes} (tris {skinned_static_tris})");
    eprintln!("dynamic physics instances: {}", dynamic_bodies.len());
    if std::env::var("FNV_TILTED").is_ok() { for r in &cell.refs { if r.rot[0].abs() > 0.01 || r.rot[1].abs() > 0.01 { eprintln!("TILT {:08X} rot=[{:.3},{:.3},{:.3}] pos=[{:.0},{:.0},{:.0}] {}", r.form_id.0, r.rot[0], r.rot[1], r.rot[2], r.pos[0], r.pos[1], r.pos[2], r.modl); } } }
    if std::env::var("FNV_TILT_FIT").is_ok() {
        let flat = |m: &str| { let m = m.to_lowercase(); ["sign", "poster", "mirror", "painting"].iter().any(|w| m.contains(w)) };
        let is_t: Vec<bool> = cell.refs.iter().map(|r| flat(&r.modl) && (r.rot[0].abs() > 0.01 || r.rot[1].abs() > 0.01)).collect();
        let (mut dec, mut sol) = (Vec::new(), Vec::new());
        for (ti, t) in all_tris.iter().enumerate() { if ti >= tri_ref.len() { break; } let p = [t.verts[0].pos, t.verts[1].pos, t.verts[2].pos]; let r = tri_ref[ti] as usize; if is_t[r] { dec.push(p) } else if !flat(&cell.refs[r].modl) { sol.push(p) } }
        if std::env::var("FNV_TILT_FIT").as_deref() == Ok("each") {
            for (ri, r) in cell.refs.iter().enumerate() { if !is_t[ri] { continue; }
                let mine: Vec<_> = all_tris.iter().enumerate().filter(|(ti, _)| *ti < tri_ref.len() && tri_ref[*ti] as usize == ri).map(|(_, t)| [t.verts[0].pos, t.verts[1].pos, t.verts[2].pos]).collect();
                let (_, m, p) = decal_fit(&mine, &sol);
                eprintln!("TFIT {:08X} rot=[{:.3},{:.3},{:.3}] med {m:.1} p90 {p:.1} {}", r.form_id.0, r.rot[0], r.rot[1], r.rot[2], r.modl);
            }
        }
        let (n, med, p90) = decal_fit(&dec, &sol);
        eprintln!("tilt_fit euler={euler}: {} tilted flat refs, {} tris (sampled {n}), median {med:.2}, p90 {p90:.2}", is_t.iter().filter(|b| **b).count(), dec.len());
    }
    if let Ok(pat) = std::env::var("FNV_NORMALS") {
        // area-weighted |normal.z| of the triangles of refs whose mesh path contains pat (1 = horizontal, 0 = vertical)
        let (mut sum, mut wsum) = (0.0f32, 0.0f32);
        for (ti, t) in all_tris.iter().enumerate() { if ti >= tri_ref.len() { break; } if !cell.refs[tri_ref[ti] as usize].modl.to_lowercase().contains(&pat) { continue; }
            let (a, b, c) = (t.verts[0].pos, t.verts[1].pos, t.verts[2].pos); let e1 = [b[0]-a[0], b[1]-a[1], b[2]-a[2]]; let e2 = [c[0]-a[0], c[1]-a[1], c[2]-a[2]];
            let n = [e1[1]*e2[2]-e1[2]*e2[1], e1[2]*e2[0]-e1[0]*e2[2], e1[0]*e2[1]-e1[1]*e2[0]]; let l = (n[0]*n[0]+n[1]*n[1]+n[2]*n[2]).sqrt(); if l > 0.0 { sum += n[2].abs(); wsum += l; } }
        eprintln!("normals {pat}: area-weighted |nz| = {:.3}", sum / wsum.max(1e-9));
    }
    if let Ok(s) = std::env::var("FNV_NEAR") { // c-030: "x,y,r" → refs near a SHOT eye with their geometry bbox
        let v: Vec<f32> = s.split(',').filter_map(|t| t.trim().parse().ok()).collect();
        if v.len() == 3 { for (i, r) in cell.refs.iter().enumerate() { let (dx, dy) = (r.pos[0] - v[0], r.pos[1] - v[1]); if dx * dx + dy * dy > v[2] * v[2] { continue; }
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]); let mut n = 0;
            for (ti, t) in all_tris.iter().enumerate() { if ti >= tri_ref.len() || tri_ref[ti] as usize != i { continue; } n += 1; for vv in &t.verts { for k in 0..3 { lo[k] = lo[k].min(vv.pos[k]); hi[k] = hi[k].max(vv.pos[k]); } } }
            eprintln!("NEAR {:08X} {} tris={n} pos=[{:.0},{:.0},{:.0}] rot=[{:.2},{:.2},{:.2}] zext={:.0} {}", r.form_id.0, r.base_kind, r.pos[0], r.pos[1], r.pos[2], r.rot[0], r.rot[1], r.rot[2], hi[2] - lo[2], r.modl); } }
    }
    if std::env::var("FNV_ZERO_REFS").is_ok() {
        let mut n = vec![0u32; cell.refs.len()];
        for &r in &tri_ref { n[r as usize] += 1; }
        for (i, r) in cell.refs.iter().enumerate() { if n[i] == 0 { eprintln!("ZERO {:08X} {} {}", r.form_id.0, r.base_kind, r.modl); } }
    }
    // [M-18] exterior terrain (round 12): LAND triangles, one material per diffuse, vertex colours
    for t in &terrain {
        let terrain_lights = select_object_lights(&cell.lights, t.pos.iter().copied());
        let diffuse = if t.diffuse.is_empty() { String::new() } else { norm_tex(&t.diffuse) };
        let mat_id = mat_id_for(&mut mat_map, &mut mat_list, MatKey { diffuse: diffuse.clone(), glow: String::new(), flags: 16, alpha_ref: 0 });
        let mut bv = [BakedVert { pos: [0.0; 3], nrm: [0.0, 0.0, 1.0], uv: [0.0; 2], color: [255; 4], sun_visibility: 255 }; 3];
        for k in 0..3 {
            let vc = [t.color[k][0] as f32 / 255.0, t.color[k][1] as f32 / 255.0, t.color[k][2] as f32 / 255.0, 1.0];
            let (color, sun_visibility, rays) = bake_lighting_with_shadows(t.pos[k], t.nrm[k], vc, ambient, directional, &terrain_lights, &shadow_bvh, true, EXTERIOR_SUN_DIRECTION_TO_SUN_1300);
            shadow_ray_count += rays;
            bv[k] = BakedVert { pos: t.pos[k], nrm: t.nrm[k], uv: t.uv[k], color, sun_visibility };
        }
        add_density(&mut density, &diffuse, &bv);
        all_tris.push(Tri { verts: bv, mat_id, room_id: crate::cell::UNASSIGNED_ROOM, lod: 3, class: vpak::CLASS_NONE, group: vpak::FAR_NONE, far: false, center: [0.0; 3], actor: false });
    }
    // c-067 / 54-D: actor geometry is written to ACT1, not merged into static chunks.
    // Materials remain in this cell's VPAK so ACT1's material indices share one table.
    let mut actor_instances = Vec::new();
    let mut skeleton_bind_poses: Vec<&[nif::anim::BoneTransform]> = Vec::new();
    let mut actor_animation_bytes: Option<Vec<u8>> = None;
    // c-067 (round 23 BIG-1): placed NPCs (ACHR) in bind pose, one material per skinned shape (its diffuse),
    // no LOD class (always drawn near), excluded from collision/occluders. FNV_ACTORS=0 disables.
    if std::env::var("FNV_ACTORS").as_deref() != Ok("0") {
        // c-074: exteriors take worldspace ACHRs (persistent cell) whose position lies in this cell's terrain block
        let (mut tmn, mut tmx) = ([f32::MAX; 2], [f32::MIN; 2]);
        for t in &terrain { for p in &t.pos { for k in 0..2 { tmn[k] = tmn[k].min(p[k]); tmx[k] = tmx[k].max(p[k]); } } }
        let found = if terrain.is_empty() { crate::actors::bake_actors(&plugin, cell.form_id, &meshes_bsa) } else {
            crate::actors::bake_actors_where(&plugin, &meshes_bsa, &|e, p| e.top_group == esm::sig::WRLD && p[0] >= tmn[0] && p[0] < tmx[0] && p[1] >= tmn[1] && p[1] < tmx[1])
        };
        match found {
            Ok(actors) => {
                let mut n_tris = 0usize;
                let mut instances = Vec::with_capacity(actors.len());
                for a in &actors {
                    let xf = Transform { translation: a.pos, rotation: euler_matrix(a.rot, euler), scale: 1.0 };
                    let origin = xf.transform_point([0.0; 3]);
                    let mut instance_shapes = Vec::new();
                    for (si, (source_path, tex, verts)) in a.shapes.iter().enumerate() {
                        if std::env::var_os("FNV_ACT1_DEBUG").is_some() {
                            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
                            for vertex in verts {
                                for axis in 0..3 {
                                    lo[axis] = lo[axis].min(vertex.0[axis]);
                                    hi[axis] = hi[axis].max(vertex.0[axis]);
                                }
                            }
                            eprintln!(
                                "ACT1-WRITE ref={:08X} base={:08X} shape={si} source={source_path} per_mesh=identity actor_xf={xf:?} actor_xf_applied_to_saved_vertices=no stored_bounds={lo:?}..{hi:?}",
                                a.form_id.0, a.base_form_id,
                            );
                        }
                        let diffuse = if tex.is_empty() { String::new() } else { norm_tex(tex) };
                        // c-171: NPC parts use their NIF material like statics (was flags 0 = solid: hair, brows and
                        // beards drew as blocks). Same classification: alpha test/blend bits + the texture's own alpha.
                        let (flags, alpha_ref) = match a.shape_materials.get(si) {
                            Some(mat) => {
                                let (flags, thresh) = crate::blend::blend_bits(mat, mat.zbuf);
                                let flags = if flags & 2 != 0 && !diffuse.is_empty() {
                                    let st = *alpha_cache.entry(diffuse.clone()).or_insert_with(|| tex_alpha_stats(&tex_bsa, &diffuse));
                                    crate::blend::apply_texture_alpha_classification(flags, st, mat.alpha_mul)
                                } else { flags };
                                let flags = if flags & 1 != 0 { flags & !32 } else { flags };
                                (flags, if flags & 1 != 0 { thresh } else { 0 })
                            }
                            None => (0, 0),
                        };
                        let mat_id = mat_id_for(&mut mat_map, &mut mat_list, MatKey { diffuse: diffuse.clone(), glow: String::new(), flags, alpha_ref });
                        let actor_lights = select_object_lights(
                            &cell.lights,
                            verts.iter().map(|vertex| xf.transform_point(vertex.0)),
                        );
                        let mut instance_vertices = Vec::with_capacity(verts.len());
                        for tri in verts.chunks_exact(3) {
                            let mut bv = [BakedVert { pos: [0.0; 3], nrm: [0.0, 0.0, 1.0], uv: [0.0; 2], color: [255; 4], sun_visibility: 255 }; 3];
                            for k in 0..3 {
                                let p = xf.transform_point(tri[k].0);
                                let q = xf.transform_point(tri[k].1);
                                let n = [q[0] - origin[0], q[1] - origin[1], q[2] - origin[2]];
                                bv[k] = BakedVert { pos: p, nrm: n, uv: tri[k].2, color: bake_lighting(p, n, [1.0; 4], ambient, directional, &actor_lights), sun_visibility: 255 };
                                instance_vertices.push(crate::actor_instances::ActorVertex {
                                    position: tri[k].0,
                                    normal: tri[k].1,
                                    uv: tri[k].2,
                                    color: bv[k].color,
                                });
                            }
                            add_density(&mut density, &diffuse, &bv);
                            n_tris += 1;
                        }
                        if !instance_vertices.is_empty() {
                            instance_shapes.push(crate::actor_instances::ActorShape {
                                material_id: mat_id,
                                source_path: source_path.clone(),
                                vertices: instance_vertices,
                                skinning: a.shape_skinning.get(si).cloned().flatten(),
                            });
                        }
                    }
                    instances.push(crate::actor_instances::ActorInstance {
                        reference_form_id: a.form_id.0,
                        base_form_id: a.base_form_id,
                        position: a.pos,
                        rotation: a.rot,
                        base_edid: a.base_edid.clone(),
                        name: a.name.clone(),
                        skeleton_path: a.skeleton_path.clone(),
                        shapes: instance_shapes,
                    });
                    skeleton_bind_poses.push(a.skeleton_bind_pose.as_slice());
                }
                // c-365: interiors also get the IDLE tree's furniture loops (sit / sleep) for their actors.
                let mut extra = if terrain.is_empty() { crate::idle_tree::furniture_extra_clips(&plugin, cell.form_id, &meshes_bsa, &instances) } else { Vec::new() };
                // c-367: the unarmed walk-forward loop for every actor (kind 2; male locomotion set shared like mtidle).
                extra.push((2, "meshes\\characters\\_male\\locomotion\\male\\mtforward.kf".to_owned(), None, (0..instances.len()).collect()));
                for (kind, path, hold, who) in &extra { eprintln!("ANM1 extra kind {kind}: {path} (held pose from {hold:?}) for {} actors", who.len()); }
                actor_animation_bytes = Some(match crate::anim_bake::bake_with_extra(&instances, &skeleton_bind_poses, &meshes_bsa, &extra) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        eprintln!("actors animation: skipped ({error})");
                        crate::anim_bake::encode_without_tracks(&instances)?
                    }
                });
                actor_instances = instances;
                eprintln!("actors: {} NPCs, {n_tris} tris", actors.len());
                // NPCS2 keeps the dialogue EDID and display name separate. The
                // Vita reader still accepts the original unversioned rows.
                let mut npcs = String::from("NPCS2\n");
                for a in &actors {
                    let display_name = a.name.chars()
                        .map(|ch| if matches!(ch, '\t' | '\r' | '\n') { ' ' } else { ch })
                        .collect::<String>();
                    npcs.push_str(&format!("{} {} {} {}\t{}\n", a.base_edid, a.pos[0], a.pos[1], a.pos[2], display_name));
                }
                fs::write(out.join(format!("{editor_id}.npcs")), npcs).map_err(|e| e.to_string())?;
                // c-076: bake a DLG1 table for each unique NPC base EDID in this cell.
                // DLG1's topic count is the second u32 in its body (file bytes 16..20).
                let mut dialogue_seen = std::collections::HashSet::new();
                let mut dialogue_written = 0usize;
                let mut dialogue_skipped = 0usize;
                for a in &actors {
                    if !dialogue_seen.insert(a.base_edid.as_str()) { continue; }
                    let dialogue_path = out.join(format!("{}.dialogue", a.base_edid));
                    match crate::dialogue_gem::bake_dialogue(&plugin, &a.base_edid) {
                        Ok(bytes) => {
                            let topic_count = bytes.get(16..20).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).unwrap_or(0);
                            if topic_count == 0 {
                                if dialogue_path.exists() {
                                    fs::remove_file(&dialogue_path).map_err(|e| format!("remove stale {}: {e}", dialogue_path.display()))?;
                                }
                                dialogue_skipped += 1;
                                continue;
                            }
                            fs::write(&dialogue_path, bytes).map_err(|e| e.to_string())?;
                            dialogue_written += 1;
                            // c-162: voices too (generic, every talkable NPC; was a hand-run `fnv-bake voice <NPC>`)
                            match ArchiveSet::open(data, &["Update.bsa", "Fallout - Voices1.bsa"]).and_then(|va| crate::voice::run(&plugin, &va, &a.base_edid, out)) {
                                Ok(()) => {}
                                Err(e) => eprintln!("voice {}: skipped ({e})", a.base_edid),
                            }
                        }
                        Err(e) => {
                            eprintln!("dialogue {}: skipped ({e})", a.base_edid);
                            if dialogue_path.exists() {
                                fs::remove_file(&dialogue_path).map_err(|e| format!("remove stale {}: {e}", dialogue_path.display()))?;
                            }
                            dialogue_skipped += 1;
                        }
                    }
                }
                eprintln!("dialogue: wrote {dialogue_written} tables; skipped {dialogue_skipped} empty/unavailable NPCs");
                pick_builder.append_talkable_actors(&actors, out);
            }
            Err(e) => eprintln!("actors: skipped ({e})"),
        }
    }
    // Always replace the sidecar, including an empty ACT1 when FNV_ACTORS=0 or
    // no ACHRs could be baked, so a previous cell bake cannot leave stale actors.
    let actor_bytes = crate::actor_instances::encode(&actor_instances)?;
    fs::write(out.join(format!("{editor_id}.act1")), actor_bytes).map_err(|e| e.to_string())?;
    let animation_bytes = actor_animation_bytes.unwrap_or_else(crate::anim_bake::encode_empty);
    fs::write(out.join(format!("{editor_id}.anm1")), animation_bytes).map_err(|e| e.to_string())?;
    // Always replace IDM1, including an empty table, so deleted markers do not survive a rebake (A6).
    let idle_marker_bytes = crate::cell::encode_idle_markers(&cell.idle_markers)?;
    fs::write(out.join(format!("{editor_id}.idm1")), idle_marker_bytes).map_err(|e| e.to_string())?;
    if let Ok(pat) = std::env::var("FNV_GROUND") { // c-030: ref geometry vs LAND height under it (roads should sit on the terrain)
        let tz = |x: f32, y: f32| -> Option<f32> { for t in &terrain { let [a, b, c] = t.pos; let d = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]); if d.abs() < 1e-6 { continue; }
            let l1 = ((b[1] - c[1]) * (x - c[0]) + (c[0] - b[0]) * (y - c[1])) / d; let l2 = ((c[1] - a[1]) * (x - c[0]) + (a[0] - c[0]) * (y - c[1])) / d; let l3 = 1.0 - l1 - l2;
            if l1 >= -1e-4 && l2 >= -1e-4 && l3 >= -1e-4 { return Some(l1 * a[2] + l2 * b[2] + l3 * c[2]); } } None };
        let mut ds = Vec::new();
        for (ti, t) in all_tris.iter().enumerate() { if ti >= tri_ref.len() || ti % 7 != 0 { continue; } let r = &cell.refs[tri_ref[ti] as usize]; if !r.modl.to_lowercase().contains(&pat) { continue; }
            for v in &t.verts { if let Some(z) = tz(v.pos[0], v.pos[1]) { ds.push(v.pos[2] - z); } } }
        ds.sort_by(|a, b| a.total_cmp(b)); let q = |f: f32| ds.get(((ds.len() as f32 - 1.0) * f) as usize).copied().unwrap_or(f32::NAN);
        eprintln!("ground {pat}: {} verts, vertex z minus terrain z: p10 {:.1} median {:.1} p90 {:.1}", ds.len(), q(0.1), q(0.5), q(0.9));
    }

    // textures, each sized from its measured texel density (FNV_MIN_CAP default 128 .. --cap), then materials
    let min_cap: u32 = std::env::var("FNV_MIN_CAP").ok().and_then(|s| s.parse().ok()).unwrap_or(128).min(cap);
    let mut edge_hist: BTreeMap<u32, u32> = BTreeMap::new();
    for k in &mat_list {
        for path in [&k.diffuse, &k.glow] {
            if path.is_empty() || tex_map.contains_key(path) { continue; }
            let edge = edge_for(density.get(path), min_cap, cap);
            if std::env::var("FNV_TEX_DEBUG").is_ok() { let n = density.get(path).map_or(0, |d| d.len()); eprintln!("tex {edge:4} {n:6} tris  {path}"); }
            if let Some(id) = load_texture(&tex_bsa, &mut writer, path, edge) {
                *edge_hist.entry(edge).or_default() += 1;
                tex_map.insert(path.clone(), id);
            } else {
                eprintln!("TEX-FAIL {path}");
            }
        }
    }
    for k in &mat_list {
        writer.add_material(MaterialEntry {
            diffuse_tex: tex_map.get(&k.diffuse).copied().unwrap_or(u32::MAX),
            glow_tex: tex_map.get(&k.glow).copied().unwrap_or(u32::MAX),
            flags: k.flags,
            alpha_ref: k.alpha_ref,
        });
    }
    eprintln!("texture caps (edge: count): {edge_hist:?}");
    if std::env::var("FNV_MATS").is_ok() { for k in &mat_list { if k.flags & 3 != 0 { eprintln!("MAT flags={:#06x} translucent={} ref={} {}", k.flags, k.flags & 32 != 0, k.alpha_ref, k.diffuse); } } }

    if std::env::var("FNV_DECAL_FIT").is_ok() {
        let is_decal: Vec<bool> = mat_list.iter().map(|k| k.flags & 8 != 0 || ["stain", "decal", "dirt", "grime", "blood"].iter().any(|w| k.diffuse.contains(w))).collect();
        let (mut dec, mut sol) = (Vec::new(), Vec::new());
        for t in &all_tris { let p = [t.verts[0].pos, t.verts[1].pos, t.verts[2].pos]; if is_decal[t.mat_id as usize] { dec.push(p) } else { sol.push(p) } }
        let (n, med, p90) = decal_fit(&dec, &sol);
        // per source ref: max decal distance (the floating ones)
        let mut per: BTreeMap<u32, f32> = BTreeMap::new();
        for (ti, t) in all_tris.iter().enumerate() {
            if !is_decal[t.mat_id as usize] || ti >= tri_ref.len() { continue; }
            let p = [t.verts[0].pos, t.verts[1].pos, t.verts[2].pos];
            let c = [(p[0][0] + p[1][0] + p[2][0]) / 3.0, (p[0][1] + p[1][1] + p[2][1]) / 3.0, (p[0][2] + p[1][2] + p[2][2]) / 3.0];
            let e = per.entry(tri_ref[ti]).or_insert(0.0);
            if *e < 1e9 { let d = sol.iter().map(|s| point_tri_dist(c, s)).fold(f32::MAX, f32::min); if d > *e { *e = d; } }
        }
        for (ri, d) in &per { let r = &cell.refs[*ri as usize]; eprintln!("decal_ref {:08X} {:>7.1} rot=[{:.2},{:.2},{:.2}] scale={:.2} {}", r.form_id.0, d, r.rot[0], r.rot[1], r.rot[2], r.scale, r.modl); }
        eprintln!("decal_fit euler={euler}: {} decal tris (sampled {n}), median {med:.2}, p90 {p90:.2} units", dec.len());
    }

    // [M-16] collision (round 10, collide crate by GPT-6): every opaque triangle (before hunting) → <EDID>.vcol,
    // plus a spawn point (feet) = walkable sample nearest the cell centre → <EDID>.spawn ("x y z" text).
    let (coll_tris, spawn) = {
        let mut flags_by_id: BTreeMap<u32, u16> = BTreeMap::new();
        for (k, &id) in &mat_map { flags_by_id.insert(id, k.flags); }
        // c-053: simplified-only (lod bit0 clear) and far-tier triangles never collide and never count as see-through samples
        let see: Vec<bool> = all_tris.iter().map(|t| t.actor || t.lod & 1 == 0 || t.far || flags_by_id.get(&t.mat_id).map_or(false, |f| f & 0b11 != 0)).collect();
        let tris: Vec<[[f32; 3]; 3]> = all_tris.iter().map(|t| [t.verts[0].pos, t.verts[1].pos, t.verts[2].pos]).collect();
        let coll: Vec<collide::CollTri> = tris.iter().zip(&see).filter(|(_, s)| !**s).map(|(t, _)| collide::CollTri { v: *t }).collect();
        let samples = crate::vis_harness::house_samples(&tris, &see);
        let (mut mn, mut mx) = ([f32::MAX; 3], [f32::MIN; 3]);
        for t in &tris { for v in t { for k in 0..3 { mn[k] = mn[k].min(v[k]); mx[k] = mx[k].max(v[k]); } } }
        let c = [(mn[0] + mx[0]) * 0.5, (mn[1] + mx[1]) * 0.5];
        let spawn = samples.iter().copied().min_by(|a, b| {
            let da = (a[0] - c[0]).powi(2) + (a[1] - c[1]).powi(2);
            let db = (b[0] - c[0]).powi(2) + (b[1] - c[1]).powi(2);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        }).map(|s| [s[0], s[1], s[2] - 110.0 + 2.0]).unwrap_or([c[0], c[1], mn[2]]);
        (coll, spawn)
    };
    let world = collide::World::build(&coll_tris, 64.0);
    let vcol = world.to_bytes();
    fs::write(out.join(format!("{editor_id}.vcol")), &vcol).map_err(|e| e.to_string())?;
    fs::write(out.join(format!("{editor_id}.spawn")), format!("{} {} {}\n", spawn[0], spawn[1], spawn[2])).map_err(|e| e.to_string())?;
    let doors = if terrain.is_empty() { crate::doors::doors_text(&plugin, cell.form_id) } else {
        // exterior: every worldspace door inside the terrain block (xy bounds)
        let (mut mn, mut mx) = ([f32::MAX; 2], [f32::MIN; 2]);
        for t in &terrain { for p in &t.pos { for k in 0..2 { mn[k] = mn[k].min(p[k]); mx[k] = mx[k].max(p[k]); } } }
        crate::doors::doors_text_where(&plugin, &|e, p| e.world.is_some() && p[0] >= mn[0] && p[0] <= mx[0] && p[1] >= mn[1] && p[1] <= mx[1])
    };
    fs::write(out.join(format!("{editor_id}.doors")), &doors).map_err(|e| e.to_string())?;
    if terrain.is_empty() {
        pick_builder.append_doors(&plugin, &|entry, _pos| entry.cell == Some(cell.form_id));
    } else {
        let (mut mn, mut mx) = ([f32::MAX; 2], [f32::MIN; 2]);
        for triangle in &terrain {
            for point in &triangle.pos {
                for axis in 0..2 {
                    mn[axis] = mn[axis].min(point[axis]);
                    mx[axis] = mx[axis].max(point[axis]);
                }
            }
        }
        pick_builder.append_doors(&plugin, &|entry, position| {
            entry.world.is_some()
                && position[0] >= mn[0] && position[0] <= mx[0]
                && position[1] >= mn[1] && position[1] <= mx[1]
        });
    }
    // c-298: scripted activators of the same cell / terrain block (`.acti` rows = pick indices).
    let activators = if terrain.is_empty() {
        pick_builder.append_activators(&plugin, &|entry, _pos| entry.cell == Some(cell.form_id))
    } else {
        let (mut mn, mut mx) = ([f32::MAX; 2], [f32::MIN; 2]);
        for triangle in &terrain { for point in &triangle.pos { for axis in 0..2 { mn[axis] = mn[axis].min(point[axis]); mx[axis] = mx[axis].max(point[axis]); } } }
        pick_builder.append_activators(&plugin, &|entry, p| entry.world.is_some() && p[0] >= mn[0] && p[0] <= mx[0] && p[1] >= mn[1] && p[1] <= mx[1])
    };
    fs::write(out.join(format!("{editor_id}.acti")), &activators).map_err(|e| e.to_string())?;
    // M2: terminal row N in `.term` is addressed by PCK1 kind 6 / index N.
    let terminals = if terrain.is_empty() {
        pick_builder.append_terminals(&plugin, &|entry, _pos| entry.cell == Some(cell.form_id))
    } else {
        let (mut mn, mut mx) = ([f32::MAX; 2], [f32::MIN; 2]);
        for triangle in &terrain { for point in &triangle.pos { for axis in 0..2 { mn[axis] = mn[axis].min(point[axis]); mx[axis] = mx[axis].max(point[axis]); } } }
        pick_builder.append_terminals(&plugin, &|entry, p| entry.world.is_some() && p[0] >= mn[0] && p[0] <= mx[0] && p[1] >= mn[1] && p[1] <= mx[1])
    };
    fs::write(out.join(format!("{editor_id}.term")), &terminals).map_err(|e| e.to_string())?;
    // c-361: furniture (pick kind 7 / `.furn` row N).
    let furniture = if terrain.is_empty() {
        pick_builder.append_furniture(&plugin, &|entry, _pos| entry.cell == Some(cell.form_id))
    } else {
        let (mut mn, mut mx) = ([f32::MAX; 2], [f32::MIN; 2]);
        for triangle in &terrain { for point in &triangle.pos { for axis in 0..2 { mn[axis] = mn[axis].min(point[axis]); mx[axis] = mx[axis].max(point[axis]); } } }
        pick_builder.append_furniture(&plugin, &|entry, p| entry.world.is_some() && p[0] >= mn[0] && p[0] <= mx[0] && p[1] >= mn[1] && p[1] <= mx[1])
    };
    fs::write(out.join(format!("{editor_id}.furn")), &furniture).map_err(|e| e.to_string())?;
    // c-367: reference positions for package locations.
    let refs = if terrain.is_empty() { crate::pick_bake::ref_positions_text(&plugin, &|entry, _p| entry.cell == Some(cell.form_id)) } else {
        let (mut mn, mut mx) = ([f32::MAX; 2], [f32::MIN; 2]);
        for triangle in &terrain { for point in &triangle.pos { for axis in 0..2 { mn[axis] = mn[axis].min(point[axis]); mx[axis] = mx[axis].max(point[axis]); } } }
        crate::pick_bake::ref_positions_text(&plugin, &|entry, p| entry.world.is_some() && p[0] >= mn[0] && p[0] <= mx[0] && p[1] >= mn[1] && p[1] <= mx[1])
    };
    fs::write(out.join(format!("{editor_id}.refs")), &refs).map_err(|e| e.to_string())?;
    let (pick_boxes, pick_stats) = pick_builder.finish();
    write_pick_cell_sidecar(out, editor_id, &pick_boxes)?;
    eprintln!(
        "pick: {} boxes; rows item={} container={} actor={} door={} activator={} terminal={}; {} missing/degenerate bounds",
        pick_stats.boxes_written, pick_stats.item_rows, pick_stats.container_rows,
        pick_stats.actor_rows, pick_stats.door_rows, pick_stats.activator_rows, pick_stats.terminal_rows,
        pick_stats.missing_bounds,
    );
    eprintln!("doors: {} linked, {} skipped", doors.lines().filter(|l| !l.starts_with('#')).count(), doors.lines().filter(|l| l.starts_with("# skip")).count());
    eprintln!("collision: {} tris, {} bytes; spawn {:?}", world.tri_count(), vcol.len(), spawn);

    // [P-19] triangle hunting (round 8, GPT-6 version A): FNV_HUNT=1 drops triangles never visible
    // from walkable sample points (two-sided test: the Vita draws with culling off).
    let hunt_removed = if std::env::var("FNV_HUNT").as_deref() == Ok("1") {
        let mut flags_by_id: BTreeMap<u32, u16> = BTreeMap::new();
        for (k, &id) in &mat_map { flags_by_id.insert(id, k.flags); }
        let tris: Vec<[[f32; 3]; 3]> = all_tris.iter().map(|t| [t.verts[0].pos, t.verts[1].pos, t.verts[2].pos]).collect();
        let see: Vec<bool> = all_tris.iter().map(|t| flags_by_id.get(&t.mat_id).map_or(false, |f| f & 0b11 != 0)).collect();
        let two = vec![true; tris.len()];
        let samples = crate::vis_harness::house_samples(&tris, &see);
        let r = crate::visibility::compute_visibility(
            &crate::visibility::VisInput { tris: &tris, see_through: &see, two_sided: &two, samples: &samples },
            &crate::visibility::VisParams { face_res: 128, front_is_cw: true },
        );
        let before = all_tris.len();
        let mut i = 0usize;
        all_tris.retain(|_| { let keep = r.visible[i]; i += 1; keep });
        eprintln!("hunt: samples={} removed {} of {} triangles in {} ms", samples.len(), before - all_tris.len(), before, r.millis);
        before - all_tris.len()
    } else { 0 };

    // spatial chunking + quantisation
    // c-053: key adds size class, building group (XL only) and far flag, so each LOD unit switches as one draw
    let mut chunk_map: BTreeMap<(i32, i32, i32, u32, u8, u16, bool, u32), Vec<usize>> = BTreeMap::new();
    for (ti, t) in all_tris.iter().enumerate() {
        let cx = ((t.verts[0].pos[0] + t.verts[1].pos[0] + t.verts[2].pos[0]) / 3.0 / chunk_size).floor() as i32;
        let cy = ((t.verts[0].pos[1] + t.verts[1].pos[1] + t.verts[2].pos[1]) / 3.0 / chunk_size).floor() as i32;
        let cz = ((t.verts[0].pos[2] + t.verts[1].pos[2] + t.verts[2].pos[2]) / 3.0 / chunk_size).floor() as i32;
        let translucent = mat_list[t.mat_id as usize].flags & (1 << 5) != 0;
        let key = chunk_bucket_key(
            cx,
            cy,
            cz,
            t.mat_id,
            t.class,
            if t.class == 3 { t.group } else { vpak::FAR_NONE },
            t.far,
            translucent,
            t.room_id,
        );
        chunk_map.entry(key).or_default().push(ti);
    }
    // within a chunk: LOD0-only, shared, LOD1-only → LOD0 and LOD1 are two contiguous index ranges
    let order = |l: u8| match l { 1 => 0, 3 => 1, _ => 2 };
    for v in chunk_map.values_mut() { v.sort_by_key(|&ti| order(all_tris[ti].lod)); }

    { let ms = shadow_geometry_started.elapsed().as_millis(); eprintln!("shadow bake: rays={} geometry_pass={} ms aggregate_rate={:.0} rays/s", shadow_ray_count, ms, if ms == 0 { 0.0 } else { shadow_ray_count as f64 * 1000.0 / ms as f64 }); } // c-340 S8
    let mut vert_buf = Vec::new();
    let mut idx_buf = Vec::new();
    let mut total_verts = 0u32;
    let mut total_idx = 0u32;
    let mut emitted_chunks = 0usize;
    let mut chunk_room_order: Vec<(u8, u32, u32, u32)> = Vec::new();
    for ((_cx, _cy, _cz, mat_id, ch_class, ch_group, ch_far, _ch_room), tri_indices) in &chunk_map {
        // split at 65535 verts
        let mut start = 0;
        while start < tri_indices.len() {
            let mut local_verts: Vec<BakedVert> = Vec::new();
            let mut local_idx: Vec<u16> = Vec::new();
            // simple no-dedup for speed; quant later
            let mut end = start;
            while end < tri_indices.len() && local_verts.len() + 3 <= 65535 {
                let t = &all_tris[tri_indices[end]];
                for k in 0..3 {
                    local_idx.push(local_verts.len() as u16);
                    local_verts.push(t.verts[k].clone());
                }
                end += 1;
            }
            // quantise
            let mut aabb_min = [f32::MAX; 3];
            let mut aabb_max = [f32::MIN; 3];
            for v in &local_verts {
                for i in 0..3 {
                    aabb_min[i] = aabb_min[i].min(v.pos[i]);
                    aabb_max[i] = aabb_max[i].max(v.pos[i]);
                }
            }
            let origin = aabb_min;
            let extent = [
                (aabb_max[0] - aabb_min[0]).max(1e-3),
                (aabb_max[1] - aabb_min[1]).max(1e-3),
                (aabb_max[2] - aabb_min[2]).max(1e-3),
            ];
            let scale = extent[0].max(extent[1]).max(extent[2]) / 32767.0;

            let first_vertex = total_verts;
            let first_index = total_idx;
            for v in &local_verts {
                let qx = ((v.pos[0] - origin[0]) / scale).round().clamp(-32768.0, 32767.0) as i16;
                let qy = ((v.pos[1] - origin[1]) / scale).round().clamp(-32768.0, 32767.0) as i16;
                let qz = ((v.pos[2] - origin[2]) / scale).round().clamp(-32768.0, 32767.0) as i16;
                vert_buf.extend_from_slice(&qx.to_le_bytes());
                vert_buf.extend_from_slice(&qy.to_le_bytes());
                vert_buf.extend_from_slice(&qz.to_le_bytes());
                vert_buf.push(v.sun_visibility); // c-340 S8: byte 6 = baked sun visibility
                vert_buf.push(0); // byte 7 pad
                let u = f16_from_f32(v.uv[0]);
                let vv = f16_from_f32(v.uv[1]);
                vert_buf.extend_from_slice(&u.to_le_bytes());
                vert_buf.extend_from_slice(&vv.to_le_bytes());
                vert_buf.extend_from_slice(&v.color);
            }
            for &ix in &local_idx {
                idx_buf.extend_from_slice(&ix.to_le_bytes());
            }
            total_verts += local_verts.len() as u32;
            total_idx += local_idx.len() as u32;

            let (mut n1, mut n3, mut n2) = (0u32, 0u32, 0u32);
            for &ti in &tri_indices[start..end] { match all_tris[ti].lod { 1 => n1 += 1, 3 => n3 += 1, _ => n2 += 1 } }
            let center = if *ch_class == 3 && *ch_group != vpak::FAR_NONE { all_tris[tri_indices[start]].center } else { [(aabb_min[0] + aabb_max[0]) * 0.5, (aabb_min[1] + aabb_max[1]) * 0.5, (aabb_min[2] + aabb_max[2]) * 0.5] };
            let has_far = *ch_group != vpak::FAR_NONE;
            writer.add_chunk(ChunkEntry {
                material: *mat_id,
                first_index,
                index_count: (n1 + n3) * 3, // c-053: LOD0 range (the LOD1-only tail is excluded)
                first_vertex,
                vertex_count: local_verts.len() as u32,
                aabb_min,
                aabb_max,
                quant_origin: origin,
                quant_scale: scale,
                // c-053: LOD0 = [first_index, (n1+n3)*3); LOD1 = [first_index + n1*3, (n3+n2)*3)
                lod1_first_index: first_index + n1 * 3,
                lod1_index_count: (n3 + n2) * 3,
                size_class: *ch_class,
                flags: if *ch_far { vpak::CHUNK_FAR } else if has_far { vpak::CHUNK_XL_NEAR } else { 0 },
                far_group: *ch_group,
                group_center: center,
            });
            emitted_chunks += 1;
            start = end;
        }
    }

    sort_chunk_room_rows(&mut chunk_room_order);
    let chunk_rooms: Vec<u32> = chunk_room_order.into_iter().map(|row| row.3).collect();
    let rpt1 = crate::cell::encode_room_portal_table(&cell.rooms, &cell.portals, &chunk_rooms, euler)?;
    fs::write(out.join(format!("{editor_id}.rpt1")), &rpt1).map_err(|e| e.to_string())?;
    let assigned_room_chunks = chunk_rooms.iter().filter(|id| **id != crate::cell::UNASSIGNED_ROOM).count();
    eprintln!("rooms/portals: rooms={} portals={} chunks={} assigned={} unassigned={}",
        cell.rooms.len(), cell.portals.len(), chunk_rooms.len(), assigned_room_chunks,
        chunk_rooms.len() - assigned_room_chunks);

    writer.set_vertices(vert_buf);
    writer.set_indices(idx_buf);

    // lights
    for l in &cell.lights {
        writer.add_light(vpak::LightEntry {
            position: l.pos,
            radius: l.radius,
            color: l.color,
            flags: l.flags,
            falloff: l.falloff,
        });
    }

    let pak_bytes = writer.build();
    let pak_path = out.join(format!("{editor_id}.vpak"));
    fs::write(&pak_path, &pak_bytes).map_err(|e| e.to_string())?;
    // Keep material provenance out of VPAK so existing readers and packs remain compatible.
    let material_source_path = out.join(format!("{editor_id}.mat-sources.txt"));
    let mut material_source_text = String::new();
    for (material_id, paths) in &mat_sources {
        for source_path in paths {
            material_source_text.push_str(&format!("{material_id}\t{source_path}\n"));
        }
    }
    fs::write(&material_source_path, material_source_text).map_err(|e| e.to_string())?;
    let dyn_path = out.join(format!("{editor_id}.dyn"));
    if physics_enabled {
        if dynamic_bodies.is_empty() {
            let _ = fs::remove_file(&dyn_path);
        } else {
            write_dyn_sidecar(&dyn_path, &dynamic_bodies)?;
        }
    } else {
        let _ = fs::remove_file(&dyn_path);
    }
    // glb
    let glb_path = out.join(format!("{editor_id}.glb"));
    glb::write_glb(&pak_bytes, &glb_path)?;

    // report
    let mut report = String::new();
    report.push_str(&format!("CELL {editor_id}\n"));
    report.push_str(&format!("refs used: {}\n", cell.refs.len()));
    report.push_str(&format!("refs skipped: {}\n", cell.skipped.len()));
    for (id, reason) in cell.skipped.iter().take(50) {
        report.push_str(&format!("  skip {id}: {reason}\n"));
    }
    report.push_str(&format!("meshes processed: {mesh_count}\n"));
    report.push_str(&format!("swap list: {swap_dropped} refs dropped, {swap_replaced} refs replaced\n"));
    if lod_on { report.push_str(&format!("LOD: refs S {} M {} L {} XL {} (far _lod {} / none {}), source tris LOD0 {} LOD1 {}\n", lod_stats[0], lod_stats[1], lod_stats[2], lod_stats[3], lod_stats[4], lod_stats[5], lod_tris[0], lod_tris[1])); }
    if crushed_before > 0 { report.push_str(&format!("CRUSH experiment: object tris {crushed_before} -> {crushed_after}\n")); }
    report.push_str(&format!("nif errors: {nif_errors}\n"));
    report.push_str(&format!("untextured no-lighting shapes skipped: {untextured_skipped}\n"));
    report.push_str(&format!("material source table: {}\n", material_source_path.display()));
    report.push_str(&format!("textures: {}\n", tex_map.len()));
    report.push_str(&format!("materials: {}\n", mat_map.len()));
    report.push_str(&format!("triangles: {} (hunt removed {})\n", all_tris.len(), hunt_removed));
    report.push_str(&format!("chunks: {emitted_chunks}\n"));
    report.push_str(&format!("rooms: {}\nportals: {}\nroom-assigned chunks: {} / {}\nRPT1: {}\n",
        cell.rooms.len(), cell.portals.len(), assigned_room_chunks, chunk_rooms.len(), out.join(format!("{editor_id}.rpt1")).display()));
    report.push_str(&format!("pack bytes: {}\n", pak_bytes.len()));
    report.push_str(&format!(
        "under_80mib: {}\n",
        pak_bytes.len() <= 80 * 1024 * 1024
    ));
    let report_path = out.join(format!("{editor_id}_report.txt"));
    fs::write(&report_path, &report).map_err(|e| e.to_string())?;
    print!("{report}");
    Ok(())
}

pub fn run_check(path: &str) -> Result<(), String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let pak = Pak::parse(&bytes).map_err(|e| e.to_string())?;
    let mut tris = 0u32;
    for c in &pak.chunks {
        tris += c.index_count / 3;
    }
    println!("textures: {}", pak.textures.len());
    println!("materials: {}", pak.materials.len());
    println!("chunks: {}", pak.chunks.len());
    println!("lights: {}", pak.lights.len());
    println!("vertices: {} bytes", pak.vertices.len());
    println!("indices: {} bytes", pak.indices.len());
    println!("triangles: {tris}");
    println!("draw_calls: {}", pak.chunks.len());
    println!("total: {} bytes", bytes.len());
    Ok(())
}

pub fn run_scan_scene(data: &Path) -> Result<(), String> {
    let meshes = ArchiveSet::open(
        data,
        &["Fallout - Meshes.bsa", "Update.bsa"],
    )?;
    let mut type_stats: BTreeMap<String, (u32, u32)> = BTreeMap::new(); // type → (count, mismatch)
    let mut files = 0u32;
    for (_, arch) in &meshes.archives {
        for fe in arch.files() {
            if !fe.path.ends_with(".nif") {
                continue;
            }
            files += 1;
            if files % 2000 == 0 {
                eprintln!("scan-scene: {files} ...");
            }
            let Ok(bytes) = arch.read(fe) else { continue };
            let Ok(nif) = parse_header(&bytes) else { continue };
            let scene = parse_scene(&nif, &bytes);
            for (bi, err) in &scene.errors {
                if err.contains("size mismatch") {
                    let tn = nif.blocks.get(*bi).map(|b| b.type_name.as_str()).unwrap_or("?");
                    let e = type_stats.entry(tn.to_string()).or_insert((0, 0));
                    e.1 += 1;
                }
            }
            for bi in &nif.blocks {
                let e = type_stats.entry(bi.type_name.clone()).or_insert((0, 0));
                e.0 += 1;
            }
            // also exercise material / parse_mesh on shapes
            for (i, bi) in nif.blocks.iter().enumerate() {
                let bad = if bi.type_name == "NiTriShapeData" || bi.type_name == "NiTriStripsData" {
                    parse_mesh(&nif, &bytes, i).is_err()
                } else {
                    nif::scene::property_layout_ok(&nif, &bytes, i) == Some(false)
                };
                if bad {
                    type_stats.entry(bi.type_name.clone()).or_insert((0, 0)).1 += 1;
                }
            }
            let _ = world_shapes(&nif, &bytes, &scene);
        }
    }
    println!("files: {files}");
    println!("type,count,size_mismatch");
    for (k, (c, m)) in &type_stats {
        println!("{k},{c},{m}");
    }
    Ok(())
}

// BakedVert needs Clone
impl Clone for BakedVert {
    fn clone(&self) -> Self {
        Self {
            pos: self.pos,
            nrm: self.nrm,
            uv: self.uv,
            color: self.color,
            sun_visibility: self.sun_visibility,
        }
    }
}

fn point_tri_dist(p: [f32; 3], t: &[[f32; 3]; 3]) -> f32 {
    // closest point on triangle (Ericson, Real-Time Collision Detection 5.1.5)
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (a, b, c) = (t[0], t[1], t[2]);
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    let q = if d1 <= 0.0 && d2 <= 0.0 { a } else {
        let bp = sub(p, b); let (d3, d4) = (dot(ab, bp), dot(ac, bp));
        if d3 >= 0.0 && d4 <= d3 { b } else {
            let vc = d1 * d4 - d3 * d2;
            if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 { let v = d1 / (d1 - d3); [a[0] + ab[0] * v, a[1] + ab[1] * v, a[2] + ab[2] * v] } else {
                let cp = sub(p, c); let (d5, d6) = (dot(ab, cp), dot(ac, cp));
                if d6 >= 0.0 && d5 <= d6 { c } else {
                    let vb = d5 * d2 - d1 * d6;
                    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 { let w = d2 / (d2 - d6); [a[0] + ac[0] * w, a[1] + ac[1] * w, a[2] + ac[2] * w] } else {
                        let va = d3 * d6 - d5 * d4;
                        if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 { let w = (d4 - d3) / ((d4 - d3) + (d5 - d6)); let bc = sub(c, b); [b[0] + bc[0] * w, b[1] + bc[1] * w, b[2] + bc[2] * w] } else {
                            let den = 1.0 / (va + vb + vc); let (v, w) = (vb * den, vc * den);
                            [a[0] + ab[0] * v + ac[0] * w, a[1] + ab[1] * v + ac[1] * w, a[2] + ab[2] * v + ac[2] * w]
                        }
                    }
                }
            }
        }
    };
    let d = sub(p, q); dot(d, d).sqrt()
}

/// Euler convention check: decals must lie flush on real surfaces. Returns (decal tris sampled, median, p90 distance).
fn decal_fit(decals: &[[[f32; 3]; 3]], solid: &[[[f32; 3]; 3]]) -> (usize, f32, f32) {
    let step = (decals.len() / 400).max(1);
    let mut d: Vec<f32> = decals.iter().step_by(step).map(|t| {
        let c = [(t[0][0] + t[1][0] + t[2][0]) / 3.0, (t[0][1] + t[1][1] + t[2][1]) / 3.0, (t[0][2] + t[1][2] + t[2][2]) / 3.0];
        solid.iter().map(|s| point_tri_dist(c, s)).fold(f32::MAX, f32::min)
    }).collect();
    if d.is_empty() { return (0, 0.0, 0.0); }
    d.sort_by(|a, b| a.partial_cmp(b).unwrap());
    (d.len(), d[d.len() / 2], d[(d.len() * 9 / 10).min(d.len() - 1)])
}

/// c-027 debug: compare a NIF's render geometry (root space, our sub-node transforms) with its Havok collision
/// vertices (hkPackedNiTriStripsData, ×7 = game units; stored in root space, independent of NiNode rotations).
/// Prints mean nearest-render-vertex distance per collision vertex: small = our transform convention is right.
fn colcheck(nif: &nif::Nif, nbytes: &[u8], scene: &nif::scene::Scene, shapes: &[(usize, Transform, Vec<i32>)], mpath: &str) {
    let mut rv: Vec<[f32; 3]> = Vec::new();
    for (si, xf, _) in shapes {
        let nif::scene::SceneNode::Shape(sd) = &scene.nodes[*si] else { continue };
        if sd.data < 0 { continue; }
        if let Ok(m) = parse_mesh(nif, nbytes, sd.data as usize) { rv.extend(m.positions.iter().map(|p| xf.transform_point(*p))); }
    }
    for (bi, b) in nif.blocks.iter().enumerate() {
        if b.type_name != "hkPackedNiTriStripsData" { continue; }
        let d = nif::block_bytes(nif, nbytes, bi);
        let u32a = |o: usize| u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]) as usize;
        let f32a = |o: usize| f32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
        if d.len() < 4 { continue; }
        let nt = u32a(0); let o = 4 + nt * 8; if d.len() < o + 5 { continue; }
        let nv = u32a(o); let comp = d[o + 4]; let mut o = o + 5;
        if comp != 0 || d.len() < o + nv * 12 { eprintln!("COL {mpath}: compressed/short ({nv} verts)"); continue; }
        let cv: Vec<[f32; 3]> = (0..nv).map(|i| { let p = [f32a(o), f32a(o + 4), f32a(o + 8)]; o += 12; let _ = i; [p[0] * 7.0, p[1] * 7.0, p[2] * 7.0] }).collect();
        let step = (cv.len() / 300).max(1);
        let (mut s, mut n) = (0.0f32, 0);
        for c in cv.iter().step_by(step) {
            let dmin = rv.iter().map(|r| ((r[0] - c[0]).powi(2) + (r[1] - c[1]).powi(2) + (r[2] - c[2]).powi(2)).sqrt()).fold(f32::MAX, f32::min);
            s += dmin; n += 1;
        }
        let bb = |v: &[[f32; 3]]| { let mut lo = [f32::MAX; 3]; let mut hi = [f32::MIN; 3]; for p in v { for k in 0..3 { lo[k] = lo[k].min(p[k]); hi[k] = hi[k].max(p[k]); } } (lo.map(|x| x.round()), hi.map(|x| x.round())) };
        eprintln!("COL {mpath}: {nv} col verts, mean dist to render {:.2} | col bb {:?} render bb {:?}", s / n.max(1) as f32, bb(&cv), bb(&rv));
    }
}

/// c-040: decoded mip-0 alpha of a DDS → has 0 / has 255 / any value strictly between (decides the translucent pass).
fn tex_alpha_stats(tex_bsa: &ArchiveSet, path: &str) -> crate::blend::TextureAlphaStats {
    let mut st = crate::blend::TextureAlphaStats::default();
    let Some((t, _)) = tex_bsa.read(path) else { return st };
    if t.len() < 128 || &t[0..4] != b"DDS " { return st; }
    let h = u32::from_le_bytes([t[12], t[13], t[14], t[15]]);
    let w = u32::from_le_bytes([t[16], t[17], t[18], t[19]]);
    let fourcc = std::str::from_utf8(&t[84..88]).unwrap_or("????").trim_end_matches('\0').to_string();
    let Some(rgba) = crate::dxt::decode_mip0_rgba(&fourcc, w, h, &t[128..]) else { return st };
    if std::env::var("FNV_ALPHA_HIST").is_ok() {
        let (mut z, mut o, mut f) = (0usize, 0usize, 0usize);
        for a in rgba.chunks_exact(4).map(|p| p[3]) { match a { 0..=7 => z += 1, 248..=255 => o += 1, _ => f += 1 } }
        let n = (z + o + f).max(1) as f32;
        eprintln!("ALPHA {path} {fourcc} {w}x{h}: clear {:.1}% opaque {:.1}% partial {:.1}%", 100.0 * z as f32 / n, 100.0 * o as f32 / n, 100.0 * f as f32 / n);
    }
    // c-041: "fractional" = at least 15 % of texels partly transparent. Measured (FNV_ALPHA_HIST): water tank 2.1 %,
    // fan / camera / utensils 4–9 % (solid objects, stay in the depth-writing pass); glass, bottles, stains, screens 22–93 %.
    let (mut part, mut n) = (0usize, 0usize);
    for a in rgba.chunks_exact(4).map(|p| p[3]) {
        n += 1;
        match a { 0 => st.has_zero = true, 255 => st.has_opaque = true, _ => part += 1 }
    }
    st.fractional = n > 0 && part * 100 >= n * 15;
    st
}

/// c-043 round 17 evaluation: run both helper simplifiers on real FNV meshes and measure geometric error.
/// `fnv-bake simplify-test` (meshes listed below). Error = distance from every ORIGINAL vertex to the simplified surface.
pub fn run_simplify_test(data: &Path) -> Result<(), String> {
    let arch = ArchiveSet::open(data, &["Update.bsa", "Fallout - Meshes.bsa", "Fallout - Misc.bsa"])?;
    let meshes = ["vehicles\\motorcycle01.nif", "architecture\\goodsprings\\nv_prospectorsaloon.nif", "clutter\\creosotebush\\creosotebushsm.nif",
        "vehicles\\nv_woodcart.nif", "furniture\\workbench.nif", "architecture\\goodsprings\\nv_watertank.nif", "architecture\\goodsprings\\nv_generalstore.nif"];
    for m in meshes {
        let Some((bytes, _)) = arch.read(&norm_mesh(m)) else { println!("{m}: not found"); continue };
        let Ok(nif) = nif::parse_header(&bytes) else { continue };
        let scene = parse_scene(&nif, &bytes);
        let shapes = world_shapes(&nif, &bytes, &scene);
        for (name, which) in [("gpt", 0), ("deepseek", 1), ("meshopt", 2)] {
            for ratio in [0.5f32, 0.25] {
                let (mut t0, mut t1, mut flips, mut emax, mut esum, mut en) = (0usize, 0usize, 0usize, 0f32, 0f64, 0usize);
                let start = std::time::Instant::now();
                for (si, _, _) in &shapes {
                    let nif::scene::SceneNode::Shape(sd) = &scene.nodes[*si] else { continue };
                    if sd.data < 0 { continue; }
                    let Ok(mesh) = parse_mesh(&nif, &bytes, sd.data as usize) else { continue };
                    let n = mesh.positions.len();
                    if n == 0 || mesh.triangles.is_empty() { continue; }
                    let uvs: Vec<[f32; 2]> = if mesh.uvs.len() == n { mesh.uvs.clone() } else { vec![[0.0; 2]; n] };
                    let nrm: Vec<[f32; 3]> = if mesh.normals.len() == n { mesh.normals.clone() } else { vec![[0.0, 0.0, 1.0]; n] };
                    let tris: Vec<[u32; 3]> = mesh.triangles.iter().map(|t| [t[0] as u32, t[1] as u32, t[2] as u32]).collect();
                    let out = if which == 2 {
                        meshopt_lod(&mesh.positions, &uvs, &nrm, &tris, ratio, std::env::var("FNV_MO_ERR").ok().and_then(|s| s.parse().ok()).unwrap_or(4.0))
                    } else if which == 0 {
                        crate::simplify_gpt::simplify(&mesh.positions, &uvs, &nrm, &tris, ratio, 4.0, crate::simplify_gpt::SimplifyOpts::default())
                    } else {
                        crate::simplify_ds::simplify(&mesh.positions, &uvs, &nrm, &tris, ratio, 4.0, crate::simplify_ds::SimplifyOpts::default())
                    };
                    t0 += tris.len(); t1 += out.len();
                    let st: Vec<[[f32; 3]; 3]> = out.iter().map(|t| [mesh.positions[t[0] as usize], mesh.positions[t[1] as usize], mesh.positions[t[2] as usize]]).collect();
                    for t in &out {
                        let (a, b, c) = (mesh.positions[t[0] as usize], mesh.positions[t[1] as usize], mesh.positions[t[2] as usize]);
                        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]]; let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                        let fnrm = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
                        let vn = [0, 1, 2].iter().fold([0f32; 3], |s, &k| { let q = nrm[t[k] as usize]; [s[0] + q[0], s[1] + q[1], s[2] + q[2]] });
                        if fnrm[0] * vn[0] + fnrm[1] * vn[1] + fnrm[2] * vn[2] < 0.0 { flips += 1; }
                    }
                    if st.is_empty() { continue; }
                    for p in mesh.positions.iter().step_by((n / 400).max(1)) {
                        let d = st.iter().map(|t| point_tri_dist(*p, t)).fold(f32::MAX, f32::min);
                        emax = emax.max(d); esum += d as f64; en += 1;
                    }
                }
                println!("{:<52} {:<8} ratio {:.2}: tris {:>6} → {:>6} ({:>3.0} %), err mean {:>5.2} max {:>6.2}, flipped {:>4}, {:>5} ms",
                    m, name, ratio, t0, t1, 100.0 * t1 as f32 / t0.max(1) as f32, esum / en.max(1) as f64, emax, flips, start.elapsed().as_millis());
            }
        }
    }
    Ok(())
}

/// c-043: triangle count of a mesh (all non-skinned shapes), for comparing originals with the game's `_lod.nif`.
pub fn run_tri_count(data: &Path, list: &str) -> Result<(), String> {
    let arch = ArchiveSet::open(data, &["Update.bsa", "Fallout - Meshes.bsa", "Fallout - Misc.bsa"])?;
    for m in list.split(',') {
        let Some((bytes, _)) = arch.read(&norm_mesh(m)) else { println!("{m}: not found"); continue };
        let Ok(nif) = nif::parse_header(&bytes) else { println!("{m}: bad nif"); continue };
        let scene = parse_scene(&nif, &bytes);
        let mut n = 0usize;
        for (si, _, _) in world_shapes(&nif, &bytes, &scene) {
            if let nif::scene::SceneNode::Shape(sd) = &scene.nodes[si] { if sd.data >= 0 { if let Ok(me) = parse_mesh(&nif, &bytes, sd.data as usize) { n += me.triangles.len(); } } }
        }
        println!("{m}: {n} tris");
    }
    Ok(())
}

/// c-043: meshoptimizer seam-aware simplification (PC baker only). Index-only LOD over the original vertex buffer.
/// Attributes: normal ×0.5, uv ×1.0; ErrorAbsolute = `max_error_world` in model units; borders of open meshes locked.
pub fn meshopt_lod(pos: &[[f32; 3]], uv: &[[f32; 2]], nrm: &[[f32; 3]], tris: &[[u32; 3]], ratio: f32, max_error_world: f32) -> Vec<[u32; 3]> {
    let n = pos.len();
    let mut vbytes = Vec::with_capacity(n * 12);
    for p in pos { for c in p { vbytes.extend_from_slice(&c.to_le_bytes()); } }
    let Ok(adapter) = meshopt::VertexDataAdapter::new(&vbytes, 12, 0) else { return tris.to_vec() };
    let attrs: Vec<f32> = (0..n).flat_map(|i| [nrm[i][0], nrm[i][1], nrm[i][2], uv[i][0], uv[i][1]]).collect();
    let weights = [0.5f32, 0.5, 0.5, 1.0, 1.0];
    let locks = vec![false; n];
    let idx: Vec<u32> = tris.iter().flatten().copied().collect();
    let target = ((idx.len() as f32 * ratio) as usize / 3 * 3).max(3);
    let out = meshopt::simplify_with_attributes_and_locks(&idx, &adapter, &attrs, &weights, 5 * 4, &locks, target, max_error_world,
        if std::env::var("FNV_MO_NOLOCK").is_ok() { meshopt::SimplifyOptions::ErrorAbsolute } else { meshopt::SimplifyOptions::LockBorder | meshopt::SimplifyOptions::ErrorAbsolute }, None);
    out.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect()
}

/// c-046: `model -> replacement|drop` lines (paths relative to meshes\, any slash / case); `#` comments.
fn load_swaps() -> BTreeMap<String, String> {
    let path = std::env::var("FNV_SWAPS").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/swaps.txt").into());
    let mut m = BTreeMap::new();
    if path == "off" { return m; }
    let Ok(text) = std::fs::read_to_string(&path) else { return m };
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((a, b)) = line.split_once("->") else { continue };
        let (a, b) = (a.trim(), b.trim());
        if a.is_empty() || b.is_empty() { continue; }
        m.insert(norm_mesh(a), if b.eq_ignore_ascii_case("drop") { "drop".to_string() } else { b.to_string() });
    }
    eprintln!("swap list {path}: {} entries", m.len());
    m
}

/// c-047: find meshes whose file name starts with any of the comma-separated prefixes and print their triangle count.
pub fn run_prop_scan(data: &Path, prefixes: &str) -> Result<(), String> {
    let arch = ArchiveSet::open(data, &["Update.bsa", "Fallout - Meshes.bsa", "Fallout - Misc.bsa"])?;
    let pre: Vec<String> = prefixes.split(',').map(|s| s.trim().to_lowercase()).collect();
    let mut rows = Vec::new();
    for (_, a) in &arch.archives {
        for f in a.files() {
            if !f.path.ends_with(".nif") || !pre.iter().any(|p| f.name.starts_with(p.as_str())) { continue; }
            let Ok(bytes) = a.read(f) else { continue };
            let Ok(nif) = nif::parse_header(&bytes) else { continue };
            let scene = parse_scene(&nif, &bytes);
            let mut n = 0usize;
            for (si, _, _) in world_shapes(&nif, &bytes, &scene) {
                if let nif::scene::SceneNode::Shape(sd) = &scene.nodes[si] { if sd.data >= 0 { if let Ok(me) = parse_mesh(&nif, &bytes, sd.data as usize) { n += me.triangles.len(); } } }
            }
            rows.push((n, f.path.clone()));
        }
    }
    rows.sort();
    for (n, p) in rows { println!("{n:6} {p}"); }
    Ok(())
}

/// c-048: aggressive topology-ignoring reduction (meshopt simplify_sloppy) to `ratio` of the triangles; tiny shapes may vanish.
#[allow(dead_code)]
fn crush_tris(pos: &[[f32; 3]], tris: &[[u16; 3]], ratio: f32) -> Vec<[u16; 3]> {
    if tris.is_empty() { return Vec::new(); }
    let mut vb = Vec::with_capacity(pos.len() * 12);
    for p in pos { for c in p { vb.extend_from_slice(&c.to_le_bytes()); } }
    let Ok(ad) = meshopt::VertexDataAdapter::new(&vb, 12, 0) else { return tris.to_vec() };
    let idx: Vec<u32> = tris.iter().flatten().map(|&i| i as u32).collect();
    let target = ((tris.len() as f32 * ratio).round() as usize) * 3;
    let out = meshopt::simplify_sloppy(&idx, &ad, target, 1.0, None);
    out.chunks_exact(3).map(|t| [t[0] as u16, t[1] as u16, t[2] as u16]).collect()
}

/// c-053: world bounding radius of a model (all non-skinned shapes, root transform dropped) × ref scale; 0 if unreadable.
fn ref_radius(arch: &ArchiveSet, mpath: &str, scale: f32) -> f32 {
    let Some((bytes, _)) = arch.read(mpath) else { return 0.0 };
    let Ok(nif) = nif::parse_header(&bytes) else { return 0.0 };
    let scene = parse_scene(&nif, &bytes);
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for (si, xf, _) in world_shapes(&nif, &bytes, &scene) {
        let nif::scene::SceneNode::Shape(sd) = &scene.nodes[si] else { continue };
        if sd.data < 0 { continue; }
        let Ok(m) = parse_mesh(&nif, &bytes, sd.data as usize) else { continue };
        for p in &m.positions { let w = xf.transform_point(*p); for k in 0..3 { lo[k] = lo[k].min(w[k]); hi[k] = hi[k].max(w[k]); } }
    }
    if lo[0] > hi[0] { return 0.0; }
    let d = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    0.5 * (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() * scale.max(0.01)
}

/// c-053: meshopt_lod with an explicit border-lock choice (class policy), independent of the test-harness env switches.
fn meshopt_lod_with(pos: &[[f32; 3]], uv: &[[f32; 2]], nrm: &[[f32; 3]], tris: &[[u32; 3]], ratio: f32, err: f32, lock: bool) -> Vec<[u32; 3]> {
    let n = pos.len();
    let mut vb = Vec::with_capacity(n * 12);
    for p in pos { for c in p { vb.extend_from_slice(&c.to_le_bytes()); } }
    let Ok(ad) = meshopt::VertexDataAdapter::new(&vb, 12, 0) else { return tris.to_vec() };
    let attrs: Vec<f32> = (0..n).flat_map(|i| [nrm[i][0], nrm[i][1], nrm[i][2], uv[i][0], uv[i][1]]).collect();
    let locks = vec![false; n];
    let idx: Vec<u32> = tris.iter().flatten().copied().collect();
    let target = ((idx.len() as f32 * ratio) as usize / 3 * 3).max(3);
    let opts = if lock { meshopt::SimplifyOptions::LockBorder | meshopt::SimplifyOptions::ErrorAbsolute } else { meshopt::SimplifyOptions::ErrorAbsolute };
    let out = meshopt::simplify_with_attributes_and_locks(&idx, &ad, &attrs, &[0.5, 0.5, 0.5, 1.0, 1.0], 5 * 4, &locks, target, err, opts, None);
    out.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect()
}

/// c-054: walk a mod folder and map its Data-relative paths (lower case, backslashes) to files on disk.
fn index_loose(root: &Path, dir: &Path, out: &mut BTreeMap<String, std::path::PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() { index_loose(root, &p, out); continue; }
        if p.extension().map_or(false, |x| x.eq_ignore_ascii_case("bsa") || x.eq_ignore_ascii_case("esp") || x.eq_ignore_ascii_case("esm")) { continue; }
        if let Ok(rel) = p.strip_prefix(root) {
            out.insert(rel.to_string_lossy().replace('/', "\\").to_lowercase(), p.clone());
        }
    }
}

/// c-058: try foliage card thinning (round 21) on real plant meshes: `fnv-bake card-test`.
pub fn run_card_test(data: &Path) -> Result<(), String> {
    let arch = ArchiveSet::open(data, &["Update.bsa", "Fallout - Meshes.bsa", "Fallout - Misc.bsa"])?;
    for m in ["clutter\\creosotebush\\creosotebushsm.nif", "clutter\\creosotebush\\creosotebushlg.nif", "landscape\\trees\\treejoshbnv.nif", "landscape\\trees\\yuccabnv.nif", "landscape\\plants\\maize_healthy01.nif"] {
        let Some((bytes, _)) = arch.read(&norm_mesh(m)) else { continue };
        let Ok(nif) = nif::parse_header(&bytes) else { continue };
        let scene = parse_scene(&nif, &bytes);
        let (mut a, mut b) = (0, 0);
        for (si, _, _) in world_shapes(&nif, &bytes, &scene) {
            let nif::scene::SceneNode::Shape(sd) = &scene.nodes[si] else { continue };
            if sd.data < 0 { continue; }
            let Ok(me) = parse_mesh(&nif, &bytes, sd.data as usize) else { continue };
            let uv: Vec<[f32; 2]> = if me.uvs.len() == me.positions.len() { me.uvs.clone() } else { vec![[0.0; 2]; me.positions.len()] };
            let t: Vec<[u32; 3]> = me.triangles.iter().map(|x| [x[0] as u32, x[1] as u32, x[2] as u32]).collect();
            a += t.len(); b += crate::foliage::thin_alpha_cards(&me.positions, &uv, &t, 0.35).len();
        }
        println!("{m}: {a} → {b} tris at card ratio 0.35");
    }
    Ok(())
}
