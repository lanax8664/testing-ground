//! Vita-side loading-screen selection and LSC1/LST1 reading.
//!
//! Reads `ui/loadscreens.bin` (LSC1 v1) and indexes `ui/loadscreen_textures.bin`
//! (LST1 v1). The texture file is indexed without copying all RGBA payloads;
//! only the selected screen's mip-0 pixels are read during a cell transition.
//!
//! Door-transition selection builds a location-specific candidate pool first,
//! then a generic pool, and selects up to the [Loading] screen limits. The
//! chosen sequence can advance on the configured background-update interval.
//! RANDOM_INDEX's executable leaf body is not translated in nv-rs; the seeded
//! xorshift indexer below is a deterministic compatibility fallback, not an
//! assertion of bit-identical FalloutNV.exe RNG behavior.
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const LSC1_MAGIC: &[u8; 4] = b"LSC1";
const LSC1_VERSION: u32 = 1;
const LST1_MAGIC: &[u8; 4] = b"LST1";
const LST1_VERSION: u32 = 1;
const LST1_HEADER_SIZE: usize = 20;
const LST1_ENTRY_SIZE: usize = 24;
const LOCATION_CELL: u8 = 0;
const LOCATION_WORLDSPACE: u8 = 1;
const LOCATION_ANY: u8 = 2;
const MAX_RUNTIME_RGBA_BYTES: usize = 32 * 1024 * 1024;
/// Fallout_default.ini [Loading] default: `iMaxScreens=4`.
pub const DEFAULT_I_MAX_SCREENS: usize = 4;
/// Fallout_default.ini [Loading] default: `iNumLocationSpecificScreens=1`.
pub const DEFAULT_I_NUM_LOCATION_SPECIFIC_SCREENS: usize = 1;
/// Fallout_default.ini [Loading] default: `fLoadingBkgdUpdateInterval=10.0000`.
pub const DEFAULT_F_LOADING_BKGD_UPDATE_INTERVAL_SECONDS: f32 = 10.0;
#[derive(Clone, Debug, PartialEq, Eq)]
struct Location {
    kind: u8,
    name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Screen {
    form_id: u32,
    texture_path: String,
    text: String,
    locations: Vec<Location>,
    record_flags: u32,
    wmi1_form_id: u32,
    screen_type: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TextureMeta {
    path: String,
    width: u32,
    height: u32,
    pixel_offset: u64,
    pixel_len: usize,
}

/// One selected LSCR with only its own texture payload loaded into memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedLoadScreen {
    pub form_id: u32,
    pub texture_path: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub text: String,
}

/// Runtime view of both baked files. The large LST1 pixel pool remains on disk.
pub struct LoadScreenRuntime {
    screens: Vec<Screen>,
    textures: Vec<TextureMeta>,
    texture_file: PathBuf,
}
/// Runtime values read from the game's `[Loading]` INI section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadScreenSettings {
    pub max_screens: usize,
    pub location_specific_screens: usize,
    pub background_interval_ms: u64,
}
impl Default for LoadScreenSettings {
    fn default() -> Self {
        Self {
            max_screens: DEFAULT_I_MAX_SCREENS,
            location_specific_screens: DEFAULT_I_NUM_LOCATION_SPECIFIC_SCREENS,
            background_interval_ms: (DEFAULT_F_LOADING_BKGD_UPDATE_INTERVAL_SECONDS * 1000.0) as u64,
        }
    }
}
impl LoadScreenSettings {
    /// Parse the shipped defaults or a user INI. Only `[Loading]` keys used by
    /// normal door transitions are consumed; unrelated keys are ignored.
    pub fn from_ini_text(text: &str) -> Self {
        let mut settings = Self::default();
        settings.apply_ini_overrides(text);
        settings
    }

    /// Apply a later INI on top of defaults, allowing Fallout.ini to override
    /// Fallout_default.ini just as the game's settings layer does.
    pub fn apply_ini_overrides(&mut self, text: &str) {
        let mut in_loading = false;
        for raw_line in text.lines() {
            let line = raw_line.split(';').next().unwrap_or("").trim();
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                in_loading = line[1..line.len() - 1].trim().eq_ignore_ascii_case("Loading");
                continue;
            }
            if !in_loading {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim();
            if key.trim().eq_ignore_ascii_case("iMaxScreens") {
                if let Ok(parsed) = value.parse::<i32>() {
                    self.max_screens = parsed.max(0) as usize;
                }
            } else if key.trim().eq_ignore_ascii_case("iNumLocationSpecificScreens") {
                if let Ok(parsed) = value.parse::<i32>() {
                    self.location_specific_screens = parsed.max(0) as usize;
                }
            } else if key.trim().eq_ignore_ascii_case("fLoadingBkgdUpdateInterval") {
                if let Ok(seconds) = value.parse::<f32>() {
                    if seconds.is_finite() {
                        let millis = (f64::from(seconds) * 1000.0).trunc();
                        self.background_interval_ms = if millis <= 0.0 {
                            0
                        } else if millis >= u64::MAX as f64 {
                            u64::MAX
                        } else {
                            millis as u64
                        };
                    }
                }
            }
        }
    }
}
/// The five INI-selected images used by LoadingMenu's initial-load path.
/// The fifth entry is `sMainMenuBackground`; entries 1–4 are
/// the welcome slides shown before it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MainMenuBackgroundSettings {
    welcome_screens: [String; 4],
    main_menu_background: String,
    main_menu_movie_intro: String,
}
/// GECK documents `main_background` as the vanilla SMainMenuBackground default.
impl Default for MainMenuBackgroundSettings {
    fn default() -> Self {
        Self {
            welcome_screens: [String::new(), String::new(), String::new(), String::new()],
            main_menu_background: "main_background".to_owned(),
            main_menu_movie_intro: String::new(),
        }
    }
}
impl MainMenuBackgroundSettings {
    pub fn from_ini_text(text: &str) -> Self {
        let mut settings = Self::default();
        settings.apply_ini_overrides(text);
        settings
    }

    /// Apply a later INI on top of defaults, preserving override order.
    pub fn apply_ini_overrides(&mut self, text: &str) {
        let mut section = String::new();
        for raw_line in text.lines() {
            let line = raw_line.split(';').next().unwrap_or("");
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_ascii_lowercase();
                continue;
            }
            let Some((key, raw_value)) = line.split_once('=') else { continue };
            let key = key.trim();
            let value = raw_value.trim().trim_matches('"').trim().to_owned();
            if section == "loading" {
                if key.eq_ignore_ascii_case("sMainMenuBackground") {
                    self.main_menu_background = value;
                } else {
                    let lower_key = key.to_ascii_lowercase();
                    if let Some(number) = lower_key.strip_prefix("swelcomescreen") {
                        if let Ok(index) = number.parse::<usize>() {
                            if (1..=4).contains(&index) {
                                self.welcome_screens[index - 1] = value;
                            }
                        }
                    }
                }
            } else if section == "general" && key.eq_ignore_ascii_case("SMainMenuMovieIntro") {
                self.main_menu_movie_intro = value;
            }
        }
    }

    /// Native `MakeLoadScreenList` starts at welcome slot 1, or slot 4 when
    /// its movie-sequence setting is non-empty.
    pub fn initial_screen_path(&self) -> Option<String> {
        let index = if !self.main_menu_movie_intro.is_empty() { 3 } else { 0 };
        let name = self.welcome_screens.get(index)?;
        if name.is_empty() {
            return None;
        }
        Some(format!("Interface\\Loading\\{name}.dds"))
    }
    /// Path shown by LoadingMenu after its initial welcome slides, when the
    /// native main-menu setup leaves the fifth configured image visible.
    /// This is a texture path, not an LSCR row in `loadscreens.bin`.
    pub fn main_menu_background_path(&self) -> Option<String> {
        if self.main_menu_background.is_empty() {
            return None;
        }
        Some(format!("Interface\\Main\\{}.dds", self.main_menu_background))
    }
    /// All five possible initial-load images, in native setting order.
    pub fn texture_paths(&self) -> Vec<String> {
        let mut paths = Vec::with_capacity(5);
        for name in &self.welcome_screens {
            if !name.is_empty() {
                paths.push(format!("Interface\\Loading\\{name}.dds"));
            }
        }
        if !self.main_menu_background.is_empty() {
            paths.push(format!("Interface\\Main\\{}.dds", self.main_menu_background));
        }
        paths
    }
}
/// Selected LSCR row indices in the order they will be displayed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadScreenSelection {
    screen_indices: Vec<usize>,
    current: usize,
    interval_ms: u64,
    next_swap_ms: u64,
}
impl LoadScreenSelection {
    fn new(screen_indices: Vec<usize>, interval_ms: u64) -> Self {
        Self { screen_indices, current: 0, interval_ms, next_swap_ms: interval_ms }
    }

    pub fn len(&self) -> usize {
        self.screen_indices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.screen_indices.is_empty()
    }

    pub fn current_screen_index(&self) -> Option<usize> {
        self.screen_indices.get(self.current).copied()
    }

    /// Advance once when the elapsed transition time reaches the next swap.
    /// The original schedules from its current timer value and truncates its
    /// INI seconds to milliseconds; zero/negative intervals therefore advance
    /// on the next presentation callback.
    pub fn advance_if_due(&mut self, elapsed_ms: u64) -> bool {
        if self.screen_indices.len() <= 1 || elapsed_ms < self.next_swap_ms {
            return false;
        }
        self.current = (self.current + 1) % self.screen_indices.len();
        self.next_swap_ms = elapsed_ms.saturating_add(self.interval_ms);
        true
    }
}

/// Small deterministic source for the candidate-index calls. The executable
/// helper at 0x005A00A0 is a leaf in nv-rs, so this must not be mistaken for an
/// exact port of its internal generator.
struct SeededIndex {
    state: u32,
}
impl SeededIndex {
    fn new(seed: u64) -> Self {
        let folded = seed as u32 ^ (seed >> 32) as u32;
        Self { state: if folded == 0 { 0x6d2b_79f5 } else { folded } }
    }

    fn next_index(&mut self, length: usize) -> usize {
        debug_assert!(length != 0);
        let mut value = self.state;
        value ^= value << 13;
        value ^= value >> 17;
        value ^= value << 5;
        self.state = value;
        (value as usize) % length
    }
}

fn take_random_candidates(
    candidates: &mut Vec<usize>,
    screens: &[Screen],
    selected: &mut Vec<usize>,
    total_limit: usize,
    random: &mut SeededIndex,
) {
    while selected.len() < total_limit && !candidates.is_empty() {
        let candidate_slot = random.next_index(candidates.len());
        let candidate = candidates.remove(candidate_slot);
        let candidate_form_id = screens[candidate].form_id;
        // The original checks LSCR names. LSC1 currently carries FormID but
        // not EDID, so this prevents repeated forms only; see MISSING above.
        if selected.iter().all(|&index| screens[index].form_id != candidate_form_id) {
            selected.push(candidate);
        }
    }
}

struct SliceReader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> SliceReader<'a> {
    fn take(&mut self, length: usize, what: &str) -> Result<&'a [u8], String> {
        let end = self.offset.checked_add(length)
            .ok_or_else(|| format!("LSC1 {what} range overflow"))?;
        let value = self.bytes.get(self.offset..end)
            .ok_or_else(|| format!("LSC1 truncated while reading {what}"))?;
        self.offset = end;
        Ok(value)
    }

    fn u8(&mut self, what: &str) -> Result<u8, String> {
        Ok(self.take(1, what)?[0])
    }

    fn u16(&mut self, what: &str) -> Result<u16, String> {
        let b = self.take(2, what)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self, what: &str) -> Result<u32, String> {
        let b = self.take(4, what)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn string_u16(&mut self, what: &str) -> Result<String, String> {
        let length = usize::from(self.u16(&format!("{what} length"))?);
        let bytes = self.take(length, what)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|error| format!("LSC1 {what} is not UTF-8: {error}"))
    }
}

fn decode_lsc1(bytes: &[u8]) -> Result<Vec<Screen>, String> {
    let mut reader = SliceReader { bytes, offset: 0 };
    if reader.take(4, "magic")? != &LSC1_MAGIC[..] {
        return Err("LSC1 bad magic".to_owned());
    }
    let version = reader.u32("version")?;
    if version != LSC1_VERSION {
        return Err(format!("LSC1 unsupported version {version}"));
    }
    let count = usize::try_from(reader.u32("row count")?)
        .map_err(|_| "LSC1 row count does not fit usize".to_owned())?;
    if count > 65_536 {
        return Err(format!("LSC1 row count {count} exceeds runtime limit 65536"));
    }
    if count > bytes.len().saturating_sub(reader.offset) / 25 {
        return Err(format!("LSC1 row count {count} cannot fit in file"));
    }

    let mut screens = Vec::with_capacity(count);
    for row in 0..count {
        let form_id = reader.u32(&format!("row #{row} FormID"))?;
        let texture_path = reader.string_u16(&format!("row #{row} ICON"))?;
        let text = reader.string_u16(&format!("row #{row} DESC"))?;
        let location_count = usize::from(reader.u16(&format!("row #{row} location count"))?);
        if location_count == 0 {
            return Err(format!("LSC1 row #{row} has no locations"));
        }
        let mut locations = Vec::with_capacity(location_count);
        for index in 0..location_count {
            let kind = reader.u8(&format!("row #{row} location #{index} kind"))?;
            if kind > LOCATION_ANY {
                return Err(format!("LSC1 row #{row} has unknown location kind {kind}"));
            }
            let name = reader.string_u16(&format!("row #{row} location #{index} name"))?;
            if kind == LOCATION_ANY && !name.is_empty() {
                return Err(format!("LSC1 row #{row} generic location must have an empty name"));
            }
            locations.push(Location { kind, name });
        }
        let record_flags = reader.u32(&format!("row #{row} record flags"))?;
        let wmi1_form_id = reader.u32(&format!("row #{row} WMI1 FormID"))?;
        let screen_type = reader.u32(&format!("row #{row} LSCT type"))?;
        screens.push(Screen {
            form_id,
            texture_path,
            text,
            locations,
            record_flags,
            wmi1_form_id,
            screen_type,
        });
    }
    if reader.offset != bytes.len() {
        return Err(format!("LSC1 has {} trailing bytes", bytes.len() - reader.offset));
    }
    Ok(screens)
}

fn read_u32(bytes: &[u8], offset: usize, what: &str) -> Result<u32, String> {
    let end = offset.checked_add(4).ok_or_else(|| format!("{what} offset overflow"))?;
    let b = bytes.get(offset..end).ok_or_else(|| format!("truncated {what}"))?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn rgba_len(width: u32, height: u32) -> Result<usize, String> {
    usize::try_from(width).ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "LST1 RGBA dimensions overflow address space".to_owned())
}

fn read_lst1_index(path: &Path) -> Result<Vec<TextureMeta>, String> {
    let mut file = File::open(path)
        .map_err(|error| format!("opening {}: {error}", path.display()))?;
    let file_len = file.metadata()
        .map_err(|error| format!("stat {}: {error}", path.display()))?.len();
    let mut header = [0u8; LST1_HEADER_SIZE];
    file.read_exact(&mut header)
        .map_err(|error| format!("reading {} header: {error}", path.display()))?;
    if &header[0..4] != LST1_MAGIC {
        return Err(format!("{} has invalid LST1 magic", path.display()));
    }
    let version = read_u32(&header, 4, "LST1 version")?;
    if version != LST1_VERSION {
        return Err(format!("LST1 unsupported version {version}"));
    }
    let count = usize::try_from(read_u32(&header, 8, "LST1 count")?)
        .map_err(|_| "LST1 count does not fit usize".to_owned())?;
    let table_offset = usize::try_from(read_u32(&header, 12, "LST1 table offset")?)
        .map_err(|_| "LST1 table offset does not fit usize".to_owned())?;
    let data_offset = usize::try_from(read_u32(&header, 16, "LST1 data offset")?)
        .map_err(|_| "LST1 data offset does not fit usize".to_owned())?;
    if table_offset != LST1_HEADER_SIZE {
        return Err(format!("LST1 table offset is {table_offset}, expected {LST1_HEADER_SIZE}"));
    }
    if count > 65_536 {
        return Err(format!("LST1 texture count {count} exceeds runtime limit 65536"));
    }
    let table_end = table_offset.checked_add(count.checked_mul(LST1_ENTRY_SIZE)
        .ok_or_else(|| "LST1 row table size overflow".to_owned())?)
        .ok_or_else(|| "LST1 row table end overflow".to_owned())?;
    if table_end > data_offset || data_offset as u64 > file_len || data_offset & 3 != 0 {
        return Err("LST1 table/data offsets are invalid".to_owned());
    }

    let mut textures = Vec::with_capacity(count);
    let mut payload_end = data_offset as u64;
    for index in 0..count {
        let row_offset = table_offset + index * LST1_ENTRY_SIZE;
        file.seek(SeekFrom::Start(row_offset as u64))
            .map_err(|error| format!("seeking LST1 row #{index}: {error}"))?;
        let mut row = [0u8; LST1_ENTRY_SIZE];
        file.read_exact(&mut row)
            .map_err(|error| format!("reading LST1 row #{index}: {error}"))?;
        let path_offset = u64::from(read_u32(&row, 0, "LST1 path offset")?);
        let path_len = usize::try_from(read_u32(&row, 4, "LST1 path length")?)
            .map_err(|_| format!("LST1 row #{index} path length overflow"))?;
        let width = read_u32(&row, 8, "LST1 width")?;
        let height = read_u32(&row, 12, "LST1 height")?;
        let pixel_offset = u64::from(read_u32(&row, 16, "LST1 pixel offset")?);
        let pixel_len = usize::try_from(read_u32(&row, 20, "LST1 pixel length")?)
            .map_err(|_| format!("LST1 row #{index} pixel length overflow"))?;
        let path_end = path_offset.checked_add(path_len as u64)
            .ok_or_else(|| format!("LST1 row #{index} path range overflow"))?;
        if path_offset < table_end as u64 || path_end > data_offset as u64 || path_len > 65535 {
            return Err(format!("LST1 row #{index} path is outside the string pool"));
        }
        file.seek(SeekFrom::Start(path_offset))
            .map_err(|error| format!("seeking LST1 row #{index} path: {error}"))?;
        let mut path_bytes = vec![0u8; path_len];
        file.read_exact(&mut path_bytes)
            .map_err(|error| format!("reading LST1 row #{index} path: {error}"))?;
        let texture_path = String::from_utf8(path_bytes)
            .map_err(|error| format!("LST1 row #{index} path is not UTF-8: {error}"))?;

        if pixel_len == 0 {
            if width != 0 || height != 0 || pixel_offset != 0 {
                return Err(format!("LST1 row #{index} has malformed missing-texture placeholder"));
            }
        } else {
            if width == 0 || height == 0 || rgba_len(width, height)? != pixel_len {
                return Err(format!("LST1 row #{index} has inconsistent RGBA dimensions/length"));
            }
            if pixel_offset < data_offset as u64 {
                return Err(format!("LST1 row #{index} pixels begin before pixel data"));
            }
            let end = pixel_offset.checked_add(pixel_len as u64)
                .ok_or_else(|| format!("LST1 row #{index} pixel range overflow"))?;
            if end > file_len {
                return Err(format!("LST1 row #{index} pixel range exceeds file"));
            }
            payload_end = payload_end.max(end);
        }
        textures.push(TextureMeta {
            path: texture_path,
            width,
            height,
            pixel_offset,
            pixel_len,
        });
    }
    if payload_end != file_len {
        return Err(format!("LST1 has {} trailing or unreferenced bytes", file_len.saturating_sub(payload_end)));
    }
    Ok(textures)
}

fn normalize_icon_path(filename: &str) -> Option<String> {
    let raw = filename.trim().trim_matches('"').replace('/', "\\");
    let mut components = Vec::new();
    for component in raw.split('\\') {
        match component {
            "" | "." => {}
            ".." => { components.pop(); }
            value => components.push(value.to_ascii_lowercase()),
        }
    }
    let mut path = components.join("\\");
    loop {
        if let Some(rest) = path.strip_prefix("data\\textures\\") {
            path = rest.to_owned();
        } else if let Some(rest) = path.strip_prefix("textures\\") {
            path = rest.to_owned();
        } else if let Some(rest) = path.strip_prefix("data\\") {
            path = rest.to_owned();
        } else {
            break;
        }
    }
    if path.is_empty() { None } else { Some(format!("textures\\{path}")) }
}

fn location_matches(location: &Location, cell_name: &str) -> bool {
    match location.kind {
        LOCATION_CELL => location.name.eq_ignore_ascii_case(cell_name),
        LOCATION_WORLDSPACE => {
            let wanted = location.name.to_ascii_lowercase();
            let actual = cell_name.to_ascii_lowercase();
            if let Some(prefix) = wanted.strip_suffix('*') {
                actual.starts_with(prefix)
            } else {
                actual == wanted
            }
        }
        _ => false,
    }
}

fn select_screen(screens: &[Screen], cell_name: &str) -> Option<usize> {
    screens.iter().position(|screen| {
        screen.locations.iter().any(|location| location_matches(location, cell_name))
    }).or_else(|| {
        screens.iter().position(|screen| {
            screen.locations.iter().any(|location| location.kind == LOCATION_ANY)
        })
    })
}

impl LoadScreenRuntime {
    /// Load both baked indexes from `<ui_dir>`; image pixels stay on disk.
    pub fn load(ui_dir: &Path) -> Result<Self, String> {
        let screen_file = ui_dir.join("loadscreens.bin");
        let screen_bytes = fs::read(&screen_file)
            .map_err(|error| format!("reading {}: {error}", screen_file.display()))?;
        let screens = decode_lsc1(&screen_bytes)
            .map_err(|error| format!("decoding {}: {error}", screen_file.display()))?;
        let texture_file = ui_dir.join("loadscreen_textures.bin");
        let textures = read_lst1_index(&texture_file)?;
        Ok(Self { screens, textures, texture_file })
    }
    /// Build the original two candidate passes: matching locations first,
    /// then screens with no locations. Each pass removes a random candidate
    /// until its limit is reached or its candidate pool is empty.
    pub fn select_for_cell(
        &self,
        cell_name: &str,
        tick_seed: u64,
        settings: &LoadScreenSettings,
    ) -> LoadScreenSelection {
        let mut location_candidates = Vec::new();
        let mut generic_candidates = Vec::new();
        for (index, screen) in self.screens.iter().enumerate() {
            if screen.locations.iter().any(|location| location.kind == LOCATION_ANY) {
                generic_candidates.push(index);
            } else if screen.locations.iter().any(|location| location_matches(location, cell_name)) {
                location_candidates.push(index);
            }
        }
        let mut random = SeededIndex::new(tick_seed);
        let mut selected = Vec::with_capacity(settings.max_screens.min(self.screens.len()));
        let location_limit = settings.location_specific_screens.min(settings.max_screens);
        take_random_candidates(
            &mut location_candidates,
            &self.screens,
            &mut selected,
            location_limit,
            &mut random,
        );
        take_random_candidates(
            &mut generic_candidates,
            &self.screens,
            &mut selected,
            settings.max_screens,
            &mut random,
        );
        LoadScreenSelection::new(selected, settings.background_interval_ms)
    }

    /// Prepare the currently selected row; only that row's RGBA payload is
    /// loaded, keeping the complete LST1 image pool on disk.
    pub fn prepare_current(
        &self,
        selection: &LoadScreenSelection,
    ) -> Result<Option<PreparedLoadScreen>, String> {
        match selection.current_screen_index() {
            Some(index) => self.prepare_index(index),
            None => Ok(None),
        }
    }

    /// Compatibility wrapper for callers that need only one selected screen.
    pub fn prepare_for_cell(&self, cell_name: &str) -> Result<Option<PreparedLoadScreen>, String> {
        let settings = LoadScreenSettings::default();
        let selection = self.select_for_cell(cell_name, 1, &settings);
        self.prepare_current(&selection)
    }
    /// Prepare a configured texture path present in the LST1 index.
    /// These INI-driven images are not LSCR records and have no LSC1 row.
    pub fn prepare_texture_path(&self, texture_path: &str) -> Result<Option<PreparedLoadScreen>, String> {
        let Some(normalized) = normalize_icon_path(texture_path) else {
            return Ok(None);
        };
        let Some(texture) = self.textures.iter().find(|item| item.path == normalized) else {
            return Ok(None);
        };
        if texture.pixel_len == 0 {
            return Ok(None);
        }
        if texture.pixel_len > MAX_RUNTIME_RGBA_BYTES {
            return Err(format!(
                "LoadingMenu image {} is {} RGBA bytes; runtime cap is {}",
                texture.path, texture.pixel_len, MAX_RUNTIME_RGBA_BYTES
            ));
        }
        let mut file = File::open(&self.texture_file)
            .map_err(|error| format!("opening {}: {error}", self.texture_file.display()))?;
        file.seek(SeekFrom::Start(texture.pixel_offset))
            .map_err(|error| format!("seeking {} pixels: {error}", texture.path))?;
        let mut rgba = vec![0; texture.pixel_len];
        file.read_exact(&mut rgba)
            .map_err(|error| format!("reading {} pixels: {error}", texture.path))?;
        Ok(Some(PreparedLoadScreen {
            form_id: 0,
            texture_path: texture_path.to_owned(),
            width: texture.width,
            height: texture.height,
            rgba,
            text: String::new(),
        }))
    }
    fn prepare_index(&self, index: usize) -> Result<Option<PreparedLoadScreen>, String> {
        let Some(screen) = self.screens.get(index) else {
            return Ok(None);
        };
        let mut width = 0;
        let mut height = 0;
        let mut rgba = Vec::new();
        if let Some(normalized) = normalize_icon_path(&screen.texture_path) {
            if let Some(texture) = self.textures.iter().find(|item| item.path == normalized) {
                if texture.pixel_len != 0 {
                    if texture.pixel_len > MAX_RUNTIME_RGBA_BYTES {
                        return Err(format!(
                            "LSCR {:08X} ICON {} is {} RGBA bytes; runtime cap is {}",
                            screen.form_id, texture.path, texture.pixel_len, MAX_RUNTIME_RGBA_BYTES
                        ));
                    }
                    let mut file = File::open(&self.texture_file)
                        .map_err(|error| format!("opening {}: {error}", self.texture_file.display()))?;
                    file.seek(SeekFrom::Start(texture.pixel_offset))
                        .map_err(|error| format!("seeking {} pixels: {error}", texture.path))?;
                    rgba.resize(texture.pixel_len, 0);
                    file.read_exact(&mut rgba)
                        .map_err(|error| format!("reading {} pixels: {error}", texture.path))?;
                    width = texture.width;
                    height = texture.height;
                }
            }
        }
        Ok(Some(PreparedLoadScreen {
            form_id: screen.form_id,
            texture_path: screen.texture_path.clone(),
            width,
            height,
            rgba,
            text: screen.text.clone(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn candidate_test_screen(form_id: u32, locations: Vec<Location>) -> Screen {
        Screen {
            form_id,
            texture_path: String::new(),
            text: String::new(),
            locations,
            record_flags: 0,
            wmi1_form_id: 0,
            screen_type: 0,
        }
    }
    fn candidate_test_runtime() -> LoadScreenRuntime {
        LoadScreenRuntime {
            screens: vec![
                candidate_test_screen(0x101, vec![Location { kind: LOCATION_CELL, name: "WastelandNV_10_-4".to_owned() }]),
                candidate_test_screen(0x102, vec![Location { kind: LOCATION_WORLDSPACE, name: "WastelandNV_*".to_owned() }]),
                candidate_test_screen(0x202, vec![Location { kind: LOCATION_ANY, name: String::new() }]),
                candidate_test_screen(0x203, vec![Location { kind: LOCATION_ANY, name: String::new() }]),
                candidate_test_screen(0x204, vec![Location { kind: LOCATION_ANY, name: String::new() }]),
            ],
            textures: Vec::new(),
            texture_file: PathBuf::new(),
        }
    }
    #[test]
    fn settings_read_loading_keys_and_keep_fallout_default_ini_defaults() {
        let defaults = LoadScreenSettings::default();
        assert_eq!(defaults.max_screens, 4);
        assert_eq!(defaults.location_specific_screens, 1);
        assert_eq!(defaults.background_interval_ms, 10_000);

        let mut settings = LoadScreenSettings::from_ini_text(
            "[Display]\niMaxScreens=99\n[Loading]\niMaxScreens=3\niNumLocationSpecificScreens=2\nfLoadingBkgdUpdateInterval=1.25\n",
        );
        assert_eq!(settings.max_screens, 3);
        assert_eq!(settings.location_specific_screens, 2);
        assert_eq!(settings.background_interval_ms, 1_250);
        settings.apply_ini_overrides("[Loading]\niMaxScreens=5\n");
        assert_eq!(settings.max_screens, 5);
        assert_eq!(settings.location_specific_screens, 2);
    }
    #[test]
    fn main_menu_background_uses_native_initial_slot_and_fifth_main_image() {
        let defaults = "[General]\nSMainMenuMovieIntro=\n[Loading]\nsWelcomeScreen1=legal\nsWelcomeScreen2=bethsoft\nsWelcomeScreen3=bgs\nsWelcomeScreen4=welcome4\nsMainMenuBackground=main_background\n";
        let mut settings = MainMenuBackgroundSettings::from_ini_text(defaults);
        assert_eq!(settings.initial_screen_path().as_deref(), Some("Interface\\Loading\\legal.dds"));
        assert_eq!(settings.texture_paths(), vec![
            "Interface\\Loading\\legal.dds",
            "Interface\\Loading\\bethsoft.dds",
            "Interface\\Loading\\bgs.dds",
            "Interface\\Loading\\welcome4.dds",
            "Interface\\Main\\main_background.dds",
        ]);
        settings.apply_ini_overrides("[General]\nSMainMenuMovieIntro=Intro.bik\n[Loading]\nsWelcomeScreen4=override4\n");
        assert_eq!(settings.initial_screen_path().as_deref(), Some("Interface\\Loading\\override4.dds"));
        assert_eq!(
            MainMenuBackgroundSettings::default().main_menu_background_path().as_deref(),
            Some("Interface\\Main\\main_background.dds")
        );
    }
    #[test]
    fn builds_location_candidates_before_generic_candidates_and_obeys_limits() {
        let runtime = candidate_test_runtime();
        let settings = LoadScreenSettings { location_specific_screens: 2, ..LoadScreenSettings::default() };
        let selection = runtime.select_for_cell("WastelandNV_10_-4", 1, &settings);
        let selected_form_ids: Vec<u32> = selection.screen_indices.iter()
            .map(|&index| runtime.screens[index].form_id)
            .collect();
        assert_eq!(selected_form_ids.len(), 4);
        assert_eq!(selected_form_ids.iter().filter(|id| **id == 0x101 || **id == 0x102).count(), 2);
        assert_eq!(selected_form_ids.iter().filter(|id| **id >= 0x200).count(), 2);
        assert!(selected_form_ids[..2].iter().all(|id| *id == 0x101 || *id == 0x102));
        assert!(selected_form_ids[2..].iter().all(|id| *id >= 0x200));
    }
    #[test]
    fn default_limit_selects_one_location_screen_then_three_generic_screens() {
        let runtime = candidate_test_runtime();
        let selection = runtime.select_for_cell(
            "WastelandNV_10_-4",
            0x1234_5678,
            &LoadScreenSettings::default(),
        );
        let selected_form_ids: Vec<u32> = selection.screen_indices.iter()
            .map(|&index| runtime.screens[index].form_id)
            .collect();
        assert_eq!(selected_form_ids.len(), 4);
        assert!(selected_form_ids[0] == 0x101 || selected_form_ids[0] == 0x102);
        assert!(selected_form_ids[1..].iter().all(|id| *id >= 0x200));
    }
    #[test]
    fn fixed_tick_seed_produces_a_repeatable_candidate_sequence() {
        let runtime = candidate_test_runtime();
        let settings = LoadScreenSettings::default();
        let a = runtime.select_for_cell("WastelandNV_10_-4", 0x1234_5678, &settings);
        let b = runtime.select_for_cell("WastelandNV_10_-4", 0x1234_5678, &settings);
        assert_eq!(a.screen_indices, b.screen_indices);
        assert_eq!(a.current_screen_index(), b.current_screen_index());
    }
    #[test]
    fn advances_through_selected_screens_at_interval_and_wraps() {
        let mut selection = LoadScreenSelection::new(vec![4, 7, 9], 10_000);
        assert_eq!(selection.current_screen_index(), Some(4));
        assert!(!selection.advance_if_due(9_999));
        assert!(selection.advance_if_due(10_000));
        assert_eq!(selection.current_screen_index(), Some(7));
        assert!(!selection.advance_if_due(19_999));
        assert!(selection.advance_if_due(20_000));
        assert_eq!(selection.current_screen_index(), Some(9));
        assert!(selection.advance_if_due(30_000));
        assert_eq!(selection.current_screen_index(), Some(4));
    }
    fn push_string(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&(value.len() as u16).to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    }

    fn lsc1_bytes() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"LSC1");
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&0x0100_1234u32.to_le_bytes());
        push_string(&mut out, "Textures\\LoadScreens\\Goodsprings.dds");
        push_string(&mut out, "A realistic test description with a second line.\nSecond line.");
        out.extend_from_slice(&2u16.to_le_bytes());
        out.push(LOCATION_CELL);
        push_string(&mut out, "GSDocMitchellHouse");
        out.push(LOCATION_WORLDSPACE);
        push_string(&mut out, "WastelandNV_*");
        out.extend_from_slice(&0x0000_0400u32.to_le_bytes());
        out.extend_from_slice(&0x0100_5678u32.to_le_bytes());
        out.extend_from_slice(&3u32.to_le_bytes());
        out
    }

    fn lst1_test_file() -> (PathBuf, Vec<u8>) {
        let first_path = b"textures\\loadscreens\\goodsprings.dds";
        let second_path = b"textures\\loadscreens\\missing.dds";
        let table_end = LST1_HEADER_SIZE + 2 * LST1_ENTRY_SIZE;
        let strings_end = table_end + first_path.len() + second_path.len();
        let data_offset = (strings_end + 3) & !3;
        let pixels = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"LST1");
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&(LST1_HEADER_SIZE as u32).to_le_bytes());
        bytes.extend_from_slice(&(data_offset as u32).to_le_bytes());
        let first_path_offset = table_end as u32;
        let second_path_offset = (table_end + first_path.len()) as u32;
        for value in [
            first_path_offset,
            first_path.len() as u32,
            2,
            1,
            data_offset as u32,
            pixels.len() as u32,
            second_path_offset,
            second_path.len() as u32,
            0,
            0,
            0,
            0,
        ] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(first_path);
        bytes.extend_from_slice(second_path);
        bytes.resize(data_offset, 0);
        bytes.extend_from_slice(&pixels);
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("fnv-vita-lst1-{}-{nonce}.bin", std::process::id()));
        (path, bytes)
    }

    #[test]
    fn reads_realistic_lsc1_row_and_preserves_flags_type_and_locations() {
        let screens = decode_lsc1(&lsc1_bytes()).unwrap();
        assert_eq!(screens.len(), 1);
        let row = &screens[0];
        assert_eq!(row.form_id, 0x0100_1234);
        assert_eq!(row.record_flags, 0x400);
        assert_eq!(row.wmi1_form_id, 0x0100_5678);
        assert_eq!(row.screen_type, 3);
        assert_eq!(row.locations.len(), 2);
        assert_eq!(row.text, "A realistic test description with a second line.\nSecond line.");
    }

    #[test]
    fn picks_exact_destination_before_worldspace_or_generic_and_uses_generic_fallback() {
        let screens = decode_lsc1(&lsc1_bytes()).unwrap();
        assert_eq!(select_screen(&screens, "GSDocMitchellHouse"), Some(0));
        assert_eq!(select_screen(&screens, "WastelandNV_10_-4"), Some(0));
        let mut generic = screens.clone();
        generic[0].locations = vec![Location { kind: LOCATION_ANY, name: String::new() }];
        assert_eq!(select_screen(&generic, "UnmappedCell"), Some(0));
        assert_eq!(select_screen(&[], "UnmappedCell"), None);
    }

    #[test]
    fn indexes_lstr_rows_with_pixels_and_missing_placeholder() {
        let (path, bytes) = lst1_test_file();
        fs::write(&path, &bytes).unwrap();
        let result = read_lst1_index(&path).unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].width, 2);
        assert_eq!(result[0].height, 1);
        assert_eq!(result[0].pixel_len, 8);
        assert_eq!(result[1].pixel_len, 0);
        assert_eq!(result[1].width, 0);
        let mut file = File::open(&path).unwrap();
        file.seek(SeekFrom::Start(result[0].pixel_offset)).unwrap();
        let mut pixels = vec![0; result[0].pixel_len];
        file.read_exact(&mut pixels).unwrap();
        assert_eq!(pixels, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn prepares_selected_screen_and_reads_only_its_matching_icon() {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("fnv-vita-loadscreen-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("loadscreens.bin"), lsc1_bytes()).unwrap();
        let (_, texture_bytes) = lst1_test_file();
        fs::write(dir.join("loadscreen_textures.bin"), texture_bytes).unwrap();

        let runtime = LoadScreenRuntime::load(&dir).unwrap();
        let selected = runtime.prepare_for_cell("GSDocMitchellHouse").unwrap().unwrap();
        assert_eq!(selected.form_id, 0x0100_1234);
        assert_eq!(selected.width, 2);
        assert_eq!(selected.height, 1);
        assert_eq!(selected.rgba, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(selected.text.starts_with("A realistic test description"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_truncated_indexes_and_bad_icon_metadata() {
        let (path, mut bytes) = lst1_test_file();
        bytes.truncate(19);
        fs::write(&path, &bytes).unwrap();
        assert!(read_lst1_index(&path).is_err());
        fs::remove_file(&path).unwrap();

        let mut malformed = lsc1_bytes();
        // First location kind follows fixed row fields and two u16 strings.
        let location_kind_offset = 12 + 4 + 2 + "Textures\\LoadScreens\\Goodsprings.dds".len()
            + 2 + "A realistic test description with a second line.\nSecond line.".len() + 2;
        malformed[location_kind_offset] = 9;
        assert!(decode_lsc1(&malformed).unwrap_err().contains("unknown location kind"));
    }

    #[test]
    fn normalizes_paths_like_the_texture_baker() {
        assert_eq!(
            normalize_icon_path("Data\\Textures\\Interface\\LoadScreens\\Test.DDS"),
            Some("textures\\interface\\loadscreens\\test.dds".to_owned())
        );
        assert_eq!(
            normalize_icon_path("Interface\\Main\\main_background.dds"),
            Some("textures\\interface\\main\\main_background.dds".to_owned())
        );
    }
}
