//! `--spawns`: what scripts create while the game runs (`PlaceAtMe`, `PlaceAtReticle`,
//! `MoveTo`-less clones): NVForever's world gets a reference made at run time
//! (`fnv_sim::World::created`), which has no cooked placement, so New Vitas cannot draw it
//! unless its base's model is cooked. This scans every script of the load order for the
//! bases they name and reports them by record type (the first step: what is there to cook).

use fnv_esm::LoadOrder;
use fnv_sim::FormStore;
use std::collections::{BTreeMap, HashMap};

/// The place the templates are cooked in: no cell is numbered so, so nobody is ever in it.
pub const TEMPLATE_CELL: u32 = 0xFFFF_FFF0;

/// The actor bases among them (`NPC_` people, `CREA` creatures), with the placed kind
/// (`ACHR`, `ACRE`) the cook treats them as.
pub fn actor_bases(forms: &FormStore, found: &BTreeMap<u32, Spawn>) -> HashMap<u32, [u8; 4]> {
    found
        .keys()
        .filter_map(|&b| match forms.sig(fnv_sim::FormId(b)) {
            Some(s) if &s == b"NPC_" => Some((b, *b"ACHR")),
            Some(s) if &s == b"CREA" => Some((b, *b"ACRE")),
            _ => None,
        })
        .collect()
}

/// The pile an energy weapon's critical kill leaves of a body, and the goo pile
/// (`DefaultAshPile1`, `DefaultAshPile2`, NVForever ash-piles.md): created by `AttachAshPile`,
/// not named by a script's PlaceAtMe.
pub const ASH_PILES: [u32; 2] = [0x0000_001B, 0x0000_0022];

/// Cooks `actors/props.txt`: the things the game creates that are only seen (the ash and
/// goo piles, a placed mine, a snow globe, a car): `<base> <model> <scale>`, their models in
/// `actors/models`. Effects (an artillery strike's flash, a trap's gas) are particle systems
/// this renderer does not draw and are left out. Returns a summary.
pub fn cook_props(lo: &LoadOrder, forms: &FormStore, found: &BTreeMap<u32, Spawn>, out: &mut crate::Out) -> String {
    let mut bases: Vec<u32> = found.keys().copied().chain(ASH_PILES).collect();
    bases.sort();
    bases.dedup();
    let mut text = String::new();
    let (mut n, mut missing) = (0, 0);
    for b in bases {
        let Some(sig) = forms.sig(fnv_sim::FormId(b)) else { continue };
        let pile = ASH_PILES.contains(&b);
        if !(pile || &sig == b"STAT" || &sig == b"MSTT" || &sig == b"PROJ" || &sig == b"WEAP") {
            continue;
        }
        let Some(modl) = crate::loose::model_path(lo, b, sig) else { continue };
        match crate::weapon::model_with_bounds(out, &modl, crate::weapon::Glow::None) {
            // A beam as long as the sky (the C-Finder's targeting laser) is no prop.
            Ok((_, min, max)) if (0..3).any(|k| max[k] - min[k] > 3000.0) => missing += 1,
            Ok((model, ..)) => {
                text += &format!("{b:08X} {model} 1\n");
                n += 1;
            }
            Err(_) => missing += 1,
        }
    }
    std::fs::create_dir_all(out.dir.join(nvv_cooked::actors::ACTOR_DIR)).expect("actors dir");
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("props.txt"), &text).expect("props.txt");
    format!("props: {n} things the game creates are cooked as models ({missing} without a usable model)")
}

/// The mines and the charges that wait for a detonator (C-4): their PROJ and the weapons
/// that fire them (what a disarmed mine becomes, what the player lays), so the placed
/// mines of the plugins (PGRE), the ones thrown and the loose item a disarm leaves are all
/// cooked as models.
pub fn mine_bases(forms: &fnv_combat::CombatForms) -> Vec<u32> {
    let projs: std::collections::HashSet<_> = forms.projectiles.iter().filter(|(_, p)| fnv_combat::mine::is_mine(p) || p.has("Detonates")).map(|(&id, _)| id).collect();
    let mut out: Vec<u32> = projs.iter().map(|p| p.0).collect();
    out.extend(forms.weapons.iter().filter(|(_, w)| w.projectile.is_some_and(|p| projs.contains(&p))).map(|(&id, _)| id.0));
    out.sort();
    out
}

/// A base a script creates: how many calls name it and one example script.
#[derive(Clone, Debug, Default)]
pub struct Spawn {
    pub calls: usize,
    pub example: String,
}

/// The bases named by the `PlaceAtMe` calls (and kin) of every script, and how many calls
/// name a base through a variable instead (not known here).
pub fn scan(lo: &LoadOrder, schema: &fnv_esm::Schema, table: &fnv_script::FunctionTable) -> (BTreeMap<u32, Spawn>, usize) {
    use fnv_script::ir::{Arg, Stmt, Token};
    use fnv_script::unit::RefSlot;
    let opcodes: Vec<u16> = ["PlaceAtMe", "PlaceAtReticle"].iter().filter_map(|n| table.by_name(n)).collect();
    let (units, _) = fnv_script::unit::read_load_order(lo, schema);
    let mut out: BTreeMap<u32, Spawn> = BTreeMap::new();
    let mut unknown = 0;
    for u in &units {
        let d = fnv_script::decode(&u.bytes, table);
        let mut found: Vec<Option<u32>> = Vec::new();
        let mut of = |c: &fnv_script::ir::Call| {
            if !opcodes.contains(&c.opcode) {
                return;
            }
            let base = match c.args.first() {
                Some(Arg::Ref(r)) => match u.slot(*r) {
                    Some(RefSlot::Form(f)) => Some(f),
                    _ => None,
                },
                _ => None,
            };
            found.push(base);
        };
        d.program.walk(&mut |s| match s {
            Stmt::Call { call } => of(call),
            Stmt::Set { expr, .. } => expr.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) }),
            Stmt::If { arms, .. } => arms.iter().for_each(|a| a.cond.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) })),
            Stmt::Unmatched { cond: Some(e), .. } => e.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) }),
            _ => {}
        });
        for base in found {
            match base {
                Some(b) => {
                    let e = out.entry(b).or_default();
                    e.calls += 1;
                    if e.example.is_empty() {
                        e.example = format!("{:?}", u.owner);
                    }
                }
                None => unknown += 1,
            }
        }
    }
    (out, unknown)
}


/// Every call of the functions called `names` in every script of the load order, with
/// where it is: `<function> on <who> in <script owner>` (who: the script's own reference, a
/// form, a local variable, or the player when it names form 14).
pub fn calls_report(lo: &LoadOrder, schema: &fnv_esm::Schema, table: &fnv_script::FunctionTable, names: &[&str]) -> String {
    use fnv_script::ir::{Stmt, Token};
    use fnv_script::unit::RefSlot;
    let opcodes: Vec<(u16, String)> = names.iter().filter_map(|n| table.by_name(n).map(|o| (o, n.to_string()))).collect();
    let (units, _) = fnv_script::unit::read_load_order(lo, schema);
    let mut text = String::new();
    for u in &units {
        let d = fnv_script::decode(&u.bytes, table);
        let mut found: Vec<(String, Option<fnv_script::ir::RefIndex>)> = Vec::new();
        let mut of = |c: &fnv_script::ir::Call| {
            if let Some((_, n)) = opcodes.iter().find(|(o, _)| *o == c.opcode) {
                found.push((n.clone(), c.on));
            }
        };
        d.program.walk(&mut |s| match s {
            Stmt::Call { call } => of(call),
            Stmt::Set { expr, .. } => expr.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) }),
            Stmt::If { arms, .. } => arms.iter().for_each(|a| a.cond.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) })),
            Stmt::Unmatched { cond: Some(e), .. } => e.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) }),
            _ => {}
        });
        for (n, on) in found {
            let who = match on.and_then(|r| u.slot(r)) {
                Some(RefSlot::Form(f)) if f == 0x14 => "the player".to_string(),
                Some(RefSlot::Form(f)) => format!("form {f:08X}"),
                Some(RefSlot::Local(v)) => format!("local {v}"),
                Some(RefSlot::Unmapped(f)) => format!("unmapped {f:08X}"),
                None => "its own reference".to_string(),
            };
            text += &format!("{n} on {who} in {:?}
", u.owner);
        }
    }
    text
}

/// The report: the bases by record type, with the editor IDs of the first few.
pub fn report(lo: &LoadOrder, forms: &FormStore, found: &BTreeMap<u32, Spawn>, unknown: usize) -> String {
    let mut by_sig: HashMap<String, Vec<(u32, usize)>> = HashMap::new();
    for (&b, s) in found {
        let sig = forms.sig(fnv_sim::FormId(b)).map(|s| String::from_utf8_lossy(&s).to_string()).unwrap_or_else(|| "?".into());
        by_sig.entry(sig).or_default().push((b, s.calls));
    }
    let mut keys: Vec<_> = by_sig.keys().cloned().collect();
    keys.sort();
    let mut text = format!("{} bases named by constant, {unknown} calls through a variable\n", found.len());
    for k in keys {
        let v = &by_sig[&k];
        let sample: Vec<String> = v.iter().take(6).map(|(b, n)| format!("{b:08X}x{n}")).collect();
        text += &format!("  {k}: {} bases ({} calls): {}\n", v.len(), v.iter().map(|x| x.1).sum::<usize>(), sample.join(" "));
    }
    // Every base that is not an explosion, with its editor ID and an example script.
    for (&b, sp) in found {
        let sig = forms.sig(fnv_sim::FormId(b)).map(|s| String::from_utf8_lossy(&s).to_string()).unwrap_or_else(|| "?".into());
        if sig == "EXPL" {
            continue;
        }
        let edid = fnv_world::fields::winner(lo, b)
            .and_then(|(_, rec)| rec.subrecords().ok())
            .and_then(|subs| subs.iter().find(|x| &x.sig == b"EDID").map(|e| e.data.split(|&c| c == 0).next().unwrap_or(&[]).iter().map(|&c| c as char).collect::<String>()))
            .unwrap_or_default();
        text += &format!("{sig} {b:08X} {edid} x{} {}\n", sp.calls, sp.example);
    }
    text
}
