//! c-296: trigger volumes (placed XPRM primitives with a script) from logs/bake/triggers.txt.
//! Each frame the caller passes the actors of the loaded cell (form id + collision centre); the
//! tracker answers the script events in the original's order: OnTriggerEnter when an actor
//! starts overlapping, OnTrigger every frame while it overlaps, OnTriggerLeave when it stops.
//! Shape (exe 004a4e90): box = XPRM bounds as half extents; sphere = radius bounds.x.
//! Rotation: world = Rx(−x)·Ry(−y)·Rz(−z)·local, the reference convention the renderer uses (c-026).
//! CHOICE: the original overlaps the actor's Havok capsule with the phantom; here a point test
//! on the capsule's centre line (feet + 1/4, 1/2, 3/4 height) stands in.

use crate::object_scripts::{EVENT_ON_TRIGGER, EVENT_ON_TRIGGER_ENTER, EVENT_ON_TRIGGER_LEAVE};

#[derive(Clone, Debug)]
pub struct TriggerVolume {
    pub reference: u32,
    pub cell: u32,
    /// The app's cell key (interior EDID or `<World>_<x>_<y>`), "-" when unknown.
    pub cell_name: String,
    pub script_id: u32,
    pub kind: u32,
    pub half: [f32; 3],
    pub pos: [f32; 3],
    /// Rows of world = rot · local.
    pub rot: [[f32; 3]; 3],
    inside: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriggerEvent {
    pub reference: u32,
    pub script_id: u32,
    pub event_id: u16,
    pub actor: u32,
}

fn rotation(r: [f32; 3]) -> [[f32; 3]; 3] {
    let (x, y, z) = (-r[0], -r[1], -r[2]);
    let (cx, sx, cy, sy, cz, sz) = (x.cos(), x.sin(), y.cos(), y.sin(), z.cos(), z.sin());
    let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
    let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
    let mul = |a: [[f32; 3]; 3], b: [[f32; 3]; 3]| {
        let mut m = [[0.0f32; 3]; 3];
        for i in 0..3 { for j in 0..3 { m[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j]; } }
        m
    };
    mul(mul(rx, ry), rz)
}

impl TriggerVolume {
    pub fn contains(&self, p: [f32; 3]) -> bool {
        let d = [p[0] - self.pos[0], p[1] - self.pos[1], p[2] - self.pos[2]];
        // local = rotᵀ · d
        let l = [0, 1, 2].map(|j| self.rot[0][j] * d[0] + self.rot[1][j] * d[1] + self.rot[2][j] * d[2]);
        match self.kind {
            1 => l.iter().zip(self.half.iter()).all(|(v, h)| v.abs() <= *h),
            2 => l[0] * l[0] + l[1] * l[1] + l[2] * l[2] <= self.half[0] * self.half[0],
            _ => false,
        }
    }
}

#[derive(Default)]
pub struct TriggerSet {
    all: Vec<TriggerVolume>,
    /// Indices of the volumes in the loaded cell.
    active: Vec<usize>,
}

fn hex(s: &str) -> Option<u32> { u32::from_str_radix(s, 16).ok() }

impl TriggerSet {
    pub fn parse(text: &str) -> Self {
        let mut all = Vec::new();
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 14 { continue; }
            let n = |i: usize| f[i].parse::<f32>().unwrap_or(0.0);
            let (Some(reference), Some(cell), Some(script_id)) = (hex(f[0]), hex(f[1]), hex(f[3])) else { continue };
            all.push(TriggerVolume {
                reference, cell, script_id,
                cell_name: f.get(14).map_or("-", |s| s).to_owned(),
                kind: f[4].parse().unwrap_or(0),
                half: [n(5), n(6), n(7)],
                pos: [n(8), n(9), n(10)],
                rot: rotation([n(11), n(12), n(13)]),
                inside: Vec::new(),
            });
        }
        Self { all, active: Vec::new() }
    }

    pub fn len(&self) -> usize { self.all.len() }
    pub fn is_empty(&self) -> bool { self.all.is_empty() }

    /// Select the volumes of one cell (interior form id, or an exterior cell's form id).
    pub fn set_cells(&mut self, cells: &[u32]) {
        for volume in &mut self.all { volume.inside.clear(); }
        self.active = (0..self.all.len()).filter(|&i| cells.contains(&self.all[i].cell)).collect();
    }

    /// Select the volumes of the loaded cells by the app's cell names.
    pub fn set_cell_names(&mut self, names: &[&str]) {
        for volume in &mut self.all { volume.inside.clear(); }
        self.active = (0..self.all.len()).filter(|&i| names.iter().any(|n| n.eq_ignore_ascii_case(&self.all[i].cell_name))).collect();
    }

    pub fn active(&self) -> impl Iterator<Item = &TriggerVolume> { self.active.iter().map(|&i| &self.all[i]) }

    /// `actors`: (form id, feet position, height). Pushes this frame's events into `out`.
    pub fn update(&mut self, actors: &[(u32, [f32; 3], f32)], out: &mut Vec<TriggerEvent>) {
        for &i in &self.active {
            let volume = &mut self.all[i];
            for &(actor, feet, height) in actors {
                let now = [0.25f32, 0.5, 0.75].iter().any(|t| volume.contains([feet[0], feet[1], feet[2] + height * t]));
                let was = volume.inside.contains(&actor);
                let (reference, script_id) = (volume.reference, volume.script_id);
                let mut push = |event_id| out.push(TriggerEvent { reference, script_id, event_id, actor });
                match (was, now) {
                    (false, true) => { volume.inside.push(actor); push(EVENT_ON_TRIGGER_ENTER); push(EVENT_ON_TRIGGER); }
                    (true, true) => push(EVENT_ON_TRIGGER),
                    (true, false) => { volume.inside.retain(|a| *a != actor); push(EVENT_ON_TRIGGER_LEAVE); }
                    (false, false) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_stay_leave_on_a_vigor_tester_box() {
        // 00104C16 from the real bake: box half (216, 92.8, 100) at (1888.5, 1834.9, 7460), no rotation.
        let text = "00104C16 00103DF9 00104C07 00104C02 1 215.99586 92.803406 100 1888.4608 1834.8866 7460 0 0 0\n";
        let mut set = TriggerSet::parse(text);
        set.set_cells(&[0x0010_3DF9]);
        let mut out = Vec::new();
        set.update(&[(0x14, [1888.0, 1834.0, 7400.0], 128.0)], &mut out);
        assert_eq!(out.iter().map(|e| e.event_id).collect::<Vec<_>>(), vec![EVENT_ON_TRIGGER_ENTER, EVENT_ON_TRIGGER]);
        out.clear();
        set.update(&[(0x14, [1890.0, 1834.0, 7400.0], 128.0)], &mut out);
        assert_eq!(out.iter().map(|e| e.event_id).collect::<Vec<_>>(), vec![EVENT_ON_TRIGGER]);
        out.clear();
        set.update(&[(0x14, [2300.0, 1834.0, 7400.0], 128.0)], &mut out);
        assert_eq!(out.iter().map(|e| e.event_id).collect::<Vec<_>>(), vec![EVENT_ON_TRIGGER_LEAVE]);
    }

    #[test]
    fn rotated_box_uses_the_reference_convention() {
        // 90° about z: a box long in local x is long in world y.
        let text = "1 2 3 4 1 100 10 10 0 0 0 0 0 1.5707964\n";
        let mut set = TriggerSet::parse(text);
        set.set_cells(&[2]);
        let v = set.active().next().unwrap();
        assert!(v.contains([0.0, 90.0, 0.0]));
        assert!(!v.contains([90.0, 0.0, 0.0]));
    }
}
