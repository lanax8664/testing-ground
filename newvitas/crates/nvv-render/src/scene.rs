//! A block of exterior cells loaded for drawing: terrain, every placed model (NIF → GPU), their
//! textures, and a draw pass with distance and frustum culling.

use crate::{placement_matrix, GpuModel, GpuPart, Lighting, Renderer};
use glam::{Mat4, Vec3, Vec4};
use nvv_esm::Store;
use std::collections::HashMap;
use std::path::Path;

/// The game's archives, lowest precedence first; reads search from the highest.
pub struct Vfs {
    archives: Vec<fnv_bsa::Archive>,
}

impl Vfs {
    /// Opens the archives that exist: the base game's, Update.bsa, then each plugin's
    /// `<plugin> - Main.bsa` in load order.
    pub fn open(data_dir: &Path, plugins: &[&str]) -> Vfs {
        let mut names: Vec<String> = ["Fallout - Textures.bsa", "Fallout - Textures2.bsa", "Fallout - Meshes.bsa", "Fallout - Misc.bsa", "Update.bsa"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        for p in plugins.iter().skip(1) {
            let stem = p.rsplit_once('.').map_or(*p, |(s, _)| s);
            names.push(format!("{stem} - Main.bsa"));
        }
        let archives = names.iter().filter_map(|n| fnv_bsa::Archive::open(data_dir.join(n)).ok()).collect();
        Vfs { archives }
    }

    pub fn archive_count(&self) -> usize {
        self.archives.len()
    }

    pub fn read(&mut self, path: &str) -> Option<Vec<u8>> {
        for a in self.archives.iter_mut().rev() {
            if let Some((fi, i)) = a.find(path) {
                let rec = a.folders[fi].files[i].clone();
                return a.extract(&rec).ok();
            }
        }
        None
    }
}

pub struct Instance {
    pub model: usize,
    pub matrix: Mat4,
    pub center: Vec3,
    pub radius: f32,
}

#[derive(Default, Clone, Debug)]
pub struct LoadStats {
    pub cells: usize,
    pub placements: usize,
    pub instances: usize,
    pub models: usize,
    pub models_failed: usize,
    pub speedtrees_skipped: usize,
    pub parts: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub textures: usize,
    pub textures_missing: usize,
    pub texture_bytes: usize,
    pub mesh_bytes: usize,
    pub ms_records: f32,
    pub ms_models: f32,
    pub ms_terrain: f32,
}

#[derive(Default)]
pub struct Scene {
    pub models: Vec<GpuModel>,
    pub instances: Vec<Instance>,
    /// Terrain parts in world space: opaque bases first, then blended layers in order.
    pub terrain: Vec<GpuPart>,
    heights: HashMap<(i32, i32), Box<[f32]>>,
    pub stats: LoadStats,
}

fn ms_since(t: std::time::Instant) -> f32 {
    t.elapsed().as_secs_f32() * 1000.0
}

fn texture_index(r: &mut Renderer, vfs: &mut Vfs, path: &Option<String>, skip_mips: u32, stats: &mut LoadStats) -> Option<usize> {
    let path = path.as_ref()?;
    if let Some(known) = r.textures.lookup(path) {
        return known;
    }
    match vfs.read(path) {
        Some(bytes) => {
            let before = r.textures.bytes;
            let id = r.textures.load_dds(&r.gl, path, &bytes, skip_mips);
            if id.is_some() {
                stats.textures += 1;
                stats.texture_bytes += r.textures.bytes - before;
            } else {
                stats.textures_missing += 1;
            }
            id
        }
        None => {
            r.textures.mark_missing(path);
            stats.textures_missing += 1;
            None
        }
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

impl Scene {
    /// Loads the (2·radius+1)² exterior cells around `centre` of `world`.
    #[allow(clippy::too_many_arguments)]
    pub fn load_block(
        r: &mut Renderer,
        store: &Store,
        vfs: &mut Vfs,
        schema: &fnv_nif::schema::Schema,
        world: u32,
        centre: (i32, i32),
        radius: i32,
        skip_mips: u32,
    ) -> Scene {
        let mut scene = Scene::default();
        let mut st = LoadStats::default();

        let t = std::time::Instant::now();
        let mut cells = Vec::new();
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if let Some(c) = store.exterior_cell(world, centre.0 + dx, centre.1 + dy) {
                    if let Ok(sc) = store.load_scene_cell(c) {
                        cells.push(sc);
                    }
                }
            }
        }
        st.cells = cells.len();
        st.ms_records = ms_since(t);

        // Models.
        let t = std::time::Instant::now();
        let mut model_of_base: HashMap<u32, Option<usize>> = HashMap::new();
        let mut model_of_path: HashMap<String, Option<usize>> = HashMap::new();
        for sc in &cells {
            for p in &sc.placements {
                st.placements += 1;
                if p.initially_disabled() {
                    continue;
                }
                let idx = *model_of_base.entry(p.base).or_insert_with(|| {
                    let path = store.model_of(p.base).ok().flatten()?;
                    if path.ends_with(".spt") {
                        st.speedtrees_skipped += 1;
                        return None;
                    }
                    if let Some(known) = model_of_path.get(&path) {
                        return *known;
                    }
                    let loaded = vfs.read(&path).and_then(|bytes| nvv_mesh::extract(&bytes, schema).ok());
                    let id = match loaded {
                        Some(m) if !m.parts.is_empty() => {
                            let mut gm = GpuModel { parts: Vec::new(), min: m.min, max: m.max };
                            for part in &m.parts {
                                let tex = texture_index(r, vfs, &part.texture, skip_mips, &mut st);
                                if let Ok(g) = r.upload_part(part, tex) {
                                    st.parts += 1;
                                    st.vertices += part.positions.len();
                                    st.triangles += part.indices.len() / 3;
                                    st.mesh_bytes += part.positions.len() * crate::VERTEX_BYTES as usize + part.indices.len() * 2;
                                    gm.parts.push(g);
                                }
                            }
                            scene.models.push(gm);
                            st.models += 1;
                            Some(scene.models.len() - 1)
                        }
                        Some(_) => None,
                        None => {
                            st.models_failed += 1;
                            None
                        }
                    };
                    model_of_path.insert(path, id);
                    id
                });
                if let Some(model) = idx {
                    let m = &scene.models[model];
                    let matrix = placement_matrix(p);
                    let local_c = (Vec3::from(m.min) + Vec3::from(m.max)) * 0.5;
                    let half = (Vec3::from(m.max) - Vec3::from(m.min)).length() * 0.5;
                    scene.instances.push(Instance {
                        model,
                        matrix,
                        center: matrix.transform_point3(local_c),
                        radius: half * p.scale.abs().max(0.01),
                    });
                }
            }
        }
        st.instances = scene.instances.len();
        st.ms_models = ms_since(t);

        // Terrain.
        let t = std::time::Instant::now();
        let mut layers = Vec::new();
        for sc in &cells {
            let (Some(land), Some(grid)) = (&sc.land, sc.grid) else { continue };
            if let Some(h) = &land.heights {
                scene.heights.insert(grid, h.clone());
            }
            for part in nvv_mesh::terrain::cell_parts(land, grid, &|ltex| ltex_diffuse(store, ltex)) {
                let tex = texture_index(r, vfs, &part.texture, skip_mips, &mut st);
                if let Ok(g) = r.upload_part(&part, tex) {
                    st.mesh_bytes += part.positions.len() * crate::VERTEX_BYTES as usize + part.indices.len() * 2;
                    if g.alpha.blended() {
                        layers.push(g);
                    } else {
                        scene.terrain.push(g);
                    }
                }
            }
        }
        scene.terrain.extend(layers);
        st.ms_terrain = ms_since(t);
        scene.stats = st;
        scene
    }

    /// Terrain height at a world position (nearest vertex), if that cell is loaded.
    pub fn height_at(&self, x: f32, y: f32) -> Option<f32> {
        let gx = (x / 4096.0).floor() as i32;
        let gy = (y / 4096.0).floor() as i32;
        let h = self.heights.get(&(gx, gy))?;
        let col = (((x - gx as f32 * 4096.0) / 128.0).round() as usize).min(32);
        let row = (((y - gy as f32 * 4096.0) / 128.0).round() as usize).min(32);
        Some(h[row * 33 + col])
    }

    /// Draws everything visible: opaque and alpha-tested models, terrain (bases, then
    /// layers), then blended model parts.
    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, camera: Vec3, light: &Lighting, clear: [f32; 4]) {
        let planes = frustum_planes(viewproj);
        let max_dist = light.fog_far;
        let visible: Vec<&Instance> = self
            .instances
            .iter()
            .filter(|i| i.center.distance(camera) - i.radius < max_dist && sphere_visible(&planes, i.center, i.radius))
            .collect();
        r.begin(viewproj, camera, light, clear);
        for inst in &visible {
            for part in self.models[inst.model].parts.iter().filter(|p| !p.alpha.blended()) {
                r.draw(part, &inst.matrix, false);
            }
        }
        for part in &self.terrain {
            r.draw(part, &Mat4::IDENTITY, part.alpha.blended());
        }
        for inst in &visible {
            for part in self.models[inst.model].parts.iter().filter(|p| p.alpha.blended()) {
                r.draw(part, &inst.matrix, false);
            }
        }
        r.end();
    }
}

fn frustum_planes(m: &Mat4) -> [Vec4; 6] {
    let row = |i: usize| Vec4::new(m.x_axis[i], m.y_axis[i], m.z_axis[i], m.w_axis[i]);
    let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
    [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r3 + r2, r3 - r2]
}

fn sphere_visible(planes: &[Vec4; 6], c: Vec3, r: f32) -> bool {
    planes.iter().all(|p| p.truncate().dot(c) + p.w >= -r * p.truncate().length())
}
