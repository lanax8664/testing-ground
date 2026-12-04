//! ACT1 GPU skin palette partitioning and GLES 2.0 vertex shader source.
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
}
