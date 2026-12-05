//! Build the CPU render payload for one cell from PLC1 placements and the ASIX
//! shared asset store. This module runs on the streaming worker; it performs no
//! GL calls and returns the same owned representation as VpakDecoder.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use vpak::placement::PlacementFile;
use vpak::store::{AssetId, MeshView, TextureView};
use vpak::{f32_from_f16, MaterialEntry, FAR_NONE};

use crate::asset_cache::AssetCache;
use crate::stream::{CpuChunk, CpuRender, CpuTexture, PackDecoder};
use crate::{Door, VpakDecoder};

/// The PLC1 reader used by the pinned vpak crate. The task brief calls this a
/// `PlacementReader`; the source type at this commit is `PlacementFile`.
pub type PlacementReader<'a> = PlacementFile<'a>;

/// The exact render payload consumed by the existing streamer. The source at
/// this commit calls it `stream::CpuRender`, not `DecodedCell`.
pub type DecodedCell = CpuRender;

/// Decode one cell's PLC1 placements from the shared ASIX store.
///
/// An entire placement is classified by the sum of its LOD0 triangle counts.
/// Placements at or below `merge_max_tris` share chunks by material when their
/// compatible size-class/far-pass metadata matches. Larger
/// placements retain their per-source-chunk boundaries. The returned vertices
/// are expanded to the same 24-byte format as `VpakDecoder` and transformed to
/// world space.
pub fn build_cell_from_store(
    cache: &mut AssetCache,
    placements: &PlacementReader<'_>,
    merge_max_tris: u32,
) -> Result<DecodedCell, String> {
    let mut textures = Vec::<CpuTexture>::new();
    let mut texture_slots = HashMap::<u32, u32>::new();
    let mut materials = Vec::<MaterialEntry>::new();
    let mut material_slots = HashMap::<(u32, u32, u16, u8), u32>::new();

    // Small-object accumulators retain material identity and render metadata.
    // A different size class, far flag, or far group has different culling/LOD
    // behavior and must not be folded into the same draw chunk.
    let mut small_groups = BTreeMap::<(u32, u8, u8, u16), Vec<ChunkBuild>>::new();
    let mut large_chunks = Vec::<CpuChunk>::new();

    for placement in placements.iter() {
        let asset_id = AssetId(placement.asset_id());
        let mesh_blob = cache
            .mesh(asset_id)
            .map_err(|error| format!("read mesh {:#010x}: {error}", asset_id.0))?
            .ok_or_else(|| format!("mesh AssetId {:#010x} is missing", asset_id.0))?;
        let mesh = MeshView::parse(&mesh_blob)
            .map_err(|error| format!("parse mesh {:#010x}: {error}", asset_id.0))?;
        let transform = placement.transform();
        if !transform.iter().all(|value| value.is_finite()) {
            return Err(format!("placement {:#010x} has a non-finite transform", placement.form_id()));
        }

        let mut triangle_count = 0u32;
        for chunk_index in 0..mesh.chunk_count {
            let chunk = mesh
                .chunk_at(chunk_index)
                .ok_or_else(|| format!("mesh {:#010x}: missing chunk {chunk_index}", asset_id.0))?;
            if chunk.index_count % 3 != 0 {
                return Err(format!("mesh {:#010x}: chunk {chunk_index} has a non-triangle index count", asset_id.0));
            }
            triangle_count = triangle_count
                .checked_add(chunk.index_count / 3)
                .ok_or_else(|| format!("mesh {:#010x}: triangle count overflow", asset_id.0))?;
        }
        let merge_this_placement = triangle_count <= merge_max_tris;

        for chunk_index in 0..mesh.chunk_count {
            let chunk = mesh
                .chunk_at(chunk_index)
                .ok_or_else(|| format!("mesh {:#010x}: missing chunk {chunk_index}", asset_id.0))?;
            let source_material = mesh
                .material_at(chunk.material as usize)
                .ok_or_else(|| format!("mesh {:#010x}: chunk {chunk_index} has invalid material {}", asset_id.0, chunk.material))?;
            let material = cell_material(
                cache,
                source_material,
                &mut textures,
                &mut texture_slots,
                &mut materials,
                &mut material_slots,
            )?;
            let source = decode_source_chunk(&mesh, chunk, transform, asset_id, chunk_index)?;
            if source.vertices.is_empty() || (source.lod0.is_empty() && source.lod1.is_empty()) {
                continue;
            }

            if merge_this_placement {
                let groups = small_groups
                    .entry((material, source.size_class, source.flags, source.far_group))
                    .or_default();
                let needs_new_chunk = groups
                    .last()
                    .map_or(true, |current| !current.can_append(&source));
                if needs_new_chunk {
                    groups.push(ChunkBuild::new(material, true, Some(&source)));
                }
                groups
                    .last_mut()
                    .expect("a small material group was just created")
                    .append(&source)?;
            } else {
                let mut chunk_build = ChunkBuild::new(material, false, Some(&source));
                chunk_build.append(&source)?;
                large_chunks.push(chunk_build.finish()?);
            }
        }
    }

    let mut chunks = Vec::new();
    for (_, groups) in small_groups {
        for group in groups {
            chunks.push(group.finish()?);
        }
    }
    chunks.extend(large_chunks);

    let aabb = bounds_for_chunks(&chunks);
    Ok(CpuRender {
        textures,
        materials,
        chunks,
        aabb,
    })
}

/// Store-backed implementation of the existing worker decoder interface.
/// `PackDecoder::decode_vpak` retains its historical name, but this decoder
/// expects PLC1 bytes. `geometry_extension` makes the worker read `<cell>.plc`
/// instead of `<cell>.vpak` without changing the existing VpakDecoder default.
pub struct StoreDecoder {
    cache: Mutex<AssetCache>,
    merge_max_tris: u32,
}

impl StoreDecoder {
    pub fn new(cache: AssetCache, merge_max_tris: u32) -> Self {
        Self {
            cache: Mutex::new(cache),
            merge_max_tris,
        }
    }
}

impl PackDecoder for StoreDecoder {
    fn geometry_extension(&self) -> &'static str {
        "plc"
    }

    fn decode_vpak(&self, bytes: &[u8]) -> Result<CpuRender, String> {
        let placements = PlacementFile::parse(bytes)
            .map_err(|error| format!("parse PLC1 placements: {error}"))?;
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| "shared asset cache mutex is poisoned".to_string())?;
        build_cell_from_store(&mut cache, &placements, self.merge_max_tris)
    }

    fn decode_doors(&self, bytes: &[u8]) -> Result<Vec<Door>, String> {
        <VpakDecoder as PackDecoder>::decode_doors(&VpakDecoder, bytes)
    }

    fn decode_spawn(&self, bytes: &[u8]) -> Result<Option<[f32; 3]>, String> {
        <VpakDecoder as PackDecoder>::decode_spawn(&VpakDecoder, bytes)
    }
}

#[derive(Debug)]
struct SourceChunk {
    vertices: Vec<u8>,
    lod0: Vec<u16>,
    lod1: Vec<u16>,
    aabb_min: [f32; 3],
    aabb_max: [f32; 3],
    group_center: [f32; 3],
    size_class: u8,
    flags: u8,
    far_group: u16,
}

fn decode_source_chunk(
    mesh: &MeshView<'_>,
    chunk: vpak::ChunkEntry,
    transform: [f32; 12],
    asset_id: AssetId,
    chunk_index: usize,
) -> Result<SourceChunk, String> {
    const PACKED_VERTEX_STRIDE: usize = 16;
    const OUTPUT_VERTEX_STRIDE: usize = 24;

    let vertex_start = (chunk.first_vertex as usize)
        .checked_mul(PACKED_VERTEX_STRIDE)
        .ok_or_else(|| format!("mesh {:#010x}: vertex offset overflow", asset_id.0))?;
    let vertex_bytes = (chunk.vertex_count as usize)
        .checked_mul(PACKED_VERTEX_STRIDE)
        .ok_or_else(|| format!("mesh {:#010x}: vertex length overflow", asset_id.0))?;
    let vertex_end = vertex_start
        .checked_add(vertex_bytes)
        .ok_or_else(|| format!("mesh {:#010x}: vertex range overflow", asset_id.0))?;
    let packed = mesh.vertices.get(vertex_start..vertex_end).ok_or_else(|| {
        format!("mesh {:#010x}: chunk {chunk_index} vertices are out of range", asset_id.0)
    })?;

    let mut vertices = Vec::with_capacity(chunk.vertex_count as usize * OUTPUT_VERTEX_STRIDE);
    let (mut aabb_min, mut aabb_max) = ([f32::MAX; 3], [f32::MIN; 3]);
    for packed_vertex in packed.chunks_exact(PACKED_VERTEX_STRIDE) {
        let qx = i16::from_le_bytes([packed_vertex[0], packed_vertex[1]]) as f32;
        let qy = i16::from_le_bytes([packed_vertex[2], packed_vertex[3]]) as f32;
        let qz = i16::from_le_bytes([packed_vertex[4], packed_vertex[5]]) as f32;
        let local = [
            chunk.quant_origin[0] + qx * chunk.quant_scale,
            chunk.quant_origin[1] + qy * chunk.quant_scale,
            chunk.quant_origin[2] + qz * chunk.quant_scale,
        ];
        let world = transform_point(transform, local);
        if !world.iter().all(|value| value.is_finite()) {
            return Err(format!("mesh {:#010x}: chunk {chunk_index} transforms to a non-finite vertex", asset_id.0));
        }
        for axis in 0..3 {
            aabb_min[axis] = aabb_min[axis].min(world[axis]);
            aabb_max[axis] = aabb_max[axis].max(world[axis]);
            vertices.extend_from_slice(&world[axis].to_le_bytes());
        }
        let u = f32_from_f16(u16::from_le_bytes([packed_vertex[8], packed_vertex[9]]));
        let v = f32_from_f16(u16::from_le_bytes([packed_vertex[10], packed_vertex[11]]));
        vertices.extend_from_slice(&u.to_le_bytes());
        vertices.extend_from_slice(&v.to_le_bytes());
        // The current 24-byte GPU vertex preserves the source RGBA bytes.
        vertices.extend_from_slice(&packed_vertex[12..16]);
    }

    let lod0 = read_local_indices(
        mesh.indices,
        chunk.first_index,
        chunk.index_count,
        chunk.vertex_count,
        asset_id,
        chunk_index,
        "LOD0",
    )?;
    let lod1 = read_local_indices(
        mesh.indices,
        chunk.lod1_first_index,
        chunk.lod1_index_count,
        chunk.vertex_count,
        asset_id,
        chunk_index,
        "LOD1",
    )?;
    if chunk.vertex_count == 0 {
        aabb_min = [0.0; 3];
        aabb_max = [0.0; 3];
    }
    let group_center = transform_point(transform, chunk.group_center);
    if !group_center.iter().all(|value| value.is_finite()) {
        return Err(format!("mesh {:#010x}: chunk {chunk_index} has a non-finite group centre", asset_id.0));
    }
    Ok(SourceChunk {
        vertices,
        lod0,
        lod1,
        aabb_min,
        aabb_max,
        group_center,
        size_class: chunk.size_class,
        flags: chunk.flags,
        far_group: chunk.far_group,
    })
}

fn read_local_indices(
    bytes: &[u8],
    first: u32,
    count: u32,
    vertex_count: u32,
    asset_id: AssetId,
    chunk_index: usize,
    label: &str,
) -> Result<Vec<u16>, String> {
    if count % 3 != 0 {
        return Err(format!("mesh {:#010x}: chunk {chunk_index} {label} count is not divisible by three", asset_id.0));
    }
    let start = (first as usize)
        .checked_mul(2)
        .ok_or_else(|| format!("mesh {:#010x}: {label} index offset overflow", asset_id.0))?;
    let length = (count as usize)
        .checked_mul(2)
        .ok_or_else(|| format!("mesh {:#010x}: {label} index length overflow", asset_id.0))?;
    let end = start
        .checked_add(length)
        .ok_or_else(|| format!("mesh {:#010x}: {label} index range overflow", asset_id.0))?;
    let source = bytes.get(start..end).ok_or_else(|| {
        format!("mesh {:#010x}: chunk {chunk_index} {label} indices are out of range", asset_id.0)
    })?;
    let mut indices = Vec::with_capacity(count as usize);
    for pair in source.chunks_exact(2) {
        let index = u16::from_le_bytes([pair[0], pair[1]]);
        if u32::from(index) >= vertex_count {
            return Err(format!("mesh {:#010x}: chunk {chunk_index} {label} index {index} >= vertex_count {vertex_count}", asset_id.0));
        }
        indices.push(index);
    }
    Ok(indices)
}

fn cell_material(
    cache: &mut AssetCache,
    source: MaterialEntry,
    textures: &mut Vec<CpuTexture>,
    texture_slots: &mut HashMap<u32, u32>,
    materials: &mut Vec<MaterialEntry>,
    material_slots: &mut HashMap<(u32, u32, u16, u8), u32>,
) -> Result<u32, String> {
    let diffuse_tex = cell_texture(cache, source.diffuse_tex, textures, texture_slots)?;
    let glow_tex = cell_texture(cache, source.glow_tex, textures, texture_slots)?;
    let key = (diffuse_tex, glow_tex, source.flags, source.alpha_ref);
    if let Some(index) = material_slots.get(&key) {
        return Ok(*index);
    }
    let index = u32::try_from(materials.len())
        .map_err(|_| "too many cell materials".to_string())?;
    materials.push(MaterialEntry {
        diffuse_tex,
        glow_tex,
        flags: source.flags,
        alpha_ref: source.alpha_ref,
    });
    material_slots.insert(key, index);
    Ok(index)
}

fn cell_texture(
    cache: &mut AssetCache,
    asset_id: u32,
    textures: &mut Vec<CpuTexture>,
    texture_slots: &mut HashMap<u32, u32>,
) -> Result<u32, String> {
    if asset_id == u32::MAX {
        return Ok(u32::MAX);
    }
    if let Some(index) = texture_slots.get(&asset_id) {
        return Ok(*index);
    }
    let blob = cache
        .texture(AssetId(asset_id))
        .map_err(|error| format!("read texture {asset_id:#010x}: {error}"))?
        .ok_or_else(|| format!("texture AssetId {asset_id:#010x} is missing"))?;
    let texture = TextureView::parse(&blob)
        .map_err(|error| format!("parse texture {asset_id:#010x}: {error}"))?;
    let width = u32::from(texture.width);
    let height = u32::from(texture.height);
    let required = if &texture.fourcc == b"RGBA" {
        (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| format!("texture {asset_id:#010x} dimensions overflow"))?
    } else {
        let block = if &texture.fourcc == b"DXT1" { 8usize } else { 16usize };
        (((width + 3) / 4).max(1) as usize)
            .checked_mul(((height + 3) / 4).max(1) as usize)
            .and_then(|blocks| blocks.checked_mul(block))
            .ok_or_else(|| format!("texture {asset_id:#010x} dimensions overflow"))?
    };
    let payload = &texture.payload[..required.min(texture.payload.len())];
    let decoded = if &texture.fourcc == b"RGBA" {
        CpuTexture::Rgba {
            width,
            height,
            bytes: payload.to_vec(),
        }
    } else {
        CpuTexture::Dxt {
            fmt: u32::from_le_bytes(texture.fourcc),
            width,
            height,
            bytes: payload.to_vec(),
        }
    };
    let index = u32::try_from(textures.len())
        .map_err(|_| "too many cell textures".to_string())?;
    textures.push(decoded);
    texture_slots.insert(asset_id, index);
    Ok(index)
}

fn transform_point(transform: [f32; 12], point: [f32; 3]) -> [f32; 3] {
    [
        transform[0] * point[0] + transform[1] * point[1] + transform[2] * point[2] + transform[3],
        transform[4] * point[0] + transform[5] * point[1] + transform[6] * point[2] + transform[7],
        transform[8] * point[0] + transform[9] * point[1] + transform[10] * point[2] + transform[11],
    ]
}

struct ChunkBuild {
    vertices: Vec<u8>,
    lod0: Vec<u16>,
    lod1: Vec<u16>,
    material: u32,
    aabb_min: [f32; 3],
    aabb_max: [f32; 3],
    group_center: [f32; 3],
    size_class: u8,
    flags: u8,
    far_group: u16,
    merged: bool,
    has_bounds: bool,
}

impl ChunkBuild {
    fn new(material: u32, merged: bool, source: Option<&SourceChunk>) -> Self {
        Self {
            vertices: Vec::new(),
            lod0: Vec::new(),
            lod1: Vec::new(),
            material,
            aabb_min: [f32::MAX; 3],
            aabb_max: [f32::MIN; 3],
            group_center: source.map_or([0.0; 3], |value| value.group_center),
            size_class: source.map_or(0, |value| value.size_class),
            flags: source.map_or(0, |value| value.flags),
            far_group: source.map_or(FAR_NONE, |value| value.far_group),
            merged,
            has_bounds: false,
        }
    }

    fn vertex_count(&self) -> usize {
        self.vertices.len() / 24
    }

    fn can_append(&self, source: &SourceChunk) -> bool {
        let Some(vertex_count) = self.vertex_count().checked_add(source.vertices.len() / 24) else {
            return false;
        };
        let Some(lod0_count) = self.lod0.len().checked_add(source.lod0.len()) else {
            return false;
        };
        let Some(lod1_count) = self.lod1.len().checked_add(source.lod1.len()) else {
            return false;
        };
        let Some(total_index_count) = lod0_count.checked_add(lod1_count) else {
            return false;
        };
        (!self.merged || vertex_count <= u16::MAX as usize + 1)
            && total_index_count <= i32::MAX as usize
    }

    fn append(&mut self, source: &SourceChunk) -> Result<(), String> {
        if !self.can_append(source) {
            return Err("cell chunk exceeds the u16 vertex or i32 index limit".to_string());
        }
        let base = self.vertex_count();
        self.vertices.extend_from_slice(&source.vertices);
        for &index in &source.lod0 {
            let adjusted = usize::from(index)
                .checked_add(base)
                .and_then(|value| u16::try_from(value).ok())
                .ok_or_else(|| "merged LOD0 index exceeds u16".to_string())?;
            self.lod0.push(adjusted);
        }
        for &index in &source.lod1 {
            let adjusted = usize::from(index)
                .checked_add(base)
                .and_then(|value| u16::try_from(value).ok())
                .ok_or_else(|| "merged LOD1 index exceeds u16".to_string())?;
            self.lod1.push(adjusted);
        }
        if !self.has_bounds {
            self.aabb_min = source.aabb_min;
            self.aabb_max = source.aabb_max;
            self.has_bounds = true;
        } else {
            for axis in 0..3 {
                self.aabb_min[axis] = self.aabb_min[axis].min(source.aabb_min[axis]);
                self.aabb_max[axis] = self.aabb_max[axis].max(source.aabb_max[axis]);
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<CpuChunk, String> {
        let index_count = i32::try_from(self.lod0.len())
            .map_err(|_| "cell chunk LOD0 index count exceeds i32".to_string())?;
        let lod1_offset = index_count;
        let lod1_count = i32::try_from(self.lod1.len())
            .map_err(|_| "cell chunk LOD1 index count exceeds i32".to_string())?;
        let mut indices = Vec::with_capacity((self.lod0.len() + self.lod1.len()) * 2);
        for index in self.lod0.into_iter().chain(self.lod1) {
            indices.extend_from_slice(&index.to_le_bytes());
        }
        let group_center = if self.merged && self.has_bounds {
            [
                (self.aabb_min[0] + self.aabb_max[0]) * 0.5,
                (self.aabb_min[1] + self.aabb_max[1]) * 0.5,
                (self.aabb_min[2] + self.aabb_max[2]) * 0.5,
            ]
        } else {
            self.group_center
        };
        let (aabb_min, aabb_max) = if self.has_bounds {
            (self.aabb_min, self.aabb_max)
        } else {
            ([0.0; 3], [0.0; 3])
        };
        Ok(CpuChunk {
            vertices: self.vertices,
            indices,
            index_count,
            material: self.material,
            aabb_min,
            aabb_max,
            lod1_offset,
            lod1_count,
            size_class: self.size_class,
            flags: self.flags,
            far_group: self.far_group,
            group_center,
        })
    }
}

fn bounds_for_chunks(chunks: &[CpuChunk]) -> ([f32; 3], [f32; 3]) {
    if chunks.is_empty() {
        return ([0.0; 3], [0.0; 3]);
    }
    let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
    for chunk in chunks {
        for axis in 0..3 {
            low[axis] = low[axis].min(chunk.aabb_min[axis]);
            high[axis] = high[axis].max(chunk.aabb_max[axis]);
        }
    }
    (low, high)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use vpak::placement::{PlacementEntry, PlacementWriter};
    use vpak::store::{source_hash64, AssetStoreWriter, MeshInput, TextureInput};
    use vpak::ChunkEntry;

    static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new() -> Self {
            let serial = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "fnv-vita-store-cell-{}-{serial}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn packed_vertex(x: i16, y: i16, z: i16) -> [u8; 16] {
        let mut bytes = [0u8; 16];
        bytes[0..2].copy_from_slice(&x.to_le_bytes());
        bytes[2..4].copy_from_slice(&y.to_le_bytes());
        bytes[4..6].copy_from_slice(&z.to_le_bytes());
        // UVs are half-float zero; RGBA is opaque white.
        bytes[12..16].copy_from_slice(&[255, 255, 255, 255]);
        bytes
    }

    fn append_vertices(out: &mut Vec<u8>, positions: &[[i16; 3]]) {
        for position in positions {
            out.extend_from_slice(&packed_vertex(position[0], position[1], position[2]));
        }
    }

    fn source_chunk(vertex_count: u32, index_count: u32, max: [f32; 3]) -> ChunkEntry {
        ChunkEntry {
            material: 0,
            first_index: 0,
            index_count,
            first_vertex: 0,
            vertex_count,
            aabb_min: [0.0; 3],
            aabb_max: max,
            quant_origin: [0.0; 3],
            quant_scale: 1.0,
            lod1_first_index: 0,
            lod1_index_count: index_count,
            size_class: 0,
            flags: 0,
            far_group: FAR_NONE,
            group_center: [max[0] * 0.5, max[1] * 0.5, max[2] * 0.5],
        }
    }

    fn make_store(directory: &TestDir) -> (AssetId, AssetId, Vec<u8>) {
        let mut writer = AssetStoreWriter::new();
        let texture = writer
            .add_texture(
                "textures\\test\\shared.dds",
                source_hash64(b"test-texture"),
                TextureInput::new(*b"RGBA", 1, 1, 1, 7, &[10, 20, 30, 255]),
            )
            .unwrap();
        let material = [MaterialEntry {
            diffuse_tex: texture.0,
            glow_tex: u32::MAX,
            flags: 0,
            alpha_ref: 0,
        }];

        let mut small_vertices = Vec::new();
        append_vertices(&mut small_vertices, &[[0, 0, 0], [1, 0, 0], [0, 1, 0]]);
        let small_indices = [0u16, 1, 2].into_iter().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
        let small_chunks = [source_chunk(3, 3, [1.0, 1.0, 0.0])];
        let small_id = writer
            .add_mesh(
                "meshes\\test\\small.nif",
                source_hash64(b"small-mesh"),
                MeshInput::new(&material, &small_chunks, &small_vertices, &small_indices),
            )
            .unwrap();

        let mut large_vertices = Vec::new();
        append_vertices(
            &mut large_vertices,
            &[[0, 0, 0], [2, 0, 0], [2, 1, 0], [0, 1, 0], [1, 2, 0], [2, 2, 0]],
        );
        // LOD0 = [0, 6); LOD1 = [3, 9), so one source range overlaps.
        let large_indices = [0u16, 1, 2, 0, 2, 3, 4, 5, 3]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        let large_chunks = [ChunkEntry {
            material: 0,
            first_index: 0,
            index_count: 6,
            first_vertex: 0,
            vertex_count: 6,
            aabb_min: [0.0; 3],
            aabb_max: [2.0, 2.0, 0.0],
            quant_origin: [0.0; 3],
            quant_scale: 1.0,
            lod1_first_index: 3,
            lod1_index_count: 6,
            size_class: 0,
            flags: 0,
            far_group: FAR_NONE,
            group_center: [1.0, 1.0, 0.0],
        }];
        let large_id = writer
            .add_mesh(
                "meshes\\test\\large.nif",
                source_hash64(b"large-mesh"),
                MeshInput::new(&material, &large_chunks, &large_vertices, &large_indices),
            )
            .unwrap();

        writer.write_to_dir(&directory.0).unwrap();

        let mut placement_writer = PlacementWriter::new("TestCell");
        placement_writer.push(PlacementEntry {
            asset_id: small_id.0,
            flags: 0,
            transform: [1.0, 0.0, 0.0, 10.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            form_id: 0x0100_0001,
        });
        placement_writer.push(PlacementEntry {
            asset_id: small_id.0,
            flags: 0,
            transform: [1.0, 0.0, 0.0, 20.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            form_id: 0x0100_0002,
        });
        placement_writer.push(PlacementEntry {
            asset_id: large_id.0,
            flags: 0,
            transform: [1.0, 0.0, 0.0, 30.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            form_id: 0x0100_0003,
        });
        (small_id, large_id, placement_writer.build().unwrap())
    }

    #[test]
    fn three_placements_merge_small_meshes_by_material_and_transform_bounds() {
        let directory = TestDir::new();
        let (_small_id, _large_id, plc_bytes) = make_store(&directory);
        let placements = PlacementFile::parse(&plc_bytes).unwrap();
        assert_eq!(placements.len(), 3);

        let mut cache = AssetCache::open(directory.0.to_str().unwrap(), 1024 * 1024).unwrap();
        let render = build_cell_from_store(&mut cache, &placements, 1).unwrap();
        assert_eq!(render.materials.len(), 1);
        assert_eq!(render.textures.len(), 1);
        assert_eq!(render.materials[0].diffuse_tex, 0);
        assert_eq!(render.materials[0].glow_tex, u32::MAX);
        assert_eq!(render.chunks.len(), 2);

        let merged = render
            .chunks
            .iter()
            .find(|chunk| (chunk.aabb_min[0] - 10.0).abs() < 0.001)
            .expect("two small placements share one material chunk");
        assert_eq!(merged.index_count, 6);
        assert_eq!(merged.lod1_offset, 6);
        assert_eq!(merged.lod1_count, 6);
        assert_eq!(merged.vertices.len(), 6 * 24);
        assert!((merged.aabb_min[0] - 10.0).abs() < 0.001);
        assert!((merged.aabb_max[0] - 21.0).abs() < 0.001);

        let large = render
            .chunks
            .iter()
            .find(|chunk| (chunk.aabb_min[0] - 30.0).abs() < 0.001)
            .expect("large placement remains its own chunk");
        assert_eq!(large.index_count, 6);
        assert_eq!(large.lod1_offset, 6);
        assert_eq!(large.lod1_count, 6);
        assert_eq!(large.vertices.len(), 6 * 24);
        assert_eq!(large.indices.len(), 12 * 2);
        assert!((large.aabb_max[0] - 32.0).abs() < 0.001);
        assert!((large.aabb_max[1] - 2.0).abs() < 0.001);
        assert_eq!(render.aabb.0, [10.0, 0.0, 0.0]);
        assert_eq!(render.aabb.1, [32.0, 2.0, 0.0]);
    }

    #[test]
    fn store_decoder_uses_plc_extension_and_pack_decoder_contract() {
        let directory = TestDir::new();
        let (_, _, plc_bytes) = make_store(&directory);
        let cache = AssetCache::open(directory.0.to_str().unwrap(), 1024 * 1024).unwrap();
        let decoder = StoreDecoder::new(cache, 1);
        assert_eq!(decoder.geometry_extension(), "plc");
        let render = decoder.decode_vpak(&plc_bytes).unwrap();
        assert_eq!(render.chunks.len(), 2);
    }
}
