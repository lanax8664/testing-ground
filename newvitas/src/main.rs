//! New Vitas boot test (Rust): memory budget (DMR), cores (CapUnlocker), vitaGL at a locked
//! 30 FPS, structured logs, and a first run of NVForever's BSA reader on the Vita.

mod audio;
mod config;
mod cpu;
mod formats;
mod gameachievements;
mod gamequestevents;
mod trophies;
mod gamelayer;
mod blastfx;
mod gamecrime;
mod gamedisarm;
mod gametalk;
mod gameai;
mod gameitems;
mod gamehotkeys;
mod gameterm;
mod gamebarter;
mod gamecraft;
mod gamehud;
mod gamerepair;
mod gamestatus;
mod gamegeneral;
mod gamewheel;
mod gamesteal;
mod gamemods;
mod gamecasino;
mod gamecaravan;
mod gameidles;
mod gameobjects;
mod gameact;
mod gamegore;
mod gamedestruct;
mod gamemines;
mod gamespawns;
mod gameoutfits;
mod gametapes;
mod rain;
mod gamelips;
mod gameloot;
mod gamecombat;
mod gamechargen;
mod imods;
mod input;
mod intro;
mod ime;
mod gfx;
mod jobs;
#[macro_use]
mod log;
mod mem;
mod sys;
mod world;

use config::MIB;

/// newlib heap that backs Rust's allocator; the rest of the budget is managed explicitly.
#[used]
#[no_mangle]
pub static _newlib_heap_size_user: u32 = config::NEWLIB_HEAP;

/// Main-thread stack size read by `vita-elf-create` (`SceSize`, `.rodata`): 2 MiB instead of
/// the Vita OS's 256 KiB default.
#[used]
#[no_mangle]
pub static sceUserMainThreadStackSize: u32 = config::MAIN_STACK_SIZE;

pub fn now_us() -> u64 {
    unsafe { sys::sceKernelGetProcessTimeWide() }
}

#[derive(Default)]
struct FrameStats {
    frames: u32,
    late: u32,
    interval_sum: u64,
    interval_max: u64,
    cpu_sum: u64,
    cpu_max: u64,
    /// Last frame's draw calls and triangles (0 with the placeholder).
    draws: u32,
    tris: u64,
}

impl FrameStats {
    fn add(&mut self, interval: u64, cpu: u64) {
        self.frames += 1;
        self.interval_sum += interval;
        self.cpu_sum += cpu;
        self.interval_max = self.interval_max.max(interval);
        self.cpu_max = self.cpu_max.max(cpu);
        if interval as f32 > config::FRAME_BUDGET_MS * 1200.0 {
            self.late += 1; // more than 120% of 33.3 ms
        }
    }

    fn flush(&mut self) {
        if self.frames == 0 {
            return;
        }
        let fps = 1e6 * self.frames as f32 / self.interval_sum as f32;
        let cpu_avg = self.cpu_sum as f32 / 1000.0 / self.frames as f32;
        let cpu_max = self.cpu_max as f32 / 1000.0;
        let worst = self.interval_max as f32 / 1000.0;
        let scene = if self.draws > 0 { format!(" | {} draws, {}k tris", self.draws, self.tris / 1000) } else { String::new() };
        // As scePower reports them: PSVshell's overclock does not show here (observed: 333/111
        // read while the frame rate clearly rose with the overclock on).
        let (arm, xbar) = unsafe { (sys::scePowerGetArmClockFrequency(), sys::scePowerGetGpuXbarClockFrequency()) };
        let scene = format!("{scene} | scePower CPU {arm} MHz, xbar {xbar} MHz");
        let load: String = jobs::sample_load()
            .iter()
            .enumerate()
            .map(|(c, l)| match l {
                Some(p) => format!(" c{c}={p:.0}%"),
                None => format!(" c{c}=off"),
            })
            .collect();
        // A single late frame in a 2 s window (scheduler noise, a log write) is not a bottleneck:
        // tag only when more than 5% of the frames were late.
        if self.late * 20 <= self.frames {
            info!(
                "FRAME {fps:.1} FPS (target {}) | main-thread CPU avg {cpu_avg:.1} max {cpu_max:.1} ms | worst frame {worst:.1} ms{scene} | load{load}",
                config::TARGET_FPS
            );
        } else if cpu_max > config::FRAME_BUDGET_MS * 0.9 {
            perf!(CpuBound, "FRAME {fps:.1} FPS, {}/{} frames late | main thread {cpu_max:.1} ms max of {:.1} ms{scene} | load{load}",
                self.late, self.frames, config::FRAME_BUDGET_MS);
        } else {
            perf!(GpuBound, "FRAME {fps:.1} FPS, {}/{} frames late while the main thread peaked at {cpu_max:.1} ms: GPU or display wait (probable){scene} | load{load}",
                self.late, self.frames);
        }
        *self = FrameStats::default();
    }
}

fn main() {
    log::init(config::DATA_DIR, config::LOG_FILE);
    info!("New Vitas boot test (Rust), target {} FPS", config::TARGET_FPS);
    // Why a run ends, kept: a panic's message and place (with its thread) in the log.
    std::panic::set_hook(Box::new(|p| {
        let at = p.location().map_or(String::new(), |l| format!(" at {}:{}", l.file(), l.line()));
        let what = p.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        log::panicked(&format!("{what}{at} (thread {thread})"));
    }));
    info!("Build: {} (install this VPK to run it)", env!("NVV_BUILD"));
    // NVForever's game layer is linked in (brought to the Vita): its build hook is unset.
    info!("Game layer: NVForever fnv-game linked (build hook set: {})", fnv_game::data::BUILD_LAP_HOOK.get().is_some());
    cpu::pin_current_thread(0);
    // The game the cooked data is for (@GP02): New Vegas, or Fallout 3 when the cook says so.
    info!("Game: {:?} (cooked data {})", { config::cooked_dir(); nvv_cooked::game_profile::current() }, config::cooked_dir());

    // 1. Memory budget.
    let start = mem::query_free();
    info!(
        "Free at start: RAM {:.1} MiB, CDRAM {:.1} MiB, phycont {:.1} MiB",
        start.user as f32 / MIB as f32,
        start.cdram as f32 / MIB as f32,
        start.phycont as f32 / MIB as f32
    );
    mem::grow_budget();

    // 2. Clocks and cores.
    cpu::report_clocks();
    let core3 = cpu::probe_core3();

    // 3. GPU.
    let Some(gfx) = gfx::init() else {
        log::write(log::Tag::Error, format_args!("Graphics unavailable: exiting"));
        log::shutdown();
        unsafe { sys::sceKernelExitProcess(1) };
        return;
    };
    trophies::start();

    // 4. Asset arena from what is left of main RAM.
    let after_gl = mem::query_free();
    let arena = if config::ARENA {
        mem::Arena::reserve(after_gl.user.saturating_sub(config::ARENA_MARGIN))
    } else {
        info!("Arena: not reserved (nothing used it); the heap has {} MiB", config::NEWLIB_HEAP / config::MIB);
        None
    };
    let arena_size = arena.as_ref().map_or(0, |a| a.size);

    // 5. Workers, then the first real work: NVForever's BSA reader on the game's archives.
    jobs::init(core3);
    if config::BOOT_SELFTESTS {
        jobs::check_spread();
        formats::check_archives();
        formats::check_esm();
    }
    // The texture pack (`nvv-texpak`): a cell's textures read from a few open files.
    match nvv_cooked::texpak::pack(std::path::Path::new(config::cooked_dir())) {
        Some(p) => info!("Textures: the pack indexes {} textures in {} parts", p.len(), p.parts()),
        None => info!("Textures: no pack, textures.idx (loose files only)"),
    }
    let mut world = world::load();
    mem::report("boot", arena_size, gfx.ram_pool, gfx.vram_pool);

    // Booted: the log's lines go to its writer thread again, its boot watch stops.
    log::booted();
    // 6. Frame loop. START quits.
    unsafe { sys::sceCtrlSetSamplingMode(sys::SCE_CTRL_MODE_ANALOG_WIDE) };
    // The front touch screen (the Pip-Boy's buttons and screen, grabbing things), the rear
    // touch pad (V.A.T.S.) and the motion sensor (fine aiming down the sights), behind
    // `input`'s safe types.
    let front = input::TouchPanel::front();
    let rear = input::TouchPanel::back();
    let motion = input::Motion::start();
    let mut ds4 = input::Ds4::default();
    let mut autoinput = input::AutoInput::load();
    let mut recorder = input::Recorder::start();
    let mut touching = false;
    // A finger on the rear pad since when (µs) and where it went down: a tap is a short
    // touch that hardly moved (the fingers holding the Vita rest on the pad: V.A.T.S. came
    // and went with them, observed 2026-11-28).
    let mut back_since: Option<(u64, f32, f32)> = None;
    let mut back_moved = 0f32;
    let mut stats = FrameStats::default();
    let mut last_start = now_us();
    let mut frame: u32 = 1;
    loop {
        let start = now_us();
        let interval = start - last_start;
        last_start = start;

        let mut pad = sys::SceCtrlData::default();
        unsafe { sys::sceCtrlPeekBufferPositive(0, &mut pad, 1) };
        // Settings > Controls > DualShock 4 Controller: the external pads too, and the
        // buttons the Vita lacks (`input::Ds4`).
        let ds4_on = world.as_ref().is_some_and(|w| w.ds4_on());
        let extra = ds4.read(&mut pad, ds4_on);
        if pad.buttons & sys::SCE_CTRL_INTERCEPTED != 0 {
            pad.buttons = 0;
            pad.lx = 128;
            pad.ly = 128;
            pad.rx = 128;
            pad.ry = 128;
        }
        if let Some(r) = recorder.as_mut() {
            r.frame(&pad, now_us());
        }
        if let Some(a) = autoinput.as_mut() {
            a.apply(&mut pad, now_us());
        }
        let quit = world.as_ref().is_some_and(|w| w.quit_requested());
        // START is the game's pause menu (`World::pause_frame`); QUIT there ends the run.
        if quit {
            // Saved only once a game is under way (not from the main menu).
            if let Some(w) = world.as_ref().filter(|w| !w.in_menu()) {
                w.save_now();
            }
            break;
        }

        // A tap: a finger down this frame that was not down the last (front panel 1920 × 1088
        // [documented: VitaSDK], halved to the screen's points).
        let touch_data = front.read();
        let down = touch_data.count > 0;
        let first = touch_data.screen(0);
        let tap = first.filter(|_| !touching);
        touching = down;
        let back = rear.read();
        // One finger only (a palm on the pad is several).
        let back_down = back.count == 1;
        let mut back_tap = false;
        match (back_down, back_since) {
            (true, None) => {
                back_since = Some((now_us(), back.raw[0].0, back.raw[0].1));
                back_moved = 0.0;
            }
            (true, Some((_, x0, y0))) => {
                back_moved = back_moved.max((back.raw[0].0 - x0).hypot(back.raw[0].1 - y0));
            }
            (false, Some((t0, _, _))) => {
                back_tap = now_us() - t0 < 300_000 && back_moved < 80.0;
                back_since = None;
            }
            (false, None) => {}
        }
        // The DualShock's R1 enters V.A.T.S. as the rear pad's tap does.
        back_tap |= extra.pressed & input::DS4_R1 != 0;
        match world.as_mut() {
            Some(w) => {
                let dt = (interval as f32 / 1e6).min(0.1);
                w.ds4_pressed = extra.pressed;
                w.touch_held = first;
                w.touch_fingers = [touch_data.screen(0), touch_data.screen(1)];
                w.back_held = back_down;
                w.gyro_rate = motion.angular_velocity();
                let f = w.frame(&pad, tap, back_tap, dt);
                w.note_frame(now_us() - start);
                stats.draws = f.draws;
                stats.tris = f.triangles;
                if frame % config::STATS_EVERY_FRAMES == 0 {
                    if let Some(line) = w.stream_report() {
                        info!("{line}");
                    }
                    info!("{}", w.profile_report());
                }
            }
            None => gfx::draw_placeholder(frame),
        }
        let cpu = now_us() - start;
        jobs::add_main_busy(cpu);
        gfx::present();

        if frame > 1 {
            stats.add(interval, cpu);
        }
        if frame % config::STATS_EVERY_FRAMES == 0 {
            stats.flush();
        }
        if frame % config::MEM_REPORT_EVERY_FRAMES == 0 {
            mem::report("loop", arena_size, gfx.ram_pool, gfx.vram_pool);
        }
        frame = frame.wrapping_add(1);
    }

    info!("START pressed: shutting down");
    drop(motion);
    mem::report("exit", arena_size, gfx.ram_pool, gfx.vram_pool);
    drop(arena);
    log::shutdown();
    unsafe { sys::sceKernelExitProcess(0) };
}
