//! ACT1 GPU skin palette partitioning, VBO packing and the GLES 2.0 vertex
//! shader (c-269: moved from apps/vita-house npc_gpu_skin.rs so host tests run).
//!
//! ACT1 skin influence indices address the mesh's complete skin-bone table.
//! Each partition carries a compact global-bone -> local-slot palette and
//! local per-vertex indices for its contiguous triangle range.

/// Conservative uniform-bone limit for the vitaGL/GLES 2.0 vertex shader.
///
/// 24 mat4 values consume 96 vec4 uniform slots. GLES 2.0 guarantees at least
/// 128 vertex-uniform vec4 slots; the remaining 32 cover u_mvp (4) and the
/// current camera/fog inputs (at most 4 more), leaving additional headroom.
pub const MAX_PALETTE_BONES: usize = 24;

/// One ACT1 vertex's four influences. This intentionally mirrors the private
/// byte layout in `npc_runtime.rs` without requiring a change to that module.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkinInfluence {
    /// Indices into this mesh's complete skin-bone table.
    pub bone_indices: [u8; 4],
    /// Unnormalized byte weights; zero-weight indices are ignored.
    pub weights: [u8; 4],
}

/// One entry in a partition's global-bone -> local-palette mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaletteEntry {
    pub global_bone_index: u8,
    pub local_slot: u8,
}

/// A contiguous, triangle-aligned span of the source ACT1 vertex stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Partition {
    /// First source triangle in this partition.
    pub first_triangle: usize,
    /// Number of consecutive source triangles in this partition.
    pub triangle_count: usize,
    /// Mapping from source skin-bone index to this draw's local matrix slot.
    /// `local_slot` values are dense and equal to their position in this Vec.
    pub palette: Vec<PaletteEntry>,
    /// Four local palette indices per source vertex, in source vertex order.
    /// Indices for zero-weight slots are set to zero and must not be read.
    pub remapped_indices: Vec<[u8; 4]>,
}

fn palette_contains(palette: &[PaletteEntry], global_bone_index: u8) -> bool {
    palette
        .iter()
        .any(|entry| entry.global_bone_index == global_bone_index)
}

/// Split sequential ACT1 vertices into consecutive triangle-aligned draws.
///
/// The input must contain exactly three vertices per triangle. The effective limit is
/// `min(max_bones, MAX_PALETTE_BONES)`, so the result always fits the fixed shader array. A triangle is
/// indivisible: if its active (non-zero-weight) bone set alone exceeds
/// `max_bones`, the function returns an empty Vec rather than emitting an
/// invalid partial result. Empty input, `max_bones == 0`, and malformed input
/// also return an empty Vec. Zero-weight indices are deliberately ignored,
/// matching ACT1 validation in `npc_runtime.rs`.
pub fn partition_palettes(influences: &[SkinInfluence], max_bones: usize) -> Vec<Partition> {
    if influences.is_empty() || max_bones == 0 || influences.len() % 3 != 0 {
        return Vec::new();
    }
    let max_bones = max_bones.min(MAX_PALETTE_BONES);

    let mut partitions = Vec::new();
    let mut current = Partition {
        first_triangle: 0,
        triangle_count: 0,
        palette: Vec::new(),
        remapped_indices: Vec::new(),
    };

    for (triangle_index, triangle) in influences.chunks_exact(3).enumerate() {
        // Gather at most twelve active bones in deterministic vertex/slot order.
        let mut triangle_bones = Vec::with_capacity(12);
        for influence in triangle {
            for slot in 0..4 {
                if influence.weights[slot] == 0 {
                    continue;
                }
                let global = influence.bone_indices[slot];
                if !triangle_bones.contains(&global) {
                    triangle_bones.push(global);
                }
            }
        }

        if triangle_bones.len() > max_bones {
            return Vec::new();
        }

        let additional_bones = triangle_bones
            .iter()
            .filter(|&&global| !palette_contains(&current.palette, global))
            .count();
        if current.triangle_count != 0
            && current.palette.len().saturating_add(additional_bones) > max_bones
        {
            partitions.push(current);
            current = Partition {
                first_triangle: triangle_index,
                triangle_count: 0,
                palette: Vec::new(),
                remapped_indices: Vec::new(),
            };
        }

        for global in triangle_bones {
            if !palette_contains(&current.palette, global) {
                // The input bone index is u8, so there can be at most 256
                // distinct global indices and the largest local slot is 255.
                let local_slot = current.palette.len() as u8;
                current.palette.push(PaletteEntry {
                    global_bone_index: global,
                    local_slot,
                });
            }
        }

        for influence in triangle {
            let mut remapped = [0u8; 4];
            for slot in 0..4 {
                if influence.weights[slot] == 0 {
                    // ACT1 permits unused slots to contain out-of-range bytes.
                    remapped[slot] = 0;
                    continue;
                }
                let global = influence.bone_indices[slot];
                let Some(entry) = current
                    .palette
                    .iter()
                    .find(|entry| entry.global_bone_index == global)
                else {
                    // Defensive fail-closed path; this should be unreachable.
                    return Vec::new();
                };
                remapped[slot] = entry.local_slot;
            }
            current.remapped_indices.push(remapped);
        }
        current.triangle_count += 1;
    }

    if current.triangle_count != 0 {
        partitions.push(current);
    }
    partitions
}

/// Bytes per vertex of the bind-pose VBO: the renderer's 24-byte layout
/// (position f32x3 @0, uv f32x2 @12, colour u8x4 @20), positions in bind pose.
pub const BIND_VERTEX_STRIDE: usize = 24;
/// Bytes per vertex of the bone VBO: four local palette indices, four weights.
pub const BONE_VERTEX_STRIDE: usize = 8;
/// ACT1 render-vertex stride: position[3], normal[3], uv[2] f32, rgba u8x4.
pub const ACT1_RENDER_STRIDE: usize = 36;

/// Bind-pose VBO: bind positions with the UV and colour of the ACT1 render
/// stream (identical vertex order). `None` on a length mismatch.
pub fn pack_bind_vertices(bind_positions: &[[f32; 3]], act1_render: &[u8]) -> Option<Vec<u8>> {
    if act1_render.len() != bind_positions.len().checked_mul(ACT1_RENDER_STRIDE)? {
        return None;
    }
    let mut out = Vec::with_capacity(bind_positions.len() * BIND_VERTEX_STRIDE);
    for (index, position) in bind_positions.iter().enumerate() {
        for value in position {
            if !value.is_finite() { return None; }
            out.extend_from_slice(&value.to_le_bytes());
        }
        let at = index * ACT1_RENDER_STRIDE;
        out.extend_from_slice(&act1_render[at + 24..at + 36]);
    }
    Some(out)
}

/// Bone VBO: per vertex the partition-local palette indices (as remapped by
/// [`partition_palettes`]) and the original byte weights. `None` when the
/// partitions do not cover `influences` exactly.
pub fn pack_bone_vertices(influences: &[SkinInfluence], partitions: &[Partition]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(influences.len() * BONE_VERTEX_STRIDE);
    let mut next_vertex = 0usize;
    for partition in partitions {
        if partition.first_triangle * 3 != next_vertex
            || partition.remapped_indices.len() != partition.triangle_count * 3
        {
            return None;
        }
        for (offset, local) in partition.remapped_indices.iter().enumerate() {
            let influence = influences.get(next_vertex + offset)?;
            out.extend_from_slice(local);
            out.extend_from_slice(&influence.weights);
        }
        next_vertex += partition.remapped_indices.len();
    }
    (next_vertex == influences.len()).then_some(out)
}

/// Write one partition's palette as column-major mat4s for
/// `glUniformMatrix4fv(.., transpose = false, ..)`. `matrices` are the mesh's
/// skin matrices (row-major, column-vector convention: p' = rows · p).
/// Returns false when a palette entry has no matrix.
pub fn palette_column_major(palette: &[PaletteEntry], matrices: &[crate::skin::Mat4], out: &mut Vec<f32>) -> bool {
    out.clear();
    for entry in palette {
        let Some(matrix) = matrices.get(entry.global_bone_index as usize) else { return false; };
        for column in 0..4 {
            for row in 0..4 {
                out.push(matrix.rows[row][column]);
            }
        }
    }
    true
}

/// GLES 2.0 / GLSL ES 1.00 vertex shader for ACT1 four-weight skinning.
///
/// Bind `a_bone_indices` as four unnormalized unsigned bytes and
/// `a_bone_weights` as four unnormalized unsigned bytes. Weight normalization
/// is performed by the shader, matching the current CPU skinning path.
/// Matrices in `bones[]` must already be composed into the ACT1 mesh's local
/// skinning space. `u_cam` is likewise in actor object-space, as in main.rs.
pub const NPC_GPU_SKIN_VERTEX_SHADER: &str = r#"
precision highp float;
attribute vec3 a_pos;
attribute vec2 a_uv;
attribute vec4 a_col;
attribute vec4 a_bone_indices;
attribute vec4 a_bone_weights;
uniform mat4 u_mvp;
uniform mat4 bones[24];
uniform vec3 u_cam;
uniform vec4 u_fog;
uniform vec3 u_fog_col;
uniform float u_resist;
varying vec2 v_uv;
varying vec4 v_col;
varying float v_trans;
varying vec3 v_tint;
void main() {
    vec4 bind_position = vec4(a_pos, 1.0);
    float total_weight = dot(a_bone_weights, vec4(1.0));
    vec4 skinned_position = bind_position;
    if (total_weight > 0.0) {
        skinned_position = vec4(0.0);
        if (a_bone_weights.x > 0.0) {
            skinned_position += (bones[int(a_bone_indices.x)] * bind_position) * a_bone_weights.x;
        }
        if (a_bone_weights.y > 0.0) {
            skinned_position += (bones[int(a_bone_indices.y)] * bind_position) * a_bone_weights.y;
        }
        if (a_bone_weights.z > 0.0) {
            skinned_position += (bones[int(a_bone_indices.z)] * bind_position) * a_bone_weights.z;
        }
        if (a_bone_weights.w > 0.0) {
            skinned_position += (bones[int(a_bone_indices.w)] * bind_position) * a_bone_weights.w;
        }
        skinned_position /= total_weight;
    }

    gl_Position = u_mvp * skinned_position;
    v_uv = a_uv;
    v_col = a_col;
    float d = max(distance(skinned_position.xyz, u_cam) - u_fog.x, 0.0);
    float x = d * (1.978 / max(u_fog.y - u_fog.x, 1.0)) * u_resist;
    v_trans = mix(1.0, exp(-x * x), u_fog.z);
    float lum = dot(a_col.rgb, vec3(0.299, 0.587, 0.114));
    v_tint = u_fog_col * mix(u_fog.w, 1.0, clamp(lum * 1.6, 0.0, 1.0));
}
"#;

#[cfg(test)]
mod tests {
    use super::{partition_palettes, PaletteEntry, SkinInfluence, MAX_PALETTE_BONES};

    fn influence(indices: [u8; 4], weights: [u8; 4]) -> SkinInfluence {
        SkinInfluence {
            bone_indices: indices,
            weights,
        }
    }

    fn one_bone(global: u8) -> SkinInfluence {
        influence([global, 250, 251, 252], [255, 0, 0, 0])
    }

    #[test]
    fn partitions_cover_all_triangles_and_remaps_round_trip() {
        let influences = [
            influence([4, 5, 250, 251], [128, 127, 0, 0]),
            one_bone(5),
            influence([4, 5, 252, 253], [200, 55, 0, 0]),
            influence([5, 6, 254, 255], [200, 55, 0, 0]),
            influence([6, 5, 250, 251], [128, 127, 0, 0]),
            one_bone(5),
            influence([7, 8, 250, 251], [128, 127, 0, 0]),
            influence([8, 7, 252, 253], [200, 55, 0, 0]),
            one_bone(7),
            influence([8, 9, 254, 255], [128, 127, 0, 0]),
            one_bone(9),
            influence([8, 9, 250, 251], [200, 55, 0, 0]),
        ];
        let partitions = partition_palettes(&influences, 3);

        assert_eq!(partitions.len(), 2);
        let mut next_triangle = 0;
        for partition in &partitions {
            assert_eq!(partition.first_triangle, next_triangle);
            assert!(partition.palette.len() <= 3);
            assert_eq!(partition.remapped_indices.len(), partition.triangle_count * 3);
            for (palette_index, entry) in partition.palette.iter().enumerate() {
                assert_eq!(entry.local_slot as usize, palette_index);
            }

            let source_start = partition.first_triangle * 3;
            for (vertex_offset, remapped) in partition.remapped_indices.iter().enumerate() {
                let source = influences[source_start + vertex_offset];
                for slot in 0..4 {
                    if source.weights[slot] == 0 {
                        assert_eq!(remapped[slot], 0);
                        continue;
                    }
                    let local = remapped[slot];
                    let entry = partition
                        .palette
                        .iter()
                        .find(|entry| entry.local_slot == local)
                        .copied()
                        .expect("remapped slot must exist in the local palette");
                    assert_eq!(entry.global_bone_index, source.bone_indices[slot]);
                }
            }
            next_triangle += partition.triangle_count;
        }
        assert_eq!(next_triangle, influences.len() / 3);
        assert_eq!(partitions[0].triangle_count, 2);
        assert_eq!(partitions[1].triangle_count, 2);
    }

    #[test]
    fn rejects_bad_triangle_layout_and_an_indivisible_over_budget_triangle() {
        assert!(partition_palettes(&[one_bone(0)], 1).is_empty());
        let triangle = [one_bone(0), one_bone(1), one_bone(0)];
        assert!(partition_palettes(&triangle, 1).is_empty());
        assert!(partition_palettes(&triangle, 0).is_empty());
    }

    #[test]
    fn zero_weight_slots_do_not_consume_palette_entries() {
        let triangle = [
            influence([3, 240, 241, 242], [255, 0, 0, 0]),
            influence([3, 243, 244, 245], [255, 0, 0, 0]),
            influence([3, 246, 247, 248], [255, 0, 0, 0]),
        ];
        let partitions = partition_palettes(&triangle, MAX_PALETTE_BONES);
        assert_eq!(partitions.len(), 1);
        assert_eq!(
            partitions[0].palette,
            vec![PaletteEntry {
                global_bone_index: 3,
                local_slot: 0
            }]
        );
        assert_eq!(partitions[0].remapped_indices, vec![[0; 4]; 3]);
    }
    fn mat(rows: [[f32; 4]; 4]) -> crate::skin::Mat4 { crate::skin::Mat4 { rows } }

    /// c-269 (I4): run the vertex shader's skinning on the packed buffers and the
    /// column-major palettes; it must match the CPU path (weighted rows·p / Σw).
    #[test]
    fn packed_buffers_and_palettes_reproduce_cpu_skinning() {
        use super::{pack_bind_vertices, pack_bone_vertices, palette_column_major, BIND_VERTEX_STRIDE, BONE_VERTEX_STRIDE};
        let matrices: Vec<_> = (0..6).map(|bone| {
            let b = bone as f32;
            mat([[1.0, 0.1 * b, 0.0, b], [0.0, 1.0, 0.2, -b], [0.05 * b, 0.0, 1.0, 2.0 * b], [0.0, 0.0, 0.0, 1.0]])
        }).collect();
        let influences = [
            influence([0, 1, 9, 9], [200, 55, 0, 0]),
            influence([2, 9, 9, 9], [255, 0, 0, 0]),
            influence([1, 2, 0, 9], [100, 100, 55, 0]),
            influence([5, 4, 9, 9], [128, 127, 0, 0]),
            influence([5, 9, 9, 9], [255, 0, 0, 0]),
            influence([3, 4, 5, 9], [10, 200, 45, 0]),
        ];
        let positions: Vec<[f32; 3]> = (0..6).map(|i| [i as f32, 1.0 - i as f32, 0.5 * i as f32]).collect();
        let mut render = vec![0u8; 6 * 36];
        for i in 0..6 { render[i * 36 + 24] = i as u8; render[i * 36 + 35] = 0xAB; }
        let bind = pack_bind_vertices(&positions, &render).unwrap();
        assert_eq!(bind.len(), 6 * BIND_VERTEX_STRIDE);
        assert_eq!(bind[2 * 24 + 12], 2, "uv bytes follow the position");
        assert_eq!(bind[5 * 24 + 23], 0xAB, "colour is the last 4 bytes");
        let partitions = partition_palettes(&influences, 3);
        assert_eq!(partitions.len(), 2, "a 3-bone budget splits the two 3-bone triangles");
        let bones = pack_bone_vertices(&influences, &partitions).unwrap();
        assert_eq!(bones.len(), 6 * BONE_VERTEX_STRIDE);
        let mut palette = Vec::new();
        for partition in &partitions {
            assert!(palette_column_major(&partition.palette, &matrices, &mut palette));
            for vertex in partition.first_triangle * 3..(partition.first_triangle + partition.triangle_count) * 3 {
                let p = positions[vertex];
                let (local, weights) = (&bones[vertex * 8..vertex * 8 + 4], &bones[vertex * 8 + 4..vertex * 8 + 8]);
                let (mut gpu, mut total) = ([0.0f32; 3], 0.0f32);
                for slot in 0..4 {
                    let w = weights[slot] as f32;
                    if w == 0.0 { continue; }
                    let m = &palette[local[slot] as usize * 16..local[slot] as usize * 16 + 16];
                    for row in 0..3 {
                        gpu[row] += (m[row] * p[0] + m[4 + row] * p[1] + m[8 + row] * p[2] + m[12 + row]) * w;
                    }
                    total += w;
                }
                let (mut cpu, mut cpu_total) = ([0.0f32; 3], 0.0f32);
                for slot in 0..4 {
                    let w = influences[vertex].weights[slot] as f32;
                    if w == 0.0 { continue; }
                    let q = matrices[influences[vertex].bone_indices[slot] as usize].transform_point(p);
                    for axis in 0..3 { cpu[axis] += q[axis] * w; }
                    cpu_total += w;
                }
                for axis in 0..3 {
                    assert!((gpu[axis] / total - cpu[axis] / cpu_total).abs() < 1e-4, "vertex {vertex} axis {axis}");
                }
            }
        }
        assert!(pack_bind_vertices(&positions[..5], &render).is_none());
        assert!(pack_bone_vertices(&influences[..3], &partitions).is_none());
    }
}
