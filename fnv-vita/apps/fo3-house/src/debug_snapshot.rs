use std::fmt::Write as FmtWrite;
use std::fs::{self, OpenOptions};
use std::io::Write as IoWrite;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

pub(crate) const EVENT_CAPACITY: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Category {
    Animation,
    Audio,
    Dialogue,
    Ai,
    Quest,
    Hud,
    Load,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Code {
    AnimationClipStart,
    AnimationFallback,
    SkinBudgetFallback,
    SoundStart,
    SoundMissing,
    DialogueLineStart,
    DialogueLineEnd,
    PackageChange,
    CellLoadStart,
    CellLoadEnd,
    MenuOpen,
    MenuClose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Event {
    tick: u32,
    category: Category,
    code: Code,
    arg0: u32,
    arg1: u32,
}

#[derive(Clone, Copy)]
struct EventRing {
    entries: [Option<Event>; EVENT_CAPACITY],
    next: usize,
    len: usize,
}

impl EventRing {
    const fn new() -> Self {
        Self {
            entries: [None; EVENT_CAPACITY],
            next: 0,
            len: 0,
        }
    }

    fn push(&mut self, event: Event) {
        self.entries[self.next] = Some(event);
        self.next = (self.next + 1) % EVENT_CAPACITY;
        self.len = (self.len + 1).min(EVENT_CAPACITY);
    }

    fn oldest_index(&self) -> usize {
        (self.next + EVENT_CAPACITY - self.len) % EVENT_CAPACITY
    }

    fn write_to(&self, out: &mut String) {
        let _ = writeln!(out, "events count={} capacity={}", self.len, EVENT_CAPACITY);
        let first = self.oldest_index();
        for offset in 0..self.len {
            let index = (first + offset) % EVENT_CAPACITY;
            let Some(event) = self.entries[index] else { continue };
            let _ = writeln!(
                out,
                "event tick={} category={} code={} arg0={:08X} arg1={:08X}",
                event.tick,
                category_name(event.category),
                code_name(event.code),
                event.arg0,
                event.arg1,
            );
        }
    }
}

static CURRENT_TICK: AtomicU32 = AtomicU32::new(0);
static NEXT_SNAPSHOT: AtomicU32 = AtomicU32::new(0);
static EVENTS: Mutex<EventRing> = Mutex::new(EventRing::new());

pub(crate) fn advance_tick() -> u32 {
    CURRENT_TICK.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

/// Record one fixed-size event. This function performs no heap allocation.
pub(crate) fn record(category: Category, code: Code, arg0: u32, arg1: u32) {
    let event = Event {
        tick: CURRENT_TICK.load(Ordering::Relaxed),
        category,
        code,
        arg0,
        arg1,
    };
    if let Ok(mut ring) = EVENTS.lock() {
        ring.push(event);
    }
}

/// Stable FNV-1a hash used in the compact two-u32 event payload.
pub(crate) fn hash32(value: &str) -> u32 {
    let mut hash = 0x811C_9DC5u32;
    for byte in value.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

pub(crate) fn write_snapshot<F>(root: &str, build: F) -> Result<String, String>
where
    F: FnOnce(&mut String),
{
    fs::create_dir_all(root).map_err(|error| format!("{}: {error}", root))?;
    let mut contents = String::with_capacity(64 * 1024);
    let _ = writeln!(contents, "fnv-vita scene snapshot");
    let _ = writeln!(contents, "tick={}", CURRENT_TICK.load(Ordering::Relaxed));
    build(&mut contents);
    let _ = writeln!(contents, "-- event timeline --");
    if let Ok(ring) = EVENTS.lock() {
        ring.write_to(&mut contents);
    }

    for _ in 0..1024 {
        let number = NEXT_SNAPSHOT.fetch_add(1, Ordering::Relaxed);
        let path = Path::new(root).join(format!("snapshot_{number}.txt"));
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        file.write_all(contents.as_bytes())
            .map_err(|error| format!("{}: {error}", path.display()))?;
        file.flush().map_err(|error| format!("{}: {error}", path.display()))?;
        return Ok(path.display().to_string());
    }
    Err(format!("{}: could not reserve snapshot_N.txt name", root))
}

fn category_name(category: Category) -> &'static str {
    match category {
        Category::Animation => "ANIM",
        Category::Audio => "AUDIO",
        Category::Dialogue => "DIALOGUE",
        Category::Ai => "AI",
        Category::Quest => "QUEST",
        Category::Hud => "HUD",
        Category::Load => "LOAD",
    }
}

fn code_name(code: Code) -> &'static str {
    match code {
        Code::AnimationClipStart => "CLIP_START",
        Code::AnimationFallback => "ANIM_FALLBACK",
        Code::SkinBudgetFallback => "SKIN_BUDGET_FALLBACK",
        Code::SoundStart => "SOUND_START",
        Code::SoundMissing => "SOUND_MISSING",
        Code::DialogueLineStart => "LINE_START",
        Code::DialogueLineEnd => "LINE_END",
        Code::PackageChange => "PACKAGE_CHANGE",
        Code::CellLoadStart => "CELL_LOAD_START",
        Code::CellLoadEnd => "CELL_LOAD_END",
        Code::MenuOpen => "MENU_OPEN",
        Code::MenuClose => "MENU_CLOSE",
    }
}

#[cfg(test)]
mod tests {
    use super::{hash32, Category, Code, Event, EventRing, EVENT_CAPACITY};

    #[test]
    fn ring_retains_the_latest_256_events_in_chronological_order() {
        let mut ring = EventRing::new();
        for tick in 0..300u32 {
            ring.push(Event {
                tick,
                category: Category::Audio,
                code: Code::SoundStart,
                arg0: tick,
                arg1: 0xA5A5,
            });
        }
        assert_eq!(ring.len, EVENT_CAPACITY);
        let oldest = ring.oldest_index();
        assert_eq!(ring.entries[oldest].unwrap().tick, 44);
        let newest = (ring.next + EVENT_CAPACITY - 1) % EVENT_CAPACITY;
        assert_eq!(ring.entries[newest].unwrap().tick, 299);
    }

    #[test]
    fn event_payload_keeps_category_code_and_both_arguments() {
        let event = Event {
            tick: 17,
            category: Category::Load,
            code: Code::CellLoadEnd,
            arg0: 0x0100_1001,
            arg1: 0x1234_5678,
        };
        assert_eq!(event.category, Category::Load);
        assert_eq!(event.code, Code::CellLoadEnd);
        assert_eq!(event.arg0, 0x0100_1001);
        assert_eq!(event.arg1, 0x1234_5678);
    }

    #[test]
    fn path_hash_is_stable_and_distinguishes_paths() {
        assert_eq!(hash32("GSDocMitchellHouse"), hash32("GSDocMitchellHouse"));
        assert_ne!(hash32("sound/a.wav"), hash32("sound/b.wav"));
    }
}
