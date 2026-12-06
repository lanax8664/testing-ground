//! `--gore`: what a part gone from a body needs besides the body itself (NVForever
//! docs/spec-notes/dismemberment.md): every body part data (BPTD: which parts can be
//! severed or exploded, the odds, where the gore starts, the limb replacement model, the
//! debris and its counts) and every debris list (DEBR) as `combat/body_parts.jsonl` and
//! `combat/debris.jsonl` (the rules read them there), and the models those name, each cut
//! into its pieces (a shape each, about its own centre) as `actors/gore_pieces.txt`:
//! `<model path> <cooked model> <centre x y z> <half x y z>` a line a piece. Which BPTD an
//! actor has is `actors/gore_map.txt` (written by the actor cook).

use crate::Out;
use fnv_combat::CombatForms;
use nvv_cooked::actors::{self as fmt, ActorBatch, ModelFile};
use nvv_mesh::Alpha;
use std::collections::{BTreeSet, HashMap};

/// Cooks the gore data; returns a summary.
pub fn cook(lo: &fnv_esm::LoadOrder, forms: &CombatForms, out: &mut Out) -> String {
    let cdir = out.dir.join("combat");
    std::fs::create_dir_all(&cdir).expect("combat dir");
    let lines = |m: Vec<(u32, String)>| m.into_iter().map(|(id, j)| format!("{id:08X} {j}\n")).collect::<String>();
    let mut parts: Vec<(u32, String)> = forms.body_parts.iter().map(|(id, b)| (id.0, serde_json::to_string(b).expect("body part data"))).collect();
    parts.sort();
    std::fs::write(cdir.join("body_parts.jsonl"), lines(parts)).expect("body_parts.jsonl");
    let mut debris: Vec<(u32, String)> = forms.debris.iter().map(|(id, d)| (id.0, serde_json::to_string(d).expect("debris"))).collect();
    debris.sort();
    std::fs::write(cdir.join("debris.jsonl"), lines(debris)).expect("debris.jsonl");
    // The models named: limb replacements and debris.
    let mut paths: BTreeSet<String> = BTreeSet::new();
    for b in forms.body_parts.values() {
        for p in &b.parts {
            if let Some(m) = p.limb_replacement_model.as_deref().filter(|m| !m.trim().is_empty()) {
                paths.insert(m.trim().to_ascii_lowercase().replace('/', "\\"));
            }
        }
    }
    for d in forms.debris.values() {
        for m in d {
            if !m.model.trim().is_empty() {
                paths.insert(m.model.trim().to_ascii_lowercase().replace('/', "\\"));
            }
        }
    }
    let mut text = String::new();
    let (mut models, mut pieces, mut missing) = (0, 0, 0);
    for path in &paths {
        match cook_pieces(out, path) {
            Ok(ps) => {
                models += 1;
                for (nvm, c, h) in ps {
                    text += &format!("{path} {nvm} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3}\n", c[0], c[1], c[2], h[0], h[1], h[2]);
                    pieces += 1;
                }
            }
            Err(e) => {
                eprintln!("gore model {path}: {e}");
                missing += 1;
            }
        }
    }
    std::fs::create_dir_all(out.dir.join(fmt::ACTOR_DIR)).expect("actors dir");
    std::fs::write(out.dir.join(fmt::ACTOR_DIR).join("gore_pieces.txt"), &text).expect("gore_pieces.txt");
    // The blood decal: the flesh set's texture of `textures\decals\` (four marks in a 2 x 2 grid,
    // NVForever impact-decals.md), cooked as a texture; `actors/decals.txt`: `blood <texture>`.
    let bs = char::from(92);
    let list = out.vfs.list(&format!("textures{bs}decals{bs}"));
    eprintln!("decal textures: {}", list.iter().map(|p| p.rsplit(bs).next().unwrap_or(p).to_string()).collect::<Vec<_>>().join(" "));
    let pick = list.iter().find(|p| p.contains("flesh") && !p.ends_with("_n.dds")).or_else(|| list.iter().find(|p| p.contains("blood") && !p.ends_with("_n.dds"))).cloned();
    let blood = pick.as_deref().and_then(|p| out.texture(p));
    std::fs::write(out.dir.join(fmt::ACTOR_DIR).join("decals.txt"), blood.as_ref().map_or(String::new(), |n| format!("blood {n}{}", char::from(10)))).expect("decals.txt");
    // The sounds of the explosions the parts name (LimbExplosion and kin, EXPL DATA: sound 1 at
    // byte 16, sound 2 at byte 36): `actors/limb_sounds.txt`, `<EXPL> <min> <max> <files,...>`.
    let listing = out.vfs.list(&format!("sound{bs}fx{bs}"));
    let mut cache = HashMap::new();
    let mut expl: BTreeSet<u32> = BTreeSet::new();
    for b in forms.body_parts.values() {
        for p in &b.parts {
            expl.extend(p.explodable_explosion.map(|f| f.0));
            expl.extend(p.severable_explosion.map(|f| f.0));
        }
    }
    let mut snd = String::new();
    for e in &expl {
        let Some((pi, rec)) = fnv_world::fields::winner(lo, *e) else { continue };
        let Ok(subs) = rec.subrecords() else { continue };
        let Some(data) = subs.iter().find(|s| &s.sig == b"DATA") else { continue };
        let at = |o: usize| data.data.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).filter(|&v| v != 0);
        let line = [16usize, 36].iter().filter_map(|&o| at(o)).filter_map(|f| fnv_world::fields::global(lo, pi, f)).find_map(|s| crate::sound_files(lo, out, s, &mut cache, &listing));
        if let Some(l) = line {
            snd += &format!("{e:08X} {l}{}", char::from(10));
        }
    }
    std::fs::write(out.dir.join(fmt::ACTOR_DIR).join("limb_sounds.txt"), &snd).expect("limb_sounds.txt");
    format!("gore: {} body part sets, {} debris lists, {models} models cut into {pieces} pieces ({missing} missing); blood decal {}, {} limb explosion sounds", forms.body_parts.len(), forms.debris.len(), pick.as_deref().unwrap_or("none"), snd.lines().count())
}

/// A model's pieces: one cooked one-bone model for each of its shapes, its vertices about
/// the shape's own centre, with that centre (in the model's space) and its half sizes.
fn cook_pieces(out: &mut Out, path: &str) -> Result<Vec<(String, [f32; 3], [f32; 3])>, String> {
    let full = if path.starts_with("meshes\\") { path.to_string() } else { format!("meshes\\{path}") };
    let bytes = out.vfs.read(&full).ok_or_else(|| format!("missing {full}"))?;
    let model = nvv_mesh::extract(&bytes, &out.schema).map_err(|e| e.to_string())?;
    let mut done = Vec::new();
    let mut groups: HashMap<usize, ()> = HashMap::new();
    for (k, p) in model.parts.iter().enumerate() {
        if p.positions.is_empty() || p.indices.len() < 3 || groups.insert(k, ()).is_some() {
            continue;
        }
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for v in &p.positions {
            for c in 0..3 {
                lo[c] = lo[c].min(v[c]);
                hi[c] = hi[c].max(v[c]);
            }
        }
        let centre = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (lo[2] + hi[2]) * 0.5];
        let half = [((hi[0] - lo[0]) * 0.5).max(0.5), ((hi[1] - lo[1]) * 0.5).max(0.5), ((hi[2] - lo[2]) * 0.5).max(0.5)];
        let mut file = ModelFile { palette: vec![0], min: [-half[0], -half[1], -half[2]], max: half, ..Default::default() };
        let tex = match p.texture.as_deref().and_then(|t| out.texture(t)) {
            Some(name) => {
                file.textures.push(name);
                0
            }
            None => u16::MAX,
        };
        let (alpha, aref) = match p.alpha.unwrap_or(Alpha::Opaque) {
            Alpha::Opaque => (0, 0),
            Alpha::Test(t) => (1, t),
            Alpha::Blend => (2, 0),
            Alpha::Add => (4, 0),
        };
        let mut b = ActorBatch { texture: tex, alpha, alpha_ref: aref, vertices: Vec::new(), indices: Vec::new() };
        for (v, pos) in p.positions.iter().enumerate() {
            let at = [pos[0] - centre[0], pos[1] - centre[1], pos[2] - centre[2]];
            let nrm = p.normals.get(v).copied().unwrap_or([0.0, 0.0, 1.0]);
            let uv = p.uvs.get(v).copied().unwrap_or([0.0, 0.0]);
            let c = p.colors.get(v).copied().unwrap_or([255; 4]);
            fmt::pack_vertex(&mut b.vertices, at, nrm, uv, c, [0; 4], [1.0, 0.0, 0.0, 0.0]);
        }
        if p.positions.len() > u16::MAX as usize {
            continue;
        }
        b.indices = p.indices.iter().map(|&i| i as u16).collect();
        file.batches.push(b);
        let name = format!("{}.nvm", crate::short_hash(&format!("gore|{full}|{k}")));
        out.write("models", &name, &file.to_packed());
        done.push((name, centre, half));
    }
    if done.is_empty() {
        return Err(format!("{full}: nothing to draw"));
    }
    Ok(done)
}
