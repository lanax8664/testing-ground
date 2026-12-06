//! Cooking: exterior cells baked into `nvv_cooked` files, with their textures cut down to fit
//! the Vita. Runs on the PC over the user's own game files; the output stays on their devices.

pub mod game_profile;
pub mod collision;

use nvv_cooked::{pack_vertex, AlphaKind, Batch, CookedCell, Tier};
use nvv_esm::typed::Placement;
use nvv_esm::{SceneCell, Store};
use nvv_mesh::{Alpha, Model, Part};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Objects whose bounding radius (scaled) is below this many units are drawn only up close.
pub const SMALL_RADIUS: f32 = 150.0;
/// Objects up to this radius are drawn to a middle distance.
pub const MEDIUM_RADIUS: f32 = 500.0;
/// Batches are grouped per square of this many units inside a cell, so the frustum and the
/// distance limits cull a part of a cell instead of all of it.
pub const CHUNK: f32 = 1024.0;
/// Vertices per batch at most (a single larger part keeps its own batch): smaller uploads let
/// the Vita stream cells within its per-frame upload budget (one 1.5 MiB batch took 20 ms).
pub const MAX_BATCH_VERTICES: usize = 16384;

/// The game's archives, lowest precedence first (same order as the runtime), and, for a
/// mod profile's cook, the Data folder's loose files over them.
pub struct Vfs {
    archives: Vec<fnv_bsa::Archive>,
    /// The Data folder when its loose files count (`NVV_LOOSE_DATA=1`, set by `nvv-cooker
    /// --mods`): as in the game, a loose file wins over every archive. A vanilla cook leaves
    /// them out so that a copy holding other mods' loose files still cooks the plain game.
    loose: Option<std::path::PathBuf>,
}

/// Whether this cook reads the Data folder's loose files (a mod profile's cook).
pub fn loose_data() -> bool {
    std::env::var("NVV_LOOSE_DATA").is_ok_and(|v| v == "1")
}

impl Vfs {
    pub fn open(data_dir: &Path, plugins: &[&str]) -> Vfs {
        let mut names: Vec<String> = ["Fallout - Textures.bsa", "Fallout - Textures2.bsa", "Fallout - Meshes.bsa", "Fallout - Misc.bsa", "Update.bsa"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        for p in plugins.iter().skip(1) {
            let stem = p.rsplit_once('.').map_or(*p, |(s, _)| s);
            names.push(format!("{stem} - Main.bsa"));
            // A mod's own archive is often named after its plugin alone (`MyMod.bsa`).
            names.push(format!("{stem}.bsa"));
        }
        // Sound archives last: they hold only `sound\`, nothing else to shadow.
        names.push("Fallout - Sound.bsa".to_string());
        for p in plugins.iter().skip(1) {
            let stem = p.rsplit_once('.').map_or(*p, |(s, _)| s);
            names.push(format!("{stem} - Sounds.bsa"));
        }
        let loose = loose_data().then(|| data_dir.to_path_buf());
        Vfs { archives: names.iter().filter_map(|n| fnv_bsa::Archive::open(data_dir.join(n)).ok()).collect(), loose }
    }

    /// A loose file under the Data folder (`meshes\x.nif`), when this cook reads them.
    fn loose_file(&self, path: &str) -> Option<std::path::PathBuf> {
        let d = self.loose.as_ref()?;
        let f = d.join(path.replace('\\', "/"));
        f.is_file().then_some(f)
    }

    /// The loose files under `prefix` (lower case, `\` separated, as the archives name them).
    fn loose_list(&self, prefix: &str) -> Vec<String> {
        let Some(d) = self.loose.as_ref() else { return Vec::new() };
        let (dir, _) = prefix.rsplit_once('\\').unwrap_or(("", prefix));
        let mut out = Vec::new();
        let mut stack = vec![d.join(dir.replace('\\', "/"))];
        while let Some(at) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&at) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if let Ok(rel) = p.strip_prefix(d) {
                    let name = rel.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
                    if name.starts_with(prefix) {
                        out.push(name);
                    }
                }
            }
        }
        out
    }

    /// Archive paths (lower case) starting with `prefix`, every archive, sorted, no repeats.
    pub fn list(&self, prefix: &str) -> Vec<String> {
        let prefix = prefix.to_ascii_lowercase();
        let mut out: Vec<String> = self.archives.iter().flat_map(|a| a.entries().map(|e| e.path().to_ascii_lowercase()).filter(|p| p.starts_with(&prefix)).collect::<Vec<_>>()).collect();
        out.extend(self.loose_list(&prefix));
        out.sort();
        out.dedup();
        out
    }

    pub fn read(&mut self, path: &str) -> Option<Vec<u8>> {
        if let Some(f) = self.loose_file(path) {
            if let Ok(b) = std::fs::read(f) {
                return Some(b);
            }
        }
        for a in self.archives.iter_mut().rev() {
            if let Some((fi, i)) = a.find(path) {
                let rec = a.folders[fi].files[i].clone();
                return a.extract(&rec).ok();
            }
        }
        None
    }
}

#[derive(Default, Debug, Clone)]
pub struct CookStats {
    /// Editor marker models left out, with how many references used each.
    pub markers_skipped: std::collections::BTreeMap<String, usize>,
    pub cells: usize,
    pub instances: usize,
    pub models: usize,
    pub models_failed: usize,
    /// SpeedTree references without a usable billboard (no BNAM or no texture).
    pub speedtrees_skipped: usize,
    /// SpeedTree references drawn as crossed billboard quads.
    pub tree_billboards: usize,
    /// Jointed clutter drawn in the pose its reference stores (`XRGD`: skeletons).
    pub posed_clutter: usize,
    /// Loose objects left out of the bake (`nvv_cooked::loose`: drawn, taken and held at
    /// run time from `actors/loose.txt`).
    pub loose_left_out: usize,
    pub out_of_range_instances: usize,
    pub batches: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub cell_bytes: usize,
    pub textures: usize,
    pub textures_missing: usize,
    pub texture_bytes_in: usize,
    pub texture_bytes_out: usize,
}

pub struct Cooker<'a> {
    pub store: &'a Store,
    pub vfs: Vfs,
    pub schema: fnv_nif::schema::Schema,
    pub out: PathBuf,
    pub skip_mips: u32,
    models: HashMap<String, Option<Rc<Model>>>,
    /// TREE base → its billboard as a two-quad model.
    trees: HashMap<u32, Option<Rc<Model>>>,
    /// Source texture path → cooked file name (None when it could not be read).
    textures: HashMap<String, Option<String>>,
    /// Per worldspace, its persistent references by the grid cell they stand in.
    persistent: HashMap<u32, HashMap<(i32, i32), Vec<Placement>>>,
    /// Model path → its static collision triangles (model space).
    collision_models: HashMap<String, Option<Rc<collision::ModelTris>>>,
    /// Model path → how its collision counts for loose objects (`nvv_cooked::loose`).
    body_counts: HashMap<String, nvv_cooked::loose::Bodies>,
    /// References drawn on their own because they move in place (`actors/objects.txt`,
    /// `nvv-actors --objects`): doors that open where they stand, activators scripts
    /// animate. Their look and collision stay out of the cells' bake.
    pub animated: std::collections::HashSet<u32>,
    /// References scripts disable or enable (`actors/script_toggled.txt`): drawn as loose
    /// objects, out of the bake (`Cooker::is_toggled`).
    pub script_toggled: nvv_cooked::loose::ScriptToggled,
    pub collision_stats: collision::CollisionStats,
    pub stats: CookStats,
}

/// Editor marker meshes the game never shows (XMarker, XMarkerHeading, COCMarkerHeading,
/// door and travel markers): files named `marker*.nif` at the top of `meshes\` or anywhere in
/// a `markers\` folder [observed: Doc Mitchell's house drew its arrival marker's box].
pub fn is_marker_model(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    let file = p.rsplit('\\').next().unwrap_or(&p);
    (p.matches('\\').count() == 1 && file.starts_with("marker")) || p.contains(r"\markers\")
}

/// Writes a file, making its folder first.
fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)
}

/// FNV-1a 64 of a path: the cooked texture's file name.
pub fn hash_name(path: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}.dds")
}

/// A DDS without its `skip` largest levels (header sizes and mip count patched).
pub fn strip_mips(bytes: &[u8], skip: u32) -> Option<Vec<u8>> {
    let h = fnv_dds::DdsHeader::parse(bytes).ok()?;
    let format = h.format().ok()?;
    let levels = h.levels();
    let skip = skip.min(levels.saturating_sub(1));
    if skip == 0 || h.is_cubemap() || format.block_bytes().is_none() {
        return Some(bytes.to_vec());
    }
    let mut offset = h.data_offset();
    for l in 0..skip {
        let (w, hh) = h.level_dims(l);
        offset += format.level_size(w, hh);
    }
    let (w, hh) = h.level_dims(skip);
    let mut out = bytes[..h.data_offset()].to_vec();
    out[12..16].copy_from_slice(&hh.to_le_bytes());
    out[16..20].copy_from_slice(&w.to_le_bytes());
    out[20..24].copy_from_slice(&(format.level_size(w, hh) as u32).to_le_bytes());
    out[28..32].copy_from_slice(&(levels - skip).to_le_bytes());
    out.extend_from_slice(bytes.get(offset..)?);
    Some(out)
}

struct Builder {
    cell: u8,
    texture: u16,
    alpha: AlphaKind,
    alpha_ref: u8,
    tier: Tier,
    vertices: Vec<u8>,
    indices: Vec<u16>,
    min: [f32; 3],
    max: [f32; 3],
}

impl Builder {
    fn count(&self) -> usize {
        self.vertices.len() / nvv_cooked::VERTEX_BYTES
    }

    /// Triangle order for the post-transform vertex cache, then vertices in first-use order
    /// (meshoptimizer). The picture does not change; the GPU transforms and fetches less.
    fn optimize(&mut self) {
        let n = self.count();
        if n == 0 || self.indices.is_empty() {
            return;
        }
        let idx: Vec<u32> = self.indices.iter().map(|&i| i as u32).collect();
        let idx = meshopt::optimize_vertex_cache(&idx, n);
        // Vertices in first-use order (meshopt-rs 0.4's fetch remap is shortened to the unique
        // count, so it cannot be indexed by old vertex: done here instead).
        let vb = nvv_cooked::VERTEX_BYTES;
        let mut remap = vec![u32::MAX; n];
        let mut vertices = Vec::with_capacity(self.vertices.len());
        let mut next = 0u32;
        let indices: Vec<u16> = idx
            .iter()
            .map(|&old| {
                let slot = &mut remap[old as usize];
                if *slot == u32::MAX {
                    *slot = next;
                    next += 1;
                    let o = old as usize * vb;
                    vertices.extend_from_slice(&self.vertices[o..o + vb]);
                }
                *slot as u16
            })
            .collect();
        self.vertices = vertices; // unreferenced vertices are dropped
        self.indices = indices;
    }
    fn finish(mut self) -> Batch {
        self.optimize();
        let c = [(self.min[0] + self.max[0]) * 0.5, (self.min[1] + self.max[1]) * 0.5, (self.min[2] + self.max[2]) * 0.5];
        let r = ((self.max[0] - self.min[0]).powi(2) + (self.max[1] - self.min[1]).powi(2) + (self.max[2] - self.min[2]).powi(2)).sqrt() * 0.5;
        Batch {
            texture: self.texture,
            alpha: self.alpha,
            alpha_ref: self.alpha_ref,
            tier: self.tier,
            cell: self.cell,
            center: c,
            radius: r,
            vertices: self.vertices,
            indices: self.indices,
        }
    }
}

/// (chunk, texture, alpha, alpha ref, tier)
type Key = (u8, u16, AlphaKind, u8, Tier);

/// Groups parts by (texture, alpha, tier) into batches of at most 65,535 vertices.
#[derive(Default)]
struct Batches {
    open: HashMap<Key, Builder>,
    done: Vec<Batch>,
}

impl Batches {
    #[allow(clippy::too_many_arguments)]
    fn add(&mut self, key: Key, n: usize, mut vertex: impl FnMut(usize) -> ([f32; 3], [f32; 3], [f32; 2], [u8; 4]), indices: &[u32]) {
        if n > u16::MAX as usize {
            return; // a single part this large does not exist in the base game's scenery
        }
        let full = self.open.get(&key).is_some_and(|b| b.count() > 0 && b.count() + n > MAX_BATCH_VERTICES);
        if full {
            let b = self.open.remove(&key).unwrap();
            self.done.push(b.finish());
        }
        let b = self.open.entry(key).or_insert_with(|| Builder {
            cell: key.0,
            texture: key.1,
            alpha: key.2,
            alpha_ref: key.3,
            tier: key.4,
            vertices: Vec::new(),
            indices: Vec::new(),
            min: [f32::MAX; 3],
            max: [f32::MIN; 3],
        });
        let base = b.count() as u16;
        for i in 0..n {
            let (p, nrm, uv, c) = vertex(i);
            for k in 0..3 {
                b.min[k] = b.min[k].min(p[k]);
                b.max[k] = b.max[k].max(p[k]);
            }
            pack_vertex(&mut b.vertices, p, nrm, uv, c);
        }
        b.indices.extend(indices.iter().map(|&i| base + i as u16));
    }

    fn finish(mut self) -> Vec<Batch> {
        let mut keys: Vec<Key> = self.open.keys().copied().collect();
        keys.sort();
        for k in keys {
            let b = self.open.remove(&k).unwrap();
            self.done.push(b.finish());
        }
        // Draw order inside a cell: terrain bases, layers, then objects; stable by key.
        self.done.sort_by_key(|b| (b.tier as u8, b.alpha as u8, b.texture));
        self.done
    }
}

/// Chunk index (0..16) of a cell-local point (origin at the cell centre).
fn chunk_of(local: [f32; 2]) -> u8 {
    let per_side = (4096.0 / CHUNK) as i32;
    let cx = (((local[0] + 2048.0) / CHUNK).floor() as i32).clamp(0, per_side - 1);
    let cy = (((local[1] + 2048.0) / CHUNK).floor() as i32).clamp(0, per_side - 1);
    (cy * per_side + cx) as u8
}

fn alpha_key(a: Option<Alpha>) -> (AlphaKind, u8) {
    match a.unwrap_or(Alpha::Opaque) {
        Alpha::Opaque => (AlphaKind::Opaque, 0),
        Alpha::Test(t) => (AlphaKind::Test, t),
        Alpha::Blend => (AlphaKind::Blend, 0),
        Alpha::Add => (AlphaKind::Add, 0),
    }
}

fn ltex_diffuse(store: &Store, ltex: u32) -> Option<String> {
    if ltex == 0 {
        return None;
    }
    let rec = store.get(ltex).ok().flatten()?;
    let txst = nvv_esm::typed::ltex_texture_set(&rec, &store.remapper(rec.plugin))?;
    let set = store.get(txst).ok().flatten()?;
    nvv_esm::typed::texture_set_diffuse(&set)
}

impl<'a> Cooker<'a> {
    pub fn new(store: &'a Store, vfs: Vfs, schema: fnv_nif::schema::Schema, out: PathBuf, skip_mips: u32) -> Cooker<'a> {
        Cooker {
            store,
            vfs,
            schema,
            skip_mips,
            models: HashMap::new(),
            trees: HashMap::new(),
            textures: HashMap::new(),
            persistent: HashMap::new(),
            collision_models: HashMap::new(),
            body_counts: HashMap::new(),
            animated: std::fs::read_to_string(out.join(nvv_cooked::actors::ACTOR_DIR).join("objects.txt")).map(|t| nvv_cooked::objects::Objects::refs(&t)).unwrap_or_default(),
            script_toggled: nvv_cooked::loose::ScriptToggled::load(&out),
            out,
            collision_stats: Default::default(),
            stats: CookStats::default(),
        }
    }

    /// Cooked file name of a texture, cooking it the first time.
    fn texture(&mut self, path: &str) -> Option<String> {
        self.texture_skip(path, self.skip_mips)
    }

    fn texture_skip(&mut self, path: &str, skip: u32) -> Option<String> {
        if let Some(known) = self.textures.get(path) {
            return known.clone();
        }
        let name = self.vfs.read(path).and_then(|bytes| {
            let out = strip_mips(&bytes, skip)?;
            let name = hash_name(path);
            let path = nvv_cooked::texture_path(&self.out, &name);
            std::fs::create_dir_all(path.parent()?).ok()?;
            std::fs::write(path, &out).ok()?;
            self.stats.texture_bytes_in += bytes.len();
            self.stats.texture_bytes_out += out.len();
            Some(name)
        });
        if name.is_some() {
            self.stats.textures += 1;
        } else {
            self.stats.textures_missing += 1;
        }
        self.textures.insert(path.to_string(), name.clone());
        name
    }

    /// Reference `p`'s model in the pose the reference stores (`XRGD` "Ragdoll Bones"), as
    /// NVForever draws posed clutter (engine nvf-play `clutter_pose`, dead-on-spawn.md §5.1):
    /// for a placed MSTT, STAT, MISC or CONT whose model has collision bodies, entry k is the
    /// k-th body's node's transform under its parent (position, angles as a reference's;
    /// the file's root stands for the reference), one entry a body, or the first ones of
    /// more (a skeleton part with the whole skeleton's entries); the nodes without a body
    /// follow their parents. None (the file's own pose) when it does not fit. The cave's
    /// skeletons stood in the file's pose, upright with their arms out (2026-11-29).
    fn posed_model(&mut self, p: &Placement, path: &str) -> Option<Rc<Model>> {
        let base = self.store.get(p.base).ok().flatten()?;
        if !matches!(&base.header.sig, b"MSTT" | b"STAT" | b"MISC" | b"CONT") {
            return None;
        }
        // References are not in the store's index: their XRGD was kept as they were read.
        let xrgd = nvv_esm::typed::ragdoll_bones(p.form_id)?;
        // 28 bytes an entry: a byte, three of padding, six floats [documented: xEdit wbRagdoll].
        let f = |c: &[u8], i: usize| f32::from_le_bytes([c[4 + 4 * i], c[5 + 4 * i], c[6 + 4 * i], c[7 + 4 * i]]);
        let bones: Vec<([f32; 3], [f32; 3])> = xrgd.chunks_exact(28).map(|c| ([f(c, 0), f(c, 1), f(c, 2)], [f(c, 3), f(c, 4), f(c, 5)])).collect();
        if bones.is_empty() || !bones.iter().all(|(a, b)| a.iter().chain(b).all(|v| v.is_finite())) {
            return None;
        }
        let bytes = self.vfs.read(path)?;
        let file = fnv_nif::file::NifFile::parse(&bytes, Some(&self.schema)).ok()?;
        let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &self.schema);
        let bodies: Vec<Option<String>> = fnv_collide::nif::extract_collision(&file, &dec).objects.iter().map(|o| o.node_name.clone()).collect();
        if std::env::var("NVV_DEBUG_POSED").is_ok() && path.to_ascii_lowercase().contains("skeleton") {
            eprintln!("posing {:08X} {path}: {} entries, {} bodies", p.form_id, bones.len(), bodies.len());
        }
        // NVForever's `xrgd::matching`.
        let n = match (bones.len(), bodies.len()) {
            (_, 0) => return None,
            (e, b) if e == b => e,
            (e, b) if e > b && b >= 2 => b,
            _ => return None,
        };
        let names = nvv_mesh::node_names(&bytes, &self.schema).ok()?;
        let debug = std::env::var("NVV_DEBUG_POSED").is_ok();
        if debug {
            eprintln!("posed {:08X} {path}: {} entries, {} bodies {:?}", p.form_id, bones.len(), bodies.len(), bodies);
        }
        let mut pose = HashMap::new();
        for (body, (pos, ang)) in bodies.iter().zip(&bones[..n]) {
            let name = body.as_ref()?.to_ascii_lowercase();
            if !names.contains(&name) {
                if debug {
                    eprintln!("  refused: body node {name:?} not among the nodes {names:?}");
                }
                return None;
            }
            let r = ref_rotation(*ang);
            pose.insert(name, (*pos, [r[0][0], r[0][1], r[0][2], r[1][0], r[1][1], r[1][2], r[2][0], r[2][1], r[2][2]]));
        }
        nvv_mesh::extract_posed(&bytes, &self.schema, &pose).ok().map(Rc::new)
    }

    fn model(&mut self, path: &str) -> Option<Rc<Model>> {
        if !self.models.contains_key(path) {
            let m = self.vfs.read(path).and_then(|b| nvv_mesh::extract(&b, &self.schema).ok()).map(Rc::new);
            match &m {
                Some(_) => self.stats.models += 1,
                None => self.stats.models_failed += 1,
            }
            self.models.insert(path.to_string(), m);
        }
        self.models.get(path).and_then(|m| m.clone())
    }

    /// A SpeedTree as its billboard on two crossed upright quads, BNAM wide and high (× the
    /// reference's scale through its transform), foot at the origin, alpha-tested at 128.
    /// The game has no tree meshes in its archives; its billboards are side views of the trees
    /// (spec-notes/speedtree.md §6).
    fn tree_model(&mut self, base: u32, spt_path: &str) -> Option<Rc<Model>> {
        if let Some(known) = self.trees.get(&base) {
            return known.clone();
        }
        let size = self.store.get(base).ok().flatten().and_then(|r| nvv_esm::typed::tree_billboard_size(&r));
        let texture = nvv_esm::typed::tree_billboard_texture(spt_path);
        let model = match (size, texture) {
            (Some((w, h)), Some(tex)) if w > 0.0 && h > 0.0 => {
                let hw = w * 0.5;
                let mut part = Part { texture: Some(tex), alpha: Some(Alpha::Test(128)), ..Default::default() };
                for (a, b) in [([-hw, 0.0], [hw, 0.0]), ([0.0, -hw], [0.0, hw])] {
                    let base_i = part.positions.len() as u32;
                    for (xy, z, uv) in [(a, 0.0, [0.0, 1.0]), (b, 0.0, [1.0, 1.0]), (b, h, [1.0, 0.0]), (a, h, [0.0, 0.0])] {
                        part.positions.push([xy[0], xy[1], z]);
                        part.normals.push([0.0, 0.0, 1.0]); // lit like the ground under it
                        part.uvs.push(uv);
                        part.colors.push([255; 4]);
                    }
                    part.indices.extend_from_slice(&[base_i, base_i + 1, base_i + 2, base_i, base_i + 2, base_i + 3]);
                }
                Some(Rc::new(Model { parts: vec![part], min: [-hw, -hw, 0.0], max: [hw, hw, h] }))
            }
            _ => None,
        };
        self.trees.insert(base, model.clone());
        model
    }

    /// Bakes one decoded cell and writes `cells/<world>_<x>_<y>.nvc`.
    pub fn cook_cell(&mut self, world: u32, cell: &SceneCell) -> std::io::Result<()> {
        let grid = cell.grid.unwrap_or((0, 0));
        let heights = cell.land.as_ref().and_then(|l| l.heights.as_ref());
        let base_z = heights.map_or(0.0, |h| h.iter().copied().fold(f32::MAX, f32::min));
        let origin = [grid.0 as f32 * 4096.0 + 2048.0, grid.1 as f32 * 4096.0 + 2048.0, base_z];
        // The worldspace's persistent references standing in this cell (doors among them) live
        // in its persistent cell, not in the grid cell's own groups.
        let mut placements = cell.placements.clone();
        placements.extend(self.persistent_at(world, grid)?.iter().copied());
        let cooked = self.bake(world, grid, origin, cell.land.as_ref(), &placements);
        let bytes = cooked.to_packed()?;
        self.stats.cell_bytes += bytes.len();
        write_file(&nvv_cooked::cell_path(&self.out, nvv_cooked::EXTERIOR_DIR, world, grid), &bytes)
    }

    /// The persistent references of `world` standing in grid cell `grid`.
    pub fn persistent_at(&mut self, world: u32, grid: (i32, i32)) -> std::io::Result<&[Placement]> {
        if !self.persistent.contains_key(&world) {
            let mut by_grid: HashMap<(i32, i32), Vec<Placement>> = HashMap::new();
            for c in self.store.persistent_cells(world) {
                for p in self.store.load_scene_cell(c)?.placements {
                    let g = ((p.pos[0] / 4096.0).floor() as i32, (p.pos[1] / 4096.0).floor() as i32);
                    by_grid.entry(g).or_default().push(p);
                }
            }
            self.persistent.insert(world, by_grid);
        }
        Ok(self.persistent[&world].get(&grid).map_or(&[][..], |v| v.as_slice()))
    }

    /// Bakes landscape and placed objects around `origin` into a cooked cell.
    fn bake(&mut self, world: u32, grid: (i32, i32), origin: [f32; 3], land: Option<&nvv_esm::typed::Land>, placements: &[Placement]) -> CookedCell {
        self.bake_lit(world, grid, origin, land, placements, None)
    }

    /// [`Self::bake`], with `light` multiplied into the vertex colours when given.
    fn bake_lit(
        &mut self,
        world: u32,
        grid: (i32, i32),
        origin: [f32; 3],
        land: Option<&nvv_esm::typed::Land>,
        placements: &[Placement],
        light: Option<&LightBake>,
    ) -> CookedCell {
        let heights = land.and_then(|l| l.heights.as_ref());
        let mut texture_names: Vec<String> = Vec::new();
        let mut texture_index: HashMap<String, u16> = HashMap::new();
        let mut batches = Batches::default();
        let local = |p: [f32; 3]| [p[0] - origin[0], p[1] - origin[1], p[2] - origin[2]];

        // Resolves a source texture path to an index in this cell's table.
        let mut tex_slot = |cooker: &mut Self, path: &Option<String>| -> u16 {
            let Some(path) = path else { return nvv_cooked::NO_TEXTURE };
            let Some(name) = cooker.texture(path) else { return nvv_cooked::NO_TEXTURE };
            *texture_index.entry(name.clone()).or_insert_with(|| {
                texture_names.push(name);
                (texture_names.len() - 1) as u16
            })
        };

        // Terrain.
        if let Some(land) = land {
            let store = self.store;
            for part in nvv_mesh::terrain::cell_parts(land, grid, &|l| ltex_diffuse(store, l)) {
                let tex = tex_slot(self, &part.texture);
                let (alpha, aref) = alpha_key(part.alpha);
                let tier = if alpha == AlphaKind::Blend { Tier::TerrainLayer } else { Tier::TerrainBase };
                // A terrain part is one quadrant: its centre picks the chunk.
                let c = part.positions[part.positions.len() / 2];
                let chunk = chunk_of([c[0] - origin[0], c[1] - origin[1]]);
                batches.add((chunk, tex, alpha, aref, tier), part.positions.len(), |i| (local(part.positions[i]), part.normals[i], part.uvs[i], part.colors[i]), &part.indices);
            }
        }

        // Objects.
        for p in placements {
            // Shown and hidden by the game: drawn as a loose object (`nvv-actors --loose`);
            // moving in place: drawn as an animated object (`nvv-actors --objects`).
            if p.initially_disabled() || p.primitive || self.is_toggled(p) || self.animated.contains(&p.form_id) {
                continue;
            }
            let Some(path) = self.store.model_of(p.base).ok().flatten() else { continue };
            if is_marker_model(&path) {
                *self.stats.markers_skipped.entry(path).or_default() += 1;
                continue;
            }
            // A loose object is drawn on its own at run time (it can be taken or moved).
            if !path.ends_with(".spt") && self.is_loose(p, &path) {
                self.stats.loose_left_out += 1;
                continue;
            }
            let model = if path.ends_with(".spt") {
                match self.tree_model(p.base, &path) {
                    Some(m) => {
                        self.stats.tree_billboards += 1;
                        m
                    }
                    None => {
                        self.stats.speedtrees_skipped += 1;
                        continue;
                    }
                }
            } else if let Some(m) = self.posed_model(p, &path) {
                self.stats.posed_clutter += 1;
                m
            } else {
                let Some(model) = self.model(&path) else { continue };
                model
            };
            if model.parts.is_empty() {
                continue;
            }
            let radius = {
                let d = [model.max[0] - model.min[0], model.max[1] - model.min[1], model.max[2] - model.min[2]];
                (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() * 0.5 * p.scale.abs()
            };
            let tier = if radius < SMALL_RADIUS {
                Tier::Small
            } else if radius < MEDIUM_RADIUS {
                Tier::Medium
            } else {
                Tier::Large
            };
            let chunk = chunk_of([p.pos[0] - origin[0], p.pos[1] - origin[1]]);
            if !self.instance_fits(&model, p, origin) {
                self.stats.out_of_range_instances += 1;
                continue;
            }
            self.stats.instances += 1;
            for part in &model.parts {
                let tex = tex_slot(self, &part.texture);
                let (alpha, aref) = alpha_key(part.alpha);
                let xf = Xform::of(p);
                batches.add(
                    (chunk, tex, alpha, aref, tier),
                    part.positions.len(),
                    |i| {
                        let v = vertex_of(part, i, &xf, origin);
                        match light {
                            Some(l) => (v.0, v.1, v.2, l.lit([v.0[0] + origin[0], v.0[1] + origin[1], v.0[2] + origin[2]], v.1, v.3)),
                            None => v,
                        }
                    },
                    &part.indices,
                );
            }
        }

        let batches = batches.finish();
        self.stats.cells += 1;
        self.stats.batches += batches.len();
        self.stats.vertices += batches.iter().map(|b| b.vertex_count()).sum::<usize>();
        self.stats.triangles += batches.iter().map(|b| b.indices.len() / 3).sum::<usize>();
        CookedCell { world, grid, origin, textures: texture_names, heights: heights.map(|h| h.to_vec()), batches }
    }

    fn instance_fits(&self, model: &Model, p: &Placement, origin: [f32; 3]) -> bool {
        let xf = Xform::of(p);
        let corners = [model.min, model.max];
        (0..8).all(|k| {
            let c = [corners[k & 1][0], corners[(k >> 1) & 1][1], corners[(k >> 2) & 1][2]];
            let w = xf.point(c);
            nvv_cooked::fits([w[0] - origin[0], w[1] - origin[1], w[2] - origin[2]])
        })
    }

    pub fn prepare_dirs(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(self.out.join(nvv_cooked::EXTERIOR_DIR))?;
        std::fs::create_dir_all(self.out.join(nvv_cooked::DISTANT_DIR))?;
        std::fs::create_dir_all(self.out.join(nvv_cooked::TEXTURE_DIR))
    }

    /// Bakes the game's distant LOD for one square of 4 × 4 cells starting at cell (x, y) (x and
    /// y multiples of 4) into `lod/<world>_<x>_<y>.nvc`: the level-4 terrain chunk (one batch,
    /// normals computed, its own texture with one mip dropped) and the object block split by its
    /// segments, one batch per cell, alpha-tested at 128 (spec-notes/world.md §7). Returns false
    /// when the square has neither.
    pub fn cook_lod_square(&mut self, world: u32, world_name: &str, x: i32, y: i32) -> std::io::Result<bool> {
        let corner = [x as f32 * 4096.0, y as f32 * 4096.0];
        let side = nvv_cooked::LOD_CELLS as f32 * 4096.0;
        let mut texture_names: Vec<String> = Vec::new();
        let mut texture_index: HashMap<String, u16> = HashMap::new();
        let mut batches = Batches::default();
        let mut any = false;

        let terrain_path = format!("meshes\\landscape\\lod\\{world_name}\\{world_name}.level4.x{x}.y{y}.nif");
        let block_path = format!("meshes\\landscape\\lod\\{world_name}\\blocks\\{world_name}.level4.x{x}.y{y}.nif");
        let terrain = self.vfs.read(&terrain_path).and_then(|b| nvv_mesh::extract(&b, &self.schema).ok());
        let block = self.vfs.read(&block_path).and_then(|b| nvv_mesh::extract(&b, &self.schema).ok());

        let mut parts: Vec<(Part, bool)> = Vec::new();
        if let Some(m) = terrain {
            // The chunk's root is translated to the square's corner, which extract() leaves out
            // (a reference's transform replaces it), so the positions come out square-local.
            for mut p in m.parts.into_iter().filter(|p| p.texture.is_some()) {
                let local = p.positions.iter().all(|v| v[0] > -1024.0 && v[0] < side + 1024.0 && v[1] > -1024.0 && v[1] < side + 1024.0);
                if local {
                    for v in &mut p.positions {
                        v[0] += corner[0];
                        v[1] += corner[1];
                    }
                }
                if p.normals.len() != p.positions.len() {
                    p.normals = face_normals(&p.positions, &p.indices);
                }
                parts.push((p, true));
            }
        }
        if let Some(m) = block {
            for p in m.parts {
                parts.push((p, false));
            }
        }
        if parts.is_empty() {
            return Ok(false);
        }
        let min_z = parts.iter().flat_map(|(p, _)| p.positions.iter().map(|v| v[2])).fold(f32::MAX, f32::min);
        let origin = [corner[0] + side * 0.5, corner[1] + side * 0.5, min_z];
        for (p, is_terrain) in &parts {
            let skip = if *is_terrain { 1 } else { self.skip_mips };
            let tex = match &p.texture {
                Some(path) => match self.texture_skip(path, skip) {
                    Some(name) => *texture_index.entry(name.clone()).or_insert_with(|| {
                        texture_names.push(name);
                        (texture_names.len() - 1) as u16
                    }),
                    None => nvv_cooked::NO_TEXTURE,
                },
                None => nvv_cooked::NO_TEXTURE,
            };
            let vertex = |i: usize| {
                let v = p.positions[i];
                (
                    [v[0] - origin[0], v[1] - origin[1], v[2] - origin[2]],
                    p.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]),
                    p.uvs.get(i).copied().unwrap_or([0.0, 0.0]),
                    p.colors.get(i).copied().unwrap_or([255; 4]),
                )
            };
            if *is_terrain {
                batches.add((nvv_cooked::NO_CELL, tex, AlphaKind::Opaque, 0, Tier::TerrainBase), p.positions.len(), vertex, &p.indices);
                any = true;
                continue;
            }
            // Object block: one batch per segment (cell (i / 4, i mod 4), x-major), alpha-tested.
            let ranges: Vec<(u8, std::ops::Range<usize>)> = match &p.segments {
                Some(segs) => segs
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| !r.is_empty())
                    .map(|(i, r)| ((((i / 4) as u8) << 2) | (i % 4) as u8, r.clone()))
                    .collect(),
                None => vec![(nvv_cooked::NO_CELL, 0..p.indices.len() / 3)],
            };
            for (cell, tris) in ranges {
                let mut map: HashMap<u32, u32> = HashMap::new();
                let mut used: Vec<u32> = Vec::new();
                let mut idx: Vec<u32> = Vec::with_capacity(tris.len() * 3);
                for &i in &p.indices[tris.start * 3..tris.end * 3] {
                    let n = *map.entry(i).or_insert_with(|| {
                        used.push(i);
                        (used.len() - 1) as u32
                    });
                    idx.push(n);
                }
                batches.add((cell, tex, AlphaKind::Test, 128, Tier::Large), used.len(), |k| vertex(used[k] as usize), &idx);
                any = true;
            }
        }
        // Trees of the square's cells as billboards, one batch group per cell, so the cells
        // that are loaded hide theirs (the game ships no tree LOD: spec-notes/speedtree.md §6).
        for dy in 0..nvv_cooked::LOD_CELLS {
            for dx in 0..nvv_cooked::LOD_CELLS {
                let Some(cell) = self.store.exterior_cell(world, x + dx, y + dy) else { continue };
                let Ok(scene) = self.store.load_scene_cell(cell) else { continue };
                let cell_index = ((dx as u8) << 2) | dy as u8;
                for pl in &scene.placements {
                    if pl.initially_disabled() {
                        continue;
                    }
                    let Some(path) = self.store.model_of(pl.base).ok().flatten() else { continue };
                    if !path.ends_with(".spt") {
                        continue;
                    }
                    let Some(model) = self.tree_model(pl.base, &path) else { continue };
                    let xf = Xform::of(pl);
                    for part in &model.parts {
                        let tex = match &part.texture {
                            Some(path) => match self.texture(path) {
                                Some(name) => *texture_index.entry(name.clone()).or_insert_with(|| {
                                    texture_names.push(name);
                                    (texture_names.len() - 1) as u16
                                }),
                                None => nvv_cooked::NO_TEXTURE,
                            },
                            None => nvv_cooked::NO_TEXTURE,
                        };
                        batches.add((cell_index, tex, AlphaKind::Test, 128, Tier::Large), part.positions.len(), |i| vertex_of(part, i, &xf, origin), &part.indices);
                        any = true;
                    }
                }
            }
        }
        if !any {
            return Ok(false);
        }
        let batches = batches.finish();
        self.stats.batches += batches.len();
        self.stats.vertices += batches.iter().map(|b| b.vertex_count()).sum::<usize>();
        self.stats.triangles += batches.iter().map(|b| b.indices.len() / 3).sum::<usize>();
        let cooked = CookedCell { world, grid: (x, y), origin, textures: texture_names, heights: None, batches };
        let bytes = cooked.to_packed()?;
        self.stats.cell_bytes += bytes.len();
        write_file(&nvv_cooked::cell_path(&self.out, nvv_cooked::DISTANT_DIR, world, (x, y)), &bytes)?;
        Ok(true)
    }

}

/// What [`Cooker::cook_sky`] wrote.
#[derive(Debug, Default)]
pub struct SkyStats {
    pub weathers: usize,
    pub adapters: usize,
    pub cloud_textures: usize,
    pub mesh_batches: usize,
    pub mesh_triangles: usize,
}

impl<'a> Cooker<'a> {
    /// Bakes a worldspace's sky into `sky/`: `sky.txt` (climate hours, the climate's weathers
    /// with their colours, cloud layers and image-space grades per time of day, the sun's
    /// texture; `nvv_cooked::sky`) and `sky.nvc`, the game's sky dome (`atmosphere.nif`, batch
    /// cell 0) and cloud dome (`clouds.nif`, its four shapes as cells 1-4 = layers 0-3).
    pub fn cook_sky(&mut self, world: u32) -> std::io::Result<SkyStats> {
        use nvv_cooked::sky::{SkyData, SkyWeather, TIMES};
        use nvv_esm::sky as esm;
        let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::NotFound, what.to_string());
        let mut stats = SkyStats::default();
        let wrld = self.store.get(world)?.ok_or_else(|| bad("worldspace"))?;
        let (climate_id, image_space_id) = esm::world_sky(&wrld, &self.store.remapper(wrld.plugin));
        let clmt = self.store.get(climate_id.ok_or_else(|| bad("climate"))?)?.ok_or_else(|| bad("climate record"))?;
        let climate = esm::climate(&clmt, &self.store.remapper(clmt.plugin)).ok_or_else(|| bad("climate data"))?;
        let base = image_space_id
            .and_then(|id| self.store.get(id).ok().flatten())
            .and_then(|r| esm::image_space(&r))
            .unwrap_or_default();
        let mut sky = SkyData { sunrise: climate.sunrise, sunset: climate.sunset, ..Default::default() };
        sky.sun_texture = climate.sun_texture.as_deref().and_then(|p| self.texture_skip(p, 0));
        // Every weather of the load order (the winning records): the climate's, the
        // regions' and those scripts ask for (ForceWeather, SetWeather) alike.
        let mut ids: Vec<u32> = self.store.of_type(b"WTHR").map(|l| l.form_id).collect();
        ids.sort();
        ids.dedup();
        for id in ids {
            let Some(rec) = self.store.get(id)? else { continue };
            let Some(w) = esm::weather(&rec, &self.store.remapper(rec.plugin)) else { continue };
            let gate = climate.weathers.iter().find(|c| c.weather == id).map(|c| c.global);
            // DATA's fourth byte, Trans Delta: 30 s x it / 255 [NVForever fnv_world::sky,
            // a hypothesis; every New Vegas weather stores 255].
            let trans = rec.find(b"DATA").and_then(|d| d.get(3).copied()).unwrap_or(255);
            let mut grades = [to_grade(&base); TIMES];
            for (t, &id) in w.adapters.iter().enumerate() {
                if id == 0 {
                    continue;
                }
                if let Some(a) = self.store.get(id)?.and_then(|r| esm::adapter(&r)) {
                    grades[t] = to_grade(&base.adapt(&a));
                    stats.adapters += 1;
                }
            }
            let mut cloud_textures: [Option<String>; 4] = Default::default();
            for (l, path) in w.cloud_textures.iter().enumerate() {
                // `sky\alpha.dds` is the empty layer.
                if let Some(p) = path.as_deref().filter(|p| !p.ends_with(r"\alpha.dds")) {
                    cloud_textures[l] = self.texture_skip(p, 1);
                    stats.cloud_textures += cloud_textures[l].is_some() as usize;
                }
            }
            sky.weathers.push(SkyWeather {
                name: w.edid.clone().unwrap_or_else(|| format!("{id:08X}")),
                id,
                transition: 30.0 * f32::from(trans) / 255.0,
                night_only: gate.is_some_and(|g| g != 0),
                colors: w.colors,
                six_times: w.six_times,
                cloud_textures,
                cloud_colors: w.cloud_colors,
                grades,
                fog: [w.fog[0], w.fog[1], w.fog[2], w.fog[3]],
            });
            stats.weathers += 1;
        }
        sky.climate = climate.weathers.iter().map(|c| nvv_cooked::sky::Choice { weather: c.weather, chance: c.chance, global: c.global }).collect();
        let dir = self.out.join("sky");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("sky.txt"), sky.write())?;

        // Domes: model space as stored (about 500 units across), drawn around the camera.
        let mut batches = Batches::default();
        let identity = Xform { r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], s: 1.0, t: [0.0; 3] };
        for (path, first_cell) in [(r"meshes\sky\atmosphere.nif", 0u8), (r"meshes\sky\clouds.nif", 1u8)] {
            let model = self.model(path).ok_or_else(|| bad(path))?;
            for (i, part) in model.parts.iter().enumerate() {
                let key = (first_cell + i as u8, nvv_cooked::NO_TEXTURE, AlphaKind::Blend, 0, Tier::Large);
                batches.add(key, part.positions.len(), |k| vertex_of(part, k, &identity, [0.0; 3]), &part.indices);
            }
        }
        let batches = batches.finish();
        stats.mesh_batches = batches.len();
        stats.mesh_triangles = batches.iter().map(|b| b.indices.len() / 3).sum();
        let cooked = CookedCell { world, grid: (0, 0), origin: [0.0; 3], textures: Vec::new(), heights: None, batches };
        std::fs::write(dir.join("sky.nvc"), cooked.to_packed()?)?;
        Ok(stats)
    }
}

/// What [`Cooker::cook_water`] wrote.
#[derive(Debug, Default)]
pub struct WaterStats {
    pub cells_with_water: usize,
    pub cells_written: usize,
    pub types: usize,
}

impl<'a> Cooker<'a> {
    /// Writes `water/water.txt` for a worldspace: its water types and every exterior cell
    /// whose water surface lies above some of its land (`nvv_cooked::water`).
    pub fn cook_water(&mut self, world: u32) -> std::io::Result<WaterStats> {
        use nvv_cooked::water::{WaterCell, WaterData, WaterLook};
        use nvv_esm::sky as esm;
        let mut stats = WaterStats::default();
        let wrld = self.store.get(world)?.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "worldspace"))?;
        let (default_height, default_type) = esm::world_water(&wrld, &self.store.remapper(wrld.plugin));
        let mut data = WaterData::default();
        let mut type_index: HashMap<u32, Option<u16>> = HashMap::new();
        for y in -64..64 {
            for x in -64..64 {
                let Some(cell) = self.store.exterior_cell(world, x, y) else { continue };
                let rec = self.store.read(&cell.record)?;
                let info = nvv_esm::typed::cell_info(&rec);
                if info.flags & 2 == 0 {
                    continue;
                }
                stats.cells_with_water += 1;
                // XCLW 3.4e38 means "no height of its own" [observed: NVForever world.md].
                let Some(height) = info.water_height.filter(|h| *h < 1e30).or(default_height) else { continue };
                let Some(ty) = esm::cell_water_type(&rec, &self.store.remapper(rec.plugin)).or(default_type) else { continue };
                let scene = self.store.load_scene_cell(cell)?;
                let lowest = scene.land.as_ref().and_then(|l| l.heights.as_ref()).map(|h| h.iter().copied().fold(f32::MAX, f32::min));
                if lowest.is_some_and(|m| m >= height) {
                    continue; // under the land everywhere
                }
                let look = match type_index.get(&ty) {
                    Some(known) => *known,
                    None => {
                        let look = self.store.get(ty)?.and_then(|r| esm::water_type(&r)).map(|w| {
                            let noise = w.noise_texture.as_deref().and_then(|p| self.texture_skip(p, 0));
                            data.types.push(WaterLook {
                                name: w.edid.clone().unwrap_or_else(|| format!("{ty:08X}")),
                                shallow: w.shallow,
                                deep: w.deep,
                                reflection: w.reflection,
                                reflective: w.reflective,
                                reflectivity: w.reflectivity,
                                fresnel: w.fresnel,
                                fog_amount: w.fog[2],
                                shininess: w.shininess,
                                noise_texture: noise,
                                noise_uv_scale: w.noise_uv_scale,
                                wind_direction: w.wind_direction,
                                wind_speed: w.wind_speed,
                            });
                            (data.types.len() - 1) as u16
                        });
                        type_index.insert(ty, look);
                        look
                    }
                };
                let Some(look) = look else { continue };
                data.cells.push(WaterCell { grid: (x, y), height, look });
            }
        }
        stats.cells_written = data.cells.len();
        stats.types = data.types.len();
        let dir = self.out.join("water");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("water.txt"), data.write())?;
        Ok(stats)
    }
}

/// What [`Cooker::cook_interiors`] wrote.
#[derive(Debug, Default)]
pub struct InteriorStats {
    pub interiors: usize,
    pub doors: usize,
    pub bytes: usize,
    pub out_of_range: usize,
    pub lights: usize,
}

/// An interior's light, summed per vertex at cook time in display values: ambient, the
/// directional colour × N·L, and each light's colour × fade × (1 − (d / r)²) × N·L, times the
/// vertex colour [hypothesis fitted to the original's frames: NVForever world.md "Light on
/// surfaces in display values", "Lights (LIGH DATA)"]. Stored at 1 / LIGHT_BAKE_SCALE.
struct LightBake {
    ambient: [f32; 3],
    directional: [f32; 3],
    dir: [f32; 3],
    /// (position, radius, colour × fade / 255)
    lights: Vec<([f32; 3], f32, [f32; 3])>,
}

impl LightBake {
    fn lit(&self, p: [f32; 3], n: [f32; 3], c: [u8; 4]) -> [u8; 4] {
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let mut sum = self.ambient;
        let nd = dot(n, self.dir).max(0.0);
        for k in 0..3 {
            sum[k] += self.directional[k] * nd;
        }
        for (lp, r, col) in &self.lights {
            let d = [lp[0] - p[0], lp[1] - p[1], lp[2] - p[2]];
            let d2 = dot(d, d);
            if d2 >= r * r {
                continue;
            }
            let len = d2.sqrt().max(1e-3);
            let nl = (dot(n, d) / len).max(0.0);
            let att = 1.0 - d2 / (r * r);
            for k in 0..3 {
                sum[k] += col[k] * att * nl;
            }
        }
        let s = nvv_cooked::interiors::LIGHT_BAKE_SCALE;
        let ch = |k: usize| ((c[k] as f32) * (sum[k] / s).min(1.0)).round().clamp(0.0, 255.0) as u8;
        [ch(0), ch(1), ch(2), c[3]]
    }
}

/// Direction towards an interior's directional light from XCLL's rotations (degrees): xy about
/// the vertical, z up from the horizontal [hypothesis].
fn interior_light_dir(xy: i32, z: i32) -> [f32; 3] {
    let (yaw, pitch) = ((xy as f32).to_radians(), (z as f32).to_radians());
    let v = [pitch.cos() * yaw.sin(), pitch.cos() * yaw.cos(), pitch.sin().abs().max(0.2)];
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / n, v[1] / n, v[2] / n]
}

/// A reference's teleport: destination door, arrival position, arrival z rotation.
fn teleport(r: &nvv_esm::RecordData, remap: &dyn Fn(u32) -> u32) -> Option<(u32, [f32; 3], f32)> {
    let t = r.find(b"XTEL").filter(|t| t.len() >= 28)?;
    let f = |o: usize| f32::from_le_bytes([t[o], t[o + 1], t[o + 2], t[o + 3]]);
    let dest = remap(u32::from_le_bytes([t[0], t[1], t[2], t[3]]));
    Some((dest, [f(4), f(8), f(12)], f(24)))
}

impl<'a> Cooker<'a> {
    /// Every reference's place: the interior cell holding it, or the worldspace whose
    /// persistent cell holds it (a door's destination is a persistent reference
    /// [documented: xEdit REFR XTEL]). A door leading to another worldspace (Freeside's gates,
    /// The Strip's) thus leads there, not into the worldspace it stands in.
    pub fn ref_places(&self) -> std::io::Result<HashMap<u32, nvv_cooked::interiors::Place>> {
        use nvv_cooked::interiors::Place;
        let mut out: HashMap<u32, Place> = HashMap::new();
        for c in self.store.cells.iter().filter(|c| c.world == 0) {
            for r in self.store.load_cell(c)?.records {
                out.insert(r.header.form_id, Place::Interior(c.form_id));
            }
        }
        let worlds: std::collections::BTreeSet<u32> = self.store.cells.iter().filter(|c| c.world != 0).map(|c| c.world).collect();
        for w in worlds {
            for c in self.store.persistent_cells(w).collect::<Vec<_>>() {
                for r in self.store.load_cell(c)?.records {
                    out.insert(r.header.form_id, Place::Exterior(w));
                }
            }
        }
        Ok(out)
    }

    /// The doors of a place: (door, its position, destination door, arrival position and
    /// z rotation). Outside, those of the worldspace's persistent cells.
    fn doors_of(&self, place: nvv_cooked::interiors::Place) -> std::io::Result<Vec<(Placement, u32, [f32; 3], f32)>> {
        use nvv_cooked::interiors::Place;
        let cells: Vec<&nvv_esm::Cell> = match place {
            Place::Interior(c) => self.store.cell(c).into_iter().collect(),
            Place::Exterior(w) => self.store.persistent_cells(w).collect(),
        };
        let mut out = Vec::new();
        for c in cells {
            for r in self.store.load_cell(c)?.records {
                let remap = self.store.remapper(r.plugin);
                let Some((dest, dest_pos, dest_rot_z)) = teleport(&r, &remap) else { continue };
                let Some(p) = nvv_esm::typed::placement(&r, &remap).filter(|p| !p.deleted()) else { continue };
                out.push((p, dest, dest_pos, dest_rot_z));
            }
        }
        Ok(out)
    }

    /// The worldspaces reached through doors from `start`'s exterior (through interiors and
    /// other worldspaces), those whose parent (WNAM) is `start` [observed: Freeside, The
    /// Strip, Boulder City Ruins, the Lucky 38's and Caesar's worldspaces have WastelandNV
    /// as parent; the DLC's worlds are reached by their quests' scripts]. In the order found.
    pub fn reachable_worlds(&self, start: u32, dlc: bool) -> std::io::Result<Vec<u32>> {
        use nvv_cooked::interiors::Place;
        let places = self.ref_places()?;
        // The add-ons' worldspaces (Dead Money's Sierra Madre, Honest Hearts' Zion, Old World
        // Blues' Big MT, Lonesome Road's Divide): their quests' scripts move the player there,
        // so each is a root of its own; their test maps are left out.
        let dlc_world = |w: u32| {
            dlc && (w >> 24) != 0
                && !self.store.get(w).ok().flatten().and_then(|r| r.edid()).unwrap_or_default().to_ascii_lowercase().contains("test")
                && self.store.cells.iter().any(|c| c.world == w && c.grid.is_some())
        };
        let roots: Vec<u32> = if dlc {
            let all: std::collections::BTreeSet<u32> = self.store.cells.iter().filter(|c| c.world != 0).map(|c| c.world).collect();
            all.into_iter().filter(|&w| dlc_world(w)).collect()
        } else {
            Vec::new()
        };
        let child = |w: u32| {
            self.store
                .get(w)
                .ok()
                .flatten()
                .and_then(|r| r.find(b"WNAM"))
                .filter(|b| b.len() >= 4)
                .map(|b| self.store.remapper(self.store.get(w).ok().flatten().map_or(0, |r| r.plugin))(u32::from_le_bytes([b[0], b[1], b[2], b[3]])))
                == Some(start)
        };
        let mut seen: std::collections::HashSet<Place> = std::iter::once(start).chain(roots.iter().copied()).map(Place::Exterior).collect();
        let mut queue: std::collections::VecDeque<Place> = std::iter::once(start).chain(roots.iter().copied()).map(Place::Exterior).collect();
        let mut worlds: Vec<u32> = roots.clone();
        while let Some(p) = queue.pop_front() {
            for (_, dest, ..) in self.doors_of(p)? {
                let Some(&to) = places.get(&dest) else { continue };
                if let Place::Exterior(w) = to {
                    if w != start && !child(w) && !dlc_world(w) {
                        continue;
                    }
                    if w != start && !worlds.contains(&w) {
                        worlds.push(w);
                    }
                }
                if seen.insert(to) {
                    queue.push_back(to);
                }
            }
        }
        Ok(worlds)
    }

    /// The exterior cells of worldspace `world` worth cooking: those holding a reference
    /// (not only their landscape and navmesh), and the ring of cells around them (the land
    /// the edge looks out on).
    pub fn world_cells(&self, world: u32) -> std::io::Result<Vec<(i32, i32)>> {
        let mut held: std::collections::HashSet<(i32, i32)> = Default::default();
        for c in self.store.cells.iter().filter(|c| c.world == world) {
            let Some(g) = c.grid else { continue };
            if self.store.load_cell(c)?.records.iter().any(|r| !matches!(&r.header.sig, b"LAND" | b"NAVM" | b"PGRD")) {
                held.insert(g);
            }
        }
        let mut out: std::collections::BTreeSet<(i32, i32)> = Default::default();
        for &(x, y) in &held {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if self.store.exterior_cell(world, x + dx, y + dy).is_some() {
                        out.insert((x + dx, y + dy));
                    }
                }
            }
        }
        Ok(out.into_iter().collect())
    }

    /// A worldspace's Editor ID and the name the game shows.
    pub fn world_info(&self, world: u32) -> nvv_cooked::worlds::WorldInfo {
        let r = self.store.get(world).ok().flatten();
        let edid = r.as_ref().and_then(|r| r.edid()).unwrap_or_else(|| format!("{world:08X}"));
        let name = r.as_ref().and_then(|r| r.find(b"FULL")).map(|b| nvv_cooked::text::decode_z(&b).trim().to_string()).unwrap_or_default();
        // The world map projection: ONAM's scale and offsets, NAM0 / NAM9's centre
        // [NVForever pipboy.md, World Map; documented: xEdit wbWorldMapOffset].
        let f = |b: &[u8], o: usize| f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        let two = |sig: &[u8; 4]| r.as_ref().and_then(|r| r.find(sig)).filter(|b| b.len() >= 8).map(|b| (f(&b, 0), f(&b, 4)));
        let onam = r.as_ref().and_then(|r| r.find(b"ONAM")).filter(|b| b.len() >= 12).map(|b| (f(&b, 0), f(&b, 4), f(&b, 8))).unwrap_or((1.0, 0.0, 0.0));
        let (cx, cy) = match (two(b"NAM0"), two(b"NAM9")) {
            (Some(a), Some(b)) => ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0),
            _ => (0.0, 0.0),
        };
        // The map's root: up the parents (WNAM) while "Use Map Data" (PNAM bit 2) is set
        // [NVForever pipboy.md, World Map].
        let mut root = world;
        for _ in 0..8 {
            let Some(rec) = self.store.get(root).ok().flatten() else { break };
            let uses_parent_map = rec.find(b"PNAM").is_some_and(|b| !b.is_empty() && b[0] & 4 != 0);
            let parent = rec.find(b"WNAM").filter(|b| b.len() >= 4).map(|b| self.store.remapper(rec.plugin)(u32::from_le_bytes([b[0], b[1], b[2], b[3]])));
            match parent {
                Some(p) if uses_parent_map && p != root => root = p,
                _ => break,
            }
        }
        nvv_cooked::worlds::WorldInfo { id: world, edid, name, map: [onam.0, onam.1, onam.2, cx, cy], root }
    }

    /// Each worldspace's climate for the sky (`sky/climate_<world>.txt`: its `sun` and
    /// `climate` lines as `sky.txt` writes them): its own CNAM, else its parents' [documented:
    /// xEdit WRLD CNAM, the parent's "Use Climate"]. The Sierra Madre's red cloud, the
    /// Divide's ash storms, Zion's and Big MT's skies. Returns how many were written.
    pub fn cook_world_climates(&mut self, worlds: &[u32]) -> std::io::Result<usize> {
        use nvv_esm::sky as esm;
        let dir = self.out.join("sky");
        std::fs::create_dir_all(&dir)?;
        let mut n = 0;
        for &w in worlds {
            let mut at = w;
            let mut climate_id = None;
            for _ in 0..8 {
                let Some(rec) = self.store.get(at).ok().flatten() else { break };
                let (c, _) = esm::world_sky(&rec, &self.store.remapper(rec.plugin));
                if c.is_some() {
                    climate_id = c;
                    break;
                }
                match rec.find(b"WNAM").filter(|b| b.len() >= 4).map(|b| self.store.remapper(rec.plugin)(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))) {
                    Some(p) if p != at => at = p,
                    _ => break,
                }
            }
            let Some(clmt) = climate_id.and_then(|id| self.store.get(id).ok().flatten()) else { continue };
            let Some(c) = esm::climate(&clmt, &self.store.remapper(clmt.plugin)) else { continue };
            let sky = nvv_cooked::sky::SkyData {
                sunrise: c.sunrise,
                sunset: c.sunset,
                climate: c.weathers.iter().map(|x| nvv_cooked::sky::Choice { weather: x.weather, chance: x.chance, global: x.global }).collect(),
                ..Default::default()
            };
            std::fs::write(dir.join(format!("climate_{w:08X}.txt")), sky.write())?;
            n += 1;
        }
        Ok(n)
    }

    /// A worldspace's map picture (WRLD ICON), lower case.
    pub fn world_icon(&self, w: u32) -> Option<String> {
        let r = self.store.get(w).ok().flatten()?;
        r.find(b"ICON").map(|d| d.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| (b as char).to_ascii_lowercase()).collect::<String>()).filter(|s| !s.is_empty())
    }

    /// Writes a map root's picture and corners for the Pip-Boy (`map/<root>.dds`,
    /// `map/<root>.txt`, as `cook_map` writes the Mojave's `worldmap.dds` and `map.txt`).
    pub fn cook_root_map(&mut self, root: u32) -> std::io::Result<String> {
        let w = self.store.get(root)?.ok_or_else(|| std::io::Error::other("no worldspace"))?;
        let icon = w.find(b"ICON").map(|d| d.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect::<String>()).ok_or_else(|| std::io::Error::other("no ICON"))?;
        let mnam = w.find(b"MNAM").filter(|m| m.len() >= 16).ok_or_else(|| std::io::Error::other("no MNAM"))?;
        let i32_at = |o: usize| i32::from_le_bytes([mnam[o], mnam[o + 1], mnam[o + 2], mnam[o + 3]]);
        let i16_at = |o: usize| i16::from_le_bytes([mnam[o], mnam[o + 1]]);
        let path = format!("textures\\{}", icon.to_ascii_lowercase().replace('/', "\\").trim_start_matches("textures\\"));
        let bytes = self.vfs.read(&path).ok_or_else(|| std::io::Error::other(format!("missing {path}")))?;
        let dir = self.out.join("map");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(format!("{root:08X}.dds")), &bytes)?;
        std::fs::write(dir.join(format!("{root:08X}.txt")), format!("usable {} {}\ncells {} {} {} {}\n", i32_at(0), i32_at(4), i16_at(8), i16_at(10), i16_at(12), i16_at(14)))?;
        Ok(format!("{path} ({} bytes)", bytes.len()))
    }

    /// The map markers of worldspaces other than the Mojave (`places_worlds.txt`:
    /// `W<world> x y z name`), as `cook_places` writes the Mojave's.
    pub fn cook_world_places(&mut self, worlds: &[u32]) -> std::io::Result<usize> {
        let mut text = String::new();
        let mut types = String::new();
        let mut n = 0;
        for &w in worlds {
            let mut places = Vec::new();
            for c in self.store.persistent_cells(w).collect::<Vec<_>>() {
                for r in self.store.load_cell(c)?.records {
                    if r.find(b"XMRK").is_none() {
                        continue;
                    }
                    let Some(name) = r.find(b"FULL").map(|d| nvv_cooked::text::decode_z(&d)) else { continue };
                    let Some(p) = nvv_esm::typed::placement(&r, &self.store.remapper(r.plugin)).filter(|p| !p.deleted()) else { continue };
                    if !name.trim().is_empty() {
                        places.push((name.trim().to_string(), p.pos, marker_type(&r)));
                    }
                }
            }
            places.sort_by(|a, b| a.0.cmp(&b.0));
            for (_, p, t) in &places {
                types += &format!("{:.0} {:.0} {t}\n", p[0], p[1]);
            }
            for (name, p, _) in &places {
                text += &format!("W{w:08X} {:.0} {:.0} {:.0} {}\n", p[0], p[1], p[2], name);
            }
            n += places.len();
        }
        std::fs::write(self.out.join(nvv_cooked::worlds::PLACES_FILE), text)?;
        // Their types, after the Mojave's (`cook_places` writes the file first).
        let path = self.out.join(MARKER_TYPES_FILE);
        let before = std::fs::read_to_string(&path).unwrap_or_default();
        std::fs::write(path, before + &types)?;
        Ok(n)
    }

    /// The lamps of the cooked interiors for the detection light at run time
    /// (`interiors/lights.txt`: `<cell> <x> <y> <z> <radius> <brightest channel 0-1>`), the
    /// lights the interiors' bake counts. Returns how many.
    pub fn cook_interior_lamps(&mut self) -> std::io::Result<usize> {
        let ids: Vec<u32> = std::fs::read_to_string(self.out.join("interiors").join("interiors.txt"))
            .ok()
            .and_then(|t| nvv_cooked::interiors::InteriorData::read(&t).ok())
            .map(|d| d.interiors.iter().map(|i| i.cell).collect())
            .unwrap_or_default();
        let mut text = String::new();
        let mut n = 0;
        for id in ids {
            let Some(cell) = self.store.cell(id) else { continue };
            let scene = self.store.load_scene_cell(cell)?;
            for p in scene.placements.iter().filter(|p| !p.initially_disabled()) {
                let Some(li) = self.store.get(p.base)?.and_then(|r| nvv_esm::typed::light(&r)) else { continue };
                let radius = if p.radius > 0.0 { p.radius } else { li.radius };
                if !li.shines() || radius <= 0.0 {
                    continue;
                }
                let k = li.fade.max(0.0) / 255.0;
                let c = li.color.iter().map(|&c| c as f32 * k).fold(0.0f32, f32::max).min(1.0);
                text += &format!("{id:08X} {:.0} {:.0} {:.0} {:.0} {:.3}
", p.pos[0], p.pos[1], p.pos[2], radius, c);
                n += 1;
            }
        }
        std::fs::write(self.out.join("interiors").join("lights.txt"), text)?;
        Ok(n)
    }

    /// Bakes interior `id` (its geometry with its lights baked in, `interiors/<id>.nvc`)
    /// and returns its entry for `interiors.txt`.
    pub fn bake_interior(&mut self, id: u32, cell: &nvv_esm::Cell, scene: &nvv_esm::SceneCell, stats: &mut InteriorStats) -> std::io::Result<nvv_cooked::interiors::Interior> {
        use nvv_cooked::interiors::Interior;
        // Geometry around the middle of what the cell holds.
        let shown: Vec<Placement> = scene.placements.iter().filter(|p| !p.initially_disabled()).copied().collect();
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in &shown {
            for k in 0..3 {
                lo[k] = lo[k].min(p.pos[k]);
                hi[k] = hi[k].max(p.pos[k]);
            }
        }
        let origin = if shown.is_empty() { [0.0; 3] } else { std::array::from_fn(|k| ((lo[k] + hi[k]) * 0.5).round()) };
        let l = scene.info.lighting;
        let rec = self.store.read(&cell.record)?;
        let grade = nvv_esm::sky::cell_image_space(&rec, &self.store.remapper(rec.plugin))
            .and_then(|id| self.store.get(id).ok().flatten())
            .and_then(|r| nvv_esm::sky::image_space(&r))
            .map(|g| to_grade(&g));
        let mut bake = LightBake {
            ambient: l.map_or([60, 60, 60], |l| l.ambient).map(|v| v as f32 / 255.0),
            directional: l.map_or([80, 80, 80], |l| l.directional).map(|v| v as f32 / 255.0),
            dir: interior_light_dir(l.map_or(0, |l| l.directional_rotation_xy), l.map_or(0, |l| l.directional_rotation_z)),
            lights: Vec::new(),
        };
        for p in &shown {
            let Some(li) = self.store.get(p.base)?.and_then(|r| nvv_esm::typed::light(&r)) else { continue };
            let radius = if p.radius > 0.0 { p.radius } else { li.radius };
            if !li.shines() || radius <= 0.0 {
                continue;
            }
            let k = li.fade.max(0.0) / 255.0;
            bake.lights.push((p.pos, radius, li.color.map(|c| c as f32 * k)));
        }
        stats.lights += bake.lights.len();
        let before = self.stats.out_of_range_instances;
        let cooked = self.bake_lit(0, (0, 0), origin, None, &shown, Some(&bake));
        stats.out_of_range += self.stats.out_of_range_instances - before;
        let bytes = cooked.to_packed()?;
        stats.bytes += bytes.len();
        std::fs::write(self.out.join("interiors").join(nvv_cooked::interiors::file_name(id)), bytes)?;
        Ok(Interior {
            cell: id,
            name: scene.info.edid.clone().unwrap_or_default().replace(' ', "_"),
            ambient: l.map_or([60, 60, 60], |l| l.ambient),
            directional: l.map_or([80, 80, 80], |l| l.directional),
            fog: l.map_or([0, 0, 0], |l| l.fog),
            fog_near: l.map_or(0.0, |l| l.fog_near),
            fog_far: l.map_or(0.0, |l| l.fog_far),
            rotation_xy: l.map_or(0, |l| l.directional_rotation_xy),
            rotation_z: l.map_or(0, |l| l.directional_rotation_z),
            baked: true,
            grade,
            full: rec.find(b"FULL").map(|d| nvv_cooked::text::decode_z(&d)).unwrap_or_default().trim().to_string(),
        })
    }

    /// Cooks the interiors reached through doors from the cooked exterior cells of `worlds`
    /// (the first the Mojave, the others those its doors lead to), following doors between
    /// interiors and worldspaces, at most `limit` cells: `interiors/<FormID>.nvc` and
    /// `interiors/interiors.txt` (`nvv_cooked::interiors`). A door whose destination is in no
    /// cooked place is left out.
    pub fn cook_interiors(&mut self, worlds: &[u32], limit: usize) -> std::io::Result<InteriorStats> {
        use nvv_cooked::interiors::{Door, InteriorData, Place};
        let mut stats = InteriorStats::default();
        // Destination door → where it stands.
        let places = self.ref_places()?;
        let mut data = InteriorData::default();
        let mut queue: std::collections::VecDeque<u32> = Default::default();
        let mut seen: std::collections::HashSet<u32> = Default::default();
        let to_place = |dest: u32| places.get(&dest).copied();

        // Exterior doors in cooked cells.
        for &world in worlds {
            for (p, dest, dest_pos, dest_rot_z) in self.doors_of(Place::Exterior(world))? {
                let g = ((p.pos[0] / 4096.0).floor() as i32, (p.pos[1] / 4096.0).floor() as i32);
                if !nvv_cooked::cell_path(&self.out, nvv_cooked::EXTERIOR_DIR, world, g).exists() {
                    continue;
                }
                let Some(to) = to_place(dest) else { continue };
                if let Place::Interior(cell) = to {
                    if seen.insert(cell) {
                        queue.push_back(cell);
                    }
                }
                data.doors.push(Door { form_id: p.form_id, at: Place::Exterior(world), pos: p.pos, to, dest_pos, dest_rot_z });
            }
        }

        std::fs::create_dir_all(self.out.join("interiors"))?;
        while let Some(id) = queue.pop_front() {
            if data.interiors.len() >= limit {
                break;
            }
            let Some(cell) = self.store.cell(id) else { continue };
            let scene = self.store.load_scene_cell(cell)?;
            // Doors out of this interior.
            for (p, dest, dest_pos, dest_rot_z) in self.doors_of(Place::Interior(id))? {
                let Some(to) = to_place(dest) else { continue };
                if let Place::Interior(next) = to {
                    if seen.insert(next) {
                        queue.push_back(next);
                    }
                }
                data.doors.push(Door { form_id: p.form_id, at: Place::Interior(id), pos: p.pos, to, dest_pos, dest_rot_z });
            }
            data.interiors.push(self.bake_interior(id, cell, &scene, &mut stats)?);
        }
        // Keep only doors whose interior was cooked (or that lead outside).
        let cooked: std::collections::HashSet<u32> = data.interiors.iter().map(|i| i.cell).collect();
        let ok = |p: &Place| match p {
            Place::Exterior(w) => worlds.contains(w),
            Place::Interior(c) => cooked.contains(c),
        };
        data.doors.retain(|d| ok(&d.at) && ok(&d.to));
        stats.interiors = data.interiors.len();
        stats.doors = data.doors.len();
        std::fs::write(self.out.join("interiors").join("interiors.txt"), data.write())?;
        Ok(stats)
    }
}

/// The player's sounds (`cooked/sound/<name>.wav`) and the game files they come from: the
/// 9mm pistol's first-person shot and a bullet hitting flesh [observed: Fallout - Sound.bsa;
/// decision: one weapon until the player has an inventory].
pub const PLAYER_SOUNDS: [(&str, &str); 52] = [
    ("gun_fire_1", "sound\\fx\\wpn\\pistol_9mm\\fire_2d\\wpn_9mm_fire_2d_01.wav"),
    ("gun_fire_2", "sound\\fx\\wpn\\pistol_9mm\\fire_2d\\wpn_9mm_fire_2d_02.wav"),
    ("gun_fire_3", "sound\\fx\\wpn\\pistol_9mm\\fire_2d\\wpn_9mm_fire_2d_03.wav"),
    ("gun_fire_4", "sound\\fx\\wpn\\pistol_9mm\\fire_2d\\wpn_9mm_fire_2d_04.wav"),
    ("impact_flesh_1", "sound\\fx\\fx\\bullet\\impact\\flesh\\fx_bullet_impact_flesh_06.wav"),
    ("impact_flesh_2", "sound\\fx\\fx\\bullet\\impact\\flesh\\fx_bullet_impact_flesh_07.wav"),
    ("impact_flesh_3", "sound\\fx\\fx\\bullet\\impact\\flesh\\fx_bullet_impact_flesh_08.wav"),
    // A thrown grenade striking the ground or a wall as it bounces [observed: Fallout -
    // Sound.bsa, sound\fx\phy\weapon\grenade].
    ("grenade_bounce_1", "sound\\fx\\phy\\weapon\\grenade\\phy_grenade_impact_01.wav"),
    ("grenade_bounce_2", "sound\\fx\\phy\\weapon\\grenade\\phy_grenade_impact_02.wav"),
    ("grenade_bounce_3", "sound\\fx\\phy\\weapon\\grenade\\phy_grenade_impact_03.wav"),
    ("grenade_bounce_4", "sound\\fx\\phy\\weapon\\grenade\\phy_grenade_impact_04.wav"),
    ("grenade_bounce_5", "sound\\fx\\phy\\weapon\\grenade\\phy_grenade_impact_05.wav"),
    ("grenade_bounce_6", "sound\\fx\\phy\\weapon\\grenade\\phy_grenade_impact_06.wav"),
    // The lock's sounds [observed: Fallout - Sound.bsa, sound\fx\ui\lockpicking\<kind>].
    ("lockpick_break_1", "sound\\fx\\ui\\lockpicking\\pickbreak\\ui_lockpicking_pickbreak_01.wav"),
    ("lockpick_break_2", "sound\\fx\\ui\\lockpicking\\pickbreak\\ui_lockpicking_pickbreak_02.wav"),
    ("lockpick_break_3", "sound\\fx\\ui\\lockpicking\\pickbreak\\ui_lockpicking_pickbreak_03.wav"),
    ("lockpick_move_1", "sound\\fx\\ui\\lockpicking\\pickmovement\\ui_lockpicking_pickmovement_01.wav"),
    ("lockpick_move_2", "sound\\fx\\ui\\lockpicking\\pickmovement\\ui_lockpicking_pickmovement_02.wav"),
    ("lockpick_move_3", "sound\\fx\\ui\\lockpicking\\pickmovement\\ui_lockpicking_pickmovement_03.wav"),
    ("lockpick_move_4", "sound\\fx\\ui\\lockpicking\\pickmovement\\ui_lockpicking_pickmovement_04.wav"),
    ("lockpick_tension_1", "sound\\fx\\ui\\lockpicking\\picktension\\ui_lockpicking_picktension_01_lpm.wav"),
    ("lockpick_turn_1", "sound\\fx\\ui\\lockpicking\\cylinderturn\\ui_lockpicking_cylinderturn_01.wav"),
    ("lockpick_turn_2", "sound\\fx\\ui\\lockpicking\\cylinderturn\\ui_lockpicking_cylinderturn_02.wav"),
    ("lockpick_turn_3", "sound\\fx\\ui\\lockpicking\\cylinderturn\\ui_lockpicking_cylinderturn_03.wav"),
    ("lockpick_turn_4", "sound\\fx\\ui\\lockpicking\\cylinderturn\\ui_lockpicking_cylinderturn_04.wav"),
    ("lockpick_stop_1", "sound\\fx\\ui\\lockpicking\\cylinderstop\\ui_lockpicking_cylinderstop_01.wav"),
    ("lockpick_stop_2", "sound\\fx\\ui\\lockpicking\\cylinderstop\\ui_lockpicking_cylinderstop_02.wav"),
    ("lockpick_stop_3", "sound\\fx\\ui\\lockpicking\\cylinderstop\\ui_lockpicking_cylinderstop_03.wav"),
    ("lockpick_stop_4", "sound\\fx\\ui\\lockpicking\\cylinderstop\\ui_lockpicking_cylinderstop_04.wav"),
    ("lockpick_unlock_1", "sound\\fx\\ui\\lockpicking\\unlock\\ui_lockpicking_unlock.wav"),
    // The hacking game's [observed: sound\fx\ui\hacking, its char\single and char\enter].
    ("hack_char_1", "sound\\fx\\ui\\hacking\\char\\single\\ui_hacking_charsingle_01.wav"),
    ("hack_char_2", "sound\\fx\\ui\\hacking\\char\\single\\ui_hacking_charsingle_02.wav"),
    ("hack_char_3", "sound\\fx\\ui\\hacking\\char\\single\\ui_hacking_charsingle_03.wav"),
    ("hack_char_4", "sound\\fx\\ui\\hacking\\char\\single\\ui_hacking_charsingle_04.wav"),
    ("hack_enter_1", "sound\\fx\\ui\\hacking\\char\\enter\\ui_hacking_charenter_01.wav"),
    ("hack_enter_2", "sound\\fx\\ui\\hacking\\char\\enter\\ui_hacking_charenter_02.wav"),
    ("hack_enter_3", "sound\\fx\\ui\\hacking\\char\\enter\\ui_hacking_charenter_03.wav"),
    ("hack_good_1", "sound\\fx\\ui\\hacking\\ui_hacking_passgood.wav"),
    ("hack_bad_1", "sound\\fx\\ui\\hacking\\ui_hacking_passbad.wav"),
    // V.A.T.S.'s own sounds (the game's UI sounds for it).
    ("vats_enter_1", "sound\\fx\\ui\\vats\\ui_vats_enter.wav"),
    ("vats_ready_1", "sound\\fx\\ui\\vats\\ui_vats_ready.wav"),
    ("vats_part_1", "sound\\fx\\ui\\vats\\ui_vats_selecttargetpart.wav"),
    ("vats_target_1", "sound\\fx\\ui\\vats\\ui_vats_selecttarget.wav"),
    ("vats_move_1", "sound\\fx\\ui\\vats\\ui_vats_move.wav"),
    ("vats_cancel_1", "sound\\fx\\ui\\vats\\ui_vats_cancel.wav"),
    ("vats_exit_1", "sound\\fx\\ui\\vats\\ui_vats_exit.wav"),
    ("vats_camera_in_1", "sound\\fx\\ui\\vats\\ui_vats_camera_in.wav"),
    ("vats_camera_out_1", "sound\\fx\\ui\\vats\\ui_vats_camera_out.wav"),
    // The menus' sounds: UIMenuFocus as the choice moves, UIMenuOK as one is taken,
    // UIMenuCancel going back, UIMenuPrevNext for arrows [observed: list_box_template.xml
    // `mouseoversound`/`clicksound`, start_menu.xml; NVForever audio.md].
    ("menu_focus_1", "sound\\fx\\ui\\menu\\ui_menu_focus.wav"),
    ("menu_ok_1", "sound\\fx\\ui\\menu\\ui_menu_ok.wav"),
    ("menu_cancel_1", "sound\\fx\\ui\\menu\\ui_menu_cancel.wav"),
    ("menu_prevnext_1", "sound\\fx\\ui\\menu\\ui_menu_prevnext.wav"),
];

impl<'a> Cooker<'a> {
    /// Copies [`PLAYER_SOUNDS`] to `sound/`; returns how many were found.
    pub fn cook_player_sounds(&mut self) -> std::io::Result<usize> {
        let dir = self.out.join("sound");
        std::fs::create_dir_all(&dir)?;
        let mut n = 0;
        for (name, path) in PLAYER_SOUNDS {
            if let Some(bytes) = self.vfs.read(path) {
                std::fs::write(dir.join(format!("{name}.wav")), bytes)?;
                n += 1;
            }
        }
        Ok(n)
    }
}

impl<'a> Cooker<'a> {
    /// Writes `map/`: the worldspace's map picture (WRLD `ICON`, under `textures\`) as
    /// `worldmap.dds` (all its mips) and `map.txt`: `usable <width> <height>` and
    /// `cells <NW x> <NW y> <SE x> <SE y>` from `MNAM` (usable picture size in pixels, the
    /// cells at its corners [documented: xEdit WRLD MNAM]). Returns the picture's path.
    pub fn cook_map(&mut self, world: u32) -> std::io::Result<String> {
        let w = self.store.get(world)?.ok_or_else(|| std::io::Error::other("no worldspace"))?;
        let icon = w.find(b"ICON").map(|d| d.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect::<String>()).ok_or_else(|| std::io::Error::other("no ICON"))?;
        let mnam = w.find(b"MNAM").ok_or_else(|| std::io::Error::other("no MNAM"))?;
        if mnam.len() < 16 {
            return Err(std::io::Error::other("short MNAM"));
        }
        let i32_at = |o: usize| i32::from_le_bytes([mnam[o], mnam[o + 1], mnam[o + 2], mnam[o + 3]]);
        let i16_at = |o: usize| i16::from_le_bytes([mnam[o], mnam[o + 1]]);
        let path = format!("textures\\{}", icon.to_ascii_lowercase().replace('/', "\\").trim_start_matches("textures\\"));
        let bytes = self.vfs.read(&path).ok_or_else(|| std::io::Error::other(format!("missing {path}")))?;
        let dir = self.out.join("map");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("worldmap.dds"), &bytes)?;
        std::fs::write(dir.join("map.txt"), format!("usable {} {}\ncells {} {} {} {}\n", i32_at(0), i32_at(4), i16_at(8), i16_at(10), i16_at(12), i16_at(14)))?;
        Ok(format!("{path} ({} bytes), usable {}x{}, cells NW ({}, {}) SE ({}, {})", bytes.len(), i32_at(0), i32_at(4), i16_at(8), i16_at(10), i16_at(12), i16_at(14)))
    }

    /// Writes `places.txt`: the worldspace's map markers (persistent references with XMRK and a
    /// FULL name [documented: xEdit REFR]), one `x y z name` line each, sorted by name.
    pub fn cook_places(&mut self, world: u32) -> std::io::Result<usize> {
        let mut places = Vec::new();
        for c in self.store.persistent_cells(world).collect::<Vec<_>>() {
            for r in self.store.load_cell(c)?.records {
                if r.find(b"XMRK").is_none() {
                    continue;
                }
                let Some(name) = r.find(b"FULL").map(|d| nvv_cooked::text::decode_z(&d)) else { continue };
                let Some(p) = nvv_esm::typed::placement(&r, &self.store.remapper(r.plugin)).filter(|p| !p.deleted()) else { continue };
                if !name.trim().is_empty() {
                    places.push((name.trim().to_string(), p.pos, marker_type(&r)));
                }
            }
        }
        places.sort_by(|a, b| a.0.cmp(&b.0));
        let mut text = String::new();
        let mut types = String::new();
        for (name, p, t) in &places {
            text += &format!("{:.0} {:.0} {:.0} {}\n", p[0], p[1], p[2], name);
            types += &format!("{:.0} {:.0} {t}\n", p[0], p[1]);
        }
        std::fs::write(self.out.join("places.txt"), text)?;
        // Each marker's type (its icon on the Pip-Boy's map): `x y type`.
        std::fs::write(self.out.join(MARKER_TYPES_FILE), types)?;
        Ok(places.len())
    }
}

/// The map markers' types, `x y type` (the Mojave's, then the other worldspaces').
pub const MARKER_TYPES_FILE: &str = "places_types.txt";

/// A map marker's type (`TNAM`'s first byte: 0 None, 1 City … 14 Vault [documented: xEdit
/// REFR map marker data; NVForever pipboy.md §5.3]).
fn marker_type(r: &nvv_esm::RecordData) -> u8 {
    r.find(b"TNAM").and_then(|d| d.first().copied()).unwrap_or(0)
}

/// GMSTs the interface shows (the install's own language).
pub const UI_STRINGS: [&str; 25] = [
    "sTargetTypeOpenDoor",
    "sTargetTypeTalk",
    "sTargetTypeTake",
    "sSearch",
    "sTargetTypeActivate",
    "sTargetTypeOpen",
    // The Sleep / Wait menu (NVForever wait-menu.md §3, §9): the two refusals have records
    // in FalloutNV.esm [observed there]; the others are in the executable, so their
    // defaults below are New Vitas's own words.
    "sNoWaitHostilActorsNear",
    "sNoSleepHostileActorsNear",
    "sNoSleepInOwnedBed",
    "sWait",
    "sSleep",
    "sCancel",
    "sHowManyWait",
    // The container, barter, message and quantity menus (NVForever barter-menu.md §3, §7,
    // menu-xml.md §2.4): in the executable for the English game, so the defaults are the
    // words the original's screenshots show.
    "sTakeAll",
    "sAccept",
    "sExit",
    "sOk",
    "sHowMany",
    "sInventoryCaps",
    "sInventoryWeight",
    "sInventoryItems",
    // The recipe menu (NVForever crafting.md §3): its list's title and the words over
    // where a recipe is made, its skill and its ingredients.
    "sRecipes",
    "sMadeAt",
    "sSkillRequirement",
    "sIngredients",
];

/// The same strings' built-in values, used when no plugin has the GMST: the English game keeps
/// its interface defaults in the executable and only translated installs override them in
/// the master [observed: the English FalloutNV.esm has none of these six GMSTs, the Spanish
/// one had all of them].
pub const UI_DEFAULTS: [&str; 25] = [
    "Open",
    "Talk",
    "Take",
    "Search",
    "Activate",
    "Open",
    "Enemies are near: no waiting now.",
    "Enemies are near: no sleeping now.",
    "This bed is someone else's.",
    "Wait",
    "Sleep",
    "Cancel",
    "Hours to pass",
    "Take All",
    "Accept",
    "Exit",
    "OK",
    "How many?",
    "Caps",
    "Wg",
    "Items",
    "Recipes",
    "Made At",
    "Skill",
    "Ingredients",
];

impl<'a> Cooker<'a> {
    /// Writes `ui/`: the nine interface fonts (`font<n>.fnt` and its `.tex` picture, as the
    /// game's `Fallout_default.ini` `sFontFile_<n>` names them) and `strings.txt` (`key=value`:
    /// the GMSTs of [`UI_STRINGS`] and `world` = the worldspace's FULL name).
    pub fn cook_ui(&mut self, world: u32, font_files: &[(u32, String)]) -> std::io::Result<usize> {
        let dir = self.out.join("ui");
        std::fs::create_dir_all(dir.join("fonts"))?;
        let mut fonts = 0;
        for (n, fnt) in font_files {
            let fnt = fnt.to_ascii_lowercase().replace('/', "\\");
            let Some(bytes) = self.vfs.read(&fnt) else { continue };
            let tex = fnt.trim_end_matches(".fnt").to_string() + "_0_lod_a.tex";
            let Some(tex_bytes) = self.vfs.read(&tex) else { continue };
            std::fs::write(dir.join("fonts").join(format!("font{n}.fnt")), bytes)?;
            std::fs::write(dir.join("fonts").join(format!("font{n}.tex")), tex_bytes)?;
            fonts += 1;
        }
        // In the cook's code page (a translation's GMSTs and names).
        let text_of = |d: Vec<u8>| nvv_cooked::text::decode_z(&d);
        let mut found: HashMap<String, String> = HashMap::new();
        for loc in self.store.of_type(b"GMST").collect::<Vec<_>>() {
            let Ok(r) = self.store.read(&loc) else { continue };
            let Some(ed) = r.edid() else { continue };
            if UI_STRINGS.contains(&ed.as_str()) {
                if let Some(v) = r.find(b"DATA") {
                    found.insert(ed, text_of(v));
                }
            }
        }
        let mut lines = String::new();
        for (key, default) in UI_STRINGS.iter().zip(UI_DEFAULTS) {
            lines += &format!("{key}={}\n", found.get(*key).map_or(default, |v| v.as_str()));
        }
        if let Some(w) = self.store.get(world)? {
            if let Some(full) = w.find(b"FULL") {
                lines += &format!("world={}\n", text_of(full));
            }
        }
        std::fs::write(dir.join("strings.txt"), lines)?;
        Ok(fonts)
    }
}

fn to_grade(g: &nvv_esm::sky::Grade) -> nvv_cooked::sky::Grade {
    nvv_cooked::sky::Grade {
        saturation: g.saturation,
        contrast_avg_lum: g.contrast_avg_lum,
        contrast: g.contrast,
        brightness: g.brightness,
        tint: g.tint,
        tint_amount: g.tint_amount,
    }
}

/// A reference's transform: rotation (row-major, rotates column vectors) · scale, then translation.
struct Xform {
    r: [[f32; 3]; 3],
    s: f32,
    t: [f32; 3],
}

impl Xform {
    fn of(p: &Placement) -> Xform {
        Xform { r: p.rotation(), s: p.scale, t: p.pos }
    }
    fn point(&self, v: [f32; 3]) -> [f32; 3] {
        let r = &self.r;
        let v = [v[0] * self.s, v[1] * self.s, v[2] * self.s];
        [
            self.t[0] + r[0][0] * v[0] + r[0][1] * v[1] + r[0][2] * v[2],
            self.t[1] + r[1][0] * v[0] + r[1][1] * v[1] + r[1][2] * v[2],
            self.t[2] + r[2][0] * v[0] + r[2][1] * v[1] + r[2][2] * v[2],
        ]
    }
    fn normal(&self, n: [f32; 3]) -> [f32; 3] {
        let r = &self.r;
        let v = [
            r[0][0] * n[0] + r[0][1] * n[1] + r[0][2] * n[2],
            r[1][0] * n[0] + r[1][1] * n[1] + r[1][2] * n[2],
            r[2][0] * n[0] + r[2][1] * n[1] + r[2][2] * n[2],
        ];
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

fn vertex_of(part: &Part, i: usize, xf: &Xform, origin: [f32; 3]) -> ([f32; 3], [f32; 3], [f32; 2], [u8; 4]) {
    let w = xf.point(part.positions[i]);
    let n = xf.normal(part.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]));
    let uv = part.uvs.get(i).copied().unwrap_or([0.0, 0.0]);
    let c = part.colors.get(i).copied().unwrap_or([255; 4]);
    ([w[0] - origin[0], w[1] - origin[1], w[2] - origin[2]], n, uv, c)
}

/// Area-weighted vertex normals for meshes stored without them (LOD terrain), facing up.
fn face_normals(pos: &[[f32; 3]], idx: &[u32]) -> Vec<[f32; 3]> {
    let mut n = vec![[0f32; 3]; pos.len()];
    for t in idx.chunks_exact(3) {
        let (a, b, c) = (pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]);
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let mut f = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        if f[2] < 0.0 {
            f = [-f[0], -f[1], -f[2]]; // terrain faces up whichever way a triangle is wound
        }
        for &i in t {
            for k in 0..3 {
                n[i as usize][k] += f[k];
            }
        }
    }
    for v in &mut n {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        *v = if l > 0.0 { [v[0] / l, v[1] / l, v[2] / l] } else { [0.0, 0.0, 1.0] };
    }
    n
}


/// A reference's rotation from its stored angles (radians), row-major, `v' = M v`: as
/// `nvv_esm::typed::Placement::rotation` turns a placed reference.
fn ref_rotation(a: [f32; 3]) -> [[f32; 3]; 3] {
    let (sx, cx) = (-a[0]).sin_cos();
    let (sy, cy) = (-a[1]).sin_cos();
    let (sz, cz) = (-a[2]).sin_cos();
    let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
    let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
    let mul = |a: [[f32; 3]; 3], b: [[f32; 3]; 3]| {
        let mut m = [[0.0f32; 3]; 3];
        for (i, row) in m.iter_mut().enumerate() {
            for (j, c) in row.iter_mut().enumerate() {
                *c = (0..3).map(|k| a[i][k] * b[k][j]).sum();
            }
        }
        m
    };
    mul(mul(rx, ry), rz)
}
