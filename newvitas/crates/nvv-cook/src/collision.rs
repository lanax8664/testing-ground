//! Collision cooking: the solid Havok shapes of a cell's static references (NVForever's
//! `fnv-collide` reads them out of the NIFs) as triangles in world space, written per cell and
//! per interior (`nvv_cooked::collision`). Boxes, spheres and capsules become small
//! polyhedra, convex hulls are triangulated (parry3d's hull), triangle meshes are kept.
//! Left out: moving bodies (clutter that physics would push around) and the clutter, weapon,
//! biped and small-debris layers; references with a primitive (triggers, markers) and
//! initially disabled ones.

use crate::{Cooker, Xform};
use fnv_collide::shape::{Iso, Motion, Shape};
use nvv_cooked::collision::CollisionFile;
use nvv_esm::typed::Placement;
use std::rc::Rc;

/// Havok layers the player does not stand on or bump into [observed counts and names:
/// NVForever collision.md §4]: CLUTTER 4, WEAPON 5, BIPED 8, DEBRIS_SMALL 19,
/// DEBRIS_LARGE 20, and the non-collidable 15. TRANSPARENT_SMALL 26 is solid to the player:
/// the chain-link fences (clutter\clfence), the gated walls, the catwalks' grating and the
/// holding tanks are on it, things shots go through but the player does not (2026-12-02:
/// left out, the Vita walked through every chain-link fence).
const SKIP_LAYERS: [u8; 6] = [4, 5, 8, 15, 19, 20];

/// TRANSPARENT_SMALL: kept apart in the file as see-through (solid to bodies, passed by
/// shots and sight, `CollisionFile::see_through`).
const SEE_THROUGH_LAYER: u8 = 26;

type Tri = [[f32; 3]; 3];

/// A model's static collision in model space: the solid triangles and the see-through ones.
#[derive(Debug, Default)]
pub struct ModelTris {
    pub solid: Vec<Tri>,
    pub see_through: Vec<Tri>,
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Triangles of a convex point set (its hull).
fn hull(points: &[[f32; 3]], iso: &Iso, out: &mut Vec<Tri>) {
    if points.len() < 4 {
        return;
    }
    let pts: Vec<parry3d::math::Vector3> = points.iter().map(|p| parry3d::math::Vector3::new(p[0], p[1], p[2])).collect();
    let Ok((v, idx)) = parry3d::transformation::try_convex_hull(&pts) else { return };
    for t in idx {
        let p = |i: u32| {
            let q = v[i as usize];
            iso.apply([q.x, q.y, q.z])
        };
        out.push([p(t[0]), p(t[1]), p(t[2])]);
    }
}

/// An icosahedron's points around `c` (spheres and capsule ends).
fn ball(c: [f32; 3], r: f32, out: &mut Vec<[f32; 3]>) {
    let g = (1.0 + 5f32.sqrt()) / 2.0;
    let n = (1.0 + g * g).sqrt();
    for (a, b) in [(1.0, g), (-1.0, g), (1.0, -g), (-1.0, -g)] {
        for p in [[0.0, a, b], [a, b, 0.0], [b, 0.0, a]] {
            out.push([c[0] + r * p[0] / n, c[1] + r * p[1] / n, c[2] + r * p[2] / n]);
        }
    }
}

fn shape_tris(shape: &Shape, iso: &Iso, out: &mut Vec<Tri>) {
    match shape {
        Shape::Box { half_extents: h } => {
            let mut pts = Vec::with_capacity(8);
            for k in 0..8 {
                pts.push([if k & 1 == 0 { -h[0] } else { h[0] }, if k & 2 == 0 { -h[1] } else { h[1] }, if k & 4 == 0 { -h[2] } else { h[2] }]);
            }
            hull(&pts, iso, out);
        }
        Shape::Sphere { radius } => {
            let mut pts = Vec::new();
            ball([0.0; 3], *radius, &mut pts);
            hull(&pts, iso, out);
        }
        Shape::Capsule { a, b, radius } => {
            let mut pts = Vec::new();
            ball(*a, *radius, &mut pts);
            ball(*b, *radius, &mut pts);
            hull(&pts, iso, out);
        }
        Shape::ConvexHull { points } => hull(points, iso, out),
        Shape::TriMesh { vertices, triangles, .. } => {
            for t in triangles {
                let (Some(a), Some(b), Some(c)) = (vertices.get(t[0] as usize), vertices.get(t[1] as usize), vertices.get(t[2] as usize)) else { continue };
                let tri = [iso.apply(*a), iso.apply(*b), iso.apply(*c)];
                // Degenerate triangles carry no surface.
                let (u, v) = (sub(tri[1], tri[0]), sub(tri[2], tri[0]));
                let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                if n[0] * n[0] + n[1] * n[1] + n[2] * n[2] > 1e-6 {
                    out.push(tri);
                }
            }
        }
        Shape::Compound { children } => {
            for (ciso, c) in children {
                shape_tris(c, &iso.compose(ciso), out);
            }
        }
    }
}

/// A collision object's solid triangles in its node's space (the body's own transform
/// applied): none for a moving body or one on a layer the player passes through. An
/// object that moves in place carries them under its node (`nvv_cooked::objects`).
pub fn body_triangles(o: &fnv_collide::shape::CollisionObject) -> Vec<Tri> {
    let mut out = Vec::new();
    if o.motion != Motion::Dynamic && !SKIP_LAYERS.contains(&o.layer) {
        shape_tris(&o.shape, &o.body_transform, &mut out);
    }
    out
}

/// What [`Cooker::cook_collision_cell`] and friends wrote.
#[derive(Debug, Default, Clone)]
pub struct CollisionStats {
    pub files: usize,
    pub triangles: usize,
    pub models_with_collision: usize,
    pub bytes: usize,
}

impl<'a> Cooker<'a> {
    /// A model's static collision as triangles in model space (cached).
    fn model_collision(&mut self, path: &str) -> Option<Rc<ModelTris>> {
        if let Some(c) = self.collision_models.get(path) {
            return c.clone();
        }
        let tris = self.vfs.read(path).and_then(|bytes| {
            let file = fnv_nif::file::NifFile::parse(&bytes, Some(&self.schema)).ok()?;
            let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &self.schema);
            let (objects, _) = fnv_collide::nif::collision_objects(&file, &dec);
            let mut out = ModelTris::default();
            for o in objects.iter().filter(|o| o.motion != Motion::Dynamic && !SKIP_LAYERS.contains(&o.layer)) {
                let to = if o.layer == SEE_THROUGH_LAYER { &mut out.see_through } else { &mut out.solid };
                shape_tris(&o.shape, &o.node_transform.compose(&o.body_transform), to);
            }
            (!out.solid.is_empty() || !out.see_through.is_empty()).then(|| Rc::new(out))
        });
        if tris.is_some() {
            self.collision_stats.models_with_collision += 1;
        }
        self.collision_models.insert(path.to_string(), tris.clone());
        tris
    }

    /// How model `path`'s collision counts for loose objects: its dynamic bodies off the
    /// non-collidable layer, and the rest (cached).
    pub fn loose_bodies(&mut self, path: &str) -> nvv_cooked::loose::Bodies {
        if let Some(b) = self.body_counts.get(path) {
            return *b;
        }
        let b = self
            .vfs
            .read(path)
            .and_then(|bytes| {
                let file = fnv_nif::file::NifFile::parse(&bytes, Some(&self.schema)).ok()?;
                let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &self.schema);
                let (objects, _) = fnv_collide::nif::collision_objects(&file, &dec);
                let dynamic = objects.iter().filter(|o| o.motion == Motion::Dynamic && o.layer as i64 != nvv_cooked::loose::LAYER_NONCOLLIDABLE).count();
                Some(nvv_cooked::loose::Bodies { dynamic, other: objects.len() - dynamic })
            })
            .unwrap_or_default();
        self.body_counts.insert(path.to_string(), b);
        b
    }

    /// Whether placed reference `p` is drawn on its own because the game shows and hides it
    /// (`nvv_cooked::loose::toggled`: an enable parent here; the initially disabled are
    /// left out already). Its collision and its look then stay out of the cell's bake.
    pub fn is_toggled(&self, p: &Placement) -> bool {
        (p.enable_parent != 0 || self.script_toggled.has(p.form_id, p.base)) && self.store.get(p.base).ok().flatten().is_some_and(|b| nvv_cooked::loose::toggled(b.header.sig, false, true))
    }

    /// Whether placed reference `p` (model `path`) is a loose object (`nvv_cooked::loose`).
    pub fn is_loose(&mut self, p: &Placement, path: &str) -> bool {
        let Some(sig) = self.store.get(p.base).ok().flatten().map(|b| b.header.sig) else { return false };
        let posed = nvv_esm::typed::ragdoll_bones(p.form_id).is_some();
        let bodies = self.loose_bodies(path);
        nvv_cooked::loose::kind(sig, bodies, posed).is_some()
    }

    /// Collision of placed references, relative to `origin`: the solid triangles first, then
    /// the see-through ones.
    fn collision_of(&mut self, placements: &[Placement], origin: [f32; 3]) -> CollisionFile {
        let mut out = Vec::new();
        let mut clear = Vec::new();
        for p in placements {
            if p.initially_disabled() || p.primitive || self.is_toggled(p) || self.animated.contains(&p.form_id) {
                continue;
            }
            let Some(path) = self.store.model_of(p.base).ok().flatten() else { continue };
            if path.ends_with(".spt") || crate::is_marker_model(&path) {
                continue;
            }
            let Some(tris) = self.model_collision(&path) else { continue };
            let xf = Xform::of(p);
            out.extend(tris.solid.iter().map(|t| t.map(|v| sub(xf.point(v), origin))));
            clear.extend(tris.see_through.iter().map(|t| t.map(|v| sub(xf.point(v), origin))));
        }
        let see_through = clear.len() as u32;
        out.extend(clear);
        CollisionFile { origin, triangles: out, see_through }
    }

    /// Writes a cell's collision file (persistent references included).
    pub fn cook_collision_cell(&mut self, world: u32, scene: &nvv_esm::SceneCell) -> std::io::Result<()> {
        let grid = scene.grid.unwrap_or((0, 0));
        let origin = [grid.0 as f32 * 4096.0 + 2048.0, grid.1 as f32 * 4096.0 + 2048.0, 0.0];
        let mut placements = scene.placements.clone();
        placements.extend(self.persistent_at(world, grid)?.iter().copied());
        let file = self.collision_of(&placements, origin);
        if file.triangles.is_empty() {
            return Ok(());
        }
        self.write_collision(&nvv_cooked::collision::cell_path(&self.out, world, grid), file)
    }

    /// Writes an interior's collision file.
    pub fn cook_collision_interior(&mut self, cell: u32) -> std::io::Result<()> {
        let Some(c) = self.store.cell(cell) else { return Ok(()) };
        let scene = self.store.load_scene_cell(c)?;
        let origin = scene.placements.first().map_or([0.0; 3], |p| p.pos.map(|v| v.round()));
        let file = self.collision_of(&scene.placements, origin);
        if file.triangles.is_empty() {
            return Ok(());
        }
        self.write_collision(&nvv_cooked::collision::interior_path(&self.out, cell), file)
    }

    fn write_collision(&mut self, path: &std::path::Path, file: CollisionFile) -> std::io::Result<()> {
        let bytes = file.to_packed();
        self.collision_stats.files += 1;
        self.collision_stats.triangles += file.triangles.len();
        self.collision_stats.bytes += bytes.len();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, bytes)
    }
}
