//! What the bodies hold (`--loot`): each placed actor's carried items (its base's CNTO, or a
//! template's when its own list is empty), leveled item lists rolled at level 1 with a
//! random seed fixed per reference (so every cook rolls the same) [hypothesis: the game
//! rolls them as the cell loads, at the encounter zone's level], kept to what New Vitas can
//! use so far: ammunition (by its short name), Stimpaks and caps. Written to
//! `actors/loot.txt`:
//!
//! - `stimpak <heal> <seconds> <sound file|->`: the Stimpak's first effect (EFIT magnitude
//!   and duration) and its consume sound (ENIT) [documented: xEdit ALCH]
//! - `<REF> <kind> <count> [<kind> <count>...]`, kind `ammo:<short name>`, `stimpak`, `caps`

use crate::{sound_files, Out};
use fnv_actor::Resolver;
use fnv_esm::LoadOrder;
use fnv_sim::{FormId, FormStore};
use std::collections::{BTreeMap, HashMap};

const CAPS: u32 = 0x0000_000F;
const LEVEL: u16 = 1;

pub(crate) struct Rng(pub u32);

impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
    pub fn below(&mut self, n: u32) -> u32 {
        self.next() % n.max(1)
    }
}

/// Adds `count` of `item` to `out`, rolling leveled lists (chance none, "each", "use all",
/// "all levels"; otherwise the entries of the highest level not above [`LEVEL`])
/// [documented: GECK wiki Leveled Item flags; NVForever fnv-actor `leveled_pool`].
pub(crate) fn add(forms: &FormStore, item: FormId, count: i32, depth: u32, rng: &mut Rng, out: &mut BTreeMap<u32, i32>) {
    if count <= 0 || depth > 8 {
        return;
    }
    let Some(l) = forms.leveled(item) else {
        *out.entry(item.0).or_default() += count;
        return;
    };
    let rolls = if l.each { count } else { 1 };
    let per = if l.each { 1 } else { count };
    for _ in 0..rolls {
        if rng.below(100) < l.chance_none as u32 {
            continue;
        }
        let fits: Vec<_> = l.entries.iter().filter(|e| e.level <= LEVEL).collect();
        if fits.is_empty() {
            continue;
        }
        let pool: Vec<_> = if l.use_all || l.all_levels {
            fits
        } else {
            let top = fits.iter().map(|e| e.level).max().unwrap_or(0);
            fits.into_iter().filter(|e| e.level == top).collect()
        };
        if l.use_all {
            for e in pool {
                add(forms, e.item, per * e.count as i32, depth + 1, rng, out);
            }
        } else {
            let e = pool[rng.below(pool.len() as u32) as usize];
            add(forms, e.item, per * e.count as i32, depth + 1, rng, out);
        }
    }
}

/// The actor base whose carried items count: `base` itself, or along its template (TPLT)
/// while its own list is empty.
pub(crate) fn inventory_base(lo: &LoadOrder, forms: &FormStore, base: u32) -> u32 {
    let mut id = base;
    for _ in 0..5 {
        if forms.entries(FormId(id)).is_some_and(|e| !e.is_empty()) {
            return id;
        }
        let Some((pi, rec)) = fnv_world::fields::winner(lo, id) else { break };
        let Some(t) = rec.subrecords().ok().and_then(|s| s.iter().find(|x| &x.sig == b"TPLT").and_then(|x| x.data.get(0..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])))) else { break };
        match fnv_world::fields::global(lo, pi, t) {
            Some(g) => id = g,
            None => break,
        }
    }
    base
}

/// The Stimpak's line: heal, seconds, consume sound.
fn stimpak_line(lo: &LoadOrder, forms: &FormStore, out: &mut Out, listing: &[String]) -> Option<String> {
    let id = forms.get(FormId(0x0001_5169)).filter(|f| f.edid.as_deref() == Some("Stimpak")).map(|f| f.id.0)?;
    let (pi, rec) = fnv_world::fields::winner(lo, id)?;
    let subs = rec.subrecords().ok()?;
    let u32_at = |d: &[u8], o: usize| d.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let efit = subs.iter().find(|s| &s.sig == b"EFIT")?;
    let (mag, dur) = (u32_at(&efit.data, 0)?, u32_at(&efit.data, 8)?);
    let sound = subs
        .iter()
        .find(|s| &s.sig == b"ENIT")
        .and_then(|s| u32_at(&s.data, 16))
        .and_then(|f| fnv_world::fields::global(lo, pi, f))
        .and_then(|g| sound_files(lo, out, g, &mut HashMap::new(), listing))
        .and_then(|f| f.splitn(3, ' ').nth(2).map(|s| s.split(',').next().unwrap_or("").to_string()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "-".into());
    Some(format!("stimpak {mag} {dur} {sound}\n"))
}

/// Cooks `actors/containers.txt`: the placed containers (REFR of a CONT) of the Mojave and
/// the cooked interiors that hold something New Vitas uses (rolled as the bodies' are),
/// not disabled, not needing a key (`XLOC` level 255), its `lock <level>` (0-100, picked
/// with the Lockpick skill) on the line after when it is locked:
/// `<REF> <W|I><cell> <x> <y> <z> <name>` then, on the next line, `items <kind> <count>...`.
pub fn cook_containers(lo: &LoadOrder, schema: &fnv_esm::Schema, ix: &fnv_world::WorldIndex, forms: &FormStore, ammo_names: &HashMap<u32, String>, interiors: &std::collections::HashSet<u32>, worlds: &[u32], out: &Out) -> String {
    let mut text = String::new();
    let (mut seen, mut kept, mut locked) = (0, 0, 0);
    let mut refs: Vec<(u32, u32)> = ix.refs.iter().filter(|(_, e)| &e.sig == b"REFR").map(|(&r, e)| (r, e.cell)).collect();
    refs.sort();
    for (r, cell) in refs {
        let Some(c) = ix.cells.get(&cell) else { continue };
        let place = match c.world {
            Some(w) if worlds.contains(&w) => format!("W{w:08X}"),
            None if interiors.contains(&cell) => format!("I{cell:08X}"),
            _ => continue,
        };
        let Some(p) = fnv_world::placed::placement(lo, schema, r) else { continue };
        let Some(base) = p.base else { continue };
        let Some(b) = forms.get(FormId(base)) else { continue };
        if !matches!(b.data, fnv_sim::forms::BaseData::Container(_)) {
            continue;
        }
        seen += 1;
        if p.flags & (fnv_world::placed::ref_flags::DELETED | fnv_world::placed::ref_flags::INITIALLY_DISABLED) != 0 {
            continue;
        }
        let lock = fnv_world::fields::winner(lo, r).and_then(|(_, rec)| rec.subrecords().ok()?.iter().find(|s| &s.sig == b"XLOC").map(|s| s.data.first().copied().unwrap_or(0)));
        if lock == Some(255) {
            locked += 1;
            continue;
        }
        let mut items: BTreeMap<u32, i32> = BTreeMap::new();
        let mut rng = Rng(r ^ 0x51ed_270b);
        for e in forms.entries(FormId(base)).unwrap_or(&[]) {
            add(forms, e.item, e.count, 0, &mut rng, &mut items);
        }
        let mut line = String::new();
        for (id, n) in items {
            if n <= 0 {
                continue;
            }
            let kind = if id == CAPS {
                "caps".to_string()
            } else if forms.get(FormId(id)).is_some_and(|f| f.edid.as_deref() == Some("Stimpak")) {
                "stimpak".to_string()
            } else if let Some(a) = ammo_names.get(&id) {
                format!("ammo:{a}")
            } else {
                continue;
            };
            line += &format!(" {kind} {n}");
        }
        // Kept even when it holds nothing New Vitas counts: NVForever's inventory is what
        // a search takes now (phase 5).
        kept += 1;
        let name = b.name.clone().unwrap_or_else(|| "Container".into()).trim().replace(' ', "_");
        text += &format!("{r:08X} {place} {:.0} {:.0} {:.0} {name}\n", p.position[0], p.position[1], p.position[2]);
        if let Some(l) = lock.filter(|&l| l > 0) {
            text += &format!("lock {l}\n");
        }
        text += &format!("items{line}\n");
    }
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("containers.txt"), &text).expect("containers.txt");
    format!("containers: {seen} placed, {locked} needing a key, {kept} hold something")
}

/// Cooks `actors/loot.txt` for the placed actors `refs` (reference, base, ACHR or ACRE).
pub fn cook(lo: &LoadOrder, forms: &FormStore, resolver: &Resolver, ammo_names: &HashMap<u32, String>, refs: &[(u32, u32, [u8; 4])], out: &mut Out, listing: &[String]) -> String {
    let mut text = stimpak_line(lo, forms, out, listing).unwrap_or_default();
    let (mut bodies, mut totals) = (0, BTreeMap::<String, i64>::new());
    for &(r, base, sig) in refs {
        let resolved = if &sig == b"ACHR" { resolver.resolve(FormId(base), FormId(r)).ok().map(|a| a.npc.0) } else { resolver.resolve_creature(FormId(base), FormId(r)).ok().map(|a| a.creature.0) };
        let Some(b) = resolved else { continue };
        // The same roll as `arms.rs` (same seed): a body holds the gun its actor fought with.
        let mut rng = Rng(r ^ 0x9e37_79b9);
        let inv = crate::arms::inventory_actor(lo, forms, b, &mut rng);
        let mut items: BTreeMap<u32, i32> = BTreeMap::new();
        for e in forms.entries(FormId(inv)).unwrap_or(&[]) {
            add(forms, e.item, e.count, 0, &mut rng, &mut items);
        }
        let mut line = String::new();
        for (id, n) in items {
            if n <= 0 {
                continue;
            }
            let kind = if id == CAPS {
                "caps".to_string()
            } else if forms.get(FormId(id)).is_some_and(|f| f.edid.as_deref() == Some("Stimpak")) {
                "stimpak".to_string()
            } else if let Some(a) = ammo_names.get(&id) {
                format!("ammo:{a}")
            } else {
                continue;
            };
            *totals.entry(kind.clone()).or_default() += n as i64;
            line += &format!(" {kind} {n}");
        }
        if !line.is_empty() {
            bodies += 1;
            text += &format!("{r:08X}{line}\n");
        }
    }
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("loot.txt"), &text).expect("loot.txt");
    format!("loot: {bodies} actors carry something; totals {totals:?}")
}

/// Cooks `actors/terminals.txt`: the placed terminals (REFR of a TERM) of the Mojave and the
/// cooked interiors, not disabled or deleted: `<REF> <W|I><cell> <x> <y> <z> <name>`.
/// NVForever runs them on the Vita (`fnv_game::terminal`).
pub fn cook_terminals(lo: &LoadOrder, schema: &fnv_esm::Schema, ix: &fnv_world::WorldIndex, forms: &FormStore, interiors: &std::collections::HashSet<u32>, worlds: &[u32], out: &Out) -> String {
    let mut text = String::new();
    let mut n = 0;
    let mut refs: Vec<(u32, u32)> = ix.refs.iter().filter(|(_, e)| &e.sig == b"REFR").map(|(&r, e)| (r, e.cell)).collect();
    refs.sort();
    for (r, cell) in refs {
        let Some(c) = ix.cells.get(&cell) else { continue };
        let place = match c.world {
            Some(w) if worlds.contains(&w) => format!("W{w:08X}"),
            None if interiors.contains(&cell) => format!("I{cell:08X}"),
            _ => continue,
        };
        let Some(p) = fnv_world::placed::placement(lo, schema, r) else { continue };
        let Some(base) = p.base else { continue };
        if forms.sig(FormId(base)) != Some(*b"TERM") {
            continue;
        }
        if p.flags & (fnv_world::placed::ref_flags::DELETED | fnv_world::placed::ref_flags::INITIALLY_DISABLED) != 0 {
            continue;
        }
        let name = forms.get(FormId(base)).and_then(|b| b.name.clone()).unwrap_or_else(|| "Terminal".into()).trim().replace(' ', "_");
        text += &format!("{r:08X} {place} {:.0} {:.0} {:.0} {name}
", p.position[0], p.position[1], p.position[2]);
        n += 1;
    }
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("terminals.txt"), &text).expect("terminals.txt");
    format!("terminals: {n} placed")
}

/// Cooks `actors/activators.txt`: every placed activator (ACTI) with a name in the Mojave
/// and the cooked interiors, as `<REF> <W|I><space> <x> <y> <z> <name>` a line: what the
/// player can activate (the Vit-o-matic Vigor Tester of the opening, switches, radios),
/// through NVForever's `Game::activate` on the Vita.
pub fn cook_activators(lo: &LoadOrder, schema: &fnv_esm::Schema, ix: &fnv_world::WorldIndex, forms: &FormStore, interiors: &std::collections::HashSet<u32>, worlds: &[u32], out: &Out) -> String {
    let mut text = String::new();
    let mut n = 0;
    let mut refs: Vec<(u32, u32)> = ix.refs.iter().filter(|(_, e)| &e.sig == b"REFR").map(|(&r, e)| (r, e.cell)).collect();
    refs.sort();
    for (r, cell) in refs {
        let Some(c) = ix.cells.get(&cell) else { continue };
        let place = match c.world {
            Some(w) if worlds.contains(&w) => format!("W{w:08X}"),
            None if interiors.contains(&cell) => format!("I{cell:08X}"),
            _ => continue,
        };
        let Some(p) = fnv_world::placed::placement(lo, schema, r) else { continue };
        let Some(base) = p.base else { continue };
        if forms.sig(FormId(base)) != Some(*b"ACTI") {
            continue;
        }
        if p.flags & fnv_world::placed::ref_flags::DELETED != 0 {
            continue;
        }
        let Some(name) = forms.get(FormId(base)).and_then(|b| b.name.clone()).map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) else { continue };
        text += &format!("{r:08X} {place} {:.0} {:.0} {:.0} {}
", p.position[0], p.position[1], p.position[2], name.replace(' ', "_"));
        n += 1;
    }
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("activators.txt"), &text).expect("activators.txt");
    format!("activators: {n} placed with a name")
}

/// Cooks `actors/furniture.txt`: every placed furniture (FURN) of the Mojave and the cooked
/// interiors, a line per entry point its marker flags enable (NVForever
/// `fnv_actor::furniture`, docs/spec-notes/furniture.md §1-2):
/// `<REF> <W|I><space> <x> <y> <z> <heading> <marker id> <s|b|-> <name>`: the model's
/// `BSFurnitureMarker` position scaled and turned by the reference (placements turn
/// clockwise about z), its heading the reference's z turn plus the marker's orientation
/// [hypothesis: thousandths of a radian, furniture.md §2], `s` a seat (flag bit 30), `b` a
/// bed (bit 31). The opening's couch (VCG01: "sit on the couch", then the psych test)
/// is one of these.
pub fn cook_furniture(lo: &LoadOrder, schema: &fnv_esm::Schema, ix: &fnv_world::WorldIndex, interiors: &std::collections::HashSet<u32>, worlds: &[u32], vfs: &mut nvv_cook::Vfs, nif: &fnv_nif::schema::Schema) -> (String, String) {
    let mut issues = fnv_sim::extract::Issues::default();
    let bases: HashMap<u32, fnv_actor::furniture::Furniture> = fnv_actor::furniture::furniture(lo, schema, &mut issues).into_iter().map(|f| (f.id.0, f)).collect();
    let mut models: HashMap<String, Option<Vec<fnv_actor::furniture::Marker>>> = HashMap::new();
    let mut text = String::new();
    let (mut n, mut lines) = (0, 0);
    let mut refs: Vec<(u32, u32)> = ix.refs.iter().filter(|(_, e)| &e.sig == b"REFR").map(|(&r, e)| (r, e.cell)).collect();
    refs.sort();
    for (r, cell) in refs {
        let Some(c) = ix.cells.get(&cell) else { continue };
        let place = match c.world {
            Some(w) if worlds.contains(&w) => format!("W{w:08X}"),
            None if interiors.contains(&cell) => format!("I{cell:08X}"),
            _ => continue,
        };
        let Some(p) = fnv_world::placed::placement(lo, schema, r) else { continue };
        let Some(f) = p.base.and_then(|b| bases.get(&b)) else { continue };
        if p.flags & fnv_world::placed::ref_flags::DELETED != 0 {
            continue;
        }
        let Some(model) = f.model.clone() else { continue };
        let markers = models.entry(model.clone()).or_insert_with(|| {
            let m = model.to_ascii_lowercase().replace('/', "\\");
            let path = if m.starts_with("meshes\\") { m } else { format!("meshes\\{m}") };
            let bytes = vfs.read(&path)?;
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fnv_actor::furniture_facts::read_markers(&bytes, nif))).ok().flatten()
        });
        let Some(markers) = markers.as_ref() else { continue };
        let kind = if f.sleep() { "b" } else if f.sit() { "s" } else { "-" };
        let name = f.name.clone().or(f.edid.clone()).map(|n| n.trim().replace(' ', "_")).filter(|n| !n.is_empty()).unwrap_or_else(|| "Furniture".into());
        let rz = p.rotation[2];
        let (s, co) = rz.sin_cos();
        n += 1;
        for (i, m) in markers.iter().enumerate().filter(|(i, _)| f.marker_enabled(*i)) {
            let o = [m.offset[0] * p.scale, m.offset[1] * p.scale, m.offset[2] * p.scale];
            let x = p.position[0] + o[0] * co + o[1] * s;
            let y = p.position[1] - o[0] * s + o[1] * co;
            let z = p.position[2] + o[2];
            let _ = i;
            text += &format!("{r:08X} {place} {x:.0} {y:.0} {z:.0} {:.3} {} {kind} {name}\n", rz + m.angle(), m.ref_1);
            lines += 1;
        }
    }
    (text, format!("furniture: {n} placed, {lines} entry points"))
}

/// Cooks `actors/triggers.txt`: every trigger volume of the Mojave and the cooked
/// interiors whose script answers the player walking in or out (a placed primitive, XPRM,
/// on a base whose script has an OnTrigger block: the opening's Vigor Tester trigger
/// sets VCG01 stage 60), as `<REF> <W|I><space> <x> <y> <z> <rot z> <half x> <half y>
/// <half z>` a line (XPRM bounds are half extents [observed by NVForever,
/// docs/spec-notes/level-design.md]; the box turned about z only).
pub fn cook_triggers(lo: &LoadOrder, schema: &fnv_esm::Schema, ix: &fnv_world::WorldIndex, interiors: &std::collections::HashSet<u32>, worlds: &[u32], out: &mut Out) -> String {
    let mut text = String::new();
    let mut n = 0;
    let mut scripted: std::collections::HashMap<u32, bool> = std::collections::HashMap::new();
    let mut model_trigger_boxes: std::collections::HashMap<String, Vec<([f32; 3], [f32; 3])>> = std::collections::HashMap::new();
    let mut from_models = 0;
    let u32_of = |d: &[u8]| d.get(0..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let mut refs: Vec<(u32, u32)> = ix.refs.iter().filter(|(_, e)| &e.sig == b"REFR").map(|(&r, e)| (r, e.cell)).collect();
    refs.sort();
    for (r, cell) in refs {
        let Some(c) = ix.cells.get(&cell) else { continue };
        let place = match c.world {
            Some(w) if worlds.contains(&w) => format!("W{w:08X}"),
            None if interiors.contains(&cell) => format!("I{cell:08X}"),
            _ => continue,
        };
        let Some((_, rec)) = fnv_world::fields::winner(lo, r) else { continue };
        let Ok(subs) = rec.subrecords() else { continue };
        let prim = subs.iter().find(|s| &s.sig == b"XPRM").map(|s| s.data.clone()).filter(|d| d.len() >= 12);
        let Some(p) = fnv_world::placed::placement(lo, schema, r) else { continue };
        let Some(base) = p.base else { continue };
        if p.flags & fnv_world::placed::ref_flags::DELETED != 0 {
            continue;
        }
        // Its base's script answers triggers.
        let answers = *scripted.entry(base).or_insert_with(|| {
            let Some((bpi, brec)) = fnv_world::fields::winner(lo, base) else { return false };
            let Ok(bs) = brec.subrecords() else { return false };
            let Some(scri) = bs.iter().find(|s| &s.sig == b"SCRI").and_then(|s| u32_of(&s.data)).and_then(|l| lo.to_global(bpi, l)) else { return false };
            let Some((_, srec)) = fnv_world::fields::winner(lo, scri) else { return false };
            let Ok(ss) = srec.subrecords() else { return false };
            ss.iter().find(|s| &s.sig == b"SCTX").is_some_and(|s| String::from_utf8_lossy(&s.data).to_ascii_lowercase().contains("ontrigger"))
        });
        if !answers {
            continue;
        }
        let rz = p.rotation[2];
        match prim {
            Some(prim) => {
                let half: Vec<f32> = (0..3).map(|k| f32::from_le_bytes([prim[4 * k], prim[4 * k + 1], prim[4 * k + 2], prim[4 * k + 3]])).collect();
                text += &format!("{r:08X} {place} {:.1} {:.1} {:.1} {:.4} {:.1} {:.1} {:.1}
", p.position[0], p.position[1], p.position[2], rz, half[0], half[1], half[2]);
                n += 1;
            }
            // No primitive: the Trigger-layer phantoms of its model (the bear trap's,
            // tripwire's and pressure plate's volumes) [NVForever traps.md §1: each the box
            // of its shape's bounds in the model, moved, turned and scaled with the
            // reference; the gas traps' clouds too, #2687].
            None => {
                let Some(path) = fnv_world::placed::base_object(lo, schema, base).and_then(|b| b.world_model_path()) else { continue };
                let boxes = model_trigger_boxes.entry(path.to_ascii_lowercase()).or_insert_with(|| {
                    let Some(bytes) = out.vfs.read(&path) else { return Vec::new() };
                    let Ok(file) = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)) else { return Vec::new() };
                    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
                    let (_, phantoms, _) = fnv_collide::nif::collision_and_phantoms(&file, &dec);
                    phantoms
                        .iter()
                        .filter(|o| o.layer == 12 || o.layer == 24)
                        .filter_map(|o| {
                            let b = o.root_bounds();
                            b.is_valid().then(|| (b.center(), b.extent().map(|v| v / 2.0)))
                        })
                        .collect()
                });
                let scale = if p.scale > 0.0 { p.scale } else { 1.0 };
                let (sz, cz) = rz.sin_cos();
                for (c, half) in boxes.iter() {
                    let c = c.map(|v| v * scale);
                    // The game's z turn is clockwise: x' = x cos + y sin, y' = −x sin + y cos.
                    let (x, y) = (c[0] * cz + c[1] * sz, -c[0] * sz + c[1] * cz);
                    text += &format!("{r:08X} {place} {:.1} {:.1} {:.1} {:.4} {:.1} {:.1} {:.1}
", p.position[0] + x, p.position[1] + y, p.position[2] + c[2], rz, half[0] * scale, half[1] * scale, half[2] * scale);
                    n += 1;
                    from_models += 1;
                }
            }
        }
    }
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("triggers.txt"), &text).expect("triggers.txt");
    format!("triggers: {n} volumes answering the player ({from_models} from models: traps)")
}

/// Cooks `actors/vendors.txt`: each placed merchant's container (ACHR `XMRC`, "Merchant
/// Container", the chest a merchant trades from [documented: xEdit ACHR]): `<ACTOR REF>
/// <CONTAINER REF>` a line. The Vita's barter screen reads its contents from NVForever
/// (phase 9).
pub fn cook_vendors(lo: &LoadOrder, ix: &fnv_world::WorldIndex, out: &Out) -> String {
    let mut text = String::new();
    let mut n = 0;
    let mut refs: Vec<u32> = ix.refs.iter().filter(|(_, e)| &e.sig == b"ACHR").map(|(&r, _)| r).collect();
    refs.sort();
    for r in refs {
        let Some((pi, rec)) = fnv_world::fields::winner(lo, r) else { continue };
        let Ok(subs) = rec.subrecords() else { continue };
        let Some(local) = subs.iter().find(|s| &s.sig == b"XMRC").and_then(|s| s.data.get(0..4)).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])) else { continue };
        let Some(c) = (local != 0).then(|| lo.to_global(pi, local)).flatten() else { continue };
        text += &format!("{r:08X} {c:08X}
");
        n += 1;
    }
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("vendors.txt"), &text).expect("vendors.txt");
    format!("vendors: {n} merchants with a container")
}
