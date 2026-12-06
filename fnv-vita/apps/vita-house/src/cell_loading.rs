//! c-267: moved from main.rs in the cleanup pass (no behaviour change).
#![allow(unused_imports)]
use super::*;
std::thread_local! {
    static INTERIOR_CELL_BUFFER: std::cell::RefCell<cells::stream::InteriorCellBuffer> =
        std::cell::RefCell::new(cells::stream::InteriorCellBuffer::new(3));
}

fn take_cached_interior(name: &str) -> Option<Cell> {
    if ext_world(name).is_some() {
        return None;
    }
    INTERIOR_CELL_BUFFER.with(|buffer| buffer.borrow_mut().take(name))
}

fn set_active_interior(gl: &mut VitaGl, name: &str) {
    let active = if ext_world(name).is_some() { None } else { Some(name) };
    let evicted = INTERIOR_CELL_BUFFER.with(|buffer| buffer.borrow_mut().set_active(active));
    if let Some(cell) = evicted {
        log_line(&format!("interior buffer: evict {} (capacity=3 MRU)", cell.name));
        cells::delete_cell_gl(gl, cell);
    }
}

fn cache_departing_cell(gl: &mut VitaGl, cell: Cell) {
    let name = cell.name.clone();
    if ext_world(&name).is_some() {
        cells::unload_cell(gl, cell);
        return;
    }
    let evicted = INTERIOR_CELL_BUFFER.with(|buffer| buffer.borrow_mut().insert(cell));
    if let Some(old) = evicted {
        log_line(&format!("interior buffer: evict {} (capacity=3 MRU)", old.name));
        cells::delete_cell_gl(gl, old);
    }
    log_line(&format!("interior buffer: retained {name}"));
}


/// SQUARE cycles through these (all present on the card); doors travel only to packs that exist.
pub(crate) const CELL_CYCLE: [&str; 4] = ["GSDocMitchellHouse", "GSGeneralStore", "GSProspectorSaloonInterior", "WastelandNV_-18_0"];
/// v12: exteriors (pack name "WastelandNV_<gx>_<gy>") get a sky clear colour; interiors a dark one
pub(crate) fn set_clear_for(name: &str) {
    let c = if ext_world(name).is_some() { [0.55, 0.68, 0.85] } else { [0.15, 0.15, 0.2] };
    unsafe { glClearColor(c[0], c[1], c[2], 1.0) }
}

pub(crate) struct VitaGl;
impl VitaGl {
    pub(crate) fn tex_params() {
        unsafe {
            // level 0 only (v5: per-level compressed uploads corrupted vitaGL's heap) → no mip filter
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_REPEAT);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_REPEAT);
        }
    }
    pub(crate) fn err(what: &str) -> Result<(), String> {
        let e = unsafe { glGetError() };
        if e != 0 { Err(format!("{what}: glGetError={e:#x}")) } else { Ok(()) }
    }
}
impl Gl for VitaGl {
    fn gen_texture(&mut self) -> u32 { let mut id = 0; unsafe { glGenTextures(1, &mut id) }; id }
    fn delete_texture(&mut self, id: u32) { unsafe { glDeleteTextures(1, &id) } }
    fn upload_dxt_level0(&mut self, id: u32, fourcc: [u8; 4], w: u32, h: u32, data: &[u8]) -> Result<(), String> {
        let fmt = match &fourcc {
            b"DXT1" => GL_COMPRESSED_RGBA_S3TC_DXT1_EXT,
            b"DXT3" => GL_COMPRESSED_RGBA_S3TC_DXT3_EXT,
            b"DXT5" => GL_COMPRESSED_RGBA_S3TC_DXT5_EXT,
            _ => return Err(format!("texture {id}: unsupported fourcc {fourcc:?}")),
        };
        unsafe {
            count_gl_bind_texture();
            glBindTexture(GL_TEXTURE_2D, id);
            Self::tex_params();
            glCompressedTexImage2D(GL_TEXTURE_2D, 0, fmt, w as c_int, h as c_int, 0, data.len() as c_int, data.as_ptr() as *const c_void);
        }
        Self::err("dxt upload")
    }
    fn upload_rgba(&mut self, id: u32, w: u32, h: u32, data: &[u8]) -> Result<(), String> {
        if data.len() < (w * h * 4) as usize { return Err(format!("texture {id}: short RGBA data")); }
        unsafe {
            count_gl_bind_texture();
            glBindTexture(GL_TEXTURE_2D, id);
            Self::tex_params();
            glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA as c_int, w as c_int, h as c_int, 0, GL_RGBA, GL_UNSIGNED_BYTE, data.as_ptr() as *const c_void);
        }
        Self::err("rgba upload")
    }
    fn gen_buffer(&mut self) -> u32 { let mut id = 0; unsafe { glGenBuffers(1, &mut id) }; id }
    fn delete_buffer(&mut self, id: u32) { unsafe { glDeleteBuffers(1, &id) } }
    fn buffer_data(&mut self, target_is_index: bool, id: u32, bytes: &[u8]) {
        let t = if target_is_index { GL_ELEMENT_ARRAY_BUFFER } else { GL_ARRAY_BUFFER };
        unsafe {
            glBindBuffer(t, id);
            glBufferData(t, bytes.len() as isize, bytes.as_ptr() as *const c_void, GL_STATIC_DRAW);
            glBindBuffer(t, 0);
        }
    }
    fn present_blank_frame(&mut self) {
        unsafe {
            glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
            vglSwapBuffers(0);
        }
    }
}

/// Load a cell, logging timing and free memory around it. None = failed (already rolled back by cells).
pub(crate) fn load_timed(gl: &mut VitaGl, name: &str) -> Option<(Cell, cells::timing::CellLoadTimings, Duration)> {
    load_timed_with_progress(gl, name, &mut || {})
}
pub(crate) fn load_timed_with_progress(
    gl: &mut VitaGl,
    name: &str,
    progress: &mut dyn FnMut(),
) -> Option<(Cell, cells::timing::CellLoadTimings, Duration)> {
    log_free_mem(&format!("before load {name}"));
    let timer = cells::timing::StepTimer::start();
    let mut timings = cells::timing::CellLoadTimings::default();
    let result = cells::load_cell_timed(
        gl,
        DATA_DIR,
        name,
        &mut |message: &str| {
            log_line(message);
            progress();
        },
        &mut timings,
    );
    let elapsed = timer.elapsed();
    let decode = timings.parse + timings.physics + timings.actors + timings.sidecars;
    let upload = timings.gl_rgba + timings.gl_dxt + timings.gl_mesh;
    log_line(&format!(
        "cell phases {name}: read={}ms decode={}ms upload={}ms audio={}ms total={}ms",
        timings.file_read.as_millis(),
        decode.as_millis(),
        upload.as_millis(),
        timings.audio.as_millis(),
        elapsed.as_millis(),
    ));
    match &result {
        Ok(cell) => log_line(&format!(
            "loaded {name}: {} tex, {} chunks in {} ms",
            cell.textures.len(), cell.chunks.len(), elapsed.as_millis()
        )),
        Err(error) => log_line(&format!("FAIL load {name}: {error}")),
    }
    log_free_mem(&format!("after load {name}"));
    log_heap(&format!("after load {name}"));
    result.ok().map(|cell| (cell, timings, elapsed))
}
pub(crate) fn load(gl: &mut VitaGl, name: &str) -> Option<Cell> {
    if let Some(cell) = take_cached_interior(name) {
        set_active_interior(gl, name);
        log_line(&format!("interior buffer: hit {name} (read=0ms decode=0ms upload=0ms)"));
        return Some(cell);
    }
    let cell = load_timed(gl, name).map(|(cell, _, _)| cell)?;
    set_active_interior(gl, name);
    Some(cell)
}
pub(crate) fn switch_with_loading_screen<F: FnMut()>(
    gl: &mut VitaGl,
    cell: Cell,
    name: &str,
    show: &mut F,
) -> Option<(Cell, cells::timing::CellLoadTimings, Duration, Duration)> {
    if cell.name == name {
        set_active_interior(gl, name);
        return Some((cell, cells::timing::CellLoadTimings::default(), Duration::ZERO, Duration::ZERO));
    }

    let timer = cells::timing::StepTimer::start();
    let old_name = cell.name.clone();
    cache_departing_cell(gl, cell);
    let unload_elapsed = timer.elapsed();
    log_line(&format!("transition release {old_name}: {} ms", unload_elapsed.as_millis()));
    log_free_mem(&format!("after transition release {old_name}"));
    log_heap(&format!("after transition release {old_name}"));

    // Present once before either restoring a resident cell or beginning the
    // synchronous read/decode/GPU upload path.
    show();

    if let Some(cached) = take_cached_interior(name) {
        set_active_interior(gl, name);
        log_line(&format!("interior buffer: hit {name} (read=0ms decode=0ms upload=0ms)"));
        log_line(&format!("cell phases {name}: read=0ms decode=0ms upload=0ms settle=deferred-cache-hit"));
        return Some((
            cached,
            cells::timing::CellLoadTimings::default(),
            unload_elapsed,
            Duration::ZERO,
        ));
    }

    load_timed_with_progress(gl, name, show).map(|(loaded, timings, load_elapsed)| {
        set_active_interior(gl, &loaded.name);
        (loaded, timings, unload_elapsed, load_elapsed)
    })
}

pub(crate) fn wrap_loading_description(renderer: &hud::Hud, text: &str, max_width: f32) -> String {
    let mut output = String::new();
    for source_line in text.lines() {
        let mut line = String::new();
        for word in source_line.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if !line.is_empty() && renderer.text_width(1, &candidate) > max_width {
                if !output.is_empty() { output.push('\n'); }
                output.push_str(&line);
                line.clear();
                line.push_str(word);
            } else {
                line = candidate;
            }
        }
        if !line.is_empty() {
            if !output.is_empty() { output.push('\n'); }
            output.push_str(&line);
        }
    }
    output
}
pub(crate) fn queue_main_menu_background(
    renderer: &mut hud::Hud,
    texture_index: Option<u32>,
    screen: Option<&loadscreen::PreparedLoadScreen>,
    image_ready: bool,
) {
    if !image_ready {
        return;
    }
    let (Some(texture), Some(screen)) = (texture_index, screen) else { return };
    if screen.width == 0 || screen.height == 0 {
        return;
    }
    // The title background covers the complete display; do not letterbox it.
    renderer.quad(&hud::HudQuad {
        texture,
        x: 0.0,
        y: 0.0,
        w: 960.0,
        h: 544.0,
        alpha: 255.0,
        rgb: [255; 3],
    });
}
pub(crate) const LOADING_SPINNER_TEXTURE_PATH: &str = r"Interface\Loading\load_roulette_wheel.dds";
pub(crate) struct LoadingSpinner {
    pub(crate) texture_index: Option<u32>,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) ready: bool,
    pub(crate) draw_logged: bool,
}
pub(crate) fn draw_loading_screen(
    hud_renderer: &mut Option<hud::Hud>,
    texture_index: Option<u32>,
    selected: Option<&loadscreen::PreparedLoadScreen>,
    upload_attempted: &mut bool,
    image_ready: &mut bool,
    spinner: &mut LoadingSpinner,
    rotation_radians: f32,
) {
    let Some(renderer) = hud_renderer.as_mut() else { return };
    if selected.is_none() && !spinner.ready {
        return;
    }
    if let Some(screen) = selected {
        if !*upload_attempted {
            *upload_attempted = true;
            if let Some(texture) = texture_index {
                if screen.width != 0 && screen.height != 0 && !screen.rgba.is_empty() {
                    match renderer.update_dynamic_texture(texture, screen.width, screen.height, &screen.rgba) {
                        Ok(()) => { *image_ready = true; log_line(&format!("loadscreen: drawing LSCR {:08X} ({}x{}, texture slot {texture})", screen.form_id, screen.width, screen.height)); } // c-242 diagnostic
                        Err(error) => log_line(&format!("loadscreen texture upload: {error}")),
                    }
                }
            }
        }
    }
    let size = render_size();
    let screen_w = size.width as f32;
    let screen_h = size.height as f32;
    unsafe {
        glClearColor(0.0, 0.0, 0.0, 1.0);
        glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
    }
    renderer.begin();
    if *image_ready {
        if let (Some(texture), Some(screen)) = (texture_index, selected) {
            if screen.width != 0 && screen.height != 0 {
                let scale = (screen_w / screen.width as f32).min(screen_h / screen.height as f32);
                if scale.is_finite() && scale > 0.0 {
                    let width = screen.width as f32 * scale;
                    let height = screen.height as f32 * scale;
                    renderer.quad(&hud::HudQuad {
                        texture,
                        x: (screen_w - width) * 0.5,
                        y: (screen_h - height) * 0.5,
                        w: width,
                        h: height,
                        alpha: 255.0,
                        rgb: [255; 3],
                    });
                }
            }
        }
    }
    // Queue the wheel after the full-screen LSCR image so the image cannot cover it.
    let mut spinner_drawn = false;
    if spinner.ready {
        if let Some(texture) = spinner.texture_index {
            let max_dimension = spinner.width.max(spinner.height).max(1.0);
            let scale = 48.0 / max_dimension;
            let width = spinner.width * scale;
            let height = spinner.height * scale;
            renderer.quad_rotated(&hud::HudQuad {
                texture,
                x: screen_w - 24.0 - width,
                y: 24.0,
                w: width,
                h: height,
                alpha: 255.0,
                rgb: [255; 3],
            }, rotation_radians);
            spinner_drawn = true;
        }
    }
    if let Some(screen) = selected {
        let description = wrap_loading_description(renderer, &screen.text, screen_w - 80.0);
        if !description.is_empty() {
            let line_height = renderer.line_height(1).max(22.0);
            let line_count = description.lines().count() as f32;
            renderer.text(&hud::HudText {
                font: 1,
                x: 40.0,
                y: (screen_h - 24.0 - line_height * line_count).max(16.0),
                text: &description,
                alpha: 255.0,
                rgb: [255; 3],
                justify: 1,
                scale: 1.0,
            });
        }
    }
    renderer.flush(screen_w, screen_h);
    if spinner_drawn && !spinner.draw_logged {
        log_line(&format!(
            "loadscreen spinner: drew {}x{} texture slot {}",
            spinner.width as u32,
            spinner.height as u32,
            spinner.texture_index.unwrap_or(0),
        ));
        spinner.draw_logged = true;
    }
    unsafe { vglSwapBuffers(0); }
}
/// Owns the selected screen and its upload state for one cell transition.
/// Both door travel and Continue use this same selection/presentation path.
pub(crate) struct CellLoadingScreen {
    pub(crate) started: Instant,
    pub(crate) selection: Option<loadscreen::LoadScreenSelection>,
    pub(crate) current: Option<loadscreen::PreparedLoadScreen>,
    pub(crate) upload_attempted: bool,
    pub(crate) image_ready: bool,
}

impl CellLoadingScreen {
    pub(crate) fn for_cell(
        runtime: Option<&loadscreen::LoadScreenRuntime>,
        cell_name: &str,
        seed: u64,
        settings: &loadscreen::LoadScreenSettings,
    ) -> Self {
        let started = Instant::now();
        let selection = runtime.map(|runtime| runtime.select_for_cell(cell_name, seed, settings));
        let current = match (runtime, selection.as_ref()) {
            (Some(runtime), Some(selection)) => match runtime.prepare_current(selection) {
                Ok(Some(screen)) => {
                    log_line(&format!(
                        "loadscreen: selected LSCR {:08X} for {cell_name} ({}x{})",
                        screen.form_id, screen.width, screen.height
                    ));
                    Some(screen)
                }
                Ok(None) => {
                    log_line(&format!("loadscreen: no location or generic screen for {cell_name}"));
                    None
                }
                Err(error) => {
                    log_line(&format!("loadscreen: {error}"));
                    None
                }
            },
            _ => None,
        };
        Self {
            started,
            selection,
            current,
            upload_attempted: false,
            image_ready: false,
        }
    }

    pub(crate) fn present(
        &mut self,
        runtime: Option<&loadscreen::LoadScreenRuntime>,
        hud_renderer: &mut Option<hud::Hud>,
        texture_index: Option<u32>,
        spinner: &mut LoadingSpinner,
    ) -> bool {
        if let (Some(runtime), Some(selection)) = (runtime, self.selection.as_mut()) {
            let elapsed_ms = self.started.elapsed().as_millis().min(u64::MAX as u128) as u64;
            if selection.advance_if_due(elapsed_ms) {
                self.current = match runtime.prepare_current(selection) {
                    Ok(screen) => screen,
                    Err(error) => {
                        log_line(&format!("loadscreen: {error}"));
                        None
                    }
                };
                self.upload_attempted = false;
                self.image_ready = false;
            }
        }
        let should_present = (self.current.is_some() || spinner.ready) && hud_renderer.is_some();
        let rotation_radians = self.started.elapsed().as_secs_f32() * 4.0;
        draw_loading_screen(
            hud_renderer,
            texture_index,
            self.current.as_ref(),
            &mut self.upload_attempted,
            &mut self.image_ready,
            spinner,
            rotation_radians,
        );
        should_present
    }
}

/// Unload the current cell (deletes GL objects, presents cells::GC_FRAMES blank frames), then load `name`.
pub(crate) fn switch(gl: &mut VitaGl, cell: Cell, name: &str) -> Option<Cell> {
    let t = Instant::now();
    let old = cell.name.clone();
    cells::unload_cell(gl, cell);
    log_line(&format!("unloaded {old} in {} ms", t.elapsed().as_millis()));
    log_free_mem(&format!("after unload {old}"));
    log_heap(&format!("after unload {old}"));
    load(gl, name)
}

/// v20: "WastelandNV_<gx>_<gy>" → (gx, gy); no allocation (called per frame).
/// c-276: any exterior grid cell `<Worldspace>_<x>_<y>` (WastelandNV, FreesideWorld, …).
pub(crate) fn ext_world(name: &str) -> Option<(&str, i32, i32)> {
    let mut parts = name.rsplitn(3, '_');
    let y = parts.next()?.parse().ok()?;
    let x = parts.next()?.parse().ok()?;
    let world = parts.next().filter(|w| !w.is_empty())?;
    Some((world, x, y))
}
pub(crate) fn ext_key(name: &str) -> Option<(i32, i32)> {
    ext_world(name).map(|(_, x, y)| (x, y))
}

pub(crate) fn sync_stream(
    gl: &mut VitaGl,
    stream: &mut Option<cells::stream::ExteriorStreamer>,
    name: &str,
) {
    match ext_world(name) {
        Some((world, x, y)) => {
            if stream.as_ref().is_some_and(|streamer| streamer.world_name() != world) {
                if let Some(mut old) = stream.take() {
                    old.unload_all(gl);
                }
                log_line(&format!("stream: worldspace changed to {world}"));
            }
            let streamer = stream.get_or_insert_with(|| {
                log_line(&format!("stream: start {world} (predictive neighbour ring, worker thread)"));
                cells::stream::ExteriorStreamer::new(
                    DATA_DIR,
                    world,
                    4,
                    Box::new(cells::VpakDecoder),
                )
            });
            streamer.set_exclude(Some((x, y)));
            streamer.set_suspended(false);
            log_line(&format!("stream: active outdoors in {world} at ({x},{y})"));
        }
        None => {
            if let Some(streamer) = stream.as_mut() {
                streamer.set_suspended(true);
                log_line(&format!(
                    "stream: suspended indoors; retaining {} resident exterior cells and GPU objects",
                    streamer.resident_cells().count()
                ));
            }
        }
    }
}

pub(crate) fn loading_hold<F>(
    gl: &mut VitaGl,
    _streamer: &mut cells::stream::ExteriorStreamer,
    _feet: [f32; 3],
    name: &str,
    present: &mut F,
)
where
    F: FnMut() -> bool,
{
    let started = Instant::now();
    unsafe {
        glClearColor(0.05, 0.05, 0.05, 1.0);
    }
    let mut frames = 1u32;
    if !present() {
        unsafe {
            glClear(GL_COLOR_BUFFER_BIT | GL_DEPTH_BUFFER_BIT);
            vglSwapBuffers(0);
        }
    }
    set_clear_for(name);
    log_line(&format!(
        "loading settle: destination={name} ready=true ring=deferred frames={frames} settle={}ms",
        started.elapsed().as_millis(),
    ));
}

/// v23 fog settings, read from `<DATA_DIR>/WastelandNV.fog` (baked by `fnv-bake fog`, editable on the card).
/// The game's clear weather has far = 200 000 (no real fog on PC), so the Vita distances are our own: `vita_far`.
pub(crate) struct FogCfg { pub(crate) near: f32, pub(crate) far: f32, pub(crate) color: [f32; 3], pub(crate) big_radius: f32, pub(crate) big_resist: f32, pub(crate) dark_floor: f32, pub(crate) enabled: bool }

pub(crate) fn load_fog(path: &str) -> FogCfg {
    let mut f = FogCfg { near: 2450.0, far: 7000.0, color: [0.59, 0.66, 0.75], big_radius: 1200.0, big_resist: 0.6, dark_floor: 0.45, enabled: true };
    let Ok(text) = fs::read_to_string(path) else { log_line(&format!("fog: no {path}, defaults")); return f };
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (Some(k), Some(v)) = (it.next(), it.next()) else { continue };
        let x: f32 = v.parse().unwrap_or(f32::NAN);
        if !x.is_finite() { continue; }
        match k {
            "vita_far" => { f.far = x.clamp(1500.0, 20000.0); f.near = f.far * 0.35; }
            "vita_near" => f.near = x.max(0.0),
            "color" => {
                let g: Vec<f32> = line.split_whitespace().skip(1).filter_map(|s| s.parse().ok()).collect();
                if g.len() == 3 { f.color = [g[0], g[1], g[2]]; }
            }
            "big_chunk_radius" => f.big_radius = x,
            "big_chunk_resist" => f.big_resist = x.clamp(0.1, 1.0),
            "dark_floor" => f.dark_floor = x.clamp(0.0, 1.0),
            "enabled" => f.enabled = x != 0.0,
            _ => {}
        }
    }
    f
}

