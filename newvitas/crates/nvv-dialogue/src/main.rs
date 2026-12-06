//! nvv-dialogue: cooks the conversations of the placed NPCs for the Vita. Each conversation
//! is run headless by NVForever's game layer (`fnv_game::runner::run_dialogue`, the game's
//! records, conditions and scripts) from the new-game state: the greeting, then each topic
//! the NPC offers, once, down to a few levels. The result is a graph of topics per NPC:
//! what the NPC says on each and the choices it offers next. Choices that change the game
//! (quests, items) are only read here, not remembered across topics.
//!
//! Usage: nvv-dialogue <Data dir> <ESM schema dir> <cooked dir> [--near X,Y,R] [--max N]
//!                     <plugin>...
//! Reads <cooked dir>/actors/actors.txt for the NPCs; writes <cooked dir>/dialogue/xx/<REF>.txt
//! (`xx`: the reference's two last hex digits).
//!
//! File format, one line each: `node <topic>` opens a topic's node (`GREETING` first); `say
//! <voice> <text>` is a line the NPC says, with its voice file (`voice/xx/<hash>.ogg` under the
//! cooked folder, copied from the game's archives as is; `-` when it has none); `choice
//! <topic> <goodbye 0/1> <text>` is a choice offered after it.

use fnv_esm::{LoadOrder, Plugin, Schema};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::time::Instant;

const MAX_DEPTH: usize = 3;
const MAX_NODES: usize = 40;

struct Choice {
    topic: String,
    goodbye: bool,
    text: String,
}

struct Node {
    /// Text and the response said: (info, response number, speaker reference).
    lines: Vec<(String, Option<(u32, u8, u32)>)>,
    choices: Vec<Choice>,
}

fn form(v: &Value) -> Option<u32> {
    v.as_str().and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok())
}

/// FNV-1a of a path, for the voice file's name.
fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

/// The cooked voice file of a response (copied on first use), or `-`.
fn voice_file(gd: &fnv_game::GameData, refs: &fnv_sim::RefTable, bank: &fnv_voice::VoiceBank, out_dir: &std::path::Path, said: Option<(u32, u8, u32)>, stats: &mut (usize, usize, u64)) -> String {
    let Some((info, number, speaker)) = said else { return "-".into() };
    let found = (|| {
        let def = gd.infos.get(&fnv_sim::FormId(info))?;
        let index = def.responses.iter().position(|r| r.number == number)?;
        let base = refs.get(fnv_sim::FormId(speaker))?.base.0;
        let path = bank.file(info, index, base)?;
        Some(path)
    })();
    let Some(path) = found else {
        stats.1 += 1;
        return "-".into();
    };
    let h = hash(&path.to_lowercase());
    let rel = format!("voice/{:02x}/{h:016x}.ogg", h & 0xFF);
    let dest = out_dir.join(&rel);
    if !dest.exists() {
        let Some(bytes) = bank.read(&path) else {
            stats.1 += 1;
            return "-".into();
        };
        std::fs::create_dir_all(dest.parent().unwrap()).expect("voice folder");
        std::fs::write(&dest, &bytes).expect("voice file");
        stats.2 += bytes.len() as u64;
    }
    stats.0 += 1;
    rel
}

/// Runs a conversation that picks `path` (choice indexes) and returns what was said after
/// the last pick and the choices offered at the end.
fn run(gd: &fnv_game::GameData, forms: &fnv_sim::FormStore, refs: &fnv_sim::RefTable, actor: u32, path: &[usize]) -> Option<Node> {
    let mut actions = vec![serde_json::json!({"op": "talk", "actor": format!("0x{actor:08X}")}), serde_json::json!({"op": "wait_talk"})];
    for &i in path {
        actions.push(serde_json::json!({"op": "choose", "index": i}));
        actions.push(serde_json::json!({"op": "wait_talk"}));
    }
    let doc = serde_json::json!({"format": "fnv.dialogue.actions/1", "new_game": true, "actions": actions});
    let input: fnv_game::runner::Input = serde_json::from_value(doc).ok()?;
    let out = fnv_game::runner::run_dialogue(gd, forms, refs, &input, true).ok()?;
    if out["steps"].as_array().is_some_and(|s| s.iter().any(|x| x.get("error").is_some())) {
        return None;
    }
    let events = out["events"].as_array()?;
    // What was said after the last choice made (or from the start for the greeting).
    let start = events.iter().rposition(|e| e["kind"] == "choice_made").map_or(0, |i| i + 1);
    if path.len() > 0 && start == 0 {
        return None;
    }
    let mut node = Node { lines: Vec::new(), choices: Vec::new() };
    for e in &events[start..] {
        match e["kind"].as_str() {
            Some("response_said") => {
                if let Some(t) = e["text"].as_str().filter(|t| !t.trim().is_empty()) {
                    let said = (|| Some((form(&e["info"])?, e["number"].as_u64()? as u8, form(&e["speaker"])?)))();
                    node.lines.push((t.trim().to_string(), said));
                }
            }
            Some("choices_offered") => {
                node.choices = e["choices"]
                    .as_array()
                    .map(|cs| {
                        cs.iter()
                            .map(|c| Choice {
                                topic: c["topic_edid"].as_str().map_or_else(|| c["topic"].as_str().unwrap_or("?").to_string(), str::to_string),
                                goodbye: c["goodbye"].as_bool().unwrap_or(false),
                                text: c["text"].as_str().or(c["prompt"].as_str()).unwrap_or("").trim().to_string(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
            }
            _ => {}
        }
    }
    (!node.lines.is_empty() || !node.choices.is_empty()).then_some(node)
}

fn clean(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
}

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let near: Option<(f32, f32, f32)> = args.iter().position(|a| a == "--near").and_then(|i| {
        let v: Vec<f32> = args.get(i + 1)?.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        args.drain(i..i + 2);
        (v.len() == 3).then(|| (v[0], v[1], v[2]))
    });
    let max_npcs: usize = args.iter().position(|a| a == "--max").and_then(|i| {
        let n = args.get(i + 1)?.parse().ok();
        args.drain(i..i + 2);
        n
    }).unwrap_or(usize::MAX);
    let data = std::path::PathBuf::from(&args[0]);
    let schema_dir = std::path::PathBuf::from(&args[1]);
    let out_dir = std::path::PathBuf::from(&args[2]);
    let names: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();
    let t = Instant::now();
    let plugins: Vec<Plugin> = names.iter().map(|n| Plugin::open(data.join(n)).expect("plugin")).collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    let tp = schema_dir.join("..").join("script").join("functions.json");
    let fjson: Value = serde_json::from_str(&std::fs::read_to_string(&tp).expect("functions.json")).expect("functions.json");
    let table = fnv_script::FunctionTable::load_for_schema(&tp, &schema_dir).expect("function table");
    let forms = fnv_sim::FormStore::build(&lo, &schema);
    let refs = fnv_sim::RefTable::build(&lo, &schema);
    let gd = fnv_game::GameData::build(&lo, &schema, table, &fjson, &refs);
    let order = fnv_vfs::Vfs::archive_order(&data, &fnv_vfs::DEFAULT_ARCHIVE_LIST, &names);
    let vfs = fnv_vfs::Vfs::open(&data, &order).expect("archives");
    let bank = fnv_voice::VoiceBank::build(&lo, std::sync::Arc::new(vfs));
    let mut voice_stats = (0usize, 0usize, 0u64);
    println!("game loaded in {:.1} s", t.elapsed().as_secs_f32());

    // NPCs from the cooked actors (actors.txt: ref, place, x, y, z, ...; skeleton under characters).
    let actors = std::fs::read_to_string(out_dir.join("actors").join("actors.txt")).expect("actors.txt");
    let mut npcs: Vec<(u32, String)> = Vec::new();
    for l in actors.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() < 19 {
            continue;
        }
        let (Ok(r), Ok(x), Ok(y)) = (u32::from_str_radix(f[0], 16), f[2].parse::<f32>(), f[3].parse::<f32>()) else { continue };
        if let Some((cx, cy, rad)) = near {
            if f[1].starts_with('W') && ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() > rad {
                continue;
            }
        }
        // People only: their aggression column is written 0 and they have no attack clip;
        // the head-part path is not in actors.txt, so tell them by the human skeleton's run clip.
        npcs.push((r, f[18..].join(" ")));
    }
    npcs.truncate(max_npcs);
    let t = Instant::now();
    let (mut runs, mut written, mut silent) = (0usize, 0usize, 0usize);
    for (r, name) in &npcs {
        let Some(root) = run(&gd, &forms, &refs, *r, &[]) else {
            silent += 1;
            continue;
        };
        runs += 1;
        // Breadth first over topics, each topic once.
        let mut nodes: BTreeMap<String, (Node, usize)> = BTreeMap::new();
        let mut order: Vec<String> = vec!["GREETING".to_string()];
        let mut seen: HashSet<String> = HashSet::from(["GREETING".to_string()]);
        let mut queue: VecDeque<(String, Vec<usize>)> = VecDeque::new();
        for (i, c) in root.choices.iter().enumerate() {
            if !c.goodbye && seen.insert(c.topic.clone()) {
                queue.push_back((c.topic.clone(), vec![i]));
            }
        }
        nodes.insert("GREETING".to_string(), (root, 0));
        while let Some((topic, path)) = queue.pop_front() {
            if nodes.len() >= MAX_NODES {
                break;
            }
            runs += 1;
            let Some(node) = run(&gd, &forms, &refs, *r, &path) else { continue };
            if path.len() < MAX_DEPTH {
                for (i, c) in node.choices.iter().enumerate() {
                    if !c.goodbye && seen.insert(c.topic.clone()) {
                        let mut p = path.clone();
                        p.push(i);
                        queue.push_back((c.topic.clone(), p));
                    }
                }
            }
            order.push(topic.clone());
            nodes.insert(topic, (node, path.len()));
        }
        let mut text = format!("npc {r:08X} {}\n", clean(name));
        for topic in &order {
            let Some((node, _)) = nodes.get(topic) else { continue };
            text += &format!("node {topic}\n");
            for (l, said) in &node.lines {
                let v = voice_file(&gd, &refs, &bank, &out_dir, *said, &mut voice_stats);
                text += &format!("say {v} {}\n", clean(l));
            }
            for c in &node.choices {
                text += &format!("choice {} {} {}\n", c.topic, c.goodbye as u8, clean(&c.text));
            }
        }
        let dir = out_dir.join("dialogue").join(format!("{:02x}", r & 0xFF));
        std::fs::create_dir_all(&dir).expect("dialogue folder");
        std::fs::write(dir.join(format!("{r:08X}.txt")), text).expect("dialogue file");
        written += 1;
    }
    println!(
        "{} NPCs: {written} with dialogue, {silent} without a line, {runs} conversations run in {:.1} s",
        npcs.len(),
        t.elapsed().as_secs_f32()
    );
    println!("voices: {} lines with a voice file, {} without, {:.1} MiB copied", voice_stats.0, voice_stats.1, voice_stats.2 as f32 / 1048576.0);
}
