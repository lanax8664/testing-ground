//! c-267: moved from main.rs in the cleanup pass (no behaviour change).
#![allow(unused_imports)]
use super::*;

/// v16: read the back buffer (before swap) and write a 24-bit BMP. Allocates 2 MB once per shot (debug only; owner-triggered).
#[allow(non_snake_case)]
pub(crate) fn save_bmp(path: &str) -> bool {
    let size = render_size(); // c-222: shots were scrambled at 720x408
    let (W, H) = (size.width as usize, size.height as usize);
    let mut rgba = vec![0u8; W * H * 4];
    unsafe { glReadPixels(0, 0, W as c_int, H as c_int, GL_RGBA, GL_UNSIGNED_BYTE, rgba.as_mut_ptr() as *mut c_void) };
    let img = W * H * 3; // 960*3 is a multiple of 4: no row padding
    let mut out = Vec::with_capacity(54 + img);
    out.extend_from_slice(b"BM");
    for v in [(54 + img) as u32, 0, 54, 40, W as u32, H as u32] { out.extend_from_slice(&v.to_le_bytes()); }
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    for v in [0u32, img as u32, 2835, 2835, 0, 0] { out.extend_from_slice(&v.to_le_bytes()); }
    // GL rows start at the bottom, as BMP rows do
    for p in rgba.chunks_exact(4) { out.extend_from_slice(&[p[2], p[1], p[0]]); }
    let _ = std::fs::create_dir_all("ux0:data/fnvhouse/shots");
    std::fs::write(path, &out).is_ok()
}

/// v19: current clocks in MHz as "cpu/gpu/bus/xbar" (owner's clock plugin changes them; thunder: log clocks next to fps).
pub(crate) fn set_max_clocks() {
    let rc = unsafe { [scePowerSetArmClockFrequency(444), scePowerSetBusClockFrequency(222), scePowerSetGpuClockFrequency(222), scePowerSetGpuXbarClockFrequency(166)] };
    log_line(&format!("clocks: set 444/222/222/166 rc={rc:?} now={}", clocks()));
}
pub(crate) fn clocks() -> String {
    let (a, g, b, x) = unsafe { (scePowerGetArmClockFrequency(), scePowerGetGpuClockFrequency(), scePowerGetBusClockFrequency(), scePowerGetGpuXbarClockFrequency()) };
    format!("{a}/{g}/{b}/{x}")
}

/// Big chunks (radius ≥ big_radius) fade slower, so building silhouettes stay faintly visible (owner wish (a)).
pub(crate) fn chunk_resist(ch: &cells::GpuChunk, fog: &FogCfg) -> f32 {
    let (ex, ey, ez) = (ch.aabb_max[0] - ch.aabb_min[0], ch.aabb_max[1] - ch.aabb_min[1], ch.aabb_max[2] - ch.aabb_min[2]);
    let r = 0.5 * (ex * ex + ey * ey + ez * ez).sqrt();
    if r >= fog.big_radius { fog.big_resist } else { 1.0 - (1.0 - fog.big_resist) * (r / fog.big_radius) * (r / fog.big_radius) }
}

/// A chunk whose nearest point is beyond the distance where the fog is ≥ 98 % opaque for it is not drawn (performance).
pub(crate) fn fog_hidden(ch: &cells::GpuChunk, cam: [f32; 3], fog: &FogCfg) -> bool {
    let c = [(ch.aabb_min[0] + ch.aabb_max[0]) * 0.5, (ch.aabb_min[1] + ch.aabb_max[1]) * 0.5, (ch.aabb_min[2] + ch.aabb_max[2]) * 0.5];
    let (ex, ey, ez) = (ch.aabb_max[0] - ch.aabb_min[0], ch.aabb_max[1] - ch.aabb_min[1], ch.aabb_max[2] - ch.aabb_min[2]);
    let r = 0.5 * (ex * ex + ey * ey + ez * ez).sqrt();
    let d = ((c[0] - cam[0]).powi(2) + (c[1] - cam[1]).powi(2) + (c[2] - cam[2]).powi(2)).sqrt() - r;
    let reach = fog.near + (fog.far - fog.near) / chunk_resist(ch, fog);
    d > reach * 1.05
}

/// c-053 (round 18 design): distance thresholds per size class (units): (LOD0 → LOD1, LOD1 → hidden / far tier).
pub(crate) const LOD_T: [(f32, f32); 4] = [(700.0, 1600.0), (1200.0, 2800.0), (2000.0, 4500.0), (2500.0, 4000.0)];

/// Tier with ±5 % hysteresis: 0 LOD0, 1 LOD1, 2 hidden. Can move several steps in one call (teleports, doors).
pub(crate) fn lod_tier(state: u8, d: f32, t1: f32, t2: f32) -> u8 {
    let mut s = state;
    if s == 0 && d > t1 * 1.05 { s = 1; }
    if s == 1 && d > t2 * 1.05 { s = 2; }
    if s == 2 && d < t2 * 0.95 { s = 1; }
    if s == 1 && d < t1 * 0.95 { s = 0; }
    s
}

/// Index range (offset, count) to draw for a chunk this frame, or None when it is hidden. Updates the chunk's state.
/// Buildings (XL with a far group) decide on the group centre, so all their chunks switch together.
pub(crate) fn lod_pick(ch: &cells::GpuChunk, cam: [f32; 3]) -> Option<(i32, i32)> {
    if ch.size_class == vpak::CLASS_NONE { return Some((0, ch.index_count)); }
    let dist_to = |p: [f32; 3]| ((p[0] - cam[0]).powi(2) + (p[1] - cam[1]).powi(2) + (p[2] - cam[2]).powi(2)).sqrt();
    let box_dist = {
        let q = [cam[0].clamp(ch.aabb_min[0], ch.aabb_max[0]), cam[1].clamp(ch.aabb_min[1], ch.aabb_max[1]), cam[2].clamp(ch.aabb_min[2], ch.aabb_max[2])];
        dist_to(q)
    };
    let (t1, t2) = LOD_T[(ch.size_class as usize).min(3)];
    let lod1 = if ch.lod1_count > 0 { (ch.lod1_offset, ch.lod1_count) } else { (0, ch.index_count) };
    if ch.flags & vpak::CHUNK_FAR != 0 {
        // far tier (the game's _lod.nif): visible only where the near building is hidden
        let s = lod_tier(ch.lod_state.get(), dist_to(ch.group_center), t2, f32::INFINITY);
        ch.lod_state.set(s);
        return if s >= 1 { Some((0, ch.index_count)) } else { None };
    }
    let (d, t2) = if ch.flags & vpak::CHUNK_XL_NEAR != 0 { (dist_to(ch.group_center), t2) }
                  else if ch.size_class == 3 { (box_dist, f32::INFINITY) } // XL without far model: never hidden
                  else { (box_dist, t2) };
    let s = lod_tier(ch.lod_state.get(), d, t1, t2);
    ch.lod_state.set(s);
    match s { 0 => Some((0, ch.index_count)), 1 => Some(lod1), _ => None }
}

/// Slot in the per-class triangle counters: 0 S, 1 M, 2 L, 3 XL near, 4 far tier, 5 unclassed.
pub(crate) fn class_slot(ch: &cells::GpuChunk) -> usize {
    if ch.flags & vpak::CHUNK_FAR != 0 { 4 } else if ch.size_class <= 3 { ch.size_class as usize } else { 5 }
}


/// c-070: triangles per frame before farther chunks drop to LOD1
pub(crate) const TRI_BUDGET: u32 = 65_000;

/// c-066: read `<cell>.occ` ("OCC1", u32 n, n × 9 f32); missing or bad file → no occluders (never fatal).
mod lod_tests {
    #[test]
    fn hysteresis_stable_back_and_forth() {
        // walking back and forth ±3 % around a threshold must not flip the tier every step
        let mut s = 0u8;
        let mut flips = 0;
        for i in 0..1000 {
            let d = 700.0 * (1.0 + 0.03 * if i % 2 == 0 { 1.0 } else { -1.0 });
            let n = super::lod_tier(s, d, 700.0, 1600.0);
            if n != s { flips += 1; }
            s = n;
        }
        assert_eq!(flips, 0);
        assert_eq!(super::lod_tier(0, 5000.0, 700.0, 1600.0), 2); // teleport far: straight to hidden
        assert_eq!(super::lod_tier(2, 10.0, 700.0, 1600.0), 0); // and straight back
    }
}

/// c-063 autopilot line format (seconds from main-loop start):
///   `<start> goto <CellName>` · `<start> <end> stick <lx> <ly> <rx> <ry>` (0..255, 128 = centre) · `<start> quit`
pub(crate) enum AutoAct { Goto(String, Option<([f32; 3], f32)>), Stick([u8; 4]), Press(u32), Quit, Shot }
pub(crate) struct AutoStep { pub(crate) start: f32, pub(crate) end: f32, pub(crate) act: AutoAct, pub(crate) done: bool }

pub(crate) fn load_autopilot() -> Vec<AutoStep> {
    let Ok(t) = fs::read_to_string(format!("{DATA_DIR}/autosteps.txt")) else { return Vec::new() }; // c-297: own file (autopilot.txt = slice runner)
    let mut v = Vec::new();
    for line in t.lines() {
        let w: Vec<&str> = line.split('#').next().unwrap_or("").split_whitespace().collect();
        let f = |i: usize| w.get(i).and_then(|s| s.parse::<f32>().ok());
        let step = match (w.get(1).copied(), w.get(2).copied()) {
            (Some("goto"), _) => w.get(2).map(|c| { // c-322: optional `x y z yaw` (fast-travel landing checks)
                let at = match (f(3), f(4), f(5)) { (Some(x), Some(y), Some(z)) => Some(([x, y, z], f(6).unwrap_or(0.0))), _ => None };
                AutoStep { start: f(0).unwrap_or(0.0), end: 0.0, act: AutoAct::Goto(c.to_string(), at), done: false } }),
            (Some("quit"), _) => Some(AutoStep { start: f(0).unwrap_or(0.0), end: 0.0, act: AutoAct::Quit, done: false }),
            // c-355: `<t> press <button>` holds one pad button for 0.15 s (menus in EMU runs).
            (Some("press"), Some(b)) => { let m = match b { "select" => 0x1, "start" => 0x8, "up" => 0x10, "right" => 0x20, "down" => 0x40, "left" => 0x80, "l" => 0x100, "r" => 0x200, "triangle" => 0x1000, "circle" => 0x2000, "cross" => 0x4000, "square" => 0x8000, _ => 0 }; let s = f(0).unwrap_or(0.0); (m != 0).then(|| AutoStep { start: s, end: s + 0.15, act: AutoAct::Press(m), done: false }) }
            (Some("shot"), _) => Some(AutoStep { start: f(0).unwrap_or(0.0), end: 0.0, act: AutoAct::Shot, done: false }), // c-298: screenshot (EMU checks)
            (_, Some("stick")) => {
                let b = |i: usize| w.get(i).and_then(|s| s.parse::<u8>().ok()).unwrap_or(128);
                Some(AutoStep { start: f(0).unwrap_or(0.0), end: f(1).unwrap_or(0.0), act: AutoAct::Stick([b(3), b(4), b(5), b(6)]), done: false })
            }
            _ => None,
        };
        if let Some(s) = step { v.push(s); }
    }
    log_line(&format!("autopilot: {} steps", v.len()));
    v
}

/// c-205: camera position in an object's local space (inverse of a column-major model matrix with
/// rotation + optional uniform scale + translation). The fog shader measures distance from local vertices,
/// so NPCs and physics objects (drawn with a model matrix) need the camera in their space too — otherwise
/// they are "infinitely far" and fully fog-coloured (Easy Pete as a sky-blue silhouette).
pub(crate) fn cam_local(model: &[f32; 16], cam: [f32; 3]) -> [f32; 3] {
    let d = [cam[0] - model[12], cam[1] - model[13], cam[2] - model[14]];
    let mut out = [0.0f32; 3];
    for i in 0..3 {
        let c = [model[i * 4], model[i * 4 + 1], model[i * 4 + 2]];
        let len2 = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).max(1e-12);
        out[i] = (c[0] * d[0] + c[1] * d[1] + c[2] * d[2]) / len2;
    }
    out
}
