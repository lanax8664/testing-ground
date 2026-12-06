//! PC preview: renders a block of cells at the Vita's 960x544 into an offscreen framebuffer
//! and writes a PNG. Same renderer and shader as the Vita build (desktop prelude).
//! Usage: preview <Data dir> <nif schema dir> <out.png> <plugin>...
//! Optional env: NVV_CAM="x,y,z" NVV_LOOK="x,y,z" (world units), NVV_RADIUS (cells, default 2),
//! NVV_SKIP_MIPS (default 1).

use glam::{Mat4, Vec3};
use glow::HasContext;
use glutin::config::ConfigTemplateBuilder;
use glutin::context::{ContextApi, ContextAttributesBuilder, GlProfile, Version};
use glutin::display::GetGlDisplay;
use glutin::prelude::*;
use glutin::surface::{SurfaceAttributesBuilder, WindowSurface};
use glutin_winit::DisplayBuilder;
use nvv_render::scene::{Scene, Vfs};
use nvv_render::{Lighting, Renderer};
use raw_window_handle::HasWindowHandle;
use std::ffi::CString;
use std::num::NonZeroU32;
use std::time::Instant;
use winit::event_loop::EventLoop;
use winit::window::Window;

const W: i32 = 960;
const H: i32 = 544;
const WASTELAND_NV: u32 = 0x000D_A726;
const GOODSPRINGS: (i32, i32) = (-18, 0);

fn env_vec(name: &str) -> Option<Vec3> {
    let v: Vec<f32> = std::env::var(name).ok()?.split(',').filter_map(|s| s.trim().parse().ok()).collect();
    (v.len() == 3).then(|| Vec3::new(v[0], v[1], v[2]))
}

#[allow(deprecated)] // EventLoop::create_window: one hidden window, no event loop run
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 5 {
        eprintln!("usage: preview <Data dir> <nif schema dir> <out.png> <plugin>...");
        std::process::exit(2);
    }
    let data = std::path::Path::new(&args[1]);
    let schema_dir = std::path::Path::new(&args[2]);
    let out = &args[3];
    let plugins: Vec<&str> = args[4..].iter().map(|s| s.as_str()).collect();
    let radius: i32 = std::env::var("NVV_RADIUS").ok().and_then(|s| s.parse().ok()).unwrap_or(2);
    let skip_mips: u32 = std::env::var("NVV_SKIP_MIPS").ok().and_then(|s| s.parse().ok()).unwrap_or(1);

    // GL context on a hidden window.
    let event_loop = EventLoop::new().expect("event loop");
    let attrs = Window::default_attributes().with_visible(false).with_inner_size(winit::dpi::PhysicalSize::new(W as u32, H as u32));
    let (window, config) = DisplayBuilder::new()
        .with_window_attributes(Some(attrs))
        .build(&event_loop, ConfigTemplateBuilder::new().with_depth_size(24), |mut c| c.next().unwrap())
        .expect("display");
    let window = window.expect("window");
    let display = config.display();
    let raw = window.window_handle().unwrap().as_raw();
    let ctx_attrs = ContextAttributesBuilder::new()
        .with_context_api(ContextApi::OpenGl(Some(Version::new(3, 3))))
        .with_profile(GlProfile::Compatibility)
        .build(Some(raw));
    let not_current = unsafe { display.create_context(&config, &ctx_attrs).expect("context") };
    let surface_attrs = SurfaceAttributesBuilder::<WindowSurface>::new().build(raw, NonZeroU32::new(W as u32).unwrap(), NonZeroU32::new(H as u32).unwrap());
    let surface = unsafe { display.create_window_surface(&config, &surface_attrs).expect("surface") };
    let _ctx = not_current.make_current(&surface).expect("make current");
    let gl = unsafe {
        glow::Context::from_loader_function(|s| {
            let c = CString::new(s).unwrap();
            display.get_proc_address(&c) as *const _
        })
    };

    // Offscreen 960x544 target.
    unsafe {
        let fbo = gl.create_framebuffer().unwrap();
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        let color = gl.create_renderbuffer().unwrap();
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(color));
        gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, W, H);
        gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::RENDERBUFFER, Some(color));
        let depth = gl.create_renderbuffer().unwrap();
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(depth));
        gl.renderbuffer_storage(glow::RENDERBUFFER, glow::DEPTH_COMPONENT24, W, H);
        gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::RENDERBUFFER, Some(depth));
        assert_eq!(gl.check_framebuffer_status(glow::FRAMEBUFFER), glow::FRAMEBUFFER_COMPLETE);
        gl.viewport(0, 0, W, H);
    }

    let mut renderer = Renderer::new(gl, false).expect("renderer");
    let small_distance: f32 = std::env::var("NVV_SMALL_DIST").ok().and_then(|s| s.parse().ok()).unwrap_or(5000.0);
    enum Loaded {
        Live(Scene),
        Cooked(nvv_render::cooked::CookedScene),
    }
    let loaded = if let Ok(dir) = std::env::var("NVV_COOKED") {
        let cs = nvv_render::cooked::CookedScene::load(&mut renderer, std::path::Path::new(&dir), WASTELAND_NV, GOODSPRINGS, radius);
        let s = &cs.stats;
        println!(
            "cooked: {} cells ({} missing), {} batches, {} verts, {} tris, files {:.1} MiB | {} textures ({} missing) {:.1} MiB | {:.0} ms",
            s.cells, s.cells_missing, s.batches, s.vertices, s.triangles, s.file_bytes as f32 / 1048576.0,
            s.textures, s.textures_missing, s.texture_bytes as f32 / 1048576.0, s.ms
        );
        Loaded::Cooked(cs)
    } else {
        let t = Instant::now();
        let schema = fnv_nif::schema::Schema::load_dir(schema_dir).expect("nif schema");
        let store = nvv_esm::Store::open(data, &plugins, 8 << 20).expect("store");
        let mut vfs = Vfs::open(data, &plugins);
        let open_ms = t.elapsed().as_secs_f32() * 1000.0;
        let scene = Scene::load_block(&mut renderer, &store, &mut vfs, &schema, WASTELAND_NV, GOODSPRINGS, radius, skip_mips);
        let s = &scene.stats;
        println!(
            "open {open_ms:.0} ms ({} archives) | {} cells, {} placements -> {} instances of {} models ({} failed, {} SpeedTree skipped) | {} parts, {} verts, {} tris | {} textures ({} missing) {:.1} MiB, meshes {:.1} MiB | records {:.0} ms, models {:.0} ms, terrain {:.0} ms",
            vfs.archive_count(), s.cells, s.placements, s.instances, s.models, s.models_failed, s.speedtrees_skipped, s.parts, s.vertices, s.triangles,
            s.textures, s.textures_missing, s.texture_bytes as f32 / 1048576.0, s.mesh_bytes as f32 / 1048576.0, s.ms_records, s.ms_models, s.ms_terrain
        );
        Loaded::Live(scene)
    };
    let height_at = |x: f32, y: f32| match &loaded {
        Loaded::Live(s) => s.height_at(x, y),
        Loaded::Cooked(s) => s.height_at(x, y),
    };

    // Camera: default at the south edge of Goodsprings' cell, looking north.
    let cx = GOODSPRINGS.0 as f32 * 4096.0 + 2048.0;
    let cy = GOODSPRINGS.1 as f32 * 4096.0;
    let ground = height_at(cx, cy + 300.0).unwrap_or(8400.0);
    let eye = env_vec("NVV_CAM").unwrap_or(Vec3::new(cx, cy + 300.0, ground + 180.0));
    let look = env_vec("NVV_LOOK").unwrap_or(Vec3::new(cx, cy + 3500.0, ground + 60.0));
    let proj = Mat4::perspective_rh_gl(65f32.to_radians(), W as f32 / H as f32, 10.0, 40000.0);
    let view = Mat4::look_at_rh(eye, look, Vec3::Z);
    let viewproj = proj * view;
    let mut light = Lighting::default();
    if let Some(far) = std::env::var("NVV_FOG_FAR").ok().and_then(|s| s.parse::<f32>().ok()) {
        light.fog_far = far;
        light.fog_near = far * 0.3;
    }

    // NVV_SWEEP=n: turn the camera through n headings at the start point and report each
    // heading's draws and triangles (the worst one is drawn for the PNG).
    let mut viewproj = viewproj;
    let mut look = look;
    if let Some(n) = std::env::var("NVV_SWEEP").ok().and_then(|s| s.parse::<u32>().ok()) {
        let mut worst = (0u64, 0f32);
        let (mut sum, mut max_draws) = (0u64, 0u32);
        for i in 0..n {
            let yaw = i as f32 / n as f32 * std::f32::consts::TAU;
            let target = eye + Vec3::new(yaw.cos() * 1000.0, yaw.sin() * 1000.0, -40.0);
            let vp = proj * Mat4::look_at_rh(eye, target, Vec3::Z);
            match &loaded {
                Loaded::Live(s) => s.draw(&mut renderer, &vp, eye, &light, [0.62, 0.70, 0.80, 1.0]),
                Loaded::Cooked(s) => s.draw(&mut renderer, &vp, eye, &light, [0.62, 0.70, 0.80, 1.0], small_distance),
            }
            let st = renderer.stats;
            sum += st.triangles;
            max_draws = max_draws.max(st.draws);
            println!("heading {:>3.0} deg: {:>4} draws, {:>7} triangles", yaw.to_degrees(), st.draws, st.triangles);
            if st.triangles > worst.0 {
                worst = (st.triangles, yaw);
            }
        }
        println!(
            "sweep: max {} triangles at {:.0} deg, mean {}, max draws {max_draws}",
            worst.0,
            worst.1.to_degrees(),
            sum / n as u64
        );
        look = eye + Vec3::new(worst.1.cos() * 1000.0, worst.1.sin() * 1000.0, -40.0);
        viewproj = proj * Mat4::look_at_rh(eye, look, Vec3::Z);
    }

    let t = Instant::now();
    match &loaded {
        Loaded::Live(s) => s.draw(&mut renderer, &viewproj, eye, &light, [0.62, 0.70, 0.80, 1.0]),
        Loaded::Cooked(s) => s.draw(&mut renderer, &viewproj, eye, &light, [0.62, 0.70, 0.80, 1.0], small_distance),
    }
    unsafe { renderer.gl.finish() };
    println!(
        "frame: {} draws, {} triangles, {:.1} ms (desktop GPU) | camera {eye:?} -> {look:?}",
        renderer.stats.draws,
        renderer.stats.triangles,
        t.elapsed().as_secs_f32() * 1000.0
    );

    // Read back and write the PNG (rows flipped: GL's origin is bottom-left).
    let mut pixels = vec![0u8; (W * H * 4) as usize];
    unsafe {
        renderer.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pixels)));
    }
    let mut flipped = Vec::with_capacity(pixels.len());
    for row in (0..H as usize).rev() {
        flipped.extend_from_slice(&pixels[row * W as usize * 4..(row + 1) * W as usize * 4]);
    }
    let file = std::fs::File::create(out).expect("png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), W as u32, H as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&flipped).unwrap();
    println!("wrote {out}");
    drop(window);
}
