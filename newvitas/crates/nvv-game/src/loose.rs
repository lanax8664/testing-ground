//! The loose objects of the world (`actors/loose.txt`, `nvv_cooked::loose`): where each
//! is now, which are near the player, and which one a ray from the eye meets first.

use glam::{Mat3, Mat4, Quat, Vec3};
use nvv_cooked::interiors::Place;
use nvv_cooked::loose::Loose;
use std::collections::HashMap;
use std::path::Path;

/// How far from the eye a loose object can be taken or held, game units [NVForever
/// grab.md §3: the activation reach, 150].
pub const REACH: f32 = 150.0;
/// A held object is kept at least this far ahead of the eye [NVForever grab.md §3: 50].
pub const MIN_HOLD: f32 = 50.0;
/// Heaviest object picked up, and the weight from which the player walks while holding,
/// kg [NVForever grab.md §3: 100 and 25, for the plugins set neither setting].
pub const MAX_WEIGHT: f32 = 100.0;
pub const WALK_WEIGHT: f32 = 25.0;
/// Touches this near the screen's edges are thumbs holding the Vita, not gestures,
/// points [design].
pub const BEZEL: f32 = 24.0;
/// Width and height of an exterior grid cell, game units.
const CELL: f32 = 4096.0;

/// One loose object and where it is now (kept small: there are some 22,000).
#[derive(Clone, Debug)]
pub struct LooseObj {
    pub form_id: u32,
    pub base: u32,
    pub place: Place,
    /// Where it is now and how it is turned (moved by physics or scripts since it was
    /// cooked), and its scale.
    pub pos: Vec3,
    pub rot: Quat,
    pub scale: f32,
    /// Indices into [`LooseSet::models`] and [`LooseSet::names`].
    pub model: u16,
    pub name: u16,
    pub mass: f32,
    pub centre: [f32; 3],
    pub half: [f32; 3],
    pub item: bool,
    pub holdable: bool,
    pub disabled: bool,
    /// Shown and hidden by the game's Enable and Disable, never moved
    /// (`nvv_cooked::loose::toggled`).
    pub fixed: bool,
    /// Taken by the player (gone from the world).
    pub taken: bool,
}

impl LooseObj {
    /// Its world matrix now.
    pub fn pose(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(Vec3::splat(self.scale), self.rot, self.pos)
    }

    /// Puts it at world matrix `m` (uniform scale kept).
    pub fn set_pose(&mut self, m: &Mat4) {
        let (_, q, t) = m.to_scale_rotation_translation();
        if q.is_finite() && t.is_finite() {
            self.pos = t;
            self.rot = q.normalize();
        }
    }

    /// Its reference angles now (as the records and NVForever keep them).
    pub fn angles(&self) -> [f32; 3] {
        angles(Mat3::from_quat(self.rot))
    }

    /// Radius of its box at its scale.
    pub fn radius(&self) -> f32 {
        Vec3::from(self.half).length() * self.scale
    }
}

/// Loose objects nearer the player's feet than this (across) are walked against
/// ([`LooseSet::solids_near`]), game units: the player moves at most 34 a frame.
pub const SOLID_NEAR: f32 = 160.0;
/// A fixed object (shown and hidden by the game) bigger than this across (half size, game
/// units) is not walked against: one box would not be its shape (a building's piece, a
/// wall with a gap) [design].
pub const FIXED_SOLID_MAX: f32 = 150.0;
/// A loose object whose box is at least this big across and up (half sizes, game units)
/// stands in the player's way; smaller ones (cans, books, tools) are kicked aside instead
/// [design: the original's character controller pushes every Havok object it meets; what
/// it walks against is the game's, unmeasured].
pub const SOLID_HALF: f32 = 8.0;
/// The heaviest object the player pushes by walking into it, kg; heavier ones stand fast
/// [design: the barrels weigh 45-50 kg (`Barrel01`, `NVWoodBarrel`, `ToxicBarrel`), the
/// Nellis crates 60 and up].
pub const PUSH_MAX: f32 = 55.0;

/// A loose object near the player as a box: its index, world centre and axes (each
/// scaled by its half size), mass, and whether it stands in the way.
#[derive(Clone, Copy, Debug)]
pub struct Solid {
    pub k: usize,
    pub centre: Vec3,
    pub axes: [Vec3; 3],
    pub mass: f32,
    pub solid: bool,
}

impl Solid {
    /// The box's nearest gap to the player's capsule at `feet` (its spheres' centres at
    /// `spheres` above the feet), and from which sphere.
    pub fn gap(&self, feet: Vec3, spheres: &[f32]) -> f32 {
        spheres
            .iter()
            .map(|&z| {
                let c = feet + Vec3::Z * z;
                c.distance(nvv_phys::box_closest(c, self.centre, self.axes))
            })
            .fold(f32::MAX, f32::min)
    }
}

/// Where loose objects are grouped: an interior, or an exterior grid cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Bucket {
    Interior(u32),
    Cell(u32, i32, i32),
}

fn bucket(place: Place, at: Vec3) -> Bucket {
    match place {
        Place::Interior(c) => Bucket::Interior(c),
        Place::Exterior(w) => Bucket::Cell(w, (at.x / CELL).floor() as i32, (at.y / CELL).floor() as i32),
    }
}

/// Every loose object, grouped by place, and the models and names they share.
#[derive(Default)]
pub struct LooseSet {
    pub objs: Vec<LooseObj>,
    pub models: Vec<String>,
    pub names: Vec<String>,
    by: HashMap<Bucket, Vec<usize>>,
}

impl LooseSet {
    /// The loose objects among `near` within [`SOLID_NEAR`] of `feet` as boxes, at the pose
    /// `pose_of` gives (a moving one's, else its own); `skip` (the one held) is left out.
    pub fn solids_near(&self, near: &[usize], feet: Vec3, pose_of: &dyn Fn(&LooseObj) -> Mat4, skip: Option<u32>, out: &mut Vec<Solid>) {
        out.clear();
        for &k in near {
            let Some(o) = self.objs.get(k) else { continue };
            if o.taken || o.disabled || Some(o.form_id) == skip {
                continue;
            }
            let m = pose_of(o);
            let centre = m.transform_point3(Vec3::from(o.centre));
            let reach = SOLID_NEAR + o.radius();
            if (centre - feet).truncate().length() > reach || (centre.z - feet.z).abs() > reach + 200.0 {
                continue;
            }
            let h = Vec3::from(o.half);
            let axes = [m.transform_vector3(Vec3::X * h.x), m.transform_vector3(Vec3::Y * h.y), m.transform_vector3(Vec3::Z * h.z)];
            let across = axes[0].truncate().length().max(axes[1].truncate().length()).max(axes[2].truncate().length());
            let up = axes.iter().map(|a| a.z.abs()).fold(0.0, f32::max);
            let solid = across >= SOLID_HALF && up >= SOLID_HALF * 0.5 && !(o.fixed && across > FIXED_SOLID_MAX);
            // A fixed one never moves: it weighs as much as anything can.
            let mass = if o.fixed { f32::MAX } else { o.mass };
            out.push(Solid { k, centre, axes, mass, solid });
        }
    }

    /// Reads `actors/loose.txt` under the cooked folder `dir` (empty without it).
    pub fn read(dir: &Path) -> LooseSet {
        let text = std::fs::read_to_string(dir.join("actors").join("loose.txt")).unwrap_or_default();
        let mut set = LooseSet::default();
        let mut model_ix: HashMap<String, u16> = HashMap::new();
        let mut name_ix: HashMap<String, u16> = HashMap::new();
        let index = |table: &mut Vec<String>, ix: &mut HashMap<String, u16>, v: String| -> u16 {
            *ix.entry(v.clone()).or_insert_with(|| {
                table.push(v);
                (table.len() - 1) as u16
            })
        };
        for l in text.lines() {
            let Some(d) = Loose::parse(l) else { continue };
            let Some(place) = parse_place(&d.place) else { continue };
            let Some(model) = d.model else { continue };
            if set.models.len() >= u16::MAX as usize || set.names.len() >= u16::MAX as usize {
                break;
            }
            let model = index(&mut set.models, &mut model_ix, model);
            let name = index(&mut set.names, &mut name_ix, d.name);
            let scale = if d.scale.is_finite() && d.scale > 0.0 { d.scale } else { 1.0 };
            let rot = Quat::from_mat3(&rotation(d.rot)).normalize();
            let k = set.objs.len();
            set.by.entry(bucket(place, Vec3::from(d.pos))).or_default().push(k);
            set.objs.push(LooseObj {
                form_id: d.form_id,
                base: d.base,
                place,
                pos: Vec3::from(d.pos),
                rot,
                scale,
                model,
                name,
                mass: d.mass,
                centre: d.centre,
                half: d.half,
                item: d.item,
                holdable: d.holdable,
                disabled: d.disabled,
                fixed: d.fixed,
                taken: false,
            });
        }
        set
    }

    /// Adds an object the game made during play (a weapon fallen from a hand), drawn and
    /// taken as the cooked ones are; its box and weight from `like` (a cooked object of the
    /// same base) when there is one. Its index.
    #[allow(clippy::too_many_arguments)]
    pub fn add(&mut self, form_id: u32, base: u32, place: Place, pos: Vec3, rot: [f32; 3], model: &str, name: &str, like: Option<usize>) -> Option<usize> {
        let model_ix = match self.models.iter().position(|m| m == model) {
            Some(i) => i,
            None if self.models.len() < u16::MAX as usize => {
                self.models.push(model.to_string());
                self.models.len() - 1
            }
            None => return None,
        };
        let name_ix = match self.names.iter().position(|n| n == name) {
            Some(i) => i,
            None if self.names.len() < u16::MAX as usize => {
                self.names.push(name.to_string());
                self.names.len() - 1
            }
            None => return None,
        };
        // Without a cooked one alike: a gun's size [design].
        let (mass, centre, half) = like.and_then(|k| self.objs.get(k)).map_or((5.0, [0.0; 3], [24.0, 4.0, 8.0]), |o| (o.mass, o.centre, o.half));
        let k = self.objs.len();
        self.by.entry(bucket(place, pos)).or_default().push(k);
        self.objs.push(LooseObj {
            form_id,
            base,
            place,
            pos,
            rot: Quat::from_mat3(&rotation(rot)).normalize(),
            scale: 1.0,
            model: model_ix as u16,
            name: name_ix as u16,
            mass,
            centre,
            half,
            item: true,
            holdable: true,
            disabled: false,
            fixed: false,
            taken: false,
        });
        Some(k)
    }

    /// Gives object `k` another cooked model (a destroyed object's hulk).
    pub fn set_model(&mut self, k: usize, model: &str) {
        let ix = match self.models.iter().position(|m| m == model) {
            Some(i) => i,
            None if self.models.len() < u16::MAX as usize => {
                self.models.push(model.to_string());
                self.models.len() - 1
            }
            None => return,
        };
        self.objs[k].model = ix as u16;
    }

    /// The sphere a shot or a blast tests object `k` against: where its box's centre is now and
    /// the most of its half sizes at its scale (a little under, so a graze misses).
    pub fn hit_sphere(&self, k: usize) -> (Vec3, f32) {
        let o = &self.objs[k];
        let centre = o.pos + o.rot * (Vec3::from(o.centre) * o.scale);
        (centre, (Vec3::from(o.half).max_element() * o.scale * 0.9).max(8.0))
    }

    /// The object's model (`actors/models`) and name.
    pub fn model(&self, k: usize) -> &str {
        &self.models[self.objs[k].model as usize]
    }

    pub fn name(&self, k: usize) -> &str {
        &self.names[self.objs[k].name as usize]
    }

    /// The objects of `place` within `radius` of `at` (all of an interior's), not taken.
    pub fn near(&self, place: Place, at: Vec3, radius: f32, out: &mut Vec<usize>) {
        out.clear();
        let mut add = |list: Option<&Vec<usize>>| {
            for &k in list.into_iter().flatten() {
                let o = &self.objs[k];
                if !o.taken && o.pos.distance(at) <= radius {
                    out.push(k);
                }
            }
        };
        match place {
            Place::Interior(c) => add(self.by.get(&Bucket::Interior(c))),
            Place::Exterior(w) => {
                let n = (radius / CELL).ceil() as i32;
                let (cx, cy) = ((at.x / CELL).floor() as i32, (at.y / CELL).floor() as i32);
                for x in cx - n..=cx + n {
                    for y in cy - n..=cy + n {
                        add(self.by.get(&Bucket::Cell(w, x, y)));
                    }
                }
            }
        }
    }

    /// The first of `among` a ray from `origin` along unit `dir` meets within `max`
    /// units (its box, `which` deciding which count): the object, the distance and the
    /// point.
    pub fn pick(&self, among: &[usize], origin: Vec3, dir: Vec3, max: f32, which: impl Fn(&LooseObj) -> bool) -> Option<(usize, f32, Vec3)> {
        let mut best: Option<(usize, f32)> = None;
        for &k in among {
            let o = &self.objs[k];
            // Out of reach whatever its turn: not tested.
            if o.taken || o.pos.distance(origin) > max + o.radius() + Vec3::from(o.centre).length() * o.scale || !which(o) {
                continue;
            }
            if let Some(t) = ray_box(&o.pose(), Vec3::from(o.centre), Vec3::from(o.half), origin, dir).filter(|t| *t <= max) {
                if best.is_none_or(|b| t < b.1) {
                    best = Some((k, t));
                }
            }
        }
        best.map(|(k, t)| (k, t, origin + dir * t))
    }
}

/// `W<world>` or `I<cell>` as the cooked files write a place.
pub fn parse_place(s: &str) -> Option<Place> {
    let (kind, hex) = s.split_at_checked(1)?;
    let id = u32::from_str_radix(hex, 16).ok()?;
    match kind {
        "W" => Some(Place::Exterior(id)),
        "I" => Some(Place::Interior(id)),
        _ => None,
    }
}

/// Where a ray from `origin` along unit `dir` enters the box of `half` sizes about
/// `centre` (model units) of an object at `pose`, as a distance along the ray (0 when it
/// starts inside).
pub fn ray_box(pose: &Mat4, centre: Vec3, half: Vec3, origin: Vec3, dir: Vec3) -> Option<f32> {
    let inv = pose.inverse();
    if !inv.is_finite() {
        return None;
    }
    // The pose is affine: a point at distance t along the ray maps to o + d t locally.
    let o = inv.transform_point3(origin) - centre;
    let d = inv.transform_vector3(dir);
    let (mut lo, mut hi) = (0.0f32, f32::INFINITY);
    for i in 0..3 {
        if d[i].abs() < 1e-9 {
            if o[i].abs() > half[i] {
                return None;
            }
            continue;
        }
        let (a, b) = ((-half[i] - o[i]) / d[i], (half[i] - o[i]) / d[i]);
        lo = lo.max(a.min(b));
        hi = hi.min(a.max(b));
        if lo > hi {
            return None;
        }
    }
    lo.is_finite().then_some(lo)
}

/// A placed reference's world matrix: translation, rotation Rx(-x)·Ry(-y)·Rz(-z), uniform
/// scale (as the cells' and the actors' placements).
pub fn placement(pos: [f32; 3], rot: [f32; 3], scale: f32) -> Mat4 {
    let r = rotation(rot) * scale;
    Mat4::from_cols(r.x_axis.extend(0.0), r.y_axis.extend(0.0), r.z_axis.extend(0.0), Vec3::from(pos).extend(1.0))
}

/// The rotation a reference's angles stand for: Rx(-x)·Ry(-y)·Rz(-z).
pub fn rotation(rot: [f32; 3]) -> Mat3 {
    Mat3::from_rotation_x(-rot[0]) * Mat3::from_rotation_y(-rot[1]) * Mat3::from_rotation_z(-rot[2])
}

/// The reference angles of a rotation (the inverse of [`rotation`]).
pub fn angles(m: Mat3) -> [f32; 3] {
    // R = Rx(a)·Ry(b)·Rz(c) with a = -x, b = -y, c = -z: R[0][2] = sin b,
    // R[1][2] = -sin a cos b, R[2][2] = cos a cos b, R[0][1] = -cos b sin c,
    // R[0][0] = cos b cos c (rows, columns).
    let b = m.z_axis.x.clamp(-1.0, 1.0).asin();
    let a = (-m.z_axis.y).atan2(m.z_axis.z);
    let c = (-m.y_axis.x).atan2(m.x_axis.x);
    [-a, -b, -c]
}

/// The ray from the eye through screen point (`x`, `y`) of a `w` × `h` view whose
/// view-projection is `viewproj`: its origin (on the near plane) and unit direction.
pub fn screen_ray(viewproj: &Mat4, x: f32, y: f32, w: f32, h: f32) -> Option<(Vec3, Vec3)> {
    let inv = viewproj.inverse();
    let (nx, ny) = (x / w * 2.0 - 1.0, 1.0 - y / h * 2.0);
    let near = inv.project_point3(Vec3::new(nx, ny, -1.0));
    let far = inv.project_point3(Vec3::new(nx, ny, 1.0));
    let d = (far - near).normalize_or_zero();
    (near.is_finite() && d != Vec3::ZERO).then_some((near, d))
}

/// Whether a touch at (`x`, `y`) on the 960 × 544 screen is away from its edges.
pub fn in_play_area(x: f32, y: f32) -> bool {
    (BEZEL..=960.0 - BEZEL).contains(&x) && (BEZEL..=544.0 - BEZEL).contains(&y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angles_read_back_from_their_rotation() {
        for rot in [[0.0, 0.0, 0.0], [0.3, -0.4, 2.0], [-1.2, 0.7, -2.9], [1.50169, -0.98579, 3.45811]] {
            let m = rotation(rot);
            let back = rotation(angles(m));
            assert!((m - back).abs_diff_eq(Mat3::ZERO, 1e-4), "{rot:?}");
        }
    }

    #[test]
    fn a_ray_meets_the_box_of_a_turned_scaled_object() {
        let pose = placement([100.0, 0.0, 0.0], [0.0, 0.0, 0.8], 2.0);
        let t = ray_box(&pose, Vec3::ZERO, Vec3::splat(5.0), Vec3::ZERO, Vec3::X).unwrap();
        // The box is 10 wide at scale 2 about x = 100, turned: entered before 95.
        assert!(t > 80.0 && t < 95.0, "{t}");
        assert!(ray_box(&pose, Vec3::ZERO, Vec3::splat(5.0), Vec3::ZERO, Vec3::Y).is_none());
    }

    #[test]
    fn the_screen_centre_looks_ahead() {
        let eye = Vec3::new(10.0, 20.0, 30.0);
        let vp = Mat4::perspective_rh_gl(1.0, 960.0 / 544.0, 10.0, 1000.0) * Mat4::look_at_rh(eye, eye + Vec3::Y, Vec3::Z);
        let (o, d) = screen_ray(&vp, 480.0, 272.0, 960.0, 544.0).unwrap();
        assert!((d - Vec3::Y).length() < 1e-3, "{d}");
        assert!((o - eye).length() < 11.0);
        // Right of centre turns right (-x looking along +y with z up is left).
        let (_, r) = screen_ray(&vp, 900.0, 272.0, 960.0, 544.0).unwrap();
        assert!(r.x > 0.0);
    }

    #[test]
    fn the_edges_are_not_gestures() {
        assert!(in_play_area(480.0, 272.0));
        assert!(!in_play_area(10.0, 272.0) && !in_play_area(480.0, 540.0));
    }
}

#[cfg(test)]
mod set_tests {
    use super::*;

    #[test]
    fn the_cooked_list_reads_and_picks() {
        let dir = std::path::Path::new("cooked");
        if !dir.join("actors").join("loose.txt").exists() {
            return; // no cooked data on this machine
        }
        let t = std::time::Instant::now();
        let set = LooseSet::read(dir);
        eprintln!("{} loose objects, {} models, {} names in {:?}", set.objs.len(), set.models.len(), set.names.len(), t.elapsed());
        assert!(set.objs.len() > 10_000);
        // Doc Mitchell's house: the brahmin skull of the tutorial can be held.
        let skull = set.objs.iter().position(|o| o.form_id == 0x0010_4C10);
        if let Some(k) = skull {
            let o = &set.objs[k];
            eprintln!("skull: {} at {:?}, {} kg, holdable {}", set.name(k), o.pos, o.mass, o.holdable);
            assert!(o.holdable);
            let mut near = Vec::new();
            set.near(o.place, o.pos, 300.0, &mut near);
            assert!(near.contains(&k));
            let eye = o.pos + Vec3::new(0.0, -100.0, 0.0);
            let c = o.pose().transform_point3(Vec3::from(o.centre));
            let hit = set.pick(&near, eye, (c - eye).normalize(), REACH, |o| o.holdable);
            assert_eq!(hit.map(|h| h.0), Some(k));
        }
    }
}

#[cfg(test)]
mod solid_tests {
    use super::*;

    fn obj(form_id: u32, pos: Vec3, half: [f32; 3], mass: f32) -> LooseObj {
        LooseObj { form_id, base: 0, place: Place::Interior(1), pos, rot: Quat::IDENTITY, scale: 1.0, model: 0, name: 0, mass, centre: [0.0, 0.0, half[2]], half, item: false, holdable: true, disabled: false, fixed: false, taken: false }
    }

    #[test]
    fn barrels_stand_in_the_way_and_cans_do_not() {
        let mut set = LooseSet::default();
        set.objs.push(obj(1, Vec3::new(50.0, 0.0, 0.0), [30.0, 30.0, 45.0], 50.0)); // a barrel
        set.objs.push(obj(2, Vec3::new(-40.0, 0.0, 0.0), [3.0, 3.0, 5.0], 0.5)); // a can
        set.objs.push(obj(3, Vec3::new(900.0, 0.0, 0.0), [30.0, 30.0, 45.0], 50.0)); // far off
        set.objs.push(obj(4, Vec3::new(0.0, 50.0, 0.0), [30.0, 30.0, 45.0], 50.0)); // held
        let mut out = Vec::new();
        set.solids_near(&[0, 1, 2, 3], Vec3::ZERO, &|o| o.pose(), Some(4), &mut out);
        assert_eq!(out.iter().map(|s| (s.k, s.solid)).collect::<Vec<_>>(), vec![(0, true), (1, false)]);
        // The barrel's near face is 20 away from the capsule's axis (its side at x = 20).
        assert!((out[0].gap(Vec3::ZERO, &nvv_phys::SPHERES) - 20.0).abs() < 1e-3);
        assert!((out[0].centre - Vec3::new(50.0, 0.0, 45.0)).length() < 1e-4);
    }
}
