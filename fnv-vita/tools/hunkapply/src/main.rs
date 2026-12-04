//! hunkapply — apply helper-LLM diffs whose hunks have no line numbers (`@@` alone).
//!
//! Usage: hunkapply [--dry-run] <root-dir> <answer.md>
//! Reads every fenced block that contains `--- a/<path>` / `+++ b/<path>` headers.
//! Each hunk: old = context (' ') + removed ('-') lines, new = context + added ('+') lines.
//! The old text must occur exactly once in the file (whitespace at line ends ignored);
//! otherwise the hunk is reported as FAILED and the file is left unchanged for that hunk.
//! Paths are tried as given and with a leading `fnv-vita/` stripped or added.

use std::fs;
use std::path::{Path, PathBuf};

struct Hunk { path: String, old: Vec<String>, new: Vec<String> }

fn parse(answer: &str) -> Vec<Hunk> {
    let mut hunks = Vec::new();
    let mut path: Option<String> = None;
    let mut cur: Option<Hunk> = None;
    let mut in_fence = false;
    let flush = |cur: &mut Option<Hunk>, hunks: &mut Vec<Hunk>| {
        if let Some(h) = cur.take() { if !h.old.is_empty() || !h.new.is_empty() { hunks.push(h); } }
    };
    for line in answer.lines() {
        if line.trim_start().starts_with("```") {
            flush(&mut cur, &mut hunks);
            in_fence = !in_fence;
            if !in_fence { path = None; }
            continue;
        }
        if !in_fence { continue; }
        if let Some(p) = line.strip_prefix("+++ ") {
            flush(&mut cur, &mut hunks);
            let p = p.trim();
            path = Some(p.strip_prefix("b/").unwrap_or(p).to_string());
            continue;
        }
        // c-199: git file headers end the current hunk; they were read as context lines before
        // (made every last hunk of a file fail when the next file's `diff --git` header followed)
        if line.starts_with("diff --git ") || line.starts_with("index ") || line.starts_with("new file mode")
            || line.starts_with("deleted file mode") || line.starts_with("similarity index") || line.starts_with("rename ") {
            flush(&mut cur, &mut hunks);
            continue;
        }
        if line.starts_with("--- ") && cur.is_none() { continue; }
        if line.starts_with("--- a/") || line.starts_with("--- /dev/null") { flush(&mut cur, &mut hunks); continue; }
        let Some(p) = path.clone() else { continue };
        if line.starts_with("@@") {
            flush(&mut cur, &mut hunks);
            cur = Some(Hunk { path: p, old: Vec::new(), new: Vec::new() });
            continue;
        }
        let h = cur.get_or_insert_with(|| Hunk { path: p, old: Vec::new(), new: Vec::new() });
        if let Some(r) = line.strip_prefix('+') { h.new.push(r.to_string()); }
        else if let Some(r) = line.strip_prefix('-') { h.old.push(r.to_string()); }
        else { let r = line.strip_prefix(' ').unwrap_or(line); h.old.push(r.to_string()); h.new.push(r.to_string()); }
    }
    flush(&mut cur, &mut hunks);
    hunks
}

fn resolve(root: &Path, p: &str) -> Option<PathBuf> {
    let cands = [p.to_string(), p.trim_start_matches("fnv-vita/").to_string(), format!("fnv-vita/{p}")];
    cands.iter().map(|c| root.join(c)).find(|c| c.is_file())
}

/// Find `old` (trailing whitespace ignored, leading/trailing blank context trimmed) exactly once.
fn find_once(lines: &[String], old: &[String]) -> Result<usize, usize> {
    let norm = |s: &str| s.trim_end().to_string();
    let old: Vec<String> = old.iter().map(|s| norm(s)).collect();
    if old.is_empty() { return Err(0); }
    let mut hits = Vec::new();
    for i in 0..=lines.len().saturating_sub(old.len()) {
        if lines.len() >= old.len() && (0..old.len()).all(|k| norm(&lines[i + k]) == old[k]) { hits.push(i); }
    }
    if hits.len() == 1 { Ok(hits[0]) } else { Err(hits.len()) }
}

/// c-181: chat UIs drop blank context lines from diffs. Fallback: match the non-blank old lines in order,
/// skipping blank file lines in between; must be unique. Returns the file span [start, end) to replace.
fn find_once_loose(lines: &[String], old: &[String]) -> Result<(usize, usize), usize> {
    let want: Vec<String> = old.iter().map(|s| s.trim_end().to_string()).filter(|s| !s.trim().is_empty()).collect();
    if want.is_empty() { return Err(0); }
    let mut hits = Vec::new();
    for start in 0..lines.len() {
        if lines[start].trim_end() != want[0] { continue; }
        let (mut i, mut k) = (start, 0);
        while i < lines.len() && k < want.len() {
            if lines[i].trim().is_empty() { i += 1; continue; }
            if lines[i].trim_end() != want[k] { break; }
            i += 1; k += 1;
        }
        if k == want.len() { hits.push((start, i)); }
    }
    if hits.len() == 1 { Ok(hits[0]) } else { Err(hits.len()) }
}

fn trim_blank(h: &mut Hunk) {
    while h.old.first().is_some_and(|s| s.trim().is_empty()) && h.new.first().is_some_and(|s| s.trim().is_empty()) { h.old.remove(0); h.new.remove(0); }
    while h.old.last().is_some_and(|s| s.trim().is_empty()) && h.new.last().is_some_and(|s| s.trim().is_empty()) { h.old.pop(); h.new.pop(); }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dry = args.iter().any(|a| a == "--dry-run");
    let rest: Vec<&String> = args.iter().filter(|a| *a != "--dry-run").collect();
    if rest.len() != 2 { eprintln!("usage: hunkapply [--dry-run] <root-dir> <answer.md>"); std::process::exit(2); }
    let root = Path::new(rest[0]);
    let answer = fs::read_to_string(rest[1]).expect("read answer");
    let (mut ok, mut failed) = (0, 0);
    for (n, mut h) in parse(&answer).into_iter().enumerate() {
        trim_blank(&mut h);
        let Some(file) = resolve(root, &h.path) else {
            // c-258: "@@ -0,0 +1,N @@" against a missing file (no /dev/null header) creates the file.
            if h.old.is_empty() && !h.new.is_empty() {
                let rel = h.path.trim_start_matches("fnv-vita/");
                let target = if root.join("fnv-vita").is_dir() { root.join("fnv-vita").join(rel) } else { root.join(rel) };
                if !dry {
                    if let Some(dir) = target.parent() { fs::create_dir_all(dir).expect("create dir"); }
                    fs::write(&target, h.new.join("\n") + "\n").expect("write new file");
                }
                println!("ok     hunk {n} {}: created new file", h.path); ok += 1; continue;
            }
            println!("FAILED hunk {n} {}: file not found", h.path); failed += 1; continue
        };
        let text = fs::read_to_string(&file).expect("read file");
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        // c-255: a hunk whose result is already in the file was applied before (re-runs, overlapping parts):
        // skip it instead of applying it twice (round 76: an end-of-file test module got appended twice).
        let added = h.new.iter().filter(|l| !l.trim().is_empty() && !h.old.contains(l)).count();
        if added > 0 && !matches!(find_once(&lines, &h.new), Err(0)) {
            println!("skip   hunk {n} {}: already applied", h.path); ok += 1; continue;
        }
        let span = match find_once(&lines, &h.old) {
            Ok(at) => Ok((at, at + h.old.len(), "")),
            Err(c) => find_once_loose(&lines, &h.old).map(|(s, e)| (s, e, " (blank lines ignored)")).map_err(|_| c),
        };
        match span {
            Ok((at, end, how)) => {
                lines.splice(at..end, h.new.iter().cloned());
                if !dry { fs::write(&file, lines.join("\n") + "\n").expect("write"); }
                println!("ok     hunk {n} {} @ line {}{how}", h.path, at + 1); ok += 1;
            }
            Err(c) => { println!("FAILED hunk {n} {}: old text found {c}× (first old line: {:?})", h.path, h.old.first()); failed += 1; }
        }
    }
    println!("{ok} applied, {failed} failed{}", if dry { " (dry run)" } else { "" });
    if failed > 0 { std::process::exit(1); }
}
