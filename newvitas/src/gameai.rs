//! Phase 4: NPCs and creatures driven by NVForever. Its AI (`fnv_ai`: packages chosen by
//! the game, then carried out: travel, sandbox, patrols, sitting, eating, sleeping, hellos)
//! walks the actors of the loaded area over NVForever's navmeshes. The whole nav graph does
//! not fit in the Vita's memory (77 MiB on the PC), so the PC cuts it into pieces
//! (`nvv-navpieces`: `cooked/nav/nvf.idx` and `nvf.bin`, one piece per exterior cell and
//! one per interior) and the graph of the loaded area (the 5 x 5 cells around the player,
//! or the interior) is assembled from them on each change of area, with the places behind
//! its doors: the interiors whose doors open into the 5 x 5 cells, or the cells (3 x 3)
//! around where an interior's doors lead. Their actors walk too, at NVForever's low
//! process level (`fnv_ai::process`: their package taken up now and then, doors as if
//! open), and every frame once their walk leads into the loaded area: Sunny Smiles goes
//! out of the Prospector Saloon to meet the player behind it, and comes round the corner
//! (she stood in the saloon for good: nothing walked an actor outside the loaded area,
//! 2026-11-30).

use fnv_nav::{NavGraph, NavMeshRecord, Space};
use fnv_sim::FormId;
use fnv_game::package::{LocationKind, PackageType};
use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

type Key = (u32, i32, i32, u32);
type Piece = Vec<(NavMeshRecord, Option<u32>, Option<Space>)>;
type Doors = (Vec<(u32, u32, [f32; 3], f32, Space)>, Vec<(u32, [f32; 3])>, Vec<(u32, fnv_nav::graph::DoorLock)>, Vec<u32>);
type Index = (Vec<(Key, u64, u32)>, Doors);

/// The loaded area: the 5 x 5 exterior cells around a cell of a world, or an interior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Ext(u32, i32, i32),
    Int(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct NavRequest {
    area: Area,
    route: BTreeSet<Key>,
}

#[cfg(test)]
mod streaming_tests {
    use super::*;

    fn idle() -> GameAi {
        GameAi {
            pieces: std::sync::Arc::new(Pieces {
                bin: PathBuf::new(), index: HashMap::new(), teleports: HashMap::new(),
                positions: HashMap::new(), locks: Vec::new(), disabled: Vec::new(),
            }),
            area: None, pending: None, ready: None, nav: NavGraph::default(),
            route: BTreeSet::new(), wanted_route: BTreeSet::new(),
            linked: BTreeSet::new(), level_check: 0.0,
            ai: fnv_ai::Ai::new(fnv_ai::AiConfig::default()), cannot_walk: Default::default(), held: Default::default(),
        }
    }

    #[test]
    fn cell_changes_keep_the_inflight_worker() {
        let mut ai = idle();
        let (tx, rx) = std::sync::mpsc::channel();
        let first = Area::Ext(1, 0, 0);
        ai.pending = Some((NavRequest { area: first, route: BTreeSet::new() }, rx));
        for x in 1..20 {
            assert!(!ai.want(Area::Ext(1, x, 0)));
            assert_eq!(ai.pending.as_ref().unwrap().0.area, first);
        }
        // The requested result becomes usable without launching a duplicate worker.
        tx.send((NavGraph::default(), 0, 0.0)).unwrap();
        assert!(ai.want(first));
        assert!(ai.pending.is_none());
        assert!(ai.want(first));
        assert!(ai.pending.is_none());
    }

    #[test]
    fn returning_to_loaded_area_discards_the_old_result() {
        let mut ai = idle();
        let home = Area::Int(1);
        ai.area = Some(home);
        let (tx, rx) = std::sync::mpsc::channel();
        ai.pending = Some((NavRequest { area: Area::Int(2), route: BTreeSet::new() }, rx));
        tx.send((NavGraph::default(), 0, 0.0)).unwrap();
        assert!(!ai.want(home));
        assert!(ai.ready.is_none());
        assert!(ai.pending.is_none());
        assert_eq!(ai.area, Some(home));
    }

    #[test]
    fn stale_ready_graph_cannot_be_entered() {
        let mut ai = idle();
        ai.ready = Some((NavRequest { area: Area::Int(2), route: BTreeSet::new() }, (NavGraph::default(), 0, 0.0)));
        let (_tx, rx) = std::sync::mpsc::channel();
        ai.pending = Some((NavRequest { area: Area::Int(3), route: BTreeSet::new() }, rx));
        assert!(!ai.want(Area::Int(3)));
        assert!(ai.ready.is_none());
        assert_eq!(ai.pending.as_ref().unwrap().0.area, Area::Int(3));
    }
}

/// Cells loaded around the player's: uGridsToLoad 5 (two on each side).
const GRID_REACH: i32 = 2;
/// Extra pieces for short Travel packages that leave the loaded area.
const ROUTE_PIECES: usize = 16;
const ROUTE_REACH: i32 = 6;

/// The cooked pieces and door facts, shared with the thread that assembles an area.
struct Pieces {
    bin: PathBuf,
    index: HashMap<Key, (u64, u32)>,
    teleports: HashMap<u32, (u32, [f32; 3], f32, Space)>,
    positions: HashMap<u32, [f32; 3]>,
    locks: Vec<(u32, fnv_nav::graph::DoorLock)>,
    disabled: Vec<u32>,
}

/// The most interiors taken in behind an area's doors (memory on the Vita) [design].
const LINKED_INTERIORS: usize = 16;

fn cell_of(p: [f32; 3]) -> (i32, i32) {
    ((p[0] / 4096.0).floor() as i32, (p[1] / 4096.0).floor() as i32)
}

impl Pieces {
    /// The places behind an area's doors, as piece keys: for the 5 x 5 cells, the
    /// interiors whose doors open into them; for an interior, the cells (3 x 3) around
    /// where its doors lead outside and the interiors they lead into. A door's partner
    /// says where the door itself stands (it leads into the door's own place).
    fn linked(&self, area: Area) -> BTreeSet<Key> {
        let mut out = BTreeSet::new();
        let own = |d: &u32| self.teleports.get(d).map(|t| t.3);
        match area {
            Area::Ext(w, x, y) => {
                for (to, pos, _, space) in self.teleports.values() {
                    let (cx, cy) = cell_of(*pos);
                    if *space != Space::World(w) || (cx - x).abs() > GRID_REACH || (cy - y).abs() > GRID_REACH {
                        continue;
                    }
                    // This door leads out here: it stands in the interior its partner leads into.
                    if let Some(Space::Interior(c)) = own(to) {
                        out.insert((0, 0, 0, c));
                    }
                }
                while out.len() > LINKED_INTERIORS {
                    let last = *out.iter().next_back().unwrap();
                    out.remove(&last);
                }
            }
            Area::Int(c) => {
                for (to, pos, _, space) in self.teleports.values() {
                    // A door of this interior: its partner leads in here. Where it leads:
                    if own(to) != Some(Space::Interior(c)) {
                        continue;
                    }
                    match space {
                        Space::World(w) => {
                            let (cx, cy) = cell_of(*pos);
                            for dy in -1..=1 {
                                for dx in -1..=1 {
                                    out.insert((*w, cx + dx, cy + dy, 0));
                                }
                            }
                        }
                        Space::Interior(o) if *o != c => {
                            out.insert((0, 0, 0, *o));
                        }
                        _ => {}
                    }
                }
            }
        }
        out
    }

    /// The pieces of an area and of the places behind its doors, read from `nvf.bin`.
    fn read(&self, request: &NavRequest) -> Vec<Piece> {
        let area = request.area;
        let mut keys: Vec<Key> = match area {
            Area::Int(c) => vec![(0, 0, 0, c)],
            Area::Ext(w, x, y) => (-GRID_REACH..=GRID_REACH).flat_map(|dx| (-GRID_REACH..=GRID_REACH).map(move |dy| (w, x + dx, y + dy, 0))).collect(),
        };
        for k in self.linked(area) {
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
        keys.extend(request.route.iter().copied());
        let Ok(mut f) = std::fs::File::open(&self.bin) else { return Vec::new() };
        let mut out = Vec::new();
        for k in keys {
            let Some(&(off, len)) = self.index.get(&k) else { continue };
            let mut buf = vec![0u8; len as usize];
            if f.seek(SeekFrom::Start(off)).is_err() || f.read_exact(&mut buf).is_err() {
                continue;
            }
            if let Ok(p) = fnv_snap::from_slice::<Piece>(&buf) {
                out.push(p);
            }
        }
        out
    }

    /// The nav graph of an area: its pieces assembled, doors joined and placed, locks.
    fn assemble(&self, request: &NavRequest) -> (NavGraph, usize) {
        let pieces = self.read(request);
        let input: Vec<(&NavMeshRecord, Option<u32>, Option<Space>)> = pieces.iter().flatten().map(|(r, c, s)| (r, *c, *s)).collect();
        let mut nav = NavGraph::assemble(&input);
        nav.join_doors(&input, |d| self.teleports.get(&d).copied());
        nav.place_doors(|d| self.positions.get(&d).copied());
        for &(d, l) in &self.locks {
            nav.door_locks.insert(d, l);
        }
        nav.disabled_doors = self.disabled.iter().copied().collect();
        (nav, pieces.len())
    }
}

pub struct GameAi {
    pieces: std::sync::Arc<Pieces>,
    pub area: Option<Area>,
    /// An area being assembled on its thread (it took 0.1-1.5 s on the Vita's main thread,
    /// 2026-11-28): the graph, its piece count and the milliseconds it took.
    pending: Option<(NavRequest, std::sync::mpsc::Receiver<(NavGraph, usize, f32)>)>,
    /// An assembled graph waiting to go in use.
    ready: Option<(NavRequest, (NavGraph, usize, f32))>,
    nav: NavGraph,
    route: BTreeSet<Key>,
    wanted_route: BTreeSet<Key>,
    /// The places behind the area's doors (piece keys, [`Pieces::linked`]).
    linked: BTreeSet<Key>,
    /// Seconds to the next look at who is where (process levels).
    level_check: f32,
    pub ai: fnv_ai::Ai,
    /// Actors with no walk or run clip (the ravens, the turrets, the spore plants, Mr.
    /// House): handed to the AI rooted, so no package, sandbox or push moves them; their
    /// scripts still run [NVForever actor-behaviour.md: the ravens slid about their sandbox
    /// in the idle pose; the owner saw them sit still in the game, `Ai::root`].
    pub cannot_walk: std::collections::HashSet<u32>,
    /// Actors held where they are while New Vitas plays a clip that moves them (getting
    /// off furniture): their feet and heading, put back after each AI step.
    pub held: std::collections::HashMap<u32, ([f32; 3], f32)>,
}

impl GameAi {
    /// Reads the pieces' index and the door facts (100 KiB); None without them.
    pub fn load(cooked: &Path) -> Option<GameAi> {
        let dir = cooked.join("nav");
        let bytes = std::fs::read(dir.join("nvf.idx")).ok()?;
        let (entries, (tele, pos, locks, disabled)): Index = fnv_snap::from_slice(&bytes).ok()?;
        let pieces = Pieces {
            bin: dir.join("nvf.bin"),
            index: entries.into_iter().map(|(k, o, n)| (k, (o, n))).collect(),
            teleports: tele.into_iter().map(|(d, to, a, h, s)| (d, (to, a, h, s))).collect(),
            positions: pos.into_iter().collect(),
            locks,
            disabled,
        };
        Some(GameAi { pieces: std::sync::Arc::new(pieces), area: None, pending: None, ready: None, nav: NavGraph::default(), route: BTreeSet::new(), wanted_route: BTreeSet::new(), linked: BTreeSet::new(), level_check: 0.0, ai: fnv_ai::Ai::new(fnv_ai::AiConfig::default()), cannot_walk: Default::default(), held: Default::default() })
    }

    pub fn pieces(&self) -> usize {
        self.pieces.index.len()
    }

    /// The places behind `area`'s doors (for whoever lists the actors to walk).
    pub fn linked_for(&self, area: Area) -> BTreeSet<(u32, i32, i32, u32)> {
        self.pieces.linked(area)
    }

    /// Whether an actor drawn in `place` at `pos` stands in one of `linked`.
    pub fn in_linked(linked: &BTreeSet<(u32, i32, i32, u32)>, place: nvv_cooked::interiors::Place, pos: [f32; 3]) -> bool {
        use nvv_cooked::interiors::Place;
        match place {
            Place::Interior(c) => linked.contains(&(0, 0, 0, c)),
            Place::Exterior(w) => {
                let (x, y) = cell_of(pos);
                linked.contains(&(w, x, y, 0))
            }
        }
    }

    /// Where the AI has an actor now: an interior, or a worldspace.
    pub fn place_of(&self, r: u32) -> Option<nvv_cooked::interiors::Place> {
        use nvv_cooked::interiors::Place;
        match self.ai.agents.get(&FormId(r))?.walker.space {
            Space::Interior(c) => Some(Place::Interior(c)),
            Space::World(w) => Some(Place::Exterior(w)),
        }
    }

    /// Each walker's process level by where it is (`fnv_ai::process`): high in the loaded
    /// area, every frame when its walk leads into it, else the low process (now and then)
    /// [after NVForever's engine, residents.rs `process_levels`]. Lines for the log (only
    /// the first few changes).
    fn levels(&mut self, g: &fnv_game::Game<'static>) -> Vec<String> {
        let Some(loaded) = self.ai.loaded().cloned() else { return Vec::new() };
        let mut out = Vec::new();
        let ids: Vec<FormId> = self.ai.agents.keys().copied().collect();
        for id in ids {
            let Some(a) = self.ai.agents.get(&id) else { continue };
            let high = loaded.holds(a.walker.space, a.walker.feet);
            let coming = !high
                && a.activity == fnv_ai::Activity::Travelling
                && a.walker.follower.as_ref().is_some_and(|f| f.path.legs.iter().skip(f.leg).any(|l| l.points.iter().any(|p| loaded.holds(l.space, *p))));
            let level = if high {
                fnv_ai::ProcessLevel::High
            } else if coming {
                fnv_ai::ProcessLevel::Coming
            } else {
                fnv_ai::ProcessLevel::MidHigh
            };
            if self.ai.set_level(g, id, level) && out.len() < 4 {
                let what = match level {
                    fnv_ai::ProcessLevel::High => "is in the loaded area",
                    fnv_ai::ProcessLevel::Coming => "is on its way into the loaded area",
                    _ => "walks behind a door (low process)",
                };
                out.push(format!("NPC AI: {} {what}", g.data.name(id)));
            }
        }
        out
    }

    /// The player is in `area`: its graph is assembled on a thread of its own when it is
    /// not the one in use or on its way. Returns whether one is ready to put in use
    /// ([`GameAi::enter`]).
    pub fn want(&mut self, area: Area) -> bool {
        // Drain the current worker before starting another. Dropping its receiver
        // does not stop it: rapid cell changes used to build several graphs at once.
        self.take_ready();
        let route = if self.area == Some(area) { &self.wanted_route } else { &BTreeSet::new() };
        if self.ready.as_ref().is_some_and(|r| r.0.area != area || &r.0.route != route) {
            self.ready = None;
        }
        if self.area == Some(area) && &self.route == route {
            self.ready = None;
            return false;
        }
        if self.pending.is_none() && self.ready.is_none() {
            let (tx, rx) = std::sync::mpsc::channel();
            let pieces = self.pieces.clone();
            let request = NavRequest { area, route: route.clone() };
            let worker_request = request.clone();
            let spawned = std::thread::Builder::new().name("nv_navarea".into()).stack_size(512 * 1024).spawn(move || {
                let t = crate::now_us();
                let (nav, n) = pieces.assemble(&worker_request);
                let _ = tx.send((nav, n, (crate::now_us() - t) as f32 / 1000.0));
            });
            if spawned.is_ok() {
                self.pending = Some((request, rx));
            } else if self.area == Some(area) {
                self.wanted_route.clone_from(&self.route);
            }
        }
        self.ready.is_some()
    }

    /// Whether the pending area's graph has arrived (kept for [`GameAi::enter`]).
    fn take_ready(&mut self) -> bool {
        if self.ready.is_some() {
            return true;
        }
        let Some((_, rx)) = &self.pending else { return false };
        match rx.try_recv() {
            Ok(r) => {
                let (request, _) = self.pending.take().unwrap();
                self.ready = Some((request, r));
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(_) => {
                self.pending = None;
                false
            }
        }
    }

    /// The graph assembled for the player's area goes in use, and the AI is given the
    /// actors there that NVForever has present and alive (`actors`: reference, where New
    /// Vitas has it). An actor already walking keeps on from where it is; one gone from the
    /// area is let go. A line for the log.
    ///
    /// `arriving`: the player came by a load door or a fast travel: the actors new to the
    /// AI near the destination are put where their package's walk ends, as the original
    /// shows them (`Ai::arrive`, NVForever fnv-ai arrive.rs: Sunny already behind the
    /// saloon, Boone at his post).
    pub fn enter(&mut self, g: &mut fnv_game::Game<'static>, actors: &[(u32, [f32; 3], bool)], arriving: bool) -> Option<String> {
        let t = crate::now_us();
        let (NavRequest { area, route }, (nav, pieces, ms_nav)) = self.ready.take()?;
        let tris = nav.tris.len();
        self.nav = nav;
        self.area = Some(area);
        self.wanted_route = route.clone();
        self.route = route;
        let (space, cells) = match area {
            Area::Int(c) => (Space::Interior(c), Default::default()),
            Area::Ext(w, x, y) => (Space::World(w), (-GRID_REACH..=GRID_REACH).flat_map(|dx| (-GRID_REACH..=GRID_REACH).map(move |dy| (x + dx, y + dy))).collect()),
        };
        let loaded = fnv_ai::LoadedArea { space, cells };
        self.linked = self.pieces.linked(area);
        // Who walks here: those in the area and behind its doors, present and alive.
        let here: Vec<u32> = actors
            .iter()
            .filter(|(r, p, behind)| {
                let id = FormId(*r);
                (*behind || loaded.holds(space, *p)) && g.present(id) && !g.is_dead(id)
            })
            .map(|(r, ..)| *r)
            .collect();
        let gone: Vec<FormId> = self.ai.agents.keys().filter(|a| !here.contains(&a.0)).copied().collect();
        for a in &gone {
            self.ai.agents.remove(a);
        }
        self.ai.set_loaded(Some(loaded));
        let mut added = 0;
        let mut new_ones = Vec::new();
        for &r in &here {
            let id = FormId(r);
            if let Some(a) = self.ai.agents.get(&id) {
                // The graph changed under it: on from where it stands. Its walk is written
                // into the world first: `relocate` starts from the world's place, which the
                // AI does not write every step (the NPCs jumped back a few steps at each new
                // area, 2026-11-28).
                let (feet, heading) = (a.walker.feet, a.walker.heading);
                // In the place it walks in (the actors behind the area's doors walk too: all
                // of them were put in the new area's cell, Easy Pete in the saloon at his
                // porch's coordinates, device log 2026-11-30).
                let cell = match a.walker.space {
                    Space::Interior(c) => Some(FormId(c)),
                    Space::World(w) => g.world.placed.world_cell_at(FormId(w), feet).or_else(|| g.world.peek(id).and_then(|s| s.cell)),
                };
                let _ = g.set_actor_place(id, cell, feet, heading);
                self.ai.relocate(g, id);
            } else if self.ai.add(g, id).is_ok() {
                added += 1;
                if self.cannot_walk.contains(&r) {
                    self.ai.root(g, id);
                } else {
                    new_ones.push(id);
                }
            }
        }
        // Already where their package has them, on a trip of the player's.
        let mut arrived = 0;
        if arriving {
            let linked = self.linked.clone();
            let loaded = fnv_ai::LoadedArea { space, cells: match area {
                Area::Int(_) => Default::default(),
                Area::Ext(_, x, y) => (-GRID_REACH..=GRID_REACH).flat_map(|dx| (-GRID_REACH..=GRID_REACH).map(move |dy| (x + dx, y + dy))).collect(),
            } };
            let near = |p: fnv_nav::Place| {
                loaded.holds(p.space, p.pos) || match p.space {
                    Space::Interior(c) => linked.contains(&(0, 0, 0, c)),
                    Space::World(w) => {
                        let (x, y) = cell_of(p.pos);
                        linked.contains(&(w, x, y, 0))
                    }
                }
            };
            for id in new_ones {
                if self.ai.arrive(g, &self.nav, id, &near).is_some() {
                    arrived += 1;
                }
            }
        }
        let _ = self.levels(g);
        self.level_check = 0.5;
        Some(format!(
            "NPC AI: area {area:?}: {pieces} navmesh pieces ({} behind its doors, {} for travel), {tris} triangles, {} doors (assembled on a thread in {ms_nav:.0} ms); {} actors walk ({added} new, {arrived} already at their package's place, {} let go), in {:.0} ms on the main thread",
            self.linked.len(),
            self.route.len(),
            self.nav.stats.doors,
            self.ai.agents.len(),
            gone.len(),
            (crate::now_us() - t) as f32 / 1000.0
        ))
    }

    /// Extend the graph towards fixed travel markers just outside the loaded grid.
    /// A missing piece would otherwise make the rules block the package for an hour.
    fn plan_travel(&mut self, g: &fnv_game::Game<'static>) {
        let Some(Area::Ext(world, cx, cy)) = self.area else { return };
        if self.wanted_route.len() == ROUTE_PIECES {
            return;
        }
        let space = Space::World(world);
        let in_grid = |x: i32, y: i32| (x - cx).abs() <= GRID_REACH && (y - cy).abs() <= GRID_REACH;
        for (&id, actor) in &self.ai.agents {
            let Some(extra) = g.extra.get(&id) else { continue };
            if actor.walker.space != space || actor.rooted {
                continue;
            }
            let (fx, fy) = cell_of(actor.walker.feet);
            // Include packages left blocked by an older save with the smaller graph.
            let current = extra.current_package.filter(|_| !extra.package_goal_met);
            for package in current.iter().chain(extra.package_blocked.keys()) {
                let Some(def) = g.package_def(package).filter(|d| d.ty == PackageType::Travel) else { continue };
                let dest = match def.location.map(|l| l.kind) {
                    Some(LocationKind::NearReference(r)) => r,
                    Some(LocationKind::NearLinked) => g.world.placed.get(id).and_then(|r| r.linked),
                    _ => None,
                };
                let Some(to) = dest.and_then(|r| fnv_ai::goal::place_of_ref(g, r)).filter(|p| p.space == space) else { continue };
                let (tx, ty) = cell_of(to.pos);
                let goal = (world, tx, ty, 0);
                if in_grid(tx, ty) || self.wanted_route.contains(&goal) || !self.pieces.index.contains_key(&goal) {
                    continue;
                }
                if (tx - cx).abs().max((ty - cy).abs()) > ROUTE_REACH || (tx - fx).abs().max((ty - fy).abs()) > ROUTE_REACH {
                    continue;
                }
                let mut added = Vec::new();
                for x in (fx.min(tx) - 1)..=(fx.max(tx) + 1) {
                    for y in (fy.min(ty) - 1)..=(fy.max(ty) + 1) {
                        let k = (world, x, y, 0);
                        if !in_grid(x, y) && self.pieces.index.contains_key(&k) && !self.wanted_route.contains(&k) {
                            added.push(k);
                        }
                    }
                }
                if self.wanted_route.len() + added.len() <= ROUTE_PIECES {
                    self.wanted_route.extend(added);
                }
            }
        }
    }

    /// One update of the AI (its packages carried out, the walks taken a step).
    pub fn step(&mut self, g: &mut fnv_game::Game<'static>, dt: f32) -> Vec<String> {
        let Some(area) = self.area else { return Vec::new() };
        self.plan_travel(g);
        if self.wanted_route != self.route && self.pending.is_none() && self.ready.is_none() {
            self.want(area);
        }
        if self.wanted_route != self.route {
            // Let the worker finish before asking the AI to run a package outside the graph.
            return Vec::new();
        }
        self.level_check -= dt;
        let lines = if self.level_check <= 0.0 {
            self.level_check = 0.5;
            self.levels(g)
        } else {
            Vec::new()
        };
        self.ai.update(g, &self.nav, dt);
        for (r, (feet, heading)) in &self.held {
            if let Some(a) = self.ai.agents.get_mut(&FormId(*r)) {
                a.walker.feet = *feet;
                a.walker.heading = *heading;
            }
        }
        // The furniture each actor's package has it on, told to the game (GetSitting,
        // IsCurrentFurnitureRef): Doc Mitchell in his chair for the opening's psych test
        // (VCG01DocMitchellChairTriggerSCRIPT). NVForever's engine does this as it seats
        // the body (nvf_play::furniture::set_use) [design: seated at once, no clips].
        let seats: Vec<(FormId, Option<FormId>)> = self.ai.agents.iter().map(|(id, a)| (*id, a.using)).collect();
        for (id, using) in seats {
            // New Vitas tells the game the getting on and off (GetSitting 2 and 4).
            if self.held.contains_key(&id.0) || (using.is_some() && g.furniture_use(id).is_some_and(|u| Some(u.reference) == using)) {
                continue;
            }
            if g.furniture_use(id).map(|u| u.reference) != using {
                g.set_furniture_use(id, using.map(|f| fnv_game::game::FurnitureUse { reference: f, marker_id: 0, state: 3 }));
            }
        }
        self.ai.events.clear();
        lines
    }

    /// Where the AI has an actor: its feet and heading (the records' z rotation).
    pub fn feet(&self, r: u32) -> Option<([f32; 3], f32)> {
        self.ai.agents.get(&FormId(r)).map(|a| (a.walker.feet, a.walker.heading))
    }

    /// The actor stands at `feet` facing `heading` (got off furniture): its walk goes on
    /// from there.
    pub fn release_at(&mut self, r: u32, feet: [f32; 3], heading: f32) {
        self.held.remove(&r);
        if let Some(a) = self.ai.agents.get_mut(&FormId(r)) {
            a.walker.feet = feet;
            a.walker.heading = heading;
        }
    }

    /// New Vitas took the actor over (a fight): it goes on from where New Vitas leaves it.
    pub fn hand_back(&mut self, g: &mut fnv_game::Game<'static>, r: u32, feet: [f32; 3], heading: f32) {
        let id = FormId(r);
        let cell = g.world.peek(id).and_then(|s| s.cell);
        let _ = g.set_actor_place(id, cell, feet, heading);
        if self.ai.agents.contains_key(&id) {
            self.ai.relocate(g, id);
        }
    }

    /// An actor that appeared while the area is up (the game created it): it walks as the
    /// others do from now on. False when there is no area yet (the next area entry takes it).
    pub fn add_actor(&mut self, g: &mut fnv_game::Game<'static>, r: u32) -> bool {
        let id = FormId(r);
        if self.area.is_none() || self.ai.agents.contains_key(&id) {
            return false;
        }
        if self.ai.add(g, id).is_err() {
            return false;
        }
        if self.cannot_walk.contains(&r) {
            self.ai.root(g, id);
        }
        true
    }

    /// The actor died or was disabled: the AI lets it go.
    pub fn drop_actor(&mut self, r: u32) {
        self.ai.agents.remove(&FormId(r));
    }
}
