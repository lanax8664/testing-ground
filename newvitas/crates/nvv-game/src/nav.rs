//! Navigation over the cooked navmeshes (`nvv_cooked::nav`, made by `nvv-navcook` from
//! NVForever's nav graph): the cells around a point (3×3 outside, the whole interior
//! inside) read on workers, the triangle under a point, A* over triangles and the funnel
//! ("simple stupid funnel") to straighten the corridor into waypoints, and the navmesh's
//! height under a point (creatures walk on it, floors of interiors included).
//!
//! NVForever's own `fnv_nav` keeps the whole load order's graph; this keeps a few cells, as
//! the Vita's memory wants.

use glam::{Vec2, Vec3};
use nvv_cooked::interiors::Place;
use nvv_cooked::nav::{exterior_path, interior_path, NavFile, NONE};
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

const CELL: f32 = 4096.0;
const BUCKET: f32 = 512.0;
/// Most triangles A* opens before giving up.
const MAX_OPEN: usize = 4000;
/// A point is on a triangle whose plane is within this below or above it.
const BELOW: f32 = 160.0;
const ABOVE: f32 = 80.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Ext(u32, i32, i32),
    Int(u32),
}

struct Tri {
    id: u32,
    p: [Vec3; 3],
    next: [u32; 3],
    centre: Vec3,
}

/// A cell's triangles and a bucket grid over them for point lookups.
pub struct NavCell {
    tris: Vec<Tri>,
    origin: Vec2,
    cols: usize,
    rows: usize,
    buckets: Vec<Vec<u32>>,
}

impl NavCell {
    fn build(f: &NavFile) -> NavCell {
        let tris: Vec<Tri> = f
            .tris
            .iter()
            .map(|t| {
                let p = t.v.map(|v| Vec3::from(f.vertices[v as usize]));
                Tri { id: t.id, p, next: t.next, centre: (p[0] + p[1] + p[2]) / 3.0 }
            })
            .collect();
        let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for t in &tris {
            for p in &t.p {
                lo = lo.min(p.truncate());
                hi = hi.max(p.truncate());
            }
        }
        if tris.is_empty() {
            lo = Vec2::ZERO;
            hi = Vec2::ZERO;
        }
        let cols = (((hi.x - lo.x) / BUCKET).ceil() as usize).clamp(1, 256);
        let rows = (((hi.y - lo.y) / BUCKET).ceil() as usize).clamp(1, 256);
        let mut buckets = vec![Vec::new(); cols * rows];
        for (i, t) in tris.iter().enumerate() {
            let (a, b) = (t.p.iter().fold(Vec2::splat(f32::MAX), |m, p| m.min(p.truncate())), t.p.iter().fold(Vec2::splat(f32::MIN), |m, p| m.max(p.truncate())));
            let c0 = (((a.x - lo.x) / BUCKET) as usize).min(cols - 1);
            let c1 = (((b.x - lo.x) / BUCKET) as usize).min(cols - 1);
            let r0 = (((a.y - lo.y) / BUCKET) as usize).min(rows - 1);
            let r1 = (((b.y - lo.y) / BUCKET) as usize).min(rows - 1);
            for r in r0..=r1 {
                for c in c0..=c1 {
                    buckets[r * cols + c].push(i as u32);
                }
            }
        }
        NavCell { tris, origin: lo, cols, rows, buckets }
    }

    fn bucket(&self, p: Vec2) -> Option<&[u32]> {
        let d = p - self.origin;
        if d.x < 0.0 || d.y < 0.0 {
            return None;
        }
        let (c, r) = ((d.x / BUCKET) as usize, (d.y / BUCKET) as usize);
        (c < self.cols && r < self.rows).then(|| self.buckets[r * self.cols + c].as_slice())
    }
}

fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

/// Height of the triangle's plane at `p` (x, y).
fn plane_z(t: &[Vec3; 3], p: Vec2) -> f32 {
    let n = (t[1] - t[0]).cross(t[2] - t[0]);
    if n.z.abs() < 1e-6 {
        return t[0].z.max(t[1].z).max(t[2].z);
    }
    t[0].z - (n.x * (p.x - t[0].x) + n.y * (p.y - t[0].y)) / n.z
}

fn inside(t: &[Vec3; 3], p: Vec2) -> bool {
    let (a, b, c) = (t[0].truncate(), t[1].truncate(), t[2].truncate());
    let (d1, d2, d3) = (cross(b - a, p - a), cross(c - b, p - b), cross(a - c, p - c));
    let neg = d1 < -1e-3 || d2 < -1e-3 || d3 < -1e-3;
    let pos = d1 > 1e-3 || d2 > 1e-3 || d3 > 1e-3;
    !(neg && pos)
}

type Loaded = (Key, Option<NavCell>);

pub struct NavWorld {
    dir: PathBuf,
    cells: HashMap<Key, NavCell>,
    /// Triangle id → (cell, index in it).
    index: HashMap<u32, (Key, u32)>,
    pending: HashSet<Key>,
    missing: HashSet<Key>,
    tx: Sender<Loaded>,
    rx: Receiver<Loaded>,
    /// Read on the calling thread (tests, the PC examples).
    pub sync: bool,
}

/// What A* found: waypoints from the start to the goal (the start left out).
pub type Waypoints = Vec<Vec3>;

impl NavWorld {
    pub fn new(dir: &Path) -> NavWorld {
        let (tx, rx) = channel();
        NavWorld { dir: dir.to_path_buf(), cells: HashMap::new(), index: HashMap::new(), pending: HashSet::new(), missing: HashSet::new(), tx, rx, sync: false }
    }

    /// Whether any navmesh was cooked.
    pub fn available(dir: &Path) -> bool {
        dir.join(nvv_cooked::nav::NAV_DIR).is_dir()
    }

    pub fn triangle_count(&self) -> usize {
        self.cells.values().map(|c| c.tris.len()).sum()
    }

    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    fn read(dir: &Path, key: Key) -> Option<NavCell> {
        let rel = match key {
            Key::Ext(w, x, y) => exterior_path(w, x, y),
            Key::Int(c) => interior_path(c),
        };
        let bytes = std::fs::read(dir.join(rel)).ok()?;
        NavFile::from_bytes(&bytes).ok().map(|f| NavCell::build(&f))
    }

    fn insert(&mut self, key: Key, cell: Option<NavCell>) {
        self.pending.remove(&key);
        match cell {
            Some(c) => {
                for (i, t) in c.tris.iter().enumerate() {
                    self.index.insert(t.id, (key, i as u32));
                }
                self.cells.insert(key, c);
            }
            None => {
                self.missing.insert(key);
            }
        }
    }

    /// Keeps the cells around `pos` in `place` (3×3 outside, the interior inside) and frees
    /// the others; new ones are read with `spawn` (or here when `sync`).
    pub fn update(&mut self, place: Place, pos: Vec3, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        while let Ok((k, c)) = self.rx.try_recv() {
            self.insert(k, c);
        }
        let want: Vec<Key> = match place {
            Place::Interior(c) => vec![Key::Int(c)],
            Place::Exterior(w) => {
                let (gx, gy) = ((pos.x / CELL).floor() as i32, (pos.y / CELL).floor() as i32);
                (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| Key::Ext(w, gx + dx, gy + dy))).collect()
            }
        };
        let gone: Vec<Key> = self.cells.keys().copied().filter(|k| !want.contains(k)).collect();
        for k in gone {
            if let Some(c) = self.cells.remove(&k) {
                for t in &c.tris {
                    self.index.remove(&t.id);
                }
            }
        }
        self.missing.retain(|k| want.contains(k));
        for k in want {
            if self.cells.contains_key(&k) || self.pending.contains(&k) || self.missing.contains(&k) {
                continue;
            }
            if self.sync {
                let c = Self::read(&self.dir, k);
                self.insert(k, c);
            } else {
                self.pending.insert(k);
                let (dir, tx) = (self.dir.clone(), self.tx.clone());
                spawn(Box::new(move || {
                    let _ = tx.send((k, Self::read(&dir, k)));
                }));
            }
        }
    }

    fn tri(&self, id: u32) -> Option<&Tri> {
        let (k, i) = self.index.get(&id)?;
        self.cells.get(k).map(|c| &c.tris[*i as usize])
    }

    /// The triangle under `pos` (its plane within a step below or above), the nearest in
    /// height when several are.
    pub fn tri_at(&self, pos: Vec3) -> Option<u32> {
        let p = pos.truncate();
        let mut best: Option<(u32, f32)> = None;
        for c in self.cells.values() {
            let Some(list) = c.bucket(p) else { continue };
            for &i in list {
                let t = &c.tris[i as usize];
                if !inside(&t.p, p) {
                    continue;
                }
                let dz = plane_z(&t.p, p) - pos.z;
                if dz > ABOVE || dz < -BELOW {
                    continue;
                }
                if best.is_none_or(|(_, b)| dz.abs() < b) {
                    best = Some((t.id, dz.abs()));
                }
            }
        }
        best.map(|b| b.0)
    }

    /// The triangle nearest `pos` within `radius` (by its centre), for a goal off the mesh.
    pub fn nearest(&self, pos: Vec3, radius: f32) -> Option<u32> {
        let mut best: Option<(u32, f32)> = None;
        for c in self.cells.values() {
            for t in &c.tris {
                let d = t.centre.distance(pos);
                if d < radius && best.is_none_or(|(_, b)| d < b) {
                    best = Some((t.id, d));
                }
            }
        }
        best.map(|b| b.0)
    }

    /// The navmesh's height under `pos`, if a triangle is there.
    pub fn height_at(&self, pos: Vec3) -> Option<f32> {
        let t = self.tri(self.tri_at(pos)?)?;
        Some(plane_z(&t.p, pos.truncate()))
    }

    /// A path from `from` to `to` over the loaded navmesh: waypoints (the start left out,
    /// the goal last). None when either end is off the mesh or no way joins them.
    pub fn path(&self, from: Vec3, to: Vec3) -> Option<Waypoints> {
        let start = self.tri_at(from)?;
        let goal = self.tri_at(to).or_else(|| self.nearest(to, 300.0))?;
        let corridor = self.astar(start, goal, to)?;
        let goal_pos = if self.tri_at(to) == Some(goal) { to } else { self.tri(goal)?.centre };
        Some(self.funnel(&corridor, from, goal_pos))
    }

    /// A* over triangles (cost and estimate: distances between centres).
    fn astar(&self, start: u32, goal: u32, to: Vec3) -> Option<Vec<u32>> {
        #[derive(PartialEq)]
        struct Open(f32, u32);
        impl Eq for Open {}
        impl PartialOrd for Open {
            fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(o))
            }
        }
        impl Ord for Open {
            fn cmp(&self, o: &Self) -> std::cmp::Ordering {
                o.0.total_cmp(&self.0)
            }
        }
        let mut open = BinaryHeap::new();
        let mut came: HashMap<u32, u32> = HashMap::new();
        let mut cost: HashMap<u32, f32> = HashMap::new();
        cost.insert(start, 0.0);
        open.push(Open(0.0, start));
        let mut opened = 0;
        while let Some(Open(_, cur)) = open.pop() {
            if cur == goal {
                let mut out = vec![goal];
                let mut c = goal;
                while let Some(&p) = came.get(&c) {
                    out.push(p);
                    c = p;
                }
                out.reverse();
                return Some(out);
            }
            opened += 1;
            if opened > MAX_OPEN {
                return None;
            }
            let Some(t) = self.tri(cur) else { continue };
            let g = cost[&cur];
            for &n in &t.next {
                if n == NONE {
                    continue;
                }
                let Some(nt) = self.tri(n) else { continue };
                let ng = g + t.centre.distance(nt.centre);
                if cost.get(&n).is_none_or(|&c| ng < c) {
                    cost.insert(n, ng);
                    came.insert(n, cur);
                    open.push(Open(ng + nt.centre.distance(to), n));
                }
            }
        }
        None
    }

    /// The shared edge of `a` and `b` as (left, right) for one walking from `a` into `b`.
    fn portal(&self, a: u32, b: u32) -> Option<(Vec3, Vec3)> {
        let ta = self.tri(a)?;
        let k = ta.next.iter().position(|&n| n == b)?;
        let (u, v) = (ta.p[k], ta.p[(k + 1) % 3]);
        let tb = self.tri(b)?;
        let d = (tb.centre - ta.centre).truncate();
        // Left of the way: positive cross product (x east, y north).
        Some(if cross(d, (u - ta.centre).truncate()) >= cross(d, (v - ta.centre).truncate()) { (u, v) } else { (v, u) })
    }

    /// Straightens a corridor of triangles into waypoints (the simple stupid funnel).
    fn funnel(&self, corridor: &[u32], from: Vec3, to: Vec3) -> Waypoints {
        let mut portals: Vec<(Vec3, Vec3)> = vec![(from, from)];
        for w in corridor.windows(2) {
            if let Some(p) = self.portal(w[0], w[1]) {
                portals.push(p);
            }
        }
        portals.push((to, to));
        // area > 0: c is left of a→b.
        let area = |a: Vec3, b: Vec3, c: Vec3| cross((b - a).truncate(), (c - a).truncate());
        let mut out = Vec::new();
        let (mut apex, mut left, mut right) = (from, from, from);
        let (mut left_i, mut right_i) = (0usize, 0usize);
        let mut i = 1;
        while i < portals.len() {
            let (l, r) = portals[i];
            // Tighten the right side.
            if area(apex, right, r) >= 0.0 {
                if apex.truncate() == right.truncate() || area(apex, left, r) < 0.0 {
                    right = r;
                    right_i = i;
                } else {
                    // The right crossed the left: the left is a corner.
                    out.push(left);
                    apex = left;
                    right = apex;
                    right_i = left_i;
                    i = left_i + 1;
                    continue;
                }
            }
            // Tighten the left side.
            if area(apex, left, l) <= 0.0 {
                if apex.truncate() == left.truncate() || area(apex, right, l) > 0.0 {
                    left = l;
                    left_i = i;
                } else {
                    out.push(right);
                    apex = right;
                    left = apex;
                    left_i = right_i;
                    i = right_i + 1;
                    continue;
                }
            }
            i += 1;
        }
        if out.last().is_none_or(|p| p.truncate() != to.truncate()) {
            out.push(to);
        }
        // Corners at the navmesh's height there.
        out.iter().map(|p| Vec3::new(p.x, p.y, self.height_at(*p + Vec3::Z * 20.0).unwrap_or(p.z))).collect()
    }

    /// Builds a world from navmesh files already in memory (tests).
    #[cfg(test)]
    fn from_files(files: Vec<NavFile>) -> NavWorld {
        let mut w = NavWorld::new(Path::new("."));
        for (k, f) in files.iter().enumerate() {
            w.insert(Key::Int(k as u32), Some(NavCell::build(f)));
        }
        w
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvv_cooked::nav::NavTri;

    /// An L of 100-unit squares (two triangles each): up the x = 0 column from y 0 to 400,
    /// then east along y 300..400 to x 400. Triangle ids are their order.
    fn ell() -> NavFile {
        let squares: Vec<(f32, f32)> = vec![(0.0, 0.0), (0.0, 100.0), (0.0, 200.0), (0.0, 300.0), (100.0, 300.0), (200.0, 300.0), (300.0, 300.0)];
        let mut f = NavFile::default();
        let mut vid: HashMap<(i32, i32), u16> = HashMap::new();
        let mut v = |f: &mut NavFile, x: f32, y: f32| -> u16 {
            *vid.entry((x as i32, y as i32)).or_insert_with(|| {
                f.vertices.push([x, y, 10.0]);
                (f.vertices.len() - 1) as u16
            })
        };
        for &(x, y) in &squares {
            let (a, b, c, d) = (v(&mut f, x, y), v(&mut f, x + 100.0, y), v(&mut f, x + 100.0, y + 100.0), v(&mut f, x, y + 100.0));
            let n = f.tris.len() as u32;
            f.tris.push(NavTri { id: n, v: [a, b, c], next: [NONE; 3], flags: 0 });
            f.tris.push(NavTri { id: n + 1, v: [a, c, d], next: [NONE; 3], flags: 0 });
        }
        // Join triangles that share an edge.
        let edges: Vec<[(u16, u16); 3]> = f.tris.iter().map(|t| [(t.v[0], t.v[1]), (t.v[1], t.v[2]), (t.v[2], t.v[0])]).collect();
        for i in 0..f.tris.len() {
            for k in 0..3 {
                let (a, b) = edges[i][k];
                for (j, e) in edges.iter().enumerate() {
                    if j != i && e.iter().any(|&(c, d)| (c == a && d == b) || (c == b && d == a)) {
                        f.tris[i].next[k] = j as u32;
                    }
                }
            }
        }
        f
    }

    #[test]
    fn finds_the_triangle_and_height() {
        let w = NavWorld::from_files(vec![ell()]);
        assert!(w.tri_at(Vec3::new(50.0, 50.0, 10.0)).is_some());
        assert_eq!(w.tri_at(Vec3::new(250.0, 50.0, 10.0)), None, "outside the L");
        assert_eq!(w.tri_at(Vec3::new(50.0, 50.0, 500.0)), None, "far above");
        assert!((w.height_at(Vec3::new(50.0, 350.0, 30.0)).unwrap() - 10.0).abs() < 1e-3);
    }

    #[test]
    fn the_path_turns_at_the_inner_corner() {
        let w = NavWorld::from_files(vec![ell()]);
        let p = w.path(Vec3::new(50.0, 20.0, 10.0), Vec3::new(380.0, 350.0, 10.0)).expect("a path");
        // One corner, the L's inner corner (100, 300), then the goal.
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(p[0].truncate().distance(Vec2::new(100.0, 300.0)) < 1e-3, "{p:?}");
        assert!(p[1].truncate().distance(Vec2::new(380.0, 350.0)) < 1e-3);
    }

    #[test]
    fn straight_where_it_can() {
        let w = NavWorld::from_files(vec![ell()]);
        let p = w.path(Vec3::new(50.0, 20.0, 10.0), Vec3::new(60.0, 380.0, 10.0)).expect("a path");
        assert_eq!(p.len(), 1, "{p:?}");
    }

    #[test]
    fn no_path_off_the_mesh() {
        let w = NavWorld::from_files(vec![ell()]);
        assert!(w.path(Vec3::new(250.0, 50.0, 10.0), Vec3::new(50.0, 50.0, 10.0)).is_none());
    }
}
