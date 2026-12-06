//! Outfits that change in play: the people whose clothes the game changes (a script's
//! EquipItem, UnequipItem, AddItem or RemoveItem of armour, RemoveAllItems; the player's
//! teammates, who wear what the player gives them) are cooked in layers besides their whole
//! model: the head (with the hair as it is, under a hat, or none), the bare body, the bare
//! hands, and each armour they may wear as a layer of its own (shared by everyone of the
//! same sex and skin). At run time such a person whose worn armour differs from the cooked
//! one is drawn from the layers (`actors/outfits.txt`):
//! - `npc <ref> <head> <head under a hat|-> <head without hair|-> <body|-> <hands|-> <worn
//!   armour,..|->`
//! - `wear <ref> <armour> <layer|-> <flags>`: b covers the body, h the hands, t a hat, n
//!   no hair, x no head.
//! Which parts an armour covers is NVForever's resolution (`Resolver::resolve_wearing`:
//! the biped slots, the hat hair) [NVForever docs/spec-notes/actors.md §2].

use crate::{PartSpec, Skin};
use fnv_actor::Resolver;
use fnv_esm::LoadOrder;
use fnv_sim::{FormId, FormStore};
use std::collections::{BTreeSet, HashMap, HashSet};

/// The people whose clothes may change, and the armour each may get.
#[derive(Default)]
pub struct Dressers {
    /// By reference or by base (a base whose own script does it): the armour named.
    pub armour: HashMap<u32, BTreeSet<u32>>,
    /// Teammates (SetPlayerTeammate): they may wear any playable armour.
    pub teammates: HashSet<u32>,
    pub playable: Vec<u32>,
}

impl Dressers {
    pub fn find(lo: &LoadOrder, schema: &fnv_esm::Schema, forms: &FormStore, table: &fnv_script::FunctionTable) -> Dressers {
        use fnv_script::ir::{Arg, Stmt, Token};
        let op = |n: &str| table.by_name(n);
        let gives: Vec<u16> = ["EquipItem", "UnequipItem", "AddItem", "RemoveItem"].iter().filter_map(|n| op(n)).collect();
        let strips = op("RemoveAllItems");
        let mates = op("SetPlayerTeammate");
        let (units, _) = fnv_script::unit::read_load_order(lo, schema);
        let mut users: HashMap<u32, Vec<u32>> = HashMap::new();
        for b in forms.bases.values() {
            if let Some(s) = b.script {
                users.entry(s.0).or_default().push(b.id.0);
            }
        }
        let armour = |f: u32| forms.sig(FormId(f)).is_some_and(|s| &s == b"ARMO");
        let mut d = Dressers::default();
        for u in &units {
            let dec = fnv_script::decode(&u.bytes, table);
            let mut calls: Vec<(u16, Option<fnv_script::ir::RefIndex>, Option<u32>)> = Vec::new();
            let mut of = |c: &fnv_script::ir::Call| {
                let item = c.args.iter().find_map(|a| match a {
                    Arg::Ref(r) => match u.slot(*r) {
                        Some(fnv_script::unit::RefSlot::Form(f)) => Some(f),
                        _ => None,
                    },
                    _ => None,
                });
                calls.push((c.opcode, c.on, item));
            };
            dec.program.walk(&mut |s| match s {
                Stmt::Call { call } => of(call),
                Stmt::Set { expr, .. } => expr.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) }),
                Stmt::If { arms, .. } => arms.iter().for_each(|a| a.cond.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) })),
                _ => {}
            });
            for (opcode, on, item) in calls {
                let who: Vec<u32> = match (on.and_then(|r| u.slot(r)), &u.owner) {
                    (Some(fnv_script::unit::RefSlot::Form(f)), _) => vec![f],
                    (None, fnv_script::unit::UnitOwner::Script { form }) if on.is_none() => users.get(form).cloned().unwrap_or_default(),
                    _ => continue,
                };
                if Some(opcode) == mates {
                    d.teammates.extend(who);
                } else if Some(opcode) == strips {
                    for w in who {
                        d.armour.entry(w).or_default();
                    }
                } else if gives.contains(&opcode) {
                    if let Some(i) = item.filter(|&i| armour(i)) {
                        for w in who {
                            d.armour.entry(w).or_default().insert(i);
                        }
                    }
                }
            }
        }
        d.playable = forms.sigs.iter().filter(|(_, s)| *s == b"ARMO").filter(|(id, _)| forms.item(**id).is_some_and(|i| !i.non_playable)).map(|(id, _)| id.0).collect();
        d.playable.sort();
        d
    }

    /// The armour person `r` (base `base`) may come to wear, if its clothes change at all.
    pub fn candidates(&self, r: u32, base: u32) -> Option<BTreeSet<u32>> {
        let mate = self.teammates.contains(&r) || self.teammates.contains(&base);
        let named: Option<BTreeSet<u32>> = match (self.armour.get(&r), self.armour.get(&base)) {
            (None, None) => None,
            (a, b) => Some(a.into_iter().chain(b).flatten().copied().collect()),
        };
        if mate {
            let mut all: BTreeSet<u32> = self.playable.iter().copied().collect();
            all.extend(named.into_iter().flatten());
            return Some(all);
        }
        named
    }
}

/// The part spec of an appearance part, as the whole model takes it (the face texture on
/// the head, the hair colour, the skin tone).
fn spec(pt: &fnv_actor::resolve::Part, hair: Option<[u8; 3]>, skin: &Skin, face: &Option<String>) -> PartSpec {
    PartSpec {
        model: pt.model.clone(),
        texture: if pt.role == "head:head" && face.is_some() { face.clone() } else { pt.texture.clone() },
        tint: if pt.role == "hair" || pt.role == "head_part" { hair } else { None },
        skin_mul: match pt.role.as_str() {
            "head:head" => skin.head_mul,
            "body:upper_body" => skin.body_mul,
            "body:left_hand" | "body:right_hand" => skin.hand_mul,
            _ => None,
        },
        filter: None,
    }
}

/// Cooks person `r`'s layers and its armour layers (`candidates`); its lines of
/// `outfits.txt`.
#[allow(clippy::too_many_arguments)]
pub fn layers(out: &mut crate::Out, resolver: &Resolver, base: u32, r: u32, sk: &nvv_mesh::actor::Skeleton, skel_path: &str, candidates: &BTreeSet<u32>, worn: &[FormId]) -> String {
    let Ok(bare) = resolver.resolve_wearing(FormId(base), FormId(r), Some(&[])) else { return String::new() };
    let mut skin = crate::skin_of(out, &bare);
    skin.shape = bare.shape_facegen(true);
    let face = bare.parts.iter().find(|p| p.role == "head:head").and_then(|h| {
        let fgts = bare.skin_fgts(true)?;
        crate::face_texture(out, &h.model, h.texture.as_deref()?, &fgts)
    });
    if face.is_some() {
        skin.head_mul = None;
    }
    let pick = |roles: &dyn Fn(&str) -> bool| -> Vec<PartSpec> { bare.parts.iter().filter(|p| roles(&p.role)).map(|p| spec(p, bare.hair_color, &skin, &face)).collect() };
    let is_head = |r: &str| r.starts_with("head:") || r == "hair" || r == "head_part";
    let head_parts = pick(&is_head);
    let bald_parts = pick(&|r: &str| r.starts_with("head:") || r == "head_part");
    let body_parts = pick(&|r: &str| r == "body:upper_body");
    let hand_parts = pick(&|r: &str| r == "body:left_hand" || r == "body:right_hand");
    let key = |what: &str| format!("outfit|{r:08X}|{what}|{skel_path}");
    let head = out.model(&key("head"), sk, &head_parts, false, Some(&skin));
    let Some(head) = head else { return String::new() };
    let hat = out.model(&key("hat"), sk, &head_parts, true, Some(&skin));
    let bald = out.model(&key("bald"), sk, &bald_parts, false, Some(&skin));
    let body = if body_parts.is_empty() { None } else { out.model(&key("body"), sk, &body_parts, false, Some(&skin)) };
    let hands = if hand_parts.is_empty() { None } else { out.model(&key("hands"), sk, &hand_parts, false, Some(&skin)) };
    let opt = |m: &Option<String>| m.clone().unwrap_or_else(|| "-".into());
    let worn_list = if worn.is_empty() { "-".to_string() } else { worn.iter().map(|w| format!("{:08X}", w.0)).collect::<Vec<_>>().join(",") };
    let mut text = format!("npc {r:08X} {head} {} {} {} {} {worn_list}\n", opt(&hat), opt(&bald), opt(&body), opt(&hands));
    // The armour layers: worn skin shapes take the race's skin (not this person's tone, so
    // the layer is shared).
    let shared = Skin { head_mul: None, body_mul: None, hand_mul: None, shape: None, ..skin.clone() };
    for &a in candidates.iter().chain(worn.iter().map(|w| &w.0)) {
        let Ok(ap) = resolver.resolve_wearing(FormId(base), FormId(r), Some(&[FormId(a)])) else { continue };
        let parts: Vec<PartSpec> = ap.parts.iter().filter(|p| p.role == "armor").map(|p| spec(p, ap.hair_color, &shared, &None)).collect();
        if parts.is_empty() {
            continue;
        }
        let has = |role: &str| ap.parts.iter().any(|p| p.role == role);
        let mut flags = String::new();
        if !has("body:upper_body") {
            flags.push('b');
        }
        if !has("body:left_hand") || !has("body:right_hand") {
            flags.push('h');
        }
        if ap.hat {
            flags.push('t');
        }
        if !has("hair") {
            flags.push('n');
        }
        if !has("head:head") {
            flags.push('x');
        }
        // Shared by everyone of that sex and skeleton: its skin shapes take the wearer's
        // skin when drawn (batch bits 0x20 and 0x40).
        let k = format!("outfit-armour|{a:08X}|{}|{skel_path}", bare.female);
        let layer = out.model(&k, sk, &parts, ap.hat, Some(&shared));
        text += &format!("wear {r:08X} {a:08X} {} {}\n", opt(&layer), if flags.is_empty() { "-".to_string() } else { flags });
        out.bump("outfit layers");
    }
    text
}
