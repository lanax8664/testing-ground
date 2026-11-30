//! Minimal glTF 2.0 binary (GLB) writer for inspection.

use std::fs;
use std::path::Path;
use vpak::Pak;

pub fn write_glb(pak_bytes: &[u8], path: &Path) -> Result<(), String> {
    let pak = Pak::parse(pak_bytes).map_err(|e| e.to_string())?;

    // Very small GLB: one buffer with positions (dequantised float3) + indices.
    // For brevity we emit a single merged mesh of the first few chunks.
    let scale = 0.0142875f32; // game units → metres
    let mut positions: Vec<f32> = Vec::new();
    let mut colors: Vec<u8> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut base = 0u32;

    for ch in pak.chunks.iter().take(64) {
        for v in 0..ch.vertex_count {
            let off = (ch.first_vertex + v) as usize * 16;
            if off + 16 > pak.vertices.len() {
                break;
            }
            let qx = i16::from_le_bytes([pak.vertices[off], pak.vertices[off + 1]]);
            let qy = i16::from_le_bytes([pak.vertices[off + 2], pak.vertices[off + 3]]);
            let qz = i16::from_le_bytes([pak.vertices[off + 4], pak.vertices[off + 5]]);
            // Z-up → Y-up: (x, z, -y)
            let x = (ch.quant_origin[0] + qx as f32 * ch.quant_scale) * scale;
            let y = (ch.quant_origin[2] + qz as f32 * ch.quant_scale) * scale;
            let z = -(ch.quant_origin[1] + qy as f32 * ch.quant_scale) * scale;
            positions.push(x);
            positions.push(y);
            positions.push(z);
            colors.extend_from_slice(&pak.vertices[off + 12..off + 16]);
        }
        for i in 0..ch.index_count {
            let ioff = (ch.first_index + i) as usize * 2;
            if ioff + 2 > pak.indices.len() {
                break;
            }
            let idx = u16::from_le_bytes([pak.indices[ioff], pak.indices[ioff + 1]]) as u32;
            indices.push(base + idx);
        }
        base += ch.vertex_count;
    }

    // Build JSON + BIN chunk
    let pos_bytes: Vec<u8> = positions.iter().flat_map(|f| f.to_bits().to_le_bytes()).collect();
    let idx_bytes: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
    let mut bin = pos_bytes.clone();
    let idx_offset = bin.len();
    bin.extend_from_slice(&idx_bytes);

    let nverts = positions.len() / 3;
    let nidx = indices.len();
    let json = format!(
        r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":{nverts},"type":"VEC3","max":[100,100,100],"min":[-100,-100,-100]}},{{"bufferView":1,"componentType":5125,"count":{nidx},"type":"SCALAR"}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":{}}},{{"buffer":0,"byteOffset":{idx_offset},"byteLength":{}}}],"buffers":[{{"byteLength":{}}}]}}"#,
        pos_bytes.len(),
        idx_bytes.len(),
        bin.len()
    );
    let mut json_bytes = json.into_bytes();
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }

    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    // JSON chunk
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    // BIN chunk
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);

    fs::write(path, out).map_err(|e| e.to_string())?;
    Ok(())
}
