//! nvv-cooker: makes New Vitas's cooked data from the player's own copy of Fallout: New Vegas
//! (Steam, GOG or the Epic Games Store), for copying to the Vita's `ux0:data/newvitas/cooked`. It finds the game,
//! picks the load order from the plugins there, and runs every cook step in order (the list in
//! `steps.txt`, built in; the tools are the executables next to this one). The game's files are
//! only read. A finished step is not run again: a cook cut short goes on where it stopped.
//!
//! Usage: nvv-cooker [--game <Fallout New Vegas folder or its Data>] [--out <folder>]
//!                   [--from <step>] [--only <step>] [--steps <file>] [--list]
//!                   [--profile <name> --mods <a.esp,b.esm,...>] [--code-page <1252|1251|1250|936>]
//!                   [--card <X:> | --copy | --no-copy]
//!
//! The Vita: at the end it looks for the card VitaShell shows over USB (ux0: as a drive) and,
//! run in its own window, asks whether to copy the cooked folder to it (robocopy: only what
//! changed, without the work files). `--card X:` copies to that drive, `--copy` to the one
//! found without asking, `--no-copy` never copies.
//!
//! Translations: a Russian copy's language plugins (`<master>_lang.esp`) are loaded after the
//! masters, and the code page of the text (Windows-1251 for Russian, 936/GBK for simplified
//! Chinese) is read from the plugins' text (NVForever's guess) unless `--code-page` (or
//! `NVF_CODE_PAGE`) names it. A copy in another code page than English's also has its Data
//! folder's loose files read (its fonts and translated files are loose); a Chinese text has
//! its characters drawn from a font of this PC (`nvv-cjkfont`; `NVV_CJK_FONT` names another).
//!
//! Mods: `--profile Name --mods A.esp,B.esm` cooks a mod profile, the game with those plugins
//! loaded after its own (masters first, then in the order given), with the Data folder's loose
//! files over the archives as in the game. It goes to `profiles/<Name>/cooked` next to the
//! cooker (copied to the Vita as `ux0:data/newvitas/profiles/<Name>/cooked`), a whole cook of
//! its own, and the Vita picks it in its Mods screen. Only mods made of data and assets work:
//! nothing that needs NVSE, JIP or other script extenders, nor ENB.
//!
//! Nothing of the game is in New Vitas or in this program: what it writes comes from the copy
//! it is pointed at, for that player's own use.

mod achievements;
mod logic;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

/// The steps, built in (`--steps` reads another list).
const STEPS: &str = include_str!("steps.txt");

/// The game in `data`: Fallout 3 when its master is there (and New Vegas's is not), else New Vegas (@GP02).
fn game_of(data: &Path) -> nvv_cooked::game_profile::Game {
    use nvv_cooked::game_profile::Game;
    if data.join(Game::Fo3.master()).is_file() && !data.join(Game::Fnv.master()).is_file() { Game::Fo3 } else { Game::Fnv }
}

/// The load order of the game in `data` (the master, its add-ons, the packs; only the master is required).
fn load_order(data: &Path) -> &'static [&'static str] {
    game_of(data).load_order()
}

/// About how much room the cooked folder takes (bytes), and the work files besides.
const ROOM_NEEDED: u64 = 14 << 30;

struct Step {
    name: String,
    tool: String,
    args: Vec<String>,
    optional: bool,
}

fn parse_steps(text: &str) -> Vec<Step> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let first = words.next()?;
            let (optional, name) = match first.strip_prefix('?') {
                Some(n) => (true, n.to_string()),
                None => (false, first.to_string()),
            };
            let tool = words.next()?.to_string();
            Some(Step { name, tool, args: words.map(str::to_string).collect(), optional })
        })
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let steps_text = match opt("--steps") {
        Some(p) => std::fs::read_to_string(&p).unwrap_or_else(|e| fail(&format!("cannot read {p}: {e}"))),
        None => STEPS.to_string(),
    };
    let steps = parse_steps(&steps_text);
    if args.iter().any(|a| a == "--list") {
        for s in &steps {
            println!("{}{:12} {} {}", if s.optional { "?" } else { " " }, s.name, s.tool, s.args.join(" "));
        }
        return;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", include_str!("main.rs").lines().take_while(|l| l.starts_with("//!")).map(|l| l.trim_start_matches("//!").trim_start()).collect::<Vec<_>>().join("\n"));
        return;
    }
    println!("New Vitas cooker {}", env!("CARGO_PKG_VERSION"));
    println!("It reads your own copy of Fallout: New Vegas and writes the data the Vita needs.");
    println!("Nothing of the game is in New Vitas: this is made from your copy, for your own use.\n");

    // The game.
    let data = match opt("--game") {
        Some(g) => data_dir(Path::new(&g)).unwrap_or_else(|| fail(&format!("no FalloutNV.esm under {g} (give the game's folder or its Data folder)"))),
        None => find_game().unwrap_or_else(|| fail("Fallout: New Vegas was not found (Steam, GOG or Epic Games). Give its folder: nvv-cooker --game \"C:\\...\\Fallout New Vegas\"")),
    };
    println!("Game: {}", data.display());
    let base: Vec<&str> = load_order(&data).iter().copied().filter(|p| data.join(p).is_file()).collect();
    let missing: Vec<&str> = load_order(&data).iter().copied().filter(|p| !base.contains(p)).collect();
    // A mod profile: the plugins after the game's own.
    let profile = opt("--profile").map(|n| profile_name(&n).unwrap_or_else(|| fail(&format!("the profile name {n:?} must be 1-24 letters, digits, - or _"))));
    let mods = opt("--mods").map(|m| mod_list(&data, &base, &m)).unwrap_or_default();
    if !mods.is_empty() && profile.is_none() {
        fail("--mods needs --profile <name>: a mod profile is cooked apart from the plain game");
    }
    if !mods.is_empty() {
        // The tools read the Data folder's loose files too (nvv_cook::Vfs), as the game does.
        std::env::set_var("NVV_LOOSE_DATA", "1");
    }
    // A translated copy's language plugins (a Russian copy: the text of each master in
    // `<master>_lang.esp`, fonts.md §2.1), after the masters, as NVForever loads them.
    let langs: Vec<String> = base
        .iter()
        .map(|m| format!("{}_lang.esp", m.trim_end_matches(".esm")))
        .filter(|l| data.join(l).is_file() && !mods.iter().any(|m| m.eq_ignore_ascii_case(l)))
        .collect();
    let plugins: Vec<&str> = base.iter().copied().chain(langs.iter().map(String::as_str)).chain(mods.iter().map(String::as_str)).collect();
    println!("Plugins: {}", plugins.join(", "));
    // The code page of their text, for every tool (fnv_util::text reads NVF_CODE_PAGE).
    let page = code_page(opt("--code-page"), &data, &plugins);
    std::env::set_var(fnv_util::text::ENV, page.number().to_string());
    if page != fnv_util::text::CodePage::Windows1252 || !langs.is_empty() {
        // A translation's fonts and files are loose in the Data folder (a Russian copy's
        // fonts, fonts.md §2.1): read over the archives, as the game does.
        std::env::set_var("NVV_LOOSE_DATA", "1");
    }
    if let Some(p) = &profile {
        println!("Mod profile: {p} ({} mods)", mods.len());
    }
    if !missing.is_empty() {
        println!("Not in this copy (left out): {}", missing.join(", "));
    }

    // Where the tools and NVForever's schemas are: next to this program.
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."));
    let schemas = [here.join("schemas"), here.join("..").join("schemas"), here.join("../../../nvforever/schemas")]
        .into_iter()
        .find(|p| p.join("fnv").is_dir() && p.join("nif").is_dir())
        .unwrap_or_else(|| fail(&format!("NVForever's schemas (schemas/fnv and schemas/nif) are not next to {}", here.display())));

    // Where the cooked data goes.
    let default_out = match &profile {
        Some(p) => here.join("profiles").join(p).join("cooked"),
        None => here.join("cooked"),
    };
    let out = PathBuf::from(opt("--out").unwrap_or_else(|| default_out.to_string_lossy().into_owned()));
    std::fs::create_dir_all(&out).unwrap_or_else(|e| fail(&format!("cannot make {}: {e}", out.display())));
    // What the Vita's Mods screen shows of it.
    if let Some(p) = &profile {
        let text = format!("name {p}
mods {}
", mods.join(" "));
        std::fs::write(out.join("profile.txt"), text).unwrap_or_else(|e| fail(&format!("cannot write profile.txt: {e}")));
    }
    let work = out.join("_work");
    let done_dir = work.join("done");
    std::fs::create_dir_all(&done_dir).unwrap_or_else(|e| fail(&format!("cannot make {}: {e}", done_dir.display())));
    let logic_dir = work.join("logic");
    println!("Cooked data: {}", out.display());
    if let Some(free) = free_bytes(&out) {
        println!("Free there: {:.1} GiB (about {:.0} GiB are needed)", free as f64 / (1u64 << 30) as f64, ROOM_NEEDED as f64 / (1u64 << 30) as f64);
        if free < ROOM_NEEDED {
            println!("Warning: that may not be enough room.");
        }
    }

    // A different copy or load order than the cook already there: start again.
    let manifest = manifest_text(&data, &plugins, page);
    let old = std::fs::read_to_string(out.join("cook-manifest.txt")).unwrap_or_default();
    if !old.is_empty() && first_lines(&old) != first_lines(&manifest) {
        println!("The folder holds a cook of another copy or load order: every step runs again.");
        let _ = std::fs::remove_dir_all(&done_dir);
        let _ = std::fs::create_dir_all(&done_dir);
    }
    std::fs::write(out.join("cook-manifest.txt"), &manifest).unwrap_or_else(|e| fail(&format!("cannot write the manifest: {e}")));
    // The Vita reads its text in the same code page.
    nvv_cooked::text::write(&out, page).unwrap_or_else(|e| fail(&format!("cannot write {}: {e}", nvv_cooked::text::FILE)));
    // The Vita picks its game profile from it (@GP02); every run writes it, so `--only <any step>` adds it to an older cook.
    nvv_cooked::game_profile::write(&out, game_of(&data)).unwrap_or_else(|e| fail(&format!("cannot write {}: {e}", nvv_cooked::game_profile::FILE)));

    let from = opt("--from");
    let only = opt("--only");
    if let Some(n) = from.as_ref().or(only.as_ref()) {
        if !steps.iter().any(|s| &s.name == n) {
            fail(&format!("no step named {n} (nvv-cooker --list shows them)"));
        }
    }
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open(out.join("cook-log.txt")).ok();
    let fill = |a: &str| -> Vec<String> {
        if a == "{plugins}" {
            return plugins.iter().map(|p| p.to_string()).collect();
        }
        vec![a
            .replace("{data}", &data.to_string_lossy())
            .replace("{pistol}", if base.first() == Some(&"Fallout3.esm") { "Weap10mmPistol" } else { "WeapNV9mmPistol" })
            .replace("{esm}", &schemas.join(if game_of(&data) == nvv_cooked::game_profile::Game::Fo3 { "fo3" } else { "fnv" }).to_string_lossy())
            .replace("{nif}", &schemas.join("nif").to_string_lossy())
            .replace("{out}", &out.to_string_lossy())
            .replace("{logic}", &logic_dir.to_string_lossy())]
    };

    let total = Instant::now();
    let mut started = from.is_none();
    let mut skipped_optional = Vec::new();
    for (k, s) in steps.iter().enumerate() {
        if let Some(o) = &only {
            if &s.name != o {
                continue;
            }
        } else if !started {
            if Some(&s.name) == from.as_ref() {
                started = true;
            } else {
                continue;
            }
        }
        let marker = done_dir.join(&s.name);
        // `--from`: that step and those after it run again, done or not.
        if only.is_none() && from.is_none() && marker.exists() {
            println!("[{}/{}] {}: done before", k + 1, steps.len(), s.name);
            continue;
        }
        // A step reading the logic plugins after they were dropped (a cook done, run again
        // with --from): they are made again first (a second's work).
        if s.tool != "@logic" && s.args.iter().any(|a| a.contains("{logic}")) && !logic_dir.join(plugins[0]).is_file() {
            println!("  (the logic plugins are made again first)");
            if let Err(e) = logic::write(&data, &logic_dir, &plugins) {
                fail(&format!("the logic plugins: {e}"));
            }
        }
        let args: Vec<String> = s.args.iter().flat_map(|a| fill(a)).collect();
        println!("\n[{}/{}] {} ...", k + 1, steps.len(), s.name);
        note(&mut log, &format!("== step {} ({} {})", s.name, s.tool, args.join(" ")));
        let t = Instant::now();
        let ok = if s.tool == "@achievements" {
            let res = if game_of(&data) == nvv_cooked::game_profile::Game::Fo3 {
                // The Steam schema found is Fallout: New Vegas's: Fallout 3 gets its own from its scripts.
                achievements::write_from_scripts(&data, &plugins, &out)
            } else {
                achievements::schema_file(&steam_dirs())
                    .ok_or_else(|| "Steam's copy of the game's achievement list is not on this PC".to_string())
                    .and_then(|f| achievements::write(&f, &out))
            };
            match res {
                Ok(l) => {
                    println!("  {l}");
                    note(&mut log, &l);
                    true
                }
                Err(e) => {
                    println!("  {e}");
                    note(&mut log, &e);
                    false
                }
            }
        } else if s.tool == "@logic" {
            match logic::write(&data, &logic_dir, &plugins) {
                Ok(lines) => {
                    for l in lines {
                        println!("  {l}");
                        note(&mut log, &l);
                    }
                    true
                }
                Err(e) => {
                    println!("  error: {e}");
                    note(&mut log, &format!("error: {e}"));
                    false
                }
            }
        } else {
            run_tool(&here, &s.tool, &args, &mut log)
        };
        let secs = t.elapsed().as_secs_f32();
        if ok {
            let _ = std::fs::write(&marker, format!("{secs:.0} s\n"));
            println!("  {} done in {}", s.name, duration(secs));
            note(&mut log, &format!("done in {secs:.0} s"));
        } else if s.optional {
            println!("  {} did not work; going on without it", s.name);
            skipped_optional.push(s.name.clone());
        } else {
            println!("\nThe step {} failed after {}. Its output is in {}.", s.name, duration(secs), out.join("cook-log.txt").display());
            println!("Run nvv-cooker again to go on from there (the steps done are kept).");
            wait_if_own_window();
            std::process::exit(1);
        }
    }
    // The logic copies are work files (`hostility` reads them too): dropped once every step is done.
    if steps.iter().all(|s| done_dir.join(&s.name).exists()) {
        let _ = std::fs::remove_dir_all(&logic_dir);
    }
    println!("\nThe cook is done in {}.", duration(total.elapsed().as_secs_f32()));
    if !skipped_optional.is_empty() {
        println!("Left out: {}", skipped_optional.join(", "));
    }
    // Straight to the Vita when it is connected (VitaShell's USB), or the card named.
    let copied = match card_to_copy(opt("--card"), args.iter().any(|a| a == "--copy"), args.iter().any(|a| a == "--no-copy")) {
        Some(card) => copy_to_card(&out, &card, profile.as_deref()),
        None => false,
    };
    if !copied {
        match &profile {
            Some(p) => println!("Copy the folder {} to the Vita as ux0:data/newvitas/profiles/{p}/cooked", out.display()),
            None => println!("Copy the folder {} to the Vita as ux0:data/newvitas/cooked", out.display()),
        }
        println!("(VitaShell: USB or FTP; leave out its _work folder; or run the cooker again with the Vita connected and --copy).");
    }
    wait_if_own_window();
}

/// A profile's name as given, if it is one: 1 to 24 letters, digits, `-` or `_` (it names a
/// folder on the Vita's card).
fn profile_name(n: &str) -> Option<String> {
    let ok = (1..=24).contains(&n.len()) && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then(|| n.to_string())
}

/// The mods of `--mods` (comma-separated plugin names in the Data folder), in load order:
/// the master files (.esm) first, then the others, each as given; each one's masters must be
/// loaded before it.
fn mod_list(data: &Path, base: &[&str], list: &str) -> Vec<String> {
    let mut mods: Vec<String> = Vec::new();
    for m in list.split(',').map(str::trim).filter(|m| !m.is_empty()) {
        let lower = m.to_ascii_lowercase();
        if !(lower.ends_with(".esp") || lower.ends_with(".esm")) {
            fail(&format!("{m} is not a plugin (.esp or .esm)"));
        }
        if !data.join(m).is_file() {
            fail(&format!("{m} is not in {}", data.display()));
        }
        if base.iter().any(|p| p.eq_ignore_ascii_case(m)) || mods.iter().any(|p| p.eq_ignore_ascii_case(m)) {
            continue;
        }
        mods.push(m.to_string());
    }
    // Masters before plugins (the game loads them so), else as given.
    mods.sort_by_key(|m| !m.to_ascii_lowercase().ends_with(".esm"));
    let mut loaded: Vec<String> = base.iter().map(|p| p.to_ascii_lowercase()).collect();
    for m in &mods {
        let masters = plugin_masters(&data.join(m)).unwrap_or_else(|e| fail(&format!("{m}: {e}")));
        let lacking: Vec<&String> = masters.iter().filter(|x| !loaded.contains(&x.to_ascii_lowercase())).collect();
        if !lacking.is_empty() {
            fail(&format!("{m} needs {} loaded before it (add it to --mods, or it is not in this copy)", lacking.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
        }
        loaded.push(m.to_ascii_lowercase());
    }
    mods
}

/// The masters a plugin names in its header (TES4's MAST fields).
fn plugin_masters(path: &Path) -> Result<Vec<String>, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut head = [0u8; 24];
    f.read_exact(&mut head).map_err(|e| e.to_string())?;
    if &head[..4] != b"TES4" {
        return Err("not a Fallout: New Vegas plugin (no TES4 header)".into());
    }
    let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
    let mut body = vec![0u8; size];
    f.read_exact(&mut body).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut p = 0;
    while p + 6 <= body.len() {
        let sig = &body[p..p + 4];
        let n = u16::from_le_bytes([body[p + 4], body[p + 5]]) as usize;
        let end = (p + 6 + n).min(body.len());
        if sig == b"MAST" {
            let s = &body[p + 6..end];
            let s = s.split(|b| *b == 0).next().unwrap_or(s);
            out.push(String::from_utf8_lossy(s).into_owned());
        }
        p = end;
    }
    Ok(out)
}

/// Runs `tool` (an executable next to the cooker) with `args`, its output shown and logged.
fn run_tool(here: &Path, tool: &str, args: &[String], log: &mut Option<std::fs::File>) -> bool {
    let exe = here.join(format!("{tool}{}", std::env::consts::EXE_SUFFIX));
    if !exe.is_file() {
        println!("  {} is missing next to the cooker", exe.display());
        note(log, &format!("missing tool {}", exe.display()));
        return false;
    }
    let child = Command::new(&exe).args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            println!("  {tool} did not start: {e}");
            return false;
        }
    };
    // Both streams to the screen (the last lines) and the log (all of it).
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let readers: Vec<_> = [out.map(|o| Box::new(o) as Box<dyn std::io::Read + Send>), err.map(|e| Box::new(e) as Box<dyn std::io::Read + Send>)]
        .into_iter()
        .flatten()
        .map(|r| {
            let tx = tx.clone();
            std::thread::spawn(move || {
                use std::io::BufRead;
                for l in std::io::BufReader::new(r).lines().map_while(Result::ok) {
                    let _ = tx.send(l);
                }
            })
        })
        .collect();
    drop(tx);
    for l in rx {
        println!("  {l}");
        note(log, &l);
    }
    for r in readers {
        let _ = r.join();
    }
    match child.wait() {
        Ok(s) if s.success() => true,
        Ok(s) => {
            note(log, &format!("{tool} ended with {s}"));
            false
        }
        Err(e) => {
            note(log, &format!("{tool}: {e}"));
            false
        }
    }
}

fn note(log: &mut Option<std::fs::File>, line: &str) {
    if let Some(f) = log.as_mut() {
        let _ = writeln!(f, "{line}");
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("{msg}");
    wait_if_own_window();
    std::process::exit(2)
}

/// Started on its own (a double click in Explorer: its console window is its own), it waits
/// for Enter before it ends, so the window does not close before what it said is read; from
/// a terminal it ends at once (2026-12-03: on another PC it "did not open", its window gone
/// with its error).
/// The drives VitaShell shows over USB (SELECT in VitaShell, ux0: as a drive: `id.dat`,
/// `app` and `data` at its root), those holding New Vitas's folder first.
fn vita_cards() -> Vec<String> {
    let mut found: Vec<(bool, String)> = (b'C'..=b'Z')
        .map(|l| format!("{}:", l as char))
        .filter(|d| {
            let r = PathBuf::from(format!("{d}\\"));
            r.join("id.dat").is_file() && r.join("app").is_dir() && r.join("data").is_dir()
        })
        .map(|d| (!PathBuf::from(format!("{d}\\data\\newvitas")).is_dir(), d))
        .collect();
    found.sort();
    found.into_iter().map(|(_, d)| d).collect()
}

/// A drive as `X:` (`E`, `e:`, `E:\` given).
fn drive_name(d: &str) -> Option<String> {
    let l = d.trim().trim_end_matches(['\\', '/']).trim_end_matches(':');
    (l.len() == 1 && l.chars().all(|c| c.is_ascii_alphabetic())).then(|| format!("{}:", l.to_ascii_uppercase()))
}

/// The card to copy to: `--card`'s, else the one VitaShell shows (with `--copy`, or when the
/// player says yes in the cooker's own window); none with `--no-copy`.
fn card_to_copy(given: Option<String>, copy: bool, never: bool) -> Option<String> {
    if never {
        return None;
    }
    if let Some(g) = given {
        let Some(d) = drive_name(&g) else {
            println!("--card {g}: not a drive letter (E: for one); not copied.");
            return None;
        };
        if !PathBuf::from(format!("{d}\\")).is_dir() {
            println!("--card {d}: no such drive now (VitaShell: SELECT for USB); not copied.");
            return None;
        }
        return Some(d);
    }
    let cards = vita_cards();
    match cards.as_slice() {
        [] => {
            if copy {
                println!("--copy: no Vita connected (VitaShell: SELECT, USB, ux0:); not copied.");
            }
            None
        }
        [one] if copy => Some(one.clone()),
        [one] if own_console() => {
            print!("\nA Vita is connected through VitaShell ({one}). Copy the cooked data to it now? [y/N] ");
            let _ = std::io::stdout().flush();
            let mut answer = String::new();
            let _ = std::io::stdin().read_line(&mut answer);
            matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes" | "s" | "si" | "sí").then(|| one.clone())
        }
        [_] => None,
        many => {
            println!("More than one Vita drive ({}): run again with --card <its letter> to copy.", many.join(", "));
            None
        }
    }
}

/// Copies the cooked folder to the card with robocopy: the files that changed, without the
/// work folder, the loose models, clips and parts the packs hold, nor backups and logs.
fn copy_to_card(out: &Path, card: &str, profile: Option<&str>) -> bool {
    let dest = match profile {
        Some(p) => format!("{card}\\data\\newvitas\\profiles\\{p}\\cooked"),
        None => format!("{card}\\data\\newvitas\\cooked"),
    };
    println!("\nCopying to the Vita: {dest} (only what changed; the first time takes a while) ...");
    let actors = out.join("actors");
    let status = Command::new("robocopy")
        .arg(out)
        .arg(&dest)
        .args(["/E", "/MT:8", "/R:2", "/W:2", "/NFL", "/NDL", "/NJH", "/NP", "/XD"])
        .arg(out.join("_work"))
        .arg(actors.join("models"))
        .arg(actors.join("anims"))
        .arg(actors.join("parts"))
        .args(["/XF", "*.bak*", "*.zip", "cook-log.txt"])
        .status();
    match status.map(|s| s.code().unwrap_or(16)) {
        // robocopy: 0 to 7 are success (what it copied, skipped or found extra).
        Ok(code) if code < 8 => {
            println!("Copied to the Vita ({dest}).");
            true
        }
        Ok(code) => {
            println!("The copy to the Vita failed (robocopy {code}): is the card still connected and has it room?");
            false
        }
        Err(e) => {
            println!("robocopy did not run ({e}); copy the folder by hand.");
            false
        }
    }
}

fn wait_if_own_window() {
    if own_console() {
        println!("\nPress Enter to close this window.");
        let _ = std::io::stdout().flush();
        let _ = std::io::stdin().read_line(&mut String::new());
    }
}

/// Whether this program is the only one on its console (Windows' `GetConsoleProcessList`:
/// a console opened for it alone counts one process; a terminal's counts its shell too).
#[cfg(windows)]
fn own_console() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
    }
    let mut ids = [0u32; 4];
    // SAFETY: the list has room for `count` process ids, as the function asks.
    let n = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) };
    n == 1
}

#[cfg(not(windows))]
fn own_console() -> bool {
    false
}

fn duration(secs: f32) -> String {
    let s = secs.round() as u64;
    if s >= 3600 {
        format!("{} h {:02} min", s / 3600, s / 60 % 60)
    } else if s >= 60 {
        format!("{} min {:02} s", s / 60, s % 60)
    } else {
        format!("{s} s")
    }
}

/// What the cook was made from: the cooker's version, the copy, the plugins and their sizes.
fn manifest_text(data: &Path, plugins: &[&str], page: fnv_util::text::CodePage) -> String {
    let mut t = format!("data {}\nplugins {}\ntext {}\n", data.display(), plugins.join(" "), page.number());
    for p in plugins {
        let size = std::fs::metadata(data.join(p)).map(|m| m.len()).unwrap_or(0);
        t += &format!("plugin {p} {size}\n");
    }
    t += &format!("cooker {}\n", env!("CARGO_PKG_VERSION"));
    t
}

/// The lines naming the copy and its plugins (not the cooker's version).
fn first_lines(t: &str) -> String {
    t.lines().filter(|l| l.starts_with("data ") || l.starts_with("plugin") || l.starts_with("text ")).collect::<Vec<_>>().join("\n")
}

/// The code page of the plugins' text: `--code-page`, else `NVF_CODE_PAGE`, else guessed
/// from their names and lines (NVForever's `fnv_esm::text_guess`: Cyrillic in 1251, GBK
/// Chinese in 936), else Windows-1252 (English, and the Western European languages).
fn code_page(given: Option<String>, data: &Path, plugins: &[&str]) -> fnv_util::text::CodePage {
    use fnv_util::text::CodePage;
    if let Some(n) = given {
        let page = CodePage::from_name(&n).unwrap_or_else(|| fail(&format!("--code-page {n}: not one of 1252, 1251, 1250 or 936 (gbk)")));
        println!("Text: {page} (--code-page)");
        return page;
    }
    match fnv_util::text::configured(None) {
        Ok(Some(page)) => {
            println!("Text: {page} ({})", fnv_util::text::ENV);
            return page;
        }
        Ok(None) => {}
        Err(e) => fail(&e),
    }
    let opened: Vec<fnv_esm::Plugin> = plugins.iter().filter_map(|p| fnv_esm::Plugin::open(data.join(p)).ok()).collect();
    let guess = fnv_esm::text_guess::guess(&opened);
    match guess.code_page {
        Some(page) => {
            println!("Text: {page} (read from {})", guess.supporting_plugins().join(", "));
            page
        }
        None => {
            println!("Text: {} (--code-page names another)", CodePage::Windows1252);
            CodePage::Windows1252
        }
    }
}

/// The Data folder of a game folder (or the Data folder itself).
fn data_dir(p: &Path) -> Option<PathBuf> {
    [p.to_path_buf(), p.join("Data")].into_iter().find(|d| d.join("FalloutNV.esm").is_file() || d.join("Fallout3.esm").is_file())
}

/// The game where Steam, GOG or the Epic Games Store put it: the install's registry keys,
/// else Steam's libraries, else the Epic Games launcher's installs.
fn find_game() -> Option<PathBuf> {
    find_game_registry_or_steam().or_else(find_game_epic)
}

/// The Epic Games Store's copy: each game the launcher installed has a manifest
/// (`%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item`, JSON) naming its
/// `InstallLocation`; the one with FalloutNV.esm is the game. Else its usual folders.
fn find_game_epic() -> Option<PathBuf> {
    let program_data = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    let manifests = program_data.join("Epic").join("EpicGamesLauncher").join("Data").join("Manifests");
    if let Ok(dir) = std::fs::read_dir(&manifests) {
        for e in dir.flatten() {
            let p = e.path();
            if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("item")) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&p) else { continue };
            if let Some(d) = json_string(&text, "InstallLocation").and_then(|loc| data_dir(Path::new(&loc))) {
                return Some(d);
            }
        }
    }
    let drives = ["C", "D", "E", "F"];
    for drive in drives {
        for sub in [r"Program Files\Epic Games", "Epic Games"] {
            for name in ["FalloutNewVegas", "Fallout New Vegas", "FalloutNV"] {
                if let Some(d) = data_dir(&PathBuf::from(format!(r"{drive}:\{sub}\{name}"))) {
                    return Some(d);
                }
            }
        }
    }
    None
}

/// The string value of `key` in a JSON text (its first occurrence), its escapes undone:
/// enough for the launcher's manifests without a JSON reader.
fn json_string(text: &str, key: &str) -> Option<String> {
    let at = text.find(&format!("\"{key}\""))?;
    let rest = &text[at + key.len() + 2..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

/// The game where Steam or GOG put it: the install's registry keys, else Steam's libraries.
fn find_game_registry_or_steam() -> Option<PathBuf> {
    let keys = [
        (r"HKLM\SOFTWARE\WOW6432Node\Bethesda Softworks\FalloutNV", "Installed Path"),
        (r"HKLM\SOFTWARE\Bethesda Softworks\FalloutNV", "Installed Path"),
        (r"HKLM\SOFTWARE\WOW6432Node\GOG.com\Games\1454587428", "path"),
        (r"HKLM\SOFTWARE\GOG.com\Games\1454587428", "path"),
    ];
    for (key, value) in keys {
        if let Some(d) = reg_value(key, value).and_then(|p| data_dir(Path::new(&p))) {
            return Some(d);
        }
    }
    for steam in steam_dirs() {
        let vdf = std::fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")).unwrap_or_default();
        let mut libraries = vec![steam.clone()];
        for l in vdf.lines() {
            let l = l.trim();
            if let Some(rest) = l.strip_prefix("\"path\"") {
                let p = rest.trim().trim_matches('"').replace("\\\\", "\\");
                libraries.push(PathBuf::from(p));
            }
        }
        for lib in libraries {
            if let Some(d) = data_dir(&lib.join("steamapps").join("common").join("Fallout New Vegas")) {
                return Some(d);
            }
        }
    }
    None
}

/// Where Steam is installed (from the registry, else its usual folder).
fn steam_dirs() -> Vec<PathBuf> {
    let mut steams: Vec<PathBuf> = Vec::new();
    for (key, value) in [(r"HKCU\Software\Valve\Steam", "SteamPath"), (r"HKLM\SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath")] {
        if let Some(p) = reg_value(key, value) {
            steams.push(PathBuf::from(p));
        }
    }
    steams.push(PathBuf::from(r"C:\Program Files (x86)\Steam"));
    steams.retain(|p| p.is_dir());
    steams.dedup();
    steams
}

/// A registry value read with Windows' own `reg query` (no crate, no rights needed).
fn reg_value(key: &str, value: &str) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    let out = Command::new("reg").args(["query", key, "/v", value]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().find_map(|l| {
        let l = l.trim();
        let rest = l.strip_prefix(value)?.trim_start();
        let rest = rest.strip_prefix("REG_SZ").or_else(|| rest.strip_prefix("REG_EXPAND_SZ"))?;
        Some(rest.trim().to_string())
    })
}

/// Free room on the drive holding `p`, from Windows' `fsutil` (None elsewhere or if it is
/// not told).
fn free_bytes(p: &Path) -> Option<u64> {
    if !cfg!(windows) {
        return None;
    }
    let full = std::fs::canonicalize(p).ok()?;
    let s = full.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let drive = s.get(..2)?;
    let out = Command::new("fsutil").args(["volume", "diskfree", drive]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // The first number on the "free bytes" line (the wording follows Windows' language; the
    // first line is the free bytes available to the caller).
    let line = text.lines().next()?;
    let digits: String = line.split(':').nth(1)?.split('(').next()?.chars().filter(char::is_ascii_digit).collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An Epic Games manifest's install folder, its backslashes escaped as JSON writes them.
    #[test]
    fn reads_an_epic_manifests_install_folder() {
        let text = r#"{ "FormatVersion": 0, "DisplayName": "Fallout: New Vegas", "InstallLocation" : "D:\\Epic Games\\FalloutNewVegas", "x": "\u00e9" }"#;
        assert_eq!(json_string(text, "InstallLocation").as_deref(), Some(r"D:\Epic Games\FalloutNewVegas"));
        assert_eq!(json_string(text, "x").as_deref(), Some("\u{e9}"));
        assert_eq!(json_string(text, "Missing"), None);
    }

    #[test]
    fn drive_letters() {
        assert_eq!(drive_name("e"), Some("E:".to_string()));
        assert_eq!(drive_name("E:\\"), Some("E:".to_string()));
        assert_eq!(drive_name("f:/"), Some("F:".to_string()));
        assert_eq!(drive_name("EE:"), None);
        assert_eq!(drive_name("1:"), None);
        assert_eq!(card_to_copy(Some("E:".into()), false, true), None);
    }

    /// Dead Money names FalloutNV.esm as its master (run where the game is installed).
    #[test]
    fn reads_a_plugins_masters() {
        let Some(game) = find_game() else { return };
        let dm = game.join("Data/DeadMoney.esm");
        if !dm.is_file() {
            return;
        }
        assert_eq!(plugin_masters(&dm).unwrap(), vec!["FalloutNV.esm".to_string()]);
        assert!(profile_name("My_Mods-1").is_some() && profile_name("").is_none() && profile_name("a b").is_none());
    }
}
