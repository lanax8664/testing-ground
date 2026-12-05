//! Build the shared VAST asset store from the models referenced by selected cells.
//!
//! Meshes are converted once in model space. Reference placement, per-cell
//! lighting, terrain, collision, and doors remain cell data and are not baked
//! into these shared blobs. The blob writer/reader lives in `vpak::store`.

use crate::bake::{norm_mesh, ArchiveSet};
use crate::dxt::{decode_mip0_rgba, strip_mips};
use esm::Plugin;
use nif::scene::{material, parse_mesh, parse_scene, world_shapes, Transform};
use nif::{block_bytes, parse_bsx_flags, parse_header};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;
use vpak::placement::{PlacementEntry, PlacementWriter}; // c-327 R2
use vpak::store::{
    collision_fallback_key, source_hash64, AssetError, AssetId,
    AssetStoreWriter, MeshInput, TextureInput,
};
use vpak::{f16_from_f32, ChunkEntry, MaterialEntry, CHUNK_FAR, FAR_NONE};

const MAX_CHUNK_VERTICES: usize = 65_535;
const MAX_CHUNK_TRIANGLES: usize = MAX_CHUNK_VERTICES / 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellKind {
    Interior { editor_id: String },
    Exterior { grid_x: i32, grid_y: i32, worldspace: String, radius: i32 },
}

/// One requested source cell and the fixed maximum edge used for shared DDS
/// conversion. `texture_cap` is populated from the CLI's `--cap` option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellSpec {
    pub kind: CellKind,
    pub texture_cap: u32,
}

impl CellSpec {
    pub fn interior(editor_id: impl Into<String>, texture_cap: u32) -> Self {
        Self { kind: CellKind::Interior { editor_id: editor_id.into() }, texture_cap }
    }

    pub fn exterior(grid_x: i32, grid_y: i32, worldspace: impl Into<String>, radius: i32, texture_cap: u32) -> Self {
        Self {
            kind: CellKind::Exterior { grid_x, grid_y, worldspace: worldspace.into(), radius },
            texture_cap,
        }
    }

    fn label(&self) -> String {
        match &self.kind {
            CellKind::Interior { editor_id } => editor_id.clone(),
            CellKind::Exterior { grid_x, grid_y, worldspace, .. } => format!("{worldspace}_{grid_x}_{grid_y}"),
        }
    }

    fn output_name(&self) -> String { format!("{}.vpak", self.label()) }
}

/// Parse a semicolon-separated list. A token containing exactly two signed
/// integers separated by a comma is an exterior grid coordinate; all other
/// non-empty tokens are interior CELL EditorIDs. Example:
/// `GSDocMitchellHouse;-18,0;-17,0`.
pub fn parse_cell_specs(input: &str, texture_cap: u32) -> Result<Vec<CellSpec>, String> {
    if !(1..=16_384).contains(&texture_cap) {
        return Err(format!("texture cap must be in 1..=16384, got {texture_cap}"));
    }
    let mut specs = Vec::new();
    let radius = std::env::var("FNV_EXT_R").ok().and_then(|s| s.parse::<i32>().ok()).unwrap_or(0);
    for raw in input.split(';') {
        let token = raw.trim();
        if token.is_empty() { continue; }
        let pieces: Vec<&str> = token.split(',').map(str::trim).collect();
        if pieces.len() == 2 && pieces[0].parse::<i32>().is_ok() && pieces[1].parse::<i32>().is_ok() {
            let grid_x = pieces[0].parse::<i32>().map_err(|_| format!("invalid grid x in '{token}'"))?;
            let grid_y = pieces[1].parse::<i32>().map_err(|_| format!("invalid grid y in '{token}'"))?;
            specs.push(CellSpec::exterior(grid_x, grid_y, "WastelandNV", radius, texture_cap));
        } else if pieces.len() > 1 {
            let mut index = 0usize;
            while index < pieces.len() {
                if index + 1 < pieces.len()
                    && pieces[index].parse::<i32>().is_ok()
                    && pieces[index + 1].parse::<i32>().is_ok()
                {
                    let grid_x = pieces[index].parse::<i32>().map_err(|_| format!("invalid grid x in '{token}'"))?;
                    let grid_y = pieces[index + 1].parse::<i32>().map_err(|_| format!("invalid grid y in '{token}'"))?;
                    specs.push(CellSpec::exterior(grid_x, grid_y, "WastelandNV", radius, texture_cap));
                    index += 2;
                } else {
                    let editor_id = pieces[index];
                    if editor_id.parse::<i32>().is_ok() {
                        return Err(format!("invalid exterior grid cell '{token}'; expected an x,y pair"));
                    }
                    if editor_id.is_empty() || editor_id.contains('/') || editor_id.contains('\\') {
                        return Err(format!("invalid CELL EditorID '{editor_id}'"));
                    }
                    specs.push(CellSpec::interior(editor_id, texture_cap));
                    index += 1;
                }
            }
        } else {
            if token.contains('/') || token.contains('\\') {
                return Err(format!("invalid CELL EditorID '{token}'"));
            }
            specs.push(CellSpec::interior(token, texture_cap));
        }
    }
    if specs.is_empty() { return Err("asset-store requires at least one CELL EditorID or exterior grid x,y".to_string()); }
    Ok(specs)
}

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
struct MaterialKey {
    diffuse: String,
    glow: String,
    flags: u16,
    alpha_ref: u8,
}

#[derive(Default)]
struct MeshAccum {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    colors: Vec<[f32; 4]>,
    triangles: Vec<[u32; 3]>,
}

#[derive(Default)]
struct ModelUse {
    near: bool,
    far: bool,
}

#[derive(Clone, Copy)]
struct TextureInfo {
    id: AssetId,
    has_fractional_alpha: bool,
}

struct TextureBake {
    fourcc: [u8; 4],
    width: u16,
    height: u16,
    mips: u16,
    name_hash: u64,
    payload: Vec<u8>,
    source_hash: u64,
    has_fractional_alpha: bool,
}

/// Bake all requested cells into a single shared store at `<out>/assets` and
/// write one PLC1 placement sidecar beside that store for every unique cell.
pub fn run_asset_store(data: &Path, out: &Path, cells: &[CellSpec]) -> Result<(), String> {
    if cells.is_empty() { return Err("asset-store received no cells".to_string()); }
    let texture_cap = cells[0].texture_cap;
    if cells.iter().any(|c| c.texture_cap != texture_cap) {
        return Err("all CellSpec entries must use the same texture cap".to_string());
    }
    if !(1..=16_384).contains(&texture_cap) {
        return Err(format!("texture cap must be in 1..=16384, got {texture_cap}"));
    }
    fs::create_dir_all(out).map_err(|e| format!("creating {}: {e}", out.display()))?;
    let plugin = Plugin::open(crate::esm_path(&data)).map_err(|e| format!("opening FalloutNV.esm: {e}"))?;
    let meshes = ArchiveSet::open(data, &["Update.bsa", "Fallout - Meshes.bsa", "Fallout - Misc.bsa"])?;
    let textures = ArchiveSet::open(data, &[
        "Update.bsa", "Fallout - Textures.bsa", "Fallout - Textures2.bsa", "Fallout - Misc.bsa",
    ])?;
    let swaps = read_swaps();
    let lod_enabled = std::env::var("FNV_LOD").as_deref() != Ok("off");

    // `main` parses the same --euler option for bake, bake-world, and
    // asset-store. Read that selected value here to keep PLC transforms on the
    // exact convention used by the per-cell `run_bake` call without changing
    // the existing public run_asset_store signature or its callers.
    let mut euler_mode = "xyz".to_string();
    let mut args = std::env::args().skip(1);
    while let Some(argument) = args.next() {
        if argument == "--euler" {
            euler_mode = args.next().unwrap_or_else(|| "xyz".to_string());
        }
    }

    let mut model_uses: BTreeMap<String, ModelUse> = BTreeMap::new();
    let mut model_radius_cache: BTreeMap<String, f32> = BTreeMap::new();
    let mut cell_labels = HashSet::new();
    let mut cell_references: Vec<(String, Vec<crate::cell::RefInstance>)> = Vec::new();
    let mut total_refs = 0usize;
    let mut existing_vpak_bytes = 0u64;
    for spec in cells {
        let label = spec.label();
        if !cell_labels.insert(label.clone()) {
            eprintln!("asset-store: duplicate cell selection {label}; skipping repeat");
            continue;
        }
        let refs = match &spec.kind {
            CellKind::Interior { editor_id } => {
                let cell = crate::cell::load_cell(&plugin, editor_id)
                    .map_err(|e| format!("loading interior {editor_id}: {e}"))?;
                cell.refs
            }
            CellKind::Exterior { grid_x, grid_y, worldspace, radius } => {
                let center = [*grid_x as f32 * 4096.0 + 2048.0, *grid_y as f32 * 4096.0 + 2048.0];
                let (cell, _terrain) = crate::exterior::load_exterior(&plugin, worldspace, center, *radius, &label)
                    .map_err(|e| format!("loading exterior {label}: {e}"))?;
                cell.refs
            }
        };
        total_refs = total_refs.saturating_add(refs.len());
        cell_references.push((label.clone(), refs.clone()));
        let existing_path = out.join(spec.output_name());
        if let Ok(meta) = fs::metadata(&existing_path) {
            existing_vpak_bytes = existing_vpak_bytes.saturating_add(meta.len());
        }
        eprintln!("asset-store: {label}: {} refs", refs.len());
        for reference in &refs {
            let original = norm_mesh(&reference.modl);
            let effective = match swaps.get(&original).map(String::as_str) {
                Some("drop") => continue,
                Some(replacement) => norm_mesh(replacement),
                None => original,
            };
            model_uses.entry(effective.clone()).or_default().near = true;
            // Match run_bake's exterior far-job rule: only XL references request
            // the artist-authored `_lod.nif`; absent LOD files reuse the near asset.
            if lod_enabled && matches!(&spec.kind, CellKind::Exterior { .. }) {
                let radius = match model_radius_cache.get(&effective).copied() {
                    Some(v) => v,
                    None => {
                        let v = model_radius(&meshes, &effective);
                        model_radius_cache.insert(effective.clone(), v);
                        v
                    }
                } * reference.scale.max(0.01);
                if radius >= 400.0 {
                    let lod_path = format!("{}_lod.nif", effective.trim_end_matches(".nif"));
                    if meshes.read(&lod_path).is_some() {
                        model_uses.entry(lod_path).or_default().far = true;
                    }
                }
            }
        }
    }
    if cell_labels.is_empty() { return Err("asset-store had no unique cell selections".to_string()); }

    let mut writer = AssetStoreWriter::new();
    let mut texture_cache: BTreeMap<String, Option<TextureInfo>> = BTreeMap::new();
    let mut baked_mesh_ids: BTreeMap<String, AssetId> = BTreeMap::new();
    let mut mesh_blob_bytes = 0u64;
    let mut texture_blob_bytes = 0u64;
    let mut models_baked = 0usize;
    let mut textures_baked = 0usize;
    let mut nif_errors = 0usize;
    let mut shape_count = 0usize;
    for (model_path, usage) in &model_uses {
        let Some((nif_bytes, _archive_name)) = meshes.read(model_path) else {
            eprintln!("ASSET-MISSING mesh {model_path}");
            continue;
        };
        if model_path.to_ascii_lowercase().starts_with("meshes\\effects\\")
            && std::env::var("FNV_EFFECTS").is_err()
        {
            eprintln!("ASSET-FX-SKIP {model_path}");
            continue;
        }
        let nif = match parse_header(&nif_bytes) {
            Ok(n) => n,
            Err(e) => { nif_errors += 1; eprintln!("ASSET-NIF-ERROR {model_path}: {e}"); continue; }
        };
        let mut skip_model = false;
        for (index, block) in nif.blocks.iter().enumerate() {
            if block.type_name == "BSXFlags" {
                if let Ok(flags) = parse_bsx_flags(block_bytes(&nif, &nif_bytes, index)) {
                    if flags & 0x20 != 0 && std::env::var("FNV_BSX_SKIP").is_ok() { skip_model = true; }
                }
            }
        }
        if skip_model { eprintln!("ASSET-BSX-SKIP {model_path}"); continue; }
        let scene = parse_scene(&nif, &nif_bytes);
        nif_errors = nif_errors.saturating_add(scene.errors.len());
        let shapes = world_shapes(&nif, &nif_bytes, &scene);
        let radius = model_radius_from_scene(&nif, &nif_bytes, &scene, &shapes);
        let size_class = class_for_radius(radius);
        let far_only = usage.far && !usage.near;
        let mut accumulators: BTreeMap<MaterialKey, MeshAccum> = BTreeMap::new();
        for (shape_index, local_transform, properties) in &shapes {
            let Some(nif::scene::SceneNode::Shape(shape)) = scene.nodes.get(*shape_index) else { continue };
            if shape.data < 0 { continue; }
            let mesh = match parse_mesh(&nif, &nif_bytes, shape.data as usize) {
                Ok(v) => v,
                Err(_) => { nif_errors += 1; continue; }
            };
            let mat = material(&nif, &nif_bytes, properties);
            let no_texture = mat.textures.get(0).map_or(true, |s| s.is_empty());
            if no_texture && properties.iter().any(|&property| {
                property >= 0
                    && nif.blocks.get(property as usize)
                        .map_or(false, |block| block.type_name == "BSShaderNoLightingProperty")
            }) {
                continue;
            }
            let diffuse_path = mat.textures.get(0).filter(|s| !s.is_empty()).map(|s| norm_tex(s)).unwrap_or_default();
            let glow_path = if mat.glow {
                mat.textures.get(2).filter(|s| !s.is_empty()).map(|s| norm_tex(s)).unwrap_or_default()
            } else { String::new() };
            let diffuse_info = if diffuse_path.is_empty() { None } else {
                ensure_texture(&diffuse_path, &textures, &mut writer, &mut texture_cache, texture_cap, &mut texture_blob_bytes, &mut textures_baked)?
            };
            let (mut flags, threshold) = crate::blend::blend_bits(&mat, mat.zbuf);
            if flags & 2 != 0 && !diffuse_path.is_empty() {
                let fractional = diffuse_info.map_or(false, |t| t.has_fractional_alpha);
                flags = apply_alpha_classification(flags, fractional, mat.alpha_mul);
            }
            // Same cut-out rule as run_bake: alpha-tested blended shapes remain
            // in the depth-writing pass rather than the sorted translucent pass.
            if flags & 1 != 0 { flags &= !32; }
            let alpha_ref = if flags & 1 != 0 { threshold } else { 0 };
            let key = MaterialKey { diffuse: diffuse_path, glow: glow_path, flags, alpha_ref };
            let acc = accumulators.entry(key).or_default();
            append_shape_mesh(acc, &mesh, local_transform);
            shape_count += 1;
        }
        if accumulators.is_empty() { continue; }
        let mut materials = Vec::with_capacity(accumulators.len());
        let mut chunks = Vec::new();
        let mut vertex_bytes = Vec::new();
        let mut index_bytes = Vec::new();
        for (material_index, (key, accum)) in accumulators.iter().enumerate() {
            let diffuse = if key.diffuse.is_empty() { None } else {
                ensure_texture(&key.diffuse, &textures, &mut writer, &mut texture_cache, texture_cap, &mut texture_blob_bytes, &mut textures_baked)?
            };
            let glow = if key.glow.is_empty() { None } else {
                ensure_texture(&key.glow, &textures, &mut writer, &mut texture_cache, texture_cap, &mut texture_blob_bytes, &mut textures_baked)?
            };
            materials.push(MaterialEntry {
                diffuse_tex: diffuse.map_or(u32::MAX, |v| v.id.0),
                glow_tex: glow.map_or(u32::MAX, |v| v.id.0),
                flags: key.flags,
                alpha_ref: key.alpha_ref,
            });
            if accum.triangles.is_empty() { continue; }
            let lod0 = accum.triangles.clone();
            let lod1 = if !far_only && std::env::var("FNV_LOD").as_deref() != Ok("off") {
                let (ratio, error, lock) = match size_class {
                    3 => (0.5, 4.0, true),
                    _ => (0.35, 16.0, false),
                };
                let simplified = meshopt_lod_with(&accum.positions, &accum.uvs, &accum.normals, &lod0, ratio, error, lock);
                if simplified.is_empty() { lod0.clone() } else { simplified }
            } else { lod0.clone() };
            let lod1_set: HashSet<[u32; 3]> = lod1.iter().map(|t| canonical_triangle(*t)).collect();
            let lod0_set: HashSet<[u32; 3]> = lod0.iter().map(|t| canonical_triangle(*t)).collect();
            let mut emitted: Vec<([u32; 3], u8)> = lod0.iter().map(|t| (*t, if lod1_set.contains(&canonical_triangle(*t)) { 3 } else { 1 })).collect();
            emitted.extend(lod1.iter().filter(|t| !lod0_set.contains(&canonical_triangle(**t))).map(|t| (*t, 2)));
            emitted.sort_by_key(|(_, membership)| match *membership { 1 => 0, 3 => 1, _ => 2 });
            for batch in emitted.chunks(MAX_CHUNK_TRIANGLES) {
                let mut local_positions = Vec::with_capacity(batch.len() * 3);
                let mut local_uvs = Vec::with_capacity(batch.len() * 3);
                let mut local_colors = Vec::with_capacity(batch.len() * 3);
                let mut local_indices = Vec::with_capacity(batch.len() * 3);
                let (mut n1, mut n3, mut n2) = (0u32, 0u32, 0u32);
                for (triangle, membership) in batch {
                    match *membership { 1 => n1 += 1, 3 => n3 += 1, _ => n2 += 1 }
                    for source_index in triangle {
                        let i = *source_index as usize;
                        if i >= accum.positions.len() { continue; }
                        let local_index = u16::try_from(local_positions.len()).map_err(|_| format!("{model_path}: chunk vertex overflow"))?;
                        local_indices.push(local_index);
                        local_positions.push(accum.positions[i]);
                        local_uvs.push(accum.uvs.get(i).copied().unwrap_or([0.0; 2]));
                        local_colors.push(accum.colors.get(i).copied().unwrap_or([1.0; 4]));
                    }
                }
                if local_positions.is_empty() { continue; }
                let chunk = encode_chunk(
                    material_index as u32,
                    size_class,
                    if far_only { CHUNK_FAR } else { 0 },
                    &local_positions,
                    n1, n3, n2,
                    vertex_bytes.len() / 16,
                    index_bytes.len() / 2,
                )?;
                chunks.push(chunk);
                index_bytes.extend(local_indices.iter().flat_map(|v| v.to_le_bytes()));
                // Each packed vertex is the existing VPAK 16-byte format.
                let encoded = encode_vertices(&local_positions, &local_uvs, &local_colors, chunk.quant_origin, chunk.quant_scale);
                vertex_bytes.extend_from_slice(&encoded);
            }
        }
        if chunks.is_empty() || materials.is_empty() { continue; }
        let expected_len = mesh_blob_len(materials.len(), chunks.len(), vertex_bytes.len(), index_bytes.len())?;
        let source_hash = source_hash64(&nif_bytes);
        let mesh_input = MeshInput::new(&materials, &chunks, &vertex_bytes, &index_bytes);
        let asset_id = add_mesh_collision_safe(&mut writer, model_path, source_hash, mesh_input)?;
        baked_mesh_ids.insert(model_path.clone(), asset_id);
        mesh_blob_bytes = mesh_blob_bytes.saturating_add(expected_len as u64);
        models_baked += 1;
        if std::env::var("FNV_ASSET_LIST").is_ok() {
            eprintln!("ASSET-MESH {:08X} {} chunks={} mats={} class={} far={}", asset_id.0, model_path, chunks.len(), materials.len(), size_class, far_only);
        }
    }

    let files = writer.build().map_err(|e| format!("building asset store: {e}"))?;
    let shard_bytes: u64 = files.shards.iter().map(|s| s.len() as u64).sum();
    let store_bytes = files.index.len() as u64 + shard_bytes;
    let shard_count = files.shards.len();
    let store_dir = out.join("assets");
    files.write_to_dir(&store_dir).map_err(|e| format!("writing {}: {e}", store_dir.display()))?;

    // PLC1 files live beside `<out>/assets`, not inside the shared store.
    // Only references whose effective mesh was actually added to the shared
    // store receive rows; dropped, missing, skipped, and empty meshes do not
    // produce dangling AssetIds.
    let mut placement_rows = 0usize;
    let mut placement_files = 0usize;
    let mut placement_bytes = 0u64;
    for (label, refs) in &cell_references {
        let mut placement_writer = PlacementWriter::new(label);
        let mut cell_placement_rows = 0usize;
        for reference in refs {
            let original = norm_mesh(&reference.modl);
            let effective = match swaps.get(&original).map(String::as_str) {
                Some("drop") => continue,
                Some(replacement) => norm_mesh(replacement),
                None => original,
            };
            let Some(asset_id) = baked_mesh_ids.get(&effective).copied() else {
                continue;
            };

            // This is the same per-reference transform used by run_bake:
            // euler_matrix(ri.rot, euler) plus ri.pos and ri.scale. The 3x4
            // affine rows fold the uniform scale into each rotation coefficient.
            let rotation = crate::cell::euler_matrix(reference.rot, &euler_mode);
            let scale = reference.scale;
            let transform = [
                rotation[0][0] * scale, rotation[0][1] * scale, rotation[0][2] * scale, reference.pos[0],
                rotation[1][0] * scale, rotation[1][1] * scale, rotation[1][2] * scale, reference.pos[1],
                rotation[2][0] * scale, rotation[2][1] * scale, rotation[2][2] * scale, reference.pos[2],
            ];
            placement_writer.push(PlacementEntry {
                asset_id: asset_id.0,
                flags: 0,
                transform,
                form_id: reference.form_id.0,
            });
            cell_placement_rows += 1;
        }
        let bytes = placement_writer
            .build()
            .map_err(|e| format!("building {label}.plc: {e}"))?;
        let path = out.join(format!("{label}.plc"));
        fs::write(&path, &bytes).map_err(|e| format!("writing {}: {e}", path.display()))?;
        placement_rows = placement_rows.saturating_add(cell_placement_rows);
        placement_bytes = placement_bytes.saturating_add(bytes.len() as u64);
        placement_files += 1;
        eprintln!("asset-store: {label}: {cell_placement_rows} placements -> {} ({} bytes)", path.display(), bytes.len());
    }

    eprintln!(
        "asset-store: models={models_baked} textures={textures_baked} shapes={shape_count} nif_errors={nif_errors}"
    );
    eprintln!(
        "asset-store bytes: mesh_blobs={mesh_blob_bytes} texture_blobs={texture_blob_bytes} index={} shards={shard_count} shard_bytes={shard_bytes} total={store_bytes}",
        files.index.len()
    );
    eprintln!(
        "placement bytes: files={placement_files} rows={placement_rows} total={placement_bytes}"
    );
    eprintln!(
        "comparison: existing_cell_vpaks={} bytes; shared_store={} bytes; plc1_files={} rows={} bytes={}; store_plus_placements={} bytes",
        existing_vpak_bytes, store_bytes, placement_files, placement_rows, placement_bytes,
        store_bytes.saturating_add(placement_bytes)
    );
    println!(
        "asset-store: cells={} refs={} placements={} plc_files={} models={} textures={} unique_mesh_bytes={} unique_texture_bytes={} shards={} store_bytes={} placement_bytes={} existing_vpak_bytes={}",
        cell_labels.len(), total_refs, placement_rows, placement_files, models_baked,
        textures_baked, mesh_blob_bytes, texture_blob_bytes, shard_count, store_bytes,
        placement_bytes, existing_vpak_bytes
    );
    Ok(())
}

fn append_shape_mesh(acc: &mut MeshAccum, mesh: &nif::scene::Mesh, transform: &Transform) {
    let base = match u32::try_from(acc.positions.len()) { Ok(v) => v, Err(_) => return };
    for (index, position) in mesh.positions.iter().enumerate() {
        acc.positions.push(transform.transform_point(*position));
        let normal = mesh.normals.get(index).copied().unwrap_or([0.0, 0.0, 1.0]);
        acc.normals.push(transform.transform_normal(normal));
        acc.uvs.push(mesh.uvs.get(index).copied().unwrap_or([0.0, 0.0]));
        acc.colors.push(mesh.colors.get(index).copied().unwrap_or([1.0; 4]));
    }
    for tri in &mesh.triangles {
        let a = tri[0] as usize;
        let b = tri[1] as usize;
        let c = tri[2] as usize;
        if a >= mesh.positions.len() || b >= mesh.positions.len() || c >= mesh.positions.len() { continue; }
        acc.triangles.push([base + tri[0] as u32, base + tri[1] as u32, base + tri[2] as u32]);
    }
}

fn norm_tex(path: &str) -> String {
    let mut value = path.replace('/', "\\").to_ascii_lowercase();
    if value.starts_with("data\\") { value = value[5..].to_string(); }
    if !value.starts_with("textures\\") { value = format!("textures\\{value}"); }
    value
}

fn ensure_texture(
    path: &str,
    archives: &ArchiveSet,
    writer: &mut AssetStoreWriter,
    cache: &mut BTreeMap<String, Option<TextureInfo>>,
    cap: u32,
    texture_blob_bytes: &mut u64,
    textures_baked: &mut usize,
) -> Result<Option<TextureInfo>, String> {
    if let Some(value) = cache.get(path) { return Ok(*value); }
    let Some((raw, _)) = archives.read(path) else {
        eprintln!("ASSET-TEX-MISSING {path}");
        cache.insert(path.to_string(), None);
        return Ok(None);
    };
    let Some(converted) = convert_dds(path, &raw, cap) else {
        eprintln!("ASSET-TEX-INVALID {path}");
        cache.insert(path.to_string(), None);
        return Ok(None);
    };
    let input = TextureInput::new(
        converted.fourcc, converted.width, converted.height, converted.mips,
        converted.name_hash, &converted.payload,
    );
    let id = add_texture_collision_safe(writer, path, converted.source_hash, input)?;
    *texture_blob_bytes = texture_blob_bytes.saturating_add(32u64 + converted.payload.len() as u64);
    *textures_baked += 1;
    let info = TextureInfo { id, has_fractional_alpha: converted.has_fractional_alpha };
    cache.insert(path.to_string(), Some(info));
    Ok(Some(info))
}

fn convert_dds(path: &str, bytes: &[u8], cap: u32) -> Option<TextureBake> {
    if bytes.len() < 128 || bytes.get(0..4)? != b"DDS " { return None; }
    let height = read_u32(bytes, 12)?;
    let width = read_u32(bytes, 16)?;
    let mip_count = read_u32(bytes, 28)?.max(1);
    if width == 0 || height == 0 { return None; }
    let fourcc = std::str::from_utf8(bytes.get(84..88)?).unwrap_or("????").trim_end_matches('\0').to_string();
    let source_payload = bytes.get(128..)?;
    let (out_width, out_height, out_mips, stripped) = strip_mips(&fourcc, width, height, mip_count, source_payload, cap);
    let rgba = decode_mip0_rgba(&fourcc, width, height, source_payload);
    let has_fractional_alpha = rgba.as_ref().map_or(false, |pixels| {
        pixels.chunks_exact(4).any(|pixel| pixel[3] != 0 && pixel[3] != 255)
    });
    let output_fourcc = match fourcc.as_str() {
        "DXT1" => *b"DXT1",
        "DXT3" => *b"DXT3",
        "DXT5" => *b"DXT5",
        _ => *b"RGBA",
    };
    let payload = if output_fourcc == *b"RGBA" { rgba.unwrap_or(stripped) } else { stripped };
    Some(TextureBake {
        fourcc: output_fourcc,
        width: out_width.min(u16::MAX as u32) as u16,
        height: out_height.min(u16::MAX as u32) as u16,
        mips: out_mips.min(u16::MAX as u32) as u16,
        name_hash: vpak::fnv1a_hash(path),
        payload,
        source_hash: source_hash64(bytes),
        has_fractional_alpha,
    })
}

/// Mirrors the cell baker's alpha classification: fractional texel alpha or
/// material alpha below one moves a blended material into the translucent
/// pass; alpha-tested cut-outs are forced back to the depth-writing pass.
fn apply_alpha_classification(mut flags: u16, fractional_alpha: bool, alpha_mul: f32) -> u16 {
    if flags & 2 != 0 {
        if fractional_alpha || alpha_mul < 0.999 { flags |= 32; } else { flags &= !32; }
    }
    if flags & 1 != 0 { flags &= !32; }
    flags
}

fn add_texture_collision_safe(
    writer: &mut AssetStoreWriter,
    key: &str,
    source_hash: u64,
    texture: TextureInput<'_>,
) -> Result<AssetId, String> {
    match writer.add_texture(key, source_hash, texture) {
        Ok(id) => Ok(id),
        Err(AssetError::IdCollision { .. }) => {
            let fallback = collision_fallback_key(key, source_hash).map_err(|e| e.to_string())?;
            eprintln!("ASSET-ID-COLLISION texture {key} -> {fallback}");
            writer.add_texture(&fallback, source_hash, texture).map_err(|e| format!("adding texture {fallback}: {e}"))
        }
        Err(e) => Err(format!("adding texture {key}: {e}")),
    }
}

fn add_mesh_collision_safe(
    writer: &mut AssetStoreWriter,
    key: &str,
    source_hash: u64,
    mesh: MeshInput<'_>,
) -> Result<AssetId, String> {
    match writer.add_mesh(key, source_hash, mesh) {
        Ok(id) => Ok(id),
        Err(AssetError::IdCollision { .. }) => {
            let fallback = collision_fallback_key(key, source_hash).map_err(|e| e.to_string())?;
            eprintln!("ASSET-ID-COLLISION mesh {key} -> {fallback}");
            writer.add_mesh(&fallback, source_hash, mesh).map_err(|e| format!("adding mesh {fallback}: {e}"))
        }
        Err(e) => Err(format!("adding mesh {key}: {e}")),
    }
}

fn encode_chunk(
    material: u32,
    size_class: u8,
    flags: u8,
    positions: &[[f32; 3]],
    lod0_only: u32,
    shared: u32,
    lod1_only: u32,
    first_vertex: usize,
    first_index: usize,
) -> Result<ChunkEntry, String> {
    if positions.len() > MAX_CHUNK_VERTICES { return Err("asset chunk exceeds 65535 vertices".to_string()); }
    let (mut minimum, mut maximum) = ([f32::MAX; 3], [f32::MIN; 3]);
    for position in positions {
        for axis in 0..3 {
            minimum[axis] = minimum[axis].min(position[axis]);
            maximum[axis] = maximum[axis].max(position[axis]);
        }
    }
    let extent = [
        (maximum[0] - minimum[0]).max(1.0e-3),
        (maximum[1] - minimum[1]).max(1.0e-3),
        (maximum[2] - minimum[2]).max(1.0e-3),
    ];
    let quant_scale = extent[0].max(extent[1]).max(extent[2]) / 32767.0;
    let lod0_index_count = (lod0_only + shared).saturating_mul(3);
    let lod1_index_count = (shared + lod1_only).saturating_mul(3);
    Ok(ChunkEntry {
        material,
        first_index: u32::try_from(first_index).map_err(|_| "asset index offset overflow")?,
        index_count: lod0_index_count,
        first_vertex: u32::try_from(first_vertex).map_err(|_| "asset vertex offset overflow")?,
        vertex_count: u32::try_from(positions.len()).map_err(|_| "asset vertex count overflow")?,
        aabb_min: minimum,
        aabb_max: maximum,
        quant_origin: minimum,
        quant_scale,
        lod1_first_index: u32::try_from(first_index).map_err(|_| "asset LOD index offset overflow")? + lod0_only * 3,
        lod1_index_count,
        size_class,
        flags,
        far_group: FAR_NONE,
        group_center: [
            (minimum[0] + maximum[0]) * 0.5,
            (minimum[1] + maximum[1]) * 0.5,
            (minimum[2] + maximum[2]) * 0.5,
        ],
    })
}

fn encode_vertices(
    positions: &[[f32; 3]],
    uvs: &[[f32; 2]],
    colors: &[[f32; 4]],
    origin: [f32; 3],
    scale: f32,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(positions.len() * 16);
    let reciprocal = if scale.abs() < 1.0e-20 { 0.0 } else { 1.0 / scale };
    for index in 0..positions.len() {
        let p = positions[index];
        for axis in 0..3 {
            let q = ((p[axis] - origin[axis]) * reciprocal).round().clamp(-32768.0, 32767.0) as i16;
            out.extend_from_slice(&q.to_le_bytes());
        }
        out.extend_from_slice(&0i16.to_le_bytes());
        let uv = uvs.get(index).copied().unwrap_or([0.0; 2]);
        out.extend_from_slice(&f16_from_f32(uv[0]).to_le_bytes());
        out.extend_from_slice(&f16_from_f32(uv[1]).to_le_bytes());
        let color = colors.get(index).copied().unwrap_or([1.0; 4]);
        for component in color {
            out.push((component.clamp(0.0, 1.0) * 255.0) as u8);
        }
    }
    out
}

fn mesh_blob_len(material_count: usize, chunk_count: usize, vertex_bytes: usize, index_bytes: usize) -> Result<usize, String> {
    let align16 = |v: usize| v.checked_add(15).map(|n| n & !15).ok_or_else(|| "mesh blob length overflow".to_string());
    let materials_end = 64usize.checked_add(material_count.checked_mul(16).ok_or("material size overflow")?).ok_or("material end overflow")?;
    let chunks_at = align16(materials_end)?;
    let chunks_end = chunks_at.checked_add(chunk_count.checked_mul(96).ok_or("chunk size overflow")?).ok_or("chunk end overflow")?;
    let vertices_at = align16(chunks_end)?;
    let indices_at = align16(vertices_at.checked_add(vertex_bytes).ok_or("vertex end overflow")?)?;
    indices_at.checked_add(index_bytes).ok_or_else(|| "mesh blob total overflow".to_string())
}

fn class_for_radius(radius: f32) -> u8 {
    if radius < 40.0 { 0 } else if radius < 150.0 { 1 } else if radius < 400.0 { 2 } else { 3 }
}

fn model_radius(archives: &ArchiveSet, path: &str) -> f32 {
    let Some((bytes, _)) = archives.read(path) else { return 0.0 };
    let Ok(nif) = parse_header(&bytes) else { return 0.0 };
    let scene = parse_scene(&nif, &bytes);
    let shapes = world_shapes(&nif, &bytes, &scene);
    model_radius_from_scene(&nif, &bytes, &scene, &shapes)
}

fn model_radius_from_scene(
    nif: &nif::Nif,
    bytes: &[u8],
    _scene: &nif::scene::Scene,
    shapes: &[(usize, Transform, Vec<i32>)],
) -> f32 {
    let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
    for (shape_index, transform, _) in shapes {
        let Some(nif::scene::SceneNode::Shape(shape)) = _scene.nodes.get(*shape_index) else { continue };
        if shape.data < 0 { continue; }
        let Ok(mesh) = parse_mesh(nif, bytes, shape.data as usize) else { continue };
        for position in &mesh.positions {
            let p = transform.transform_point(*position);
            for axis in 0..3 { low[axis] = low[axis].min(p[axis]); high[axis] = high[axis].max(p[axis]); }
        }
    }
    if low[0] > high[0] { return 0.0; }
    let d = [high[0] - low[0], high[1] - low[1], high[2] - low[2]];
    0.5 * (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

fn meshopt_lod_with(
    positions: &[[f32; 3]],
    uvs: &[[f32; 2]],
    normals: &[[f32; 3]],
    triangles: &[[u32; 3]],
    ratio: f32,
    error: f32,
    lock_border: bool,
) -> Vec<[u32; 3]> {
    if triangles.is_empty() || positions.len() < 3 { return triangles.to_vec(); }
    let mut vertex_bytes = Vec::with_capacity(positions.len() * 12);
    for p in positions { for v in p { vertex_bytes.extend_from_slice(&v.to_le_bytes()); } }
    let Ok(adapter) = meshopt::VertexDataAdapter::new(&vertex_bytes, 12, 0) else { return triangles.to_vec() };
    let attributes: Vec<f32> = (0..positions.len()).flat_map(|i| {
        let n = normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]);
        let uv = uvs.get(i).copied().unwrap_or([0.0, 0.0]);
        [n[0], n[1], n[2], uv[0], uv[1]]
    }).collect();
    let locks = vec![false; positions.len()];
    let indices: Vec<u32> = triangles.iter().flat_map(|t| t.iter().copied()).collect();
    let target = ((indices.len() as f32 * ratio) as usize / 3 * 3).max(3).min(indices.len());
    let options = if lock_border {
        meshopt::SimplifyOptions::LockBorder | meshopt::SimplifyOptions::ErrorAbsolute
    } else {
        meshopt::SimplifyOptions::ErrorAbsolute
    };
    let simplified = meshopt::simplify_with_attributes_and_locks(
        &indices, &adapter, &attributes, &[0.5, 0.5, 0.5, 1.0, 1.0], 5 * 4,
        &locks, target, error, options, None,
    );
    let result: Vec<[u32; 3]> = simplified.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
    if result.is_empty() { triangles.to_vec() } else { result }
}

fn canonical_triangle(triangle: [u32; 3]) -> [u32; 3] {
    let min = if triangle[0] <= triangle[1] && triangle[0] <= triangle[2] { 0 }
        else if triangle[1] <= triangle[2] { 1 } else { 2 };
    [triangle[min], triangle[(min + 1) % 3], triangle[(min + 2) % 3]]
}

fn read_swaps() -> BTreeMap<String, String> {
    let path = std::env::var("FNV_SWAPS").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/swaps.txt").into());
    let mut swaps = BTreeMap::new();
    if path == "off" { return swaps; }
    let Ok(text) = fs::read_to_string(&path) else { return swaps };
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((from, to)) = line.split_once("->") else { continue };
        let (from, to) = (from.trim(), to.trim());
        if from.is_empty() || to.is_empty() { continue; }
        swaps.insert(norm_mesh(from), if to.eq_ignore_ascii_case("drop") { "drop".to_string() } else { to.to_string() });
    }
    swaps
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(offset..offset + 4)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mixed_interior_and_exterior_cell_specs() {
        let specs = parse_cell_specs(" GSDocMitchellHouse ; -18,0; -17,1 ", 256).unwrap();
        assert_eq!(specs.len(), 3);
        assert_eq!(specs[0].kind, CellKind::Interior { editor_id: "GSDocMitchellHouse".to_string() });
        for (spec, expected) in [(&specs[1], (-18, 0)), (&specs[2], (-17, 1))] {
            match &spec.kind {
                CellKind::Exterior { grid_x, grid_y, worldspace, .. } => {
                    assert_eq!((*grid_x, *grid_y), expected);
                    assert_eq!(worldspace, "WastelandNV");
                }
                _ => panic!("expected exterior grid spec"),
            }
        }
    }

    #[test]
    fn rejects_bad_grid_and_empty_list() {
        assert!(parse_cell_specs("-18,nope", 256).is_err());
        assert!(parse_cell_specs(" ; ; ", 256).is_err());
    }

    #[test]
    fn model_space_matches_identity_reference_placement() {
        let local = Transform {
            translation: [3.0, -2.0, 7.0],
            rotation: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            scale: 2.0,
        };
        let identity_reference = Transform::default();
        let point = [1.0, 2.0, 3.0];
        let model_space = local.transform_point(point);
        let world_space = identity_reference.mul(&local).transform_point(point);
        assert_eq!(model_space, world_space);
    }
}
