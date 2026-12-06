//! Prints a cooked actor model's textures and batches (`actors/models/<name>.nvm`), and
//! whether each texture is in the cooked folder: which parts a model kept, and whether
//! their pictures are there.
//!
//! Usage: cargo run -p nvv-cooked --example model_info -- <cooked dir> <model file name>

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = std::path::Path::new(&args[1]);
    let bytes = std::fs::read(dir.join("actors").join("models").join(&args[2])).expect("model");
    let m = nvv_cooked::actors::ModelFile::from_bytes(&bytes).expect("model reads");
    println!("bounds {:?} .. {:?}, palette {} bones", m.min, m.max, m.palette.len());
    for (k, t) in m.textures.iter().enumerate() {
        let there = nvv_cooked::texture_path(dir, t).exists();
        println!("texture {k}: {t} ({})", if there { "cooked" } else { "MISSING" });
    }
    for (k, b) in m.batches.iter().enumerate() {
        println!(
            "batch {k}: texture {} alpha {} ref {}, {} vertices, {} triangles",
            b.texture,
            b.alpha,
            b.alpha_ref,
            b.vertices.len() / nvv_cooked::actors::VERTEX_BYTES,
            b.indices.len() / 3
        );
        // The batch's bounds (positions are the first three floats of each vertex).
        let n = b.vertices.len() / nvv_cooked::actors::VERTEX_BYTES;
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for v in 0..n {
            for c in 0..3 {
                let o = v * nvv_cooked::actors::VERTEX_BYTES + c * 4;
                let x = f32::from_le_bytes(b.vertices[o..o + 4].try_into().unwrap());
                lo[c] = lo[c].min(x);
                hi[c] = hi[c].max(x);
            }
        }
        println!("    bounds {lo:.1?} .. {hi:.1?}");
        // Mean vertex colour and the slots used (colour at byte 24, slots at 28).
        let mut sum = [0u64; 4];
        let mut slots = std::collections::BTreeSet::new();
        for v in 0..n {
            let o = v * nvv_cooked::actors::VERTEX_BYTES;
            for c in 0..4 {
                sum[c] += b.vertices[o + 24 + c] as u64;
            }
            for c in 0..4 {
                if b.vertices[o + 32 + c] > 0 {
                    slots.insert(b.vertices[o + 28 + c]);
                }
            }
        }
        // UVs (bytes 16..24): their range, and those of the upper outer vertices (shoulders).
        let (mut ulo, mut uhi) = ([f32::MAX; 2], [f32::MIN; 2]);
        let mut shoulder = Vec::new();
        for v in 0..n {
            let o = v * nvv_cooked::actors::VERTEX_BYTES;
            let f = |k: usize| f32::from_le_bytes(b.vertices[o + k..o + k + 4].try_into().unwrap());
            let uv = [f(16), f(20)];
            for c in 0..2 {
                ulo[c] = ulo[c].min(uv[c]);
                uhi[c] = uhi[c].max(uv[c]);
            }
            if f(0).abs() > 22.0 && f(8) > 95.0 {
                shoulder.push(uv);
            }
            if std::env::var("NVV_UV_DARK").is_ok() && (0.35..0.65).contains(&uv[0]) && (uv[1] < 0.18 || uv[1] > 0.76) {
                println!("    dark uv {:.2},{:.2} at {:.1},{:.1},{:.1}", uv[0], uv[1], f(0), f(4), f(8));
            }
        }
        println!("    uv {ulo:.2?} .. {uhi:.2?}; shoulders {:?}", shoulder.iter().step_by(6).take(12).map(|u| format!("{:.2},{:.2}", u[0], u[1])).collect::<Vec<_>>());
        let n = n.max(1) as u64;
        println!("    colour {:?}, slots {:?}", sum.map(|s| s / n), slots);
        // NVV_FRONT=x0,x1,z0,z1: this batch's vertices in that box, each with the nearest
        // (in x, z) vertex of every other batch and the y of both (which is in front).
        if let Some(bx) = std::env::var("NVV_FRONT").ok().map(|s| s.split(',').filter_map(|v| v.parse::<f32>().ok()).collect::<Vec<_>>()).filter(|v| v.len() == 4) {
            let pos = |bb: &nvv_cooked::actors::ActorBatch, v: usize| {
                let o = v * nvv_cooked::actors::VERTEX_BYTES;
                let f = |k: usize| f32::from_le_bytes(bb.vertices[o + k..o + k + 4].try_into().unwrap());
                [f(0), f(4), f(8), f(16), f(20)]
            };
            let mut shown = 0;
            for v in 0..b.vertices.len() / nvv_cooked::actors::VERTEX_BYTES {
                let p = pos(b, v);
                if !(bx[0]..bx[1]).contains(&p[0]) || !(bx[2]..bx[3]).contains(&p[2]) || shown >= 12 {
                    continue;
                }
                shown += 1;
                let mut line = format!("    at x {:.1} z {:.1}: y {:.2} uv {:.2},{:.2}", p[0], p[2], p[1], p[3], p[4]);
                for (j, o) in m.batches.iter().enumerate().filter(|(j, _)| *j != k) {
                    let best = (0..o.vertices.len() / nvv_cooked::actors::VERTEX_BYTES)
                        .map(|w| pos(o, w))
                        .min_by(|a, c| ((a[0] - p[0]).powi(2) + (a[2] - p[2]).powi(2)).total_cmp(&((c[0] - p[0]).powi(2) + (c[2] - p[2]).powi(2))));
                    if let Some(q) = best {
                        line += &format!("; batch {j} at x {:.1} z {:.1}: y {:.2}", q[0], q[2], q[1]);
                    }
                }
                println!("{line}");
            }
        }
    }
}
