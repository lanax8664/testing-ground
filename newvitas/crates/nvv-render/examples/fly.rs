//! Streaming test on the PC: the camera flies from Goodsprings at the Vita's free-camera speed
//! over cooked cells while `CookedWorld` loads and frees cells around it. Reports per-frame
//! triangles, draws, upload time, resident cells and GPU bytes, and frames where the cell under
//! the camera was not loaded yet; writes a few screenshots along the way.
//! Usage: fly <cooked dir> <out prefix> [radius] [seconds] [heading degrees]

use glam::{Vec2, Mat4, Vec3};
use glow::HasContext;
use glutin::config::ConfigTemplateBuilder;
use glutin::context::{ContextApi, ContextAttributesBuilder, GlProfile, Version};
use glutin::display::GetGlDisplay;
use glutin::prelude::*;
use glutin::surface::{SurfaceAttributesBuilder, WindowSurface};
use glutin_winit::DisplayBuilder;
use nvv_render::cooked::{draw_world, CookedWorld, Environment, StreamConfig};
use nvv_render::{Lighting, Renderer};
use raw_window_handle::HasWindowHandle;
use std::ffi::CString;
use std::num::NonZeroU32;
use winit::event_loop::EventLoop;
use winit::window::Window;

const W: i32 = 960;
const H: i32 = 544;
const WASTELAND_NV: u32 = 0x000D_A726;

#[allow(deprecated)]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(&args[1]);
    let out = &args[2];
    let radius: i32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(1);
    let seconds: f32 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(40.0);
    let heading: f32 = args.get(5).and_then(|s| s.parse::<f32>().ok()).unwrap_or(45.0).to_radians();
    let use_lod = args.get(6).is_some_and(|s| s == "1");

    let event_loop = EventLoop::new().unwrap();
    let attrs = Window::default_attributes().with_visible(false).with_inner_size(winit::dpi::PhysicalSize::new(W as u32, H as u32));
    let (window, config) = DisplayBuilder::new()
        .with_window_attributes(Some(attrs))
        .build(&event_loop, ConfigTemplateBuilder::new().with_depth_size(24), |mut c| c.next().unwrap())
        .unwrap();
    let window = window.unwrap();
    let display = config.display();
    let raw = window.window_handle().unwrap().as_raw();
    let ctx_attrs = ContextAttributesBuilder::new()
        .with_context_api(ContextApi::OpenGl(Some(Version::new(3, 3))))
        .with_profile(GlProfile::Compatibility)
        .build(Some(raw));
    let not_current = unsafe { display.create_context(&config, &ctx_attrs).unwrap() };
    let surface = unsafe {
        display
            .create_window_surface(
                &config,
                &SurfaceAttributesBuilder::<WindowSurface>::new().build(raw, NonZeroU32::new(W as u32).unwrap(), NonZeroU32::new(H as u32).unwrap()),
            )
            .unwrap()
    };
    let _ctx = not_current.make_current(&surface).unwrap();
    let gl = unsafe { glow::Context::from_loader_function(|s| display.get_proc_address(&CString::new(s).unwrap()) as *const _) };
    unsafe {
        let fbo = gl.create_framebuffer().unwrap();
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        for (fmt, att) in [(glow::RGBA8, glow::COLOR_ATTACHMENT0), (glow::DEPTH_COMPONENT24, glow::DEPTH_ATTACHMENT)] {
            let rb = gl.create_renderbuffer().unwrap();
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(rb));
            gl.renderbuffer_storage(glow::RENDERBUFFER, fmt, W, H);
            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, att, glow::RENDERBUFFER, Some(rb));
        }
        gl.viewport(0, 0, W, H);
    }
    let mut r = Renderer::new(gl, false).unwrap();
    r.split_alpha = std::env::var("NVV_SINGLE_SHADER").is_err();
    // NVV_CREATOR=1: the Reflectron's face (the game's preview view) for a few picks,
    // `<out>_creator_<n>.png`, and exits.
    if std::env::var("NVV_CREATOR").is_ok() {
        use nvv_game::creator::{Creator, ROWS};
        use nvv_render::thirdperson::{Arms, Legs, PlayerBody};
        let c = Creator::load(&dir);
        let mut body = PlayerBody::load(&mut r, &dir).expect("player body");
        let males = c.races_of(false);
        let cauc = males.iter().position(|x| x.0 == 0x19).unwrap_or(0);
        let base = c.pick_of(false, cauc, 0).expect("a starting face");
        let mut picks = vec![base.clone()];
        let mut p = c.step(&base, 0, 1);
        p = c.step(&p, 1, 2);
        p = c.step(&p, 3, 3);
        p = c.step(&p, 4, 2);
        picks.push(p);
        let mut p = c.step(&base, 1, 1);
        p = c.step(&p, 2, 4);
        p = c.step(&p, 5, 2);
        p = c.step(&p, 3, 1);
        p = c.step(&p, 6, 1);
        picks.push(p);
        let mut p = c.step(&base, 1, -1);
        p = c.step(&p, 3, 5);
        p = c.step(&p, 4, 4);
        picks.push(p);
        // NVV_TWEAK="j:notches,j:notches": the base face again with those face sliders moved.
        if let Ok(t) = std::env::var("NVV_TWEAK") {
            let mut p = base.clone();
            let n = c.sliders[0].len();
            p.tweak = vec![0; n];
            for kv in t.split(',') {
                if let Some((j, v)) = kv.split_once(':') {
                    if let (Ok(j), Ok(v)) = (j.parse::<usize>(), v.parse::<i8>()) {
                        if j < n {
                            p.tweak[j] = v;
                        }
                    }
                }
            }
            picks = vec![base.clone(), p];
        }
        let mut custom_serial = 0;
        for (n, pick) in picks.iter().enumerate() {
            let mut d = c.layers(pick, &[]).expect("layers");
            if pick.tweak.iter().any(|&t| t != 0) {
                let pre = c.preset(pick).expect("preset");
                let steps: Vec<f32> = c.sliders[0].iter().enumerate().map(|(j, s)| f32::from(c.notches(pick, j)) * s.notch()).collect();
                let deltas = std::fs::read(dir.join("actors").join("creator_face").join(format!("{:08X}.nvd", pre.npc))).expect("deltas");
                let mut mf = nvv_cooked::actors::ModelFile::from_bytes(&std::fs::read(dir.join("actors").join("models").join(&pre.face)).unwrap()).unwrap();
                assert!(nvv_game::creator::apply_face_deltas(&mut mf, &deltas, &steps));
                custom_serial += 1;
                let name = format!("face_custom_{custom_serial}");
                body.set_mut().preload_model(&mut r, &pre.face);
                body.set_mut().add_model(&mut r, &name, &mf);
                d.models.iter_mut().filter(|m| **m == pre.face).for_each(|m| *m = name.clone());
            }
            println!("pick {n}: {}", (0..ROWS.len()).map(|k| format!("{} {}", ROWS[k], c.value(pick, k))).collect::<Vec<_>>().join(", "));
            println!("  models {:?} tints {:?}", d.models, d.tints);
            let (mut models, mut tints) = (d.models, d.tints);
            if let Some(k) = std::env::var("NVV_CREATOR_ONLY").ok().and_then(|s| s.parse::<usize>().ok()) {
                models = vec![models[k].clone()];
                tints = vec![tints[k]];
            }
            body.set_layers(Some(nvv_render::actors::Layers { models, body: d.body, hands: d.hands, tints }));
            if std::env::var("NVV_CREATOR_COOKED").is_ok() {
                body.set_layers(None);
            }
            for turn in [0.0f32, 0.6] {
                let yaw = std::f32::consts::FRAC_PI_2 + turn;
                for _ in 0..4 {
                    body.update(Vec3::ZERO, yaw, Legs::Idle, Arms::None, 0.1);
                }
                let eye = Vec3::new(0.0, 62.0, 116.0);
                let proj = Mat4::from_translation(Vec3::new(0.42, 0.0, 0.0)) * Mat4::perspective_rh_gl(40f32.to_radians(), 960.0 / 544.0, 1.0, 2000.0);
                let vp = proj * Mat4::look_at_rh(eye, Vec3::new(0.0, 0.0, 112.0), Vec3::Z);
                let light = Lighting { sun_dir: Vec3::new(0.3, 0.8, 0.6).normalize(), sun_col: Vec3::splat(0.75), ambient: Vec3::splat(0.5), fog_near: 100000.0, fog_far: 200000.0, ..Lighting::default() };
                r.begin(&vp, eye, &light, [0.03, 0.05, 0.03, 1.0]);
                r.end();
                r.begin_overlay();
                body.draw(&mut r, &vp, &[glam::Vec4::ZERO; 6], eye, &light);
                r.end();
                let (wu, hu) = (W as usize, H as usize);
                let mut px = vec![0u8; wu * hu * 4];
                unsafe {
                    r.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
                }
                let mut flipped = vec![0u8; wu * hu * 4];
                for y in 0..hu {
                    flipped[y * wu * 4..(y + 1) * wu * 4].copy_from_slice(&px[(hu - 1 - y) * wu * 4..(hu - y) * wu * 4]);
                }
                for a in flipped.iter_mut().skip(3).step_by(4) {
                    *a = 255;
                }
                let path = format!("{out}_creator_{n}_{}.png", if turn == 0.0 { "front" } else { "turned" });
                let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), W as u32, H as u32);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header().unwrap().write_image_data(&flipped).unwrap();
                println!("  -> {path}");
            }
        }
        return;
    }
    // NVV_HOUR=h draws the cooked sky at that hour; NVV_HOURS=a,b,c renders the start view
    // at each hour (`<out>_h<hour>.png`) and exits.
    let sky = nvv_render::sky::Sky::load(&mut r, &dir).map(|s| s.expect("sky"));
    let water = nvv_render::water::Water::load(&mut r, &dir).map(|w| w.expect("water"));
    let mut ui = if ["NVV_UI", "NVV_TALK", "NVV_PIPBOY", "NVV_MENU", "NVV_PROMPTS"].iter().any(|v| std::env::var(v).is_ok()) { nvv_render::ui::Ui::load(&mut r, &dir).map(|u| u.expect("ui")) } else { None };
    // NVV_PROMPTS=1: the pad's buttons in the interface's key hints at the Vita's 960 × 544,
    // each screen as the game lays it out (the same fonts, sizes and places), over a loading
    // picture: `<out>_prompts_<screen>.png`, then a close-up at twice the size.
    if std::env::var("NVV_PROMPTS").is_ok() {
        prompt_shots(&mut r, ui.as_mut().expect("ui"), &dir, out);
        return;
    }
    // NVV_MENU=1: the main menu (`nvv_game::mainmenu`) as the Vita draws it: its pages
    // (main, load, confirm) and the slideshow's change, `<out>_menu_<page>.png`.
    if std::env::var("NVV_MENU").is_ok() {
        use nvv_game::mainmenu::{Input, MainMenu, MenuArt, SaveInfo};
        let u = ui.as_mut().expect("ui");
        let mut art = MenuArt::load(&mut r, &dir, 12345);
        let save = SaveInfo { row: "Doc Mitchell's House".into(), details: vec!["Courier".into(), "Level 2".into(), "Saved 2026-11-29 04:12".into()] };
        let shots: [(&str, Vec<Input>, f32); 4] = [
            ("main", vec![], 3.0),
            ("new", vec![Input { down: true, ..Default::default() }], 2.0),
            ("confirm", vec![Input { down: true, ..Default::default() }, Input { ok: true, ..Default::default() }], 2.0),
            ("load", vec![Input { down: true, ..Default::default() }, Input { down: true, ..Default::default() }, Input { ok: true, ..Default::default() }], 2.0),
        ];
        for (name, inputs, secs) in shots {
            let mut saves = vec![save.clone()];
            for (n, place) in [(3, "Goodsprings"), (2, "Prospector Saloon"), (1, "Doc Mitchell's House")] {
                saves.push(SaveInfo { row: format!("Save {n}, {place}"), details: vec!["Courier".into(), "Level 2".into(), place.into()] });
            }
            let mut m = MainMenu::new(saves);
            m.status = Some("Loading the game's quests...".into());
            let steps = (secs * 30.0) as usize;
            for f in 0..steps {
                let inp = if f >= 40 && f - 40 < inputs.len() { inputs[f - 40] } else { Input::default() };
                m.update(inp, 1.0 / 30.0);
                art.update(&mut r, 1.0 / 30.0);
            }
            unsafe {
                r.gl.clear_color(0.0, 0.0, 0.0, 1.0);
                r.gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            }
            art.draw_back(u, m.backdrop());
            m.draw(u, &art);
            u.draw(&mut r);
            let (wu, hu) = (W as usize, H as usize);
            let mut px = vec![0u8; wu * hu * 4];
            unsafe {
                r.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
            }
            let mut flipped = vec![0u8; wu * hu * 4];
            for y in 0..hu {
                flipped[y * wu * 4..(y + 1) * wu * 4].copy_from_slice(&px[(hu - 1 - y) * wu * 4..(hu - y) * wu * 4]);
            }
            let path = format!("{out}_menu_{name}.png");
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), W as u32, H as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&flipped).unwrap();
            println!("menu {name} (page {:?}, sel {}) -> {path}", m.page, m.sel);
        }
        // The loading screen's roulette (`ui/loading/roulette_*.dds`) over a loading picture.
        let load = |r: &mut Renderer, f: &str| std::fs::read(dir.join("ui").join("loading").join(f)).ok().and_then(|b| {
            let gl = &r.gl;
            if f.starts_with("roulette") { r.textures.load_dds_smooth(gl, f, &b) } else { r.textures.load_dds(gl, f, &b, 0) }
        });
        if let (Some(wheel), Some(ball), Some(bars), Some(pic)) = (load(&mut r, "roulette_wheel.dds"), load(&mut r, "roulette_ball.dds"), load(&mut r, "roulette_bars.dds"), load(&mut r, "screen03.dds")) {
            unsafe {
                r.gl.clear_color(0.0, 0.0, 0.0, 1.0);
                r.gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            }
            let cut = (1.0 - 960.0 / 1088.0) * 0.5;
            u.image(pic, 0.0, 0.0, 960.0, 544.0, [cut, 0.0, 1.0 - cut, 1.0], [1.0, 1.0, 1.0, 1.0]);
            u.rect(0.0, 370.0, 960.0, 174.0, [0.0, 0.0, 0.0, 0.55]);
            u.text(3, 480.0, 380.0, 0.9, nvv_render::ui::AMBER, nvv_render::ui::Align::Center, "A tip of the loading screen would be here.");
            nvv_game::mainmenu::draw_roulette(u, (wheel, ball, bars), 1.3);
            u.draw(&mut r);
            let (wu, hu) = (W as usize, H as usize);
            let mut px = vec![0u8; wu * hu * 4];
            unsafe {
                r.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
            }
            let mut flipped = vec![0u8; wu * hu * 4];
            for y in 0..hu {
                flipped[y * wu * 4..(y + 1) * wu * 4].copy_from_slice(&px[(hu - 1 - y) * wu * 4..(hu - y) * wu * 4]);
            }
            let path = format!("{out}_loading.png");
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), W as u32, H as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&flipped).unwrap();
            println!("loading screen -> {path}");
        }
        // The slideshow over 40 s: each picture read in turn.
        for _ in 0..(40 * 30) {
            art.update(&mut r, 1.0 / 30.0);
        }
        println!("slideshow ran 40 s; textures {}", r.textures.len());
        return;
    }
    let actors = nvv_render::actors::ActorSet::load(&mut r, &dir).map(|a| {
        let mut a = a.expect("actors");
        a.sync = std::env::var("NVV_ACTORS_ASYNC").is_err();
        std::cell::RefCell::new(a)
    });
    // NVV_WORLD=<hex>: another cooked worldspace (Freeside 0010BEEA, The Strip 0013B308).
    let view_world = std::env::var("NVV_WORLD").ok().and_then(|h| u32::from_str_radix(h.trim_start_matches("0x"), 16).ok()).unwrap_or(WASTELAND_NV);
    let actor_env = actors.as_ref().map(|a| (a, nvv_cooked::interiors::Place::Exterior(view_world)));
    // NVV_DOC=1: Doc Mitchell alone, seen from the front: standing, looking at a point to his
    // left, seated (the seated loop), and half way through the blend from standing to
    // seated; `<out>_doc_<name>.png`.
    // NVV_CORPSE=<REF hex>: that placed corpse alone, lying as placed (`actors/poses.txt`,
    // `ActorSet::set_stored_pose`) and, for comparison, fallen over in its idle pose:
    // `<out>_corpse_posed.png`, `<out>_corpse_fallen.png`. NVV_CORPSE_EYE ("x,y,z" from it).
    if let Ok(hex) = std::env::var("NVV_CORPSE") {
        let a = actors.as_ref().expect("actors");
        let rf = u32::from_str_radix(hex.trim_start_matches("0x"), 16).expect("REF in hex");
        let i = a.borrow().placed.iter().position(|p| p.form_id == rf).expect("the corpse in actors.txt");
        let text = std::fs::read_to_string(dir.join("actors").join("poses.txt")).expect("poses.txt");
        let mut pose: Option<(Vec3, [f32; 3], f32)> = None;
        let mut bodies: Vec<([f32; 3], [f32; 3], String)> = Vec::new();
        let mut on = false;
        for l in text.lines() {
            let f: Vec<&str> = l.splitn(8, ' ').collect();
            let n = |k: usize| f.get(k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            if f[0] == "pose" {
                on = u32::from_str_radix(f[1], 16).ok() == Some(rf);
                if on {
                    let v: Vec<f32> = l.split_whitespace().skip(2).filter_map(|x| x.parse().ok()).collect();
                    pose = Some((Vec3::new(v[0], v[1], v[2]), [v[3], v[4], v[5]], v[6]));
                }
            } else if on && f[0] == "body" && f.len() >= 8 {
                bodies.push(([n(1), n(2), n(3)], [n(4), n(5), n(6)], f[7].to_string()));
            }
        }
        let (at, angles, scale) = pose.expect("a pose for that REF");
        let place = nvv_cooked::interiors::Place::Interior(0xFFFF_FFFE);
        {
            let mut s = a.borrow_mut();
            s.sync = true;
            s.placed[i].place = place;
            s.states[i].pos = at;
            s.states[i].dead = true;
            if let Some(c) = s.placed[i].anim.clone() {
                s.preload_clip(&c);
            }
        }
        let off = std::env::var("NVV_CORPSE_EYE").ok().and_then(|t| {
            let f: Vec<f32> = t.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (f.len() == 3).then(|| Vec3::new(f[0], f[1], f[2]))
        }).unwrap_or(Vec3::new(110.0, -110.0, 140.0));
        let eye_at = at + off;
        let proj = Mat4::perspective_rh_gl(55f32.to_radians(), W as f32 / H as f32, 1.0, 2000.0);
        let vp = proj * Mat4::look_at_rh(eye_at, at + Vec3::new(0.0, 0.0, 10.0), Vec3::Z);
        let light = Lighting { sun_dir: Vec3::new(0.3, 0.6, 0.8).normalize(), sun_col: Vec3::splat(0.8), ambient: Vec3::splat(0.45), fog_near: 100000.0, fog_far: 200000.0, ..Lighting::default() };
        let planes = [glam::Vec4::ZERO; 6];
        for (name, posed) in [("fallen", false), ("posed", true)] {
            {
                let mut s = a.borrow_mut();
                s.ragdoll.remove(&i);
                s.states[i].fall = if posed { 0.0 } else { 1.0 };
                if posed {
                    assert!(s.set_stored_pose(i, at, angles, scale, &bodies), "pose laid");
                }
            }
            let mut t = 0.0f32;
            for _ in 0..30 {
                t += 1.0 / 30.0;
                r.begin(&vp, eye_at, &light, [0.3, 0.28, 0.25, 1.0]);
                a.borrow_mut().draw(&mut r, place, &vp, &planes, eye_at, &light, t, &|job| job());
            }
            let (wu, hu) = (W as usize, H as usize);
            let mut px = vec![0u8; wu * hu * 4];
            unsafe {
                r.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
            }
            let mut flipped = vec![0u8; wu * hu * 4];
            for y in 0..hu {
                flipped[y * wu * 4..(y + 1) * wu * 4].copy_from_slice(&px[(hu - 1 - y) * wu * 4..(hu - y) * wu * 4]);
            }
            let path = format!("{out}_corpse_{name}.png");
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), W as u32, H as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&flipped).unwrap();
            println!("corpse {rf:08X} {name} -> {path} ({} bodies)", bodies.len());
        }
        return;
    }
    // NVV_ACTOR=<REF hex>: that placed actor alone, standing in its idle, seen from in front
    // of it (NVV_ACTOR_EYE "x,y,z" from its feet, else 160 ahead and 130 up):
    // `<out>_actor.png` (Victor's screen: its additive noise and glass over the face).
    if let Ok(hex) = std::env::var("NVV_ACTOR") {
        let a = actors.as_ref().expect("actors");
        let rf = u32::from_str_radix(hex.trim_start_matches("0x"), 16).expect("REF in hex");
        let i = a.borrow().placed.iter().position(|p| p.form_id == rf).expect("the actor in actors.txt");
        let place = nvv_cooked::interiors::Place::Interior(0xFFFF_FFFE);
        let (at, rot) = {
            let mut s = a.borrow_mut();
            s.sync = true;
            s.placed[i].place = place;
            s.states[i].dead = false;
            s.states[i].fall = 0.0;
            // Shown even when the game enables it later (Victor in Goodsprings).
            s.hidden.remove(&i);
            // NVV_IDLE=<cooked clip>,<seconds>: an idle laid over it at full weight.
            if let Some((c, t)) = std::env::var("NVV_IDLE").ok().and_then(|v| v.split_once(',').map(|(c, t)| (c.to_string(), t.parse::<f32>().unwrap_or(0.0)))) {
                s.preload_clip(&c);
                s.idle_layer.insert(i, (c, t, 1.0));
            }
            if let Some(c) = s.placed[i].anim.clone() {
                s.preload_clip(&c);
            }
            (s.states[i].pos, s.states[i].rot_z)
        };
        // In front: placements turn clockwise from +y.
        let ahead = Vec3::new(rot.sin(), rot.cos(), 0.0);
        let off = std::env::var("NVV_ACTOR_EYE").ok().and_then(|t| {
            let f: Vec<f32> = t.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (f.len() == 3).then(|| Vec3::new(f[0], f[1], f[2]))
        }).unwrap_or(ahead * 160.0 + Vec3::Z * 130.0);
        let eye_at = at + off;
        let proj = Mat4::perspective_rh_gl(55f32.to_radians(), W as f32 / H as f32, 1.0, 2000.0);
        let vp = proj * Mat4::look_at_rh(eye_at, at + Vec3::new(0.0, 0.0, 110.0), Vec3::Z);
        let light = Lighting { sun_dir: Vec3::new(0.3, 0.6, 0.8).normalize(), sun_col: Vec3::splat(0.8), ambient: Vec3::splat(0.45), fog_near: 100000.0, fog_far: 200000.0, ..Lighting::default() };
        let planes = [glam::Vec4::ZERO; 6];
        let mut t = 0.0f32;
        // NVV_FACE=<morph id>=<weight>,...: its head parts moved by those face morphs
        // (`nvv_cooked::face`; ids 0-32 the lip channels, 40-46 the emotions), as a line's
        // lip sync moves them (`newvitas` src/gamelips.rs).
        let face: Option<Vec<(usize, f32)>> = std::env::var("NVV_FACE").ok().map(|v| v.split(',').filter_map(|kv| kv.split_once('=')).filter_map(|(k, w)| Some((k.trim().parse().ok()?, w.trim().parse().ok()?))).collect());
        for frame in 0..30 {
            t += 1.0 / 30.0;
            r.begin(&vp, eye_at, &light, [0.3, 0.28, 0.25, 1.0]);
            a.borrow_mut().draw(&mut r, place, &vp, &planes, eye_at, &light, t, &|job| job());
            if let (1, Some(f)) = (frame, &face) {
                use nvv_cooked::face::{positions, write_positions, FaceRigs, MorphSet, IDS};
                let mut w = [0f32; IDS];
                for &(k, v) in f {
                    if k < IDS {
                        w[k] = v;
                    }
                }
                let model = a.borrow().placed[i].model.clone();
                let rigs = FaceRigs::load(&dir);
                let file = nvv_cooked::actors::ModelFile::from_bytes(&std::fs::read(dir.join("actors").join("models").join(&model)).unwrap()).unwrap();
                let mut verts: std::collections::HashMap<usize, Vec<u8>> = std::collections::HashMap::new();
                let mut moved = 0usize;
                for p in rigs.parts(&model).unwrap_or(&[]) {
                    let Some(set) = MorphSet::load(&dir, &p.set) else { continue };
                    let v = verts.entry(p.batch).or_insert_with(|| file.batches[p.batch].vertices.clone());
                    let base = positions(v, p.first, p.count);
                    let mut out = Vec::new();
                    set.apply(&base, &w, &mut out);
                    moved += out.iter().zip(&base).filter(|(x, y)| x != y).count();
                    write_positions(v, p.first, &out);
                }
                let copies: Vec<(usize, &[u8], &[u16])> = verts.iter().map(|(&b, v)| (b, v.as_slice(), file.batches[b].indices.as_slice())).collect();
                let ok = a.borrow_mut().face_begin(&mut r, i, &copies);
                println!("face: model {model}, {} head parts, {moved} vertices moved, copies made: {ok}", rigs.parts(&model).map_or(0, |p| p.len()));
            }
            // NVV_DISMEMBER=<location>:<explode|sever>,... (NVV_DISMEMBER_BPTD=<hex>, the default
            // people's 1D): those parts gone from it as the game does it (`nvv_game::gore`); what
            // a severed part takes with it hangs beside it (NVV_DISMEMBER_SHIFT "x,y,z").
            if let (1, Ok(spec)) = (frame, std::env::var("NVV_DISMEMBER")) {
                use nvv_game::gore::{cut_actor, group_of, GoreData};
                let data = GoreData::load(&dir);
                let bptd = std::env::var("NVV_DISMEMBER_BPTD").ok().and_then(|h| u32::from_str_radix(h.trim_start_matches("0x"), 16).ok()).unwrap_or(0x1D);
                let body = data.parts.get(&bptd).expect("that body part data");
                let parts: Vec<(i32, bool)> = spec.split(',').filter_map(|kv| kv.split_once(':')).filter_map(|(l, m)| Some((l.trim().parse().ok()?, m.trim() == "explode"))).collect();
                let pose = a.borrow_mut().skin_pose(i).expect("its pose");
                let g = group_of(body, &parts, &pose.names, &pose.parents);
                let mut serial = 0;
                let got = cut_actor(&mut r, &mut a.borrow_mut(), i, &[g], Some(0), &dir, &mut serial);
                let shift = std::env::var("NVV_DISMEMBER_SHIFT").ok().and_then(|t| {
                    let f: Vec<f32> = t.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    (f.len() == 3).then(|| Vec3::new(f[0], f[1], f[2]))
                }).unwrap_or(Vec3::new(60.0, 0.0, 0.0));
                match got {
                    Some(pieces) => {
                        println!("dismember: {parts:?}: cut, {} pieces", pieces.len());
                        for pc in pieces {
                            a.borrow_mut().objects.push(nvv_render::actors::SwapObject { place, world: Mat4::from_translation(pc.centre + shift), model: pc.model, texture: None, shown: true });
                        }
                    }
                    None => println!("dismember: nothing cut (the model is not up?)"),
                }
            }
        }
        let (wu, hu) = (W as usize, H as usize);
        let mut px = vec![0u8; wu * hu * 4];
        unsafe {
            r.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
        }
        let mut flipped = vec![0u8; wu * hu * 4];
        for y in 0..hu {
            flipped[y * wu * 4..(y + 1) * wu * 4].copy_from_slice(&px[(hu - 1 - y) * wu * 4..(hu - y) * wu * 4]);
        }
        let path = format!("{out}_actor.png");
        let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), W as u32, H as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&flipped).unwrap();
        println!("actor {rf:08X} -> {path}");
        return;
    }
    if std::env::var("NVV_DOC").is_ok() {
        use nvv_render::actors::Clip;
        let a = actors.as_ref().expect("actors");
        let place = nvv_cooked::interiors::Place::Interior(0xFFFF_FFFE);
        let i = a.borrow().placed.iter().position(|p| p.form_id == 0x0010_4C0F).expect("Doc Mitchell in actors.txt");
        {
            let mut s = a.borrow_mut();
            s.sync = true;
            s.placed[i].place = place;
            s.states[i].pos = Vec3::ZERO;
            s.states[i].rot_z = 0.0;
            let sk = s.placed[i].skeleton.clone();
            let anim = s.placed[i].anim.clone();
            if let Some(c) = s.sit.get(&sk).cloned() {
                s.preload_clip(&c);
            }
            if let Some(c) = anim {
                s.preload_clip(&c);
            }
        }
        // Looking at him from ahead (+Y is his ahead), at head height.
        let proj = Mat4::perspective_rh_gl(50f32.to_radians(), W as f32 / H as f32, 1.0, 1000.0);
        let light = Lighting { sun_dir: Vec3::new(0.3, 0.6, 0.8).normalize(), sun_col: Vec3::splat(0.8), ambient: Vec3::splat(0.4), fog_near: 100000.0, fog_far: 200000.0, ..Lighting::default() };
        // NVV_DOC_EYE / NVV_DOC_AT ("x,y,z"): another camera (a close look at his face).
        let v3 = |k: &str, d: Vec3| std::env::var(k).ok().and_then(|t| {
            let f: Vec<f32> = t.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (f.len() == 3).then(|| Vec3::new(f[0], f[1], f[2]))
        }).unwrap_or(d);
        let eye_at = v3("NVV_DOC_EYE", Vec3::new(30.0, 170.0, 100.0));
        let vp = proj * Mat4::look_at_rh(eye_at, v3("NVV_DOC_AT", Vec3::new(0.0, 0.0, 70.0)), Vec3::Z);
        let planes = [glam::Vec4::ZERO; 6];
        let shots: [(&str, Clip, Option<Vec3>, f32); 4] = [
            ("stand", Clip::Idle, None, 3.0),
            ("look", Clip::Idle, Some(Vec3::new(-150.0, 120.0, 110.0)), 3.0),
            ("sit", Clip::Sit, None, 3.0),
            ("blend", Clip::Sit, None, 0.12),
        ];
        let mut t = 0.0f32;
        // The psych test's card (`actors/swaps.txt`) held up beside him with a swapped picture.
        if let Ok(text) = std::fs::read_to_string(dir.join("actors").join("swaps.txt")) {
            let model = text.lines().find(|l| !l.starts_with("tex")).and_then(|l| l.split_whitespace().nth(9)).map(str::to_string);
            let tex = text.lines().find(|l| l.contains("inkblot02")).and_then(|l| l.split_whitespace().nth(2)).map(str::to_string);
            if let (Some(model), Some(tex)) = (model, tex) {
                let bytes = std::fs::read(nvv_cooked::texture_path(&dir, &tex)).expect("card texture");
                let gl = &r.gl;
                let id = r.textures.load_dds(gl, &tex, &bytes, 0).expect("card dds");
                let world = Mat4::from_translation(Vec3::new(-45.0, 30.0, 105.0)) * Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2);
                a.borrow_mut().objects.push(nvv_render::actors::SwapObject { place, world, model, texture: Some(r.textures.get(id)), shown: true });
            }
        }
        for (name, clip, look, secs) in shots {
            {
                let mut s = a.borrow_mut();
                if name == "blend" {
                    // From standing: one frame standing, then the change.
                    s.states[i].clip = Clip::Idle;
                }
            }
            if name == "blend" {
                // A second standing first, so the change starts from the standing pose.
                for _ in 0..30 {
                    t += 1.0 / 30.0;
                    r.begin(&vp, eye_at, &light, [0.25, 0.25, 0.28, 1.0]);
                    a.borrow_mut().draw(&mut r, place, &vp, &planes, eye_at, &light, t, &|job| job());
                }
            }
            {
                let mut s = a.borrow_mut();
                s.states[i].clip = clip;
                match look {
                    Some(p) => {
                        s.look_at.insert(i, p);
                    }
                    None => {
                        s.look_at.remove(&i);
                    }
                }
            }
            let frames = (secs * 30.0) as usize;
            for _ in 0..frames {
                t += 1.0 / 30.0;
                a.borrow_mut().states[i].anim_t += 1.0 / 30.0;
                r.begin(&vp, eye_at, &light, [0.25, 0.25, 0.28, 1.0]);
                a.borrow_mut().draw(&mut r, place, &vp, &planes, eye_at, &light, t, &|job| job());
            }
            let (wu, hu) = (W as usize, H as usize);
            let mut px = vec![0u8; wu * hu * 4];
            unsafe {
                r.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
            }
            let mut flipped = vec![0u8; wu * hu * 4];
            for y in 0..hu {
                flipped[y * wu * 4..(y + 1) * wu * 4].copy_from_slice(&px[(hu - 1 - y) * wu * 4..(hu - y) * wu * 4]);
            }
            let path = format!("{out}_doc_{name}.png");
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), W as u32, H as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&flipped).unwrap();
            println!("Doc {name} -> {path} (drawn {})", a.borrow().stats.drawn);
        }
        return;
    }
    // NVV_PIPBOY_BAKE=1: the Pip-Boy on the player's arm, raised (the last frame of its clip,
    // `actors/pipboy.txt` from `nvv-actors --pipboy`), seen from the first-person head; saved
    // as `<out>_pipboy.png` and, with its alpha (the world shows through), as
    // `<cooked>/ui/pipboy.rgba` (packed `NVI1`, width, height, RGBA) for the Vita. Camera
    // tweaks: NVV_PB_FOV (degrees), NVV_PB_BACK, NVV_PB_UP, NVV_PB_SIDE (units), NVV_PB_T.
    // NVV_HANDS=1: where the first-person rig's camera, weapon node and right hand are in
    // each clip (the weapon must sit ahead of the camera), then exit.
    if std::env::var("NVV_HANDS").is_ok() {
        use nvv_render::firstperson::{FirstPersonRig, Pose};
        let mut rig = FirstPersonRig::load(&mut r, &dir).expect("firstperson");
        // NVV_HANDS_WEAPON=<form id hex>: that weapon (weapon/<id>.txt) drawn at the hip and
        // down its sights (true iron sights), `<out>_hip.png` / `<out>_sights.png`, with a
        // red dot at the screen's centre.
        // NVV_HANDS_FIRST=<form id hex>: that weapon held first (the game's order: the one
        // the save had, then the one equipped).
        let first = std::env::var("NVV_HANDS_FIRST").ok();
        for id in first.into_iter().chain(std::env::var("NVV_HANDS_WEAPON").ok()) {
            let last = std::env::var("NVV_HANDS_WEAPON").ok().as_deref() == Some(id.as_str());
            let text = std::fs::read_to_string(dir.join("weapon").join(format!("{id}.txt"))).expect("weapon file");
            let mut clips = std::collections::HashMap::new();
            let (mut model, mut sighting) = (None, None);
            let mut muzzle: Option<(String, glam::Mat4)> = None;
            for l in text.lines() {
                let (k, v) = l.split_once(' ').unwrap_or((l, ""));
                if k.starts_with("fp_") {
                    clips.insert(k.to_string(), v.to_string());
                } else if k == "model" {
                    model = Some(v.to_string());
                } else if k == "muzzle" {
                    let f: Vec<&str> = v.split_whitespace().collect();
                    let n: Vec<f32> = f.iter().skip(2).filter_map(|x| x.parse().ok()).collect();
                    if n.len() == 13 {
                        let (r, t, sc) = (&n[0..9], &n[9..12], n[12]);
                        let m = [r[0] * sc, r[3] * sc, r[6] * sc, 0.0, r[1] * sc, r[4] * sc, r[7] * sc, 0.0, r[2] * sc, r[5] * sc, r[8] * sc, 0.0, t[0], t[1], t[2], 1.0];
                        muzzle = Some((f[0].to_string(), glam::Mat4::from_cols_array(&m)));
                    }
                } else if k == "sighting" {
                    let f: Vec<f32> = v.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                    sighting = Some([f[0], f[1], f[2]]);
                }
            }
            println!("weapon {id}: model {model:?}, sighting {sighting:?}, {} clips", clips.len());
            rig.set_weapon(&mut r, model.as_deref(), &clips, sighting);
            rig.set_muzzle(&mut r, muzzle);
            if !last {
                // Drawn once with it, as the game does before the change.
                let light = Lighting::default();
                rig.set(Pose::Aim, 0.0);
                rig.draw(&mut r, W as f32, H as f32, Vec3::Y, &light, Vec3::ZERO);
                continue;
            }
            let light = Lighting { sun_dir: Vec3::new(0.3, -0.5, 0.8).normalize(), sun_col: Vec3::splat(0.8), ambient: Vec3::splat(0.35), fog_near: 100000.0, fog_far: 200000.0, ..Lighting::default() };
            let mut ui = nvv_render::ui::Ui::load(&mut r, &dir).map(|u| u.expect("ui"));
            for (name, pose, share) in [("hip", Pose::Aim, 0.0), ("sights", Pose::AimSights, 1.0), ("flash", Pose::Attack, 0.0)] {
                rig.set(pose, 0.0);
                rig.set_sights(share);
                rig.flash(name == "flash");
                for _ in 0..3 {
                    unsafe {
                        r.gl.clear_color(0.45, 0.5, 0.55, 1.0);
                        r.gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
                    }
                    rig.draw(&mut r, W as f32, H as f32, Vec3::Y, &light, Vec3::ZERO);
                    if let Some(u) = ui.as_mut() {
                        u.rect(478.0, 270.0, 4.0, 4.0, [1.0, 0.0, 0.0, 1.0]);
                        u.draw(&mut r);
                    }
                }
                let (wu, hu) = (W as usize, H as usize);
                let mut px = vec![0u8; wu * hu * 4];
                unsafe { r.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px))) };
                let mut flipped = vec![0u8; wu * hu * 4];
                for y in 0..hu {
                    flipped[y * wu * 4..(y + 1) * wu * 4].copy_from_slice(&px[(hu - 1 - y) * wu * 4..(hu - y) * wu * 4]);
                }
                let path = format!("{out}_{name}.png");
                let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), W as u32, H as u32);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header().unwrap().write_image_data(&flipped).unwrap();
                println!("wrote {path}");
            }
        }
        if std::env::var("NVV_HANDS_WEAPON").is_ok() {
            return;
        }
        for p in [Pose::Aim, Pose::Attack, Pose::Reload, Pose::Equip] {
            let len = rig.length(p);
            for k in [0.0, 0.5, 0.99] {
                rig.set(p, k * len);
                if let Some([c, w, h]) = rig.points() {
                    let (dw, dh) = (w - c, h - c);
                    println!("{p:?} {:.2}/{len:.2} s: weapon from camera (right {:.1}, ahead {:.1}, up {:.1}), hand ({:.1}, {:.1}, {:.1})", k * len, dw.x, dw.y, dw.z, dh.x, dh.y, dh.z);
                }
            }
        }
        return;
    }
    if std::env::var("NVV_PIPBOY_BAKE").is_ok() {
        use nvv_cooked::actors::Placed;
        use nvv_cooked::interiors::Place;
        let text = std::fs::read_to_string(dir.join("actors").join("pipboy.txt")).expect("actors/pipboy.txt (nvv-actors --pipboy)");
        let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string())).expect(k);
        let a = actors.as_ref().expect("actors");
        let place = Place::Interior(0xFFFF_FFFE);
        let i = {
            let mut a = a.borrow_mut();
            a.placed.push(Placed {
                form_id: 0xFFFF_FFFE,
                place,
                pos: [0.0; 3],
                rot: [0.0; 3],
                scale: 1.0,
                skeleton: field("skeleton "),
                // NVV_PB_GLASS=1: the glass alone (for the screen's outline).
                model: field(if std::env::var("NVV_PB_GLASS").is_ok() { "glass " } else { "model " }),
                anim: Some(field("anim ")),
                run: None,
                attack: None,
                health: 1,
                damage: 0,
                aggression: 0,
                aggro_radius: 0,
                name: "Pip-Boy".into(),
            });
            let st = a.states[0];
            a.states.push(st);
            let i = a.placed.len() - 1;
            // Read the clip first (bone_world loads it), then its length: the last frame is
            // the Pip-Boy held up.
            let _ = a.bone_world(i, "Bip01");
            let len = a.clip_length(i, nvv_render::actors::Clip::Idle).unwrap_or(1.0);
            let t: f32 = std::env::var("NVV_PB_T").ok().and_then(|v| v.parse().ok()).unwrap_or(len - 0.001);
            let s = &mut a.states[i];
            *s = nvv_render::actors::ActorState { pos: Vec3::ZERO, rot_z: 0.0, health: 1.0, max_health: 1.0, clip: nvv_render::actors::Clip::Idle, anim_t: t, dead: false, fall: 0.0 };
            println!("clip {len:.2} s, posed at {t:.2} s");
            i
        };
        let env = |k: &str, d: f32| std::env::var(k).ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(d);
        let (head, hand, fore) = {
            let mut a = a.borrow_mut();
            let p = |m: Option<Mat4>| m.map(|m| m.transform_point3(Vec3::ZERO));
            (p(a.bone_world(i, "Bip01 Head")), p(a.bone_world(i, "Bip01 L Hand")), p(a.bone_world(i, "Bip01 L Forearm")))
        };
        println!("head {head:?} hand {hand:?} forearm {fore:?}");
        for b in ["Bip01 L ForeTwist", "Bip01 L Forearm", "Bip01 L UpperArm", "Bip01 L Clavicle", "Camera1st", "Bip01", "Bip01 NonAccum", "Bip01 Looking", "Bip01 Spine2"] {
            if let Some(m) = a.borrow_mut().bone_world(i, b) {
                println!("{b}: at {:.1} x {:.2} y {:.2} z {:.2}", m.transform_point3(Vec3::ZERO), m.x_axis.truncate().normalize(), m.y_axis.truncate().normalize(), m.z_axis.truncate().normalize());
            }
        }
        let (head, hand, fore) = (head.expect("head"), hand.expect("hand"), fore.expect("forearm"));
        // The first-person camera node, looking ahead (+y, the way the actor faces) pitched down.
        let cam = a.borrow_mut().bone_world(i, "Camera1st").map(|m| m.transform_point3(Vec3::ZERO)).unwrap_or(head);
        let _ = (hand, fore);
        let pitch = env("NVV_PB_PITCH", -20.0).to_radians();
        let yaw = env("NVV_PB_YAW", 0.0).to_radians();
        let ahead = Vec3::new(yaw.sin() * pitch.cos(), yaw.cos() * pitch.cos(), pitch.sin());
        let side = ahead.cross(Vec3::Z).normalize();
        let eye = cam - ahead * env("NVV_PB_BACK", 0.0) + Vec3::Z * env("NVV_PB_UP", 0.0) + side * env("NVV_PB_SIDE", 0.0);
        let mut look = eye + ahead * 50.0;
        let mut eye = eye;
        let mut cam_up = Vec3::Z;
        // NVV_PB_AXIS=+x|-x|+y|-y|+z|-z: the camera looks along that axis of the posed
        // Camera1st node (the first-person skeleton hangs on the camera), up along NVV_PB_UPAXIS.
        if let Ok(ax) = std::env::var("NVV_PB_AXIS") {
            let m = a.borrow_mut().bone_world(i, "Camera1st").expect("Camera1st");
            let axis = |s: &str| -> Vec3 {
                let v = match &s[1..] { "x" => m.x_axis.truncate(), "y" => m.y_axis.truncate(), _ => m.z_axis.truncate() };
                if s.starts_with('-') { -v.normalize() } else { v.normalize() }
            };
            eye = m.transform_point3(Vec3::ZERO);
            look = eye + axis(&ax) * 50.0;
            cam_up = axis(&std::env::var("NVV_PB_UPAXIS").unwrap_or("+z".into()));
            println!("camera axes x {} y {} z {}", m.x_axis.truncate().normalize(), m.y_axis.truncate().normalize(), m.z_axis.truncate().normalize());
        }
        // NVV_PB_ORBIT=x,y,z: look at the forearm's middle from that direction, 60 units away.
        if let Some(d) = std::env::var("NVV_PB_ORBIT").ok().map(|v| v.split(',').filter_map(|x| x.parse::<f32>().ok()).collect::<Vec<_>>()) {
            look = fore.lerp(hand, 0.5);
            let dir = Vec3::new(d[0], d[1], d[2]).normalize();
            // Shift the framing along the view's right and up (NVV_PB_SX, NVV_PB_SY units).
            // The view's right and up after the roll (as the camera will be turned).
            let roll = glam::Quat::from_axis_angle(-dir, env("NVV_PB_ROLL", 0.0).to_radians());
            let right = roll * (-dir).cross(Vec3::Z).normalize();
            let upv = roll * Vec3::Z;
            let upv = (upv - dir * upv.dot(dir)).normalize();
            look += right * env("NVV_PB_SX", 0.0) + upv * env("NVV_PB_SY", 0.0);
            eye = look + dir * env("NVV_PB_DIST", 60.0);
        }
        println!("camera node {cam}");
        // NVV_PB_HFOV: a horizontal field of view (the game's fPipboy1stPersonFOV, 47) instead.
        let vfov = match std::env::var("NVV_PB_HFOV").ok().and_then(|v| v.parse::<f32>().ok()) {
            // The game's FOV is horizontal at 4:3; widescreen keeps its vertical extent.
            Some(h) => 2.0 * ((h.to_radians() * 0.5).tan() * 3.0 / 4.0).atan(),
            None => env("NVV_PB_FOV", 45.0).to_radians(),
        };
        let proj = Mat4::perspective_rh_gl(vfov, W as f32 / H as f32, 1.0, 1000.0);
        let up = if std::env::var("NVV_PB_AXIS").is_ok() { cam_up } else if (eye - look).normalize().z.abs() > 0.95 { Vec3::Y } else { Vec3::Z };
        // NVV_PB_ROLL degrees about the view axis.
        let up = glam::Quat::from_axis_angle((look - eye).normalize(), env("NVV_PB_ROLL", 0.0).to_radians()) * up;
        let vp = proj * Mat4::look_at_rh(eye, look, up);
        // Light from above and to the left of the viewer, a dim ambient (NVV_PB_SUN, NVV_PB_AMB).
        let side_l = (look - eye).normalize().cross(Vec3::Z).normalize();
        let light = Lighting { sun_dir: (eye - look).normalize() * 0.6 - side_l * 0.5 + Vec3::new(0.0, 0.0, 0.8), sun_col: Vec3::splat(env("NVV_PB_SUN", 0.75)), ambient: Vec3::splat(env("NVV_PB_AMB", 0.28)), fog_near: 100000.0, fog_far: 200000.0, ..Lighting::default() };
        let light = Lighting { sun_dir: light.sun_dir.normalize(), ..light };
        // No culling: the model's bounds are its bind pose's, not the raised arm's.
        let planes = [glam::Vec4::ZERO; 6];
        for _ in 0..3 {
            r.begin(&vp, eye, &light, [0.0, 0.0, 0.0, 0.0]);
            a.borrow_mut().draw(&mut r, place, &vp, &planes, eye, &light, 0.0, &|_| {});
            r.end();
        }
        println!("actors drawn {} tris {} models {}; bounds {:?}", a.borrow().stats.drawn, a.borrow().stats.triangles, a.borrow().stats.models_loaded, a.borrow().bounds(i));
        let (wu, hu) = (W as usize, H as usize);
        let mut px = vec![0u8; wu * hu * 4];
        unsafe {
            r.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
        }
        let mut flipped = vec![0u8; wu * hu * 4];
        for y in 0..hu {
            flipped[y * wu * 4..(y + 1) * wu * 4].copy_from_slice(&px[(hu - 1 - y) * wu * 4..(hu - y) * wu * 4]);
        }
        let path = format!("{out}_pipboy.png");
        let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), W as u32, H as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&flipped).unwrap();
        let mut raw = b"NVI1".to_vec();
        raw.extend_from_slice(&(W as u32).to_le_bytes());
        raw.extend_from_slice(&(H as u32).to_le_bytes());
        raw.extend_from_slice(&flipped);
        std::fs::create_dir_all(dir.join("ui")).unwrap();
        // NVV_PB_NOSAVE=1: the picture only (a look from elsewhere must not replace the bake).
        if std::env::var("NVV_PB_NOSAVE").is_err() {
            std::fs::write(dir.join("ui").join("pipboy.rgba"), nvv_cooked::pack(&raw)).unwrap();
        }
        println!("baked -> {path} and ui/pipboy.rgba (eye {eye}, look {look})");
        return;
    }
    // NVV_INTERIORS=all|<part of a name>: enter each matching cooked interior through a door
    // that leads into it, render the arrival view (`<out>_<name>.png`), print its cost, exit.
    if let Ok(filter) = std::env::var("NVV_INTERIORS") {
        use nvv_cooked::interiors::{InteriorData, Place};
        let text = std::fs::read_to_string(dir.join("interiors").join("interiors.txt")).expect("interiors.txt");
        let data = InteriorData::read(&text).expect("interiors.txt");
        let (wu, hu) = (W as usize, H as usize);
        for i in data.interiors.iter().filter(|i| filter == "all" || i.name.to_lowercase().contains(&filter.to_lowercase())) {
            let Some(door) = data.doors.iter().find(|d| d.to == Place::Interior(i.cell)) else { continue };
            let t = std::time::Instant::now();
            let Some(scene) = nvv_render::cooked::CookedScene::load_interior(&mut r, &dir, i.cell) else { continue };
            let load_ms = t.elapsed().as_secs_f32() * 1000.0;
            if std::env::var("NVV_STREAM").is_ok() {
                // The Vita's path: read on a worker, upload within a 8 ms budget per frame.
                let cfg = StreamConfig { radius: 0, unload_radius: 1000, upload_budget_ms: 8.0, max_in_flight: 1 };
                let mut w = CookedWorld::new_interior(&dir, i.cell, cfg);
                let t2 = std::time::Instant::now();
                let mut frames = 0;
                let spawn = |job: Box<dyn FnOnce() + Send>| {
                    std::thread::spawn(job);
                };
                while !w.settled(Vec3::ZERO) && frames < 10_000 {
                    w.update(&mut r, Vec3::ZERO, &spawn);
                    frames += 1;
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                println!(
                    "  streamed: {frames} frames, {:.0} ms, read {:.0} ms, upload max {:.1} ms, {} batches",
                    t2.elapsed().as_secs_f32() * 1000.0,
                    w.stats.read_ms_max,
                    w.stats.upload_ms_max,
                    w.stats.totals.batches
                );
                w.clear(&mut r);
            }
            let (ilight, clear) = nvv_render::sky::interior_light(i);
            let eye = Vec3::from(door.dest_pos) + Vec3::new(0.0, 0.0, 110.0);
            let yaw = std::f32::consts::FRAC_PI_2 - door.dest_rot_z;
            let fwd = Vec3::new(yaw.cos(), yaw.sin(), -0.1);
            // NVV_INT_EYE / NVV_INT_AT ("x,y,z"): another view (a posed skeleton up close).
            let v3 = |k: &str| std::env::var(k).ok().and_then(|t| {
                let f: Vec<f32> = t.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                (f.len() == 3).then(|| Vec3::new(f[0], f[1], f[2]))
            });
            let (eye, fwd) = match (v3("NVV_INT_EYE"), v3("NVV_INT_AT")) {
                (Some(e), Some(a)) => (e, (a - e).normalize_or(Vec3::Y)),
                _ => (eye, fwd),
            };
            let vp = Mat4::perspective_rh_gl(65f32.to_radians(), W as f32 / H as f32, 5.0, 20000.0) * Mat4::look_at_rh(eye, eye + fwd, Vec3::Z);
            // NVV_PBLIGHT=1: the Pip-Boy's light on (PipboyLight640: radius 768).
            let mut ilight = ilight;
            if std::env::var("NVV_PBLIGHT").is_ok() {
                ilight.point = [eye.x, eye.y, eye.z - 30.0, 768.0];
                ilight.point_col = Vec3::new(194.0, 245.0, 209.0) / 255.0 * 1.2;
            }
            scene.draw(&mut r, &vp, eye, &ilight, clear, 3500.0);
            // NVV_LOOSE=1: the interior's loose objects too (`actors/loose.txt`), drawn on
            // their own as the game does (the cell cook leaves them out of its bake).
            if std::env::var("NVV_LOOSE").is_ok() {
                if let Some(a) = actors.as_ref() {
                    let set = nvv_game::loose::LooseSet::read(&dir);
                    let mut near = Vec::new();
                    set.near(Place::Interior(i.cell), eye, 1e9, &mut near);
                    near.retain(|&k| !set.objs[k].disabled);
                    {
                        let mut s = a.borrow_mut();
                        s.sync = true;
                        s.loose = near
                            .iter()
                            .map(|&k| nvv_render::actors::SwapObject { place: Place::Interior(i.cell), world: set.objs[k].pose(), model: set.model(k).to_string(), texture: None, shown: true })
                            .collect();
                    }
                    let planes = nvv_render::cooked::frustum_planes(&vp);
                    let al = nvv_render::sky::interior_actor_light(i);
                    a.borrow_mut().draw(&mut r, Place::Interior(i.cell), &vp, &planes, eye, &al, 0.0, &|job| job());
                    println!("  {} loose objects in {}", near.len(), i.name);
                }
            }
            // NVV_SEAT=<ref>,<marker>,<x>,<y>,<z>,<heading>: that placed actor on the
            // furniture entry point given, posed as the player is (`actors/player_furniture.txt`:
            // where getting on leaves the body, its loop).
            if let Some(v) = std::env::var("NVV_SEAT").ok() {
                let f: Vec<&str> = v.split(',').collect();
                let rf = u32::from_str_radix(f[0], 16).expect("ref");
                let marker: u8 = f[1].parse().expect("marker");
                let (ex, ey, ez, heading): (f32, f32, f32, f32) = (f[2].parse().unwrap(), f[3].parse().unwrap(), f[4].parse().unwrap(), f[5].parse().unwrap());
                let text = std::fs::read_to_string(dir.join("actors").join("player_furniture.txt")).expect("player_furniture.txt");
                let row: Vec<String> = text.lines().map(|l| l.split_whitespace().map(str::to_string).collect::<Vec<_>>()).find(|w| w.get(1).map(String::as_str) == Some(f[1])).expect("marker row");
                let (clip, x, y, stop, looped): (String, f32, f32, f32, f32) = (row[2].clone(), row[3].parse().unwrap(), row[4].parse().unwrap(), row[5].parse().unwrap(), row[6].parse().unwrap());
                let (sn, cs) = heading.sin_cos();
                let at = Vec3::new(ex, ey, ez) + Vec3::new(x * cs + y * sn, -x * sn + y * cs, 0.0);
                let facing = (heading - (stop - looped)).rem_euclid(std::f32::consts::TAU);
                if let Some(a) = actors.as_ref() {
                    {
                        let mut s = a.borrow_mut();
                        s.sync = true;
                        let k = s.placed.iter().position(|p| p.form_id == rf).expect("actor");
                        s.placed[k].place = Place::Interior(i.cell);
                        s.placed[k].anim = Some(clip.clone());
                        s.hidden.remove(&k);
                        s.states[k].pos = at;
                        s.states[k].rot_z = facing;
                        s.states[k].clip = nvv_render::actors::Clip::Idle;
                        s.states[k].dead = false;
                        s.states[k].fall = 0.0;
                        s.preload_clip(&clip);
                    }
                    let planes = nvv_render::cooked::frustum_planes(&vp);
                    let al = nvv_render::sky::interior_actor_light(i);
                    for t in [0.1f32, 0.2] {
                        a.borrow_mut().draw(&mut r, Place::Interior(i.cell), &vp, &planes, eye, &al, t, &|job| job());
                    }
                    println!("  seat test: marker {marker} at ({:.0}, {:.0}, {:.0}) facing {facing:.2}, loop {clip}", at.x, at.y, at.z);
                }
            }
            // NVV_OBJECTS=<sequence>,<seconds>: the interior's objects that move in place
            // (`actors/objects.txt`), each posed by that sequence when its model has it.
            if let Some((seq, t)) = std::env::var("NVV_OBJECTS").ok().and_then(|v| v.split_once(',').map(|(a, b)| (a.to_string(), b.parse::<f32>().unwrap_or(0.0)))) {
                if let Some(a) = actors.as_ref() {
                    let set = nvv_cooked::objects::Objects::load(&dir);
                    let here = format!("I{:08X}", i.cell);
                    let list: Vec<nvv_render::actors::AnimObject> = set
                        .objs
                        .iter()
                        .filter(|o| o.place == here)
                        .map(|o| {
                            let m = &set.models[o.model];
                            let clip = m.seq(&seq).and_then(|s| Some((s.clip.clone()?, t, s.clamp)));
                            println!("  object {:08X} {} ({:?}) at {:?}: {}", o.form_id, o.name, o.kind, o.pos, clip.as_ref().map_or("stored pose".to_string(), |c| format!("{} at {t}", c.0)));
                            nvv_render::actors::AnimObject { place: Place::Interior(i.cell), world: nvv_game::loose::placement(o.pos, o.rot, o.scale), skeleton: m.skeleton.clone(), model: m.model.clone(), clip, shown: true }
                        })
                        .collect();
                    {
                        let mut s = a.borrow_mut();
                        s.sync = true;
                        s.animated = list;
                    }
                    let planes = nvv_render::cooked::frustum_planes(&vp);
                    let al = nvv_render::sky::interior_actor_light(i);
                    // Twice: the clips are read on the first pass.
                    a.borrow_mut().draw(&mut r, Place::Interior(i.cell), &vp, &planes, eye, &al, 0.0, &|job| job());
                    unsafe {
                        r.gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
                    }
                    scene.draw(&mut r, &vp, eye, &ilight, clear, 3500.0);
                    a.borrow_mut().draw(&mut r, Place::Interior(i.cell), &vp, &planes, eye, &al, 0.0, &|job| job());
                }
            }
            let mut px = vec![0u8; wu * hu * 4];
            unsafe {
                r.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
            }
            let mut flipped = vec![0u8; wu * hu * 4];
            for y in 0..hu {
                flipped[y * wu * 4..(y + 1) * wu * 4].copy_from_slice(&px[(hu - 1 - y) * wu * 4..(hu - y) * wu * 4]);
            }
            let mean: f32 = flipped.chunks(4).map(|c| (c[0] as f32 + c[1] as f32 + c[2] as f32) / 3.0).sum::<f32>() / (wu * hu) as f32;
            let path = format!("{out}_{}.png", i.name);
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), W as u32, H as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&flipped).unwrap();
            println!(
                "{:32} {:6.1} MiB GPU, {:7} tris total, view {:4} draws {:6}k tris, mean {:5.1}, ambient {:?}, load {:5.0} ms",
                i.name,
                scene.gpu_bytes() as f32 / 1048576.0,
                scene.stats.triangles,
                r.stats.draws,
                r.stats.triangles / 1000,
                mean,
                i.ambient,
                load_ms
            );
            scene.free(&mut r);
        }
        return;
    }
    let hour: Option<f32> = std::env::var("NVV_HOUR").ok().and_then(|s| s.parse().ok());
    let hours: Vec<f32> = std::env::var("NVV_HOURS").ok().map(|s| s.split(',').filter_map(|h| h.trim().parse().ok()).collect()).unwrap_or_default();
    let fog_far = if use_lod { 30000.0 } else { 14000.0 };
    let light = Lighting { fog_near: fog_far * 0.3, fog_far, ..Lighting::default() };
    let proj = Mat4::perspective_rh_gl(65f32.to_radians(), W as f32 / H as f32, 10.0, fog_far + 2000.0);
    let mut lod = (use_lod && view_world == WASTELAND_NV).then(|| CookedWorld::new_lod(&dir, WASTELAND_NV, StreamConfig { radius: 2, unload_radius: 3, upload_budget_ms: 2.0, max_in_flight: 3 }));
    let mut world = CookedWorld::new(&dir, view_world, StreamConfig { radius, unload_radius: radius + 1, upload_budget_ms: 4.0, max_in_flight: 3 });
    let spawn = |job: Box<dyn FnOnce() + Send>| {
        std::thread::spawn(job);
    };

    // Start: Goodsprings, wait until the first cells are in (the game shows a loading screen).
    // NVV_START=x,y: start over that world position instead of Goodsprings.
    let start: Vec<f32> = std::env::var("NVV_START").ok().map(|v| v.split(',').filter_map(|p| p.trim().parse().ok()).collect()).unwrap_or_default();
    let mut eye = if start.len() == 2 { Vec3::new(start[0], start[1], 8600.0) } else { Vec3::new(-71680.0, 300.0, 8600.0) };
    let t0 = std::time::Instant::now();
    while !world.settled(eye) || lod.as_ref().is_some_and(|l| !l.settled(eye)) {
        world.update(&mut r, eye, &spawn);
        if let Some(l) = lod.as_mut() {
            l.update(&mut r, eye, &spawn);
        }
    }
    println!("initial {}x{} load: {:.0} ms, {} cells", 2 * radius + 1, 2 * radius + 1, t0.elapsed().as_secs_f32() * 1000.0, world.stats.resident);

    if !hours.is_empty() {
        let sky = sky.as_ref().expect("NVV_HOURS needs cooked/sky");
        let dir_v = Vec3::new(heading.cos(), heading.sin(), 0.0);
        let pitch: f32 = std::env::var("NVV_PITCH").ok().and_then(|s| s.parse().ok()).unwrap_or(-60.0);
        if let Some(g) = world.height_at(eye.x, eye.y) {
            eye.z = g + 180.0;
        }
        for h in &hours {
            let (wu, hu) = (W as usize, H as usize);
            // NVV_WEATHER=<editor ID>: that weather instead of the climate's (the weather
            // system's choice, as `nvv_game::weather` gives it).
            let f = match std::env::var("NVV_WEATHER").ok().and_then(|n| sky.data.weathers.iter().position(|w| w.name.eq_ignore_ascii_case(&n))) {
                Some(i) => sky.frame_of(*h, &light, i, None),
                None => sky.frame(*h, &light).unwrap(),
            };
            let vp = proj * Mat4::look_at_rh(eye, eye + dir_v * 1000.0 + Vec3::new(0.0, 0.0, pitch), Vec3::Z);
            draw_world(&mut r, &world, lod.as_ref(), &vp, eye, &f.light, f.clear, 3500.0, 14000.0, &Environment { sky: Some((sky, &f)), water: water.as_ref(), actors: actor_env, spawn: None, seconds: std::env::var("NVV_T").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0) });
            // NVV_NVHUD=hud|pause|wait: the original's HUD, pause menu or wait menu over the
            // view (`nvv_game::hud`), instead of the test overlay below.
            if let (Ok(which), Some(u)) = (std::env::var("NVV_NVHUD"), ui.as_mut()) {
                let art = nvv_game::hud::HudArt::load(&mut r, &dir);
                match which.as_str() {
                    "pause" => {
                        nvv_game::hud::draw_pause_screen(u, &art);
                        nvv_game::hud::draw_column(u, &[("CONTINUE", true), ("SAVE", true), ("LOAD", true), ("SETTINGS", false), ("QUIT", true)], 1, true);
                    }
                    "wait" => nvv_game::hud::draw_wait(u, &art, "Hours to pass", 8, "8 hours (22:00)", "19.10.81, 14:00", "Wait", "Cancel", false),
                    "achievement" => {
                        assert!(nvv_game::hud::draw_achievement_notice(u, &art, "Logro desbloqueado: Menudo patadón en la cabeza", 1.0));
                    }
                    "loot" | "barter" | "quantity" => {
                        // NVV_NVHUD=loot|barter|quantity: the container or barter menu with
                        // sample rows (`nvv_game::menus`), the item picture NVV_ICON (an
                        // item's FormID hex, default the 9mm pistol's).
                        use nvv_game::menus::{draw_item_menu, draw_quantity, Card, Flow, Half, ItemIcons, ItemMenu, Pad, Row, Tile};
                        let barter = which != "loot";
                        let row = |n: &str, c: i32, p: i32, e: bool, o: bool| Row { name: n.into(), count: c, price: barter.then(|| if p > 0 { p.to_string() } else { "--".into() }), equipped: e, offered: o, dim: false };
                        let mine = vec![row("10mm Pistol", 1, 189, false, false), row(".357 Magnum Round", 48, 1, false, false), row("Bottle Cap Mine", 1, 75, false, false), row("Pre-War Book", 2, 6, false, false), row("Sunset Sarsaparilla", 3, 4, false, false), row("Tin Can", 7, 0, false, false), row("Wonderglue", 1, 18, false, false), row("Whiskey", 2, 6, false, false), row("Abraxo Cleaner", 1, 14, false, false)];
                        let other = vec![row("Gold Bar", 1, 9492, false, barter), row("9mm Pistol", 1, 250, false, false), row("Doctor's Bag", 2, 67, false, false), row("Leather Armor, Reinforced", 1, 214, false, false), row("Stimpak", 6, 75, false, false)];
                        let scroll = [std::cell::Cell::new(0.0f32), std::cell::Cell::new(0.0f32)];
                        let mut icons = ItemIcons::load(&dir);
                        let icon_id = std::env::var("NVV_ICON").ok().and_then(|h| u32::from_str_radix(&h, 16).ok()).unwrap_or(0x000E3778);
                        let icon = icons.show(&mut r, icon_id);
                        let card = Card {
                            icon,
                            tiles: vec![
                                Tile { col: 0, row: 0, title: "DAM".into(), value: "18".into() },
                                Tile { col: 1, row: 0, title: "WG".into(), value: "2".into() },
                                Tile { col: 2, row: 0, title: "VAL".into(), value: "250".into() },
                                Tile { col: 2, row: -1, title: "STR".into(), value: "2".into() },
                            ],
                            condition: Some(0.72),
                            wide: Some("9mm Round (36)".into()),
                        };
                        let m = ItemMenu {
                            barter,
                            left: Half { title: "ITEMS", figure: if barter { "Caps   312" } else { "Wg   52/200" }, rows: &mine, sel: None, scroll: &scroll[0] },
                            right: Half { title: if barter { "Chet" } else { "Footlocker" }, figure: if barter { "Caps   800" } else { "" }, rows: &other, sel: Some(1), scroll: &scroll[1] },
                            focus: 1,
                            card: Some(&card),
                            flow: if barter { Flow::Caps { amount: 9492, to_player: false, afford: false } } else { Flow::Item { to_player: true } },
                            buttons: [(if barter { "Accept" } else { "Take All" }, Pad::Square, true), ("Exit", Pad::Circle, true)],
                            subtitle: if barter { "You don't have enough caps." } else { "Took Stimpak (2)" },
                        };
                        draw_item_menu(u, &art, &m);
                        if which == "quantity" {
                            draw_quantity(u, &art, "How many?", "OK", "Cancel", 4, 6);
                        }
                    }
                    "talk" => {
                        nvv_game::menus::draw_talk_line(u, "Sunny Smiles", "{friendly}Hey there. I'm Sunny Smiles. Doc Mitchell asked me to show you the ropes, so if you're ready, follow me out back behind the saloon.");
                    }
                    "choices" => {
                        let cs: Vec<(String, bool)> = [
                            ("Sure, I'll come with you.", false),
                            ("What's in it for me?", true),
                            ("[Speech 25] I'm sure a seasoned survivalist like you could teach me plenty, if you've got the time to spare for it.", false),
                            ("Tell me about Goodsprings.", false),
                            ("Who's that dog?", false),
                            ("Goodbye.", false),
                        ]
                        .iter()
                        .map(|(t, d)| (t.to_string(), *d))
                        .collect();
                        let sel = std::env::var("NVV_SEL").ok().and_then(|s| s.parse().ok()).unwrap_or(2);
                        nvv_game::menus::draw_talk_choices(u, "Sunny Smiles", &cs, sel);
                    }
                    "subtitle" => {
                        use nvv_game::hud::{CompassMark, EnemyBar, MarkKind, SneakWord};
                        let h = (90.0 - heading.to_degrees()).rem_euclid(360.0);
                        let marks = vec![
                            CompassMark { bearing: h - 20.0, kind: MarkKind::Actor { hostile: false } },
                            CompassMark { bearing: h + 8.0, kind: MarkKind::Actor { hostile: true } },
                            CompassMark { bearing: h - 35.0, kind: MarkKind::Place { found: true } },
                            CompassMark { bearing: h + 30.0, kind: MarkKind::Place { found: false } },
                            CompassMark { bearing: h + 120.0, kind: MarkKind::Quest },
                        ];
                        let v = nvv_game::hud::HudView {
                            health: 0.8,
                            ap: 0.6,
                            ap_queued: 0.0,
                            heading: h,
                            condition: Some(0.7),
                            ammo: Some((13, 120)),
                            ammo_label: Some("JHP".into()),
                            alpha: 1.0,
                            marks,
                            sneak: Some(SneakWord::Caution),
                            enemy: Some(EnemyBar { name: "Bark Scorpion".into(), health: 0.62, hostile: true, dt_shield: Some(false), preview: 0.0, time: 0.0 }),
                            // Hardcore's words: thirsty (Minor), hungry (Advanced), RAD red, one limb.
                            needs: {
                                use nvv_game::hud::NeedLook;
                                [Some(NeedLook::Faded), Some(NeedLook::Normal), None, Some(NeedLook::Red), Some(NeedLook::Normal)]
                            },
                            time: 0.0,
                            radiation: Some(("+9".into(), 240.0)),
                        };
                        nvv_game::hud::draw_hud(u, &art, &v);
                        nvv_game::hud::draw_notice(u, &art, "You are now Well Rested!", 1.0);
                        nvv_game::menus::draw_subtitle(u, "{angry}You'd better watch yourself around here, stranger. Powder Gangers don't take kindly to folks poking around.", 1.0);
                    }
                    "pipitems" => {
                        // The Pip-Boy's ITEMS page on its 1024 × 768 canvas, stretched over the view.
                        use nvv_game::pipboy::{InvRow, PipBoy, Status, Tab};
                        let mut pip = PipBoy::new(&[]);
                        pip.open = true;
                        pip.set_tab(Tab::Items);
                        pip.art = nvv_game::pipboy::Art::load(&mut r, &dir);
                        let row = |id: u32, name: &str, count: i32, equipped: bool| InvRow { tab: 0, id, name: name.into(), count, equipped, weight: 2.0, value: 250 };
                        pip.inv = vec![row(0x000E3778, "9mm Pistol", 1, true), row(1, "Varmint Rifle", 1, false), row(2, "Single Shotgun", 1, false), row(3, "Hunting Rifle, Extended Magazines", 1, false)];
                        let mut icons = nvv_game::menus::ItemIcons::load(&dir);
                        let icon = icons.show(&mut r, 0x000E3778);
                        use nvv_game::menus::{Card, Tile};
                        pip.card = Some(Card {
                            icon,
                            tiles: vec![
                                Tile { col: 0, row: 0, title: "DAM".into(), value: "18".into() },
                                Tile { col: 1, row: 0, title: "WG".into(), value: "2".into() },
                                Tile { col: 2, row: 0, title: "VAL".into(), value: "250".into() },
                                Tile { col: 2, row: -1, title: "STR".into(), value: "2".into() },
                            ],
                            condition: Some(0.72),
                            wide: Some("9mm Round (36)".into()),
                        });
                        let st = Status {
                            name: "Courier", health: 95.0, max_health: 110.0, kills: 3, hour: 14.0, location: "Goodsprings", weapon: "9mm Pistol", damage: 18.0, mag: 13, clip: 13, reserve: 36, ammo: "9mm",
                            pos: glam::Vec3::ZERO, yaw: 0.0, stimpaks: 4, caps: 312, other_ammo: Vec::new(), level: 2, xp: 220, next_xp: Some(350), special: &[5, 5, 5, 5, 5, 5, 5], skills: &[], points: 0,
                            weight: (52.4, 200.0), dt: 6.0, ap: (72.0, 80.0), date: "10.19.81, 14:00",
                        };
                        // NVV_PIP=special|skills|perks|quests|notes|radio: another page.
                        let skills: Vec<(String, u32)> = ["Barter", "Energy Weapons", "Explosives", "Guns", "Lockpick", "Medicine", "Melee Weapons", "Repair", "Science", "Sneak", "Speech", "Survival", "Unarmed"].iter().map(|n| (n.to_string(), 15)).collect();
                        let st = Status { skills: &skills, ..st };
                        let page = std::env::var("NVV_PIP").unwrap_or_default();
                        pip.perks = vec!["Intense Training".into(), "Black Widow".into()];
                        pip.quests = vec![
                            ("Ain't That a Kick in the Head".into(), vec![("Talk to Sunny Smiles about the geckos.".into(), true), ("Find the man in the checkered coat who shot you in the head and left you for dead in Goodsprings.".into(), false)], false),
                            ("Back in the Saddle".into(), vec![("Meet Sunny Smiles behind the saloon.".into(), false)], false),
                            ("By a Campfire on the Trail".into(), vec![("Talk to Sunny Smiles.".into(), true)], true),
                        ];
                        pip.radio = vec![("Radio New Vegas".into(), true), ("Mojave Music Radio".into(), false), ("Emergency Radio Broadcast".into(), false)];
                        let tab = match page.as_str() {
                            "special" => Some((Tab::Stats, 1usize)),
                            "skills" => Some((Tab::Stats, 2)),
                            "perks" => Some((Tab::Stats, 3)),
                            "quests" => Some((Tab::Data, 2)),
                            "radio" => Some((Tab::Data, 4)),
                            "general" | "reps" => Some((Tab::Stats, 4)),
                            _ => None,
                        };
                        // NVV_PIP=cnd|rad|eff: the Status page's views, a hurt and irradiated player.
                        if let Some(view) = ["cnd", "rad", "eff"].iter().position(|v| *v == page) {
                            pip.set_tab(Tab::Stats);
                            pip.sub[0] = 0;
                            pip.card = None;
                            for _ in 0..view {
                                pip.input(nvv_game::pipboy::Buttons { down: true, ..Default::default() });
                            }
                            let sp = &mut pip.status_page;
                            sp.limbs = [1.0, 0.65, 0.4, 1.0, 0.0, 0.85];
                            sp.rad_resist = 8.0;
                            sp.rads = 236.0;
                            sp.counts = [4, 1, 2, 3];
                            sp.effects = vec![("Vault 21 Jumpsuit".into(), "Speech +2, Melee Weap. +2".into()), ("Buffout".into(), "STR +2, END +3, HP +60".into()), ("Psycho".into(), "Damage +25%".into())];
                        }
                        // NVV_PIP=general|reps: the General page's statistics and karma, or the
                        // reputations.
                        {
                            use nvv_game::pipboy::{Karma, Reputation};
                            let figures = [3, 12, 9, 21, 4, 2, 6, 0, 1, 3];
                            pip.general.stats = ["Quests Completed", "Locations Discovered", "People Killed", "Creatures Killed", "Locks Picked", "Computers Hacked", "Stimpaks Taken", "Rad-X Taken", "RadAway Taken", "Chems Taken"].iter().zip(figures).map(|(n, v)| (n.to_string(), v.to_string())).collect();
                            pip.general.karma = Some(Karma { word: "Good".into(), picture: "karma_good".into(), title: "Pilgrim".into(), value: 320 });
                            pip.general.reputations = vec![
                                Reputation { name: "Goodsprings".into(), title: "Trusted".into(), fame: 24, infamy: 0 },
                                Reputation { name: "Powder Gangers".into(), title: "Despised".into(), fame: 0, infamy: 30 },
                            ];
                            pip.general_reputations = page == "reps";
                        }
                        // NVV_PIP=mods: the Varmint Rifle's mods.
                        if page == "mods" {
                            use nvv_game::pipboy::{ModList, ModRow};
                            pip.mods = Some(ModList {
                                weapon: 0x000E3778,
                                name: "Varmint Rifle".into(),
                                rows: vec![
                                    ModRow { item: 1, name: "Varmint Rifle Extended Mags".into(), count: 0, attached: true, effect: "Ammunition capacity + 3".into() },
                                    ModRow { item: 2, name: "Varmint Rifle Night Scope".into(), count: 1, attached: false, effect: "Zoom increased".into() },
                                    ModRow { item: 3, name: "Varmint Rifle Silencer".into(), count: 2, attached: false, effect: "Silenced".into() },
                                ],
                                sel: 1,
                            });
                        }
                        // NVV_PIP=repair: the 9mm Pistol's repair list.
                        if page == "repair" {
                            use nvv_game::pipboy::{RepairList, RepairRow};
                            pip.repair = Some(RepairList {
                                item: 0x000E3778,
                                name: "9mm Pistol".into(),
                                condition: 0.42,
                                parts: vec![
                                    RepairRow { id: 0x000E3778, name: "9mm Pistol".into(), condition: 0.61, count: 1, after: 0.68 },
                                    RepairRow { id: 0x000E3778, name: "9mm Pistol".into(), condition: 0.25, count: 2, after: 0.55 },
                                    RepairRow { id: 5, name: "Weapon Repair Kit".into(), condition: 0.9, count: 3, after: 0.79 },
                                ],
                                sel: 0,
                            });
                        }
                        if let Some((t, sub)) = tab {
                            pip.set_tab(t);
                            pip.sub[match t { Tab::Stats => 0, Tab::Items => 1, Tab::Data => 2 }] = sub;
                            pip.card = None;
                            pip.stat = pip.selected_stat(&skills).and_then(|(kind, name)| icons.stat(&mut r, kind, &name));
                        }
                        pip.draw(u, &st);
                        u.draw_to(&mut r, 1024.0, 768.0, false);
                    }
                    "craft" => {
                        use nvv_game::menus::{draw_recipe_menu, Card, ItemIcons, Pad, RecipeMenu, Row, Tile};
                        let row = |n: &str, dim: bool| Row { name: n.into(), count: 1, dim, ..Row::default() };
                        let rows = vec![row("Antivenom (2)", true), row("Atomic Cocktail (4)", true), row("Battle Brew", true), row("Bighorner Steak", false), row("Black Blood Sausage", true), row("Black Coffee", false), row("Blood Sausage", true), row("Bloatfly Slider", false)];
                        let scroll = std::cell::Cell::new(0.0f32);
                        let mut icons = ItemIcons::load(&dir);
                        let icon = icons.show(&mut r, 0x000E3778);
                        let card = Card { icon, tiles: vec![Tile { col: 1, row: 0, title: "WG".into(), value: "1".into() }, Tile { col: 2, row: 0, title: "VAL".into(), value: "15".into() }], condition: None, wide: None };
                        let ingredients = vec![("Bighorner Meat (2/1)".to_string(), true), ("Barrel Cactus Fruit (0/1)".to_string(), false)];
                        let m = RecipeMenu {
                            title: "RECIPES",
                            rows: &rows,
                            sel: Some(3),
                            scroll: &scroll,
                            made_at: "Campfire",
                            skill_word: "Skill",
                            ingredients_word: "Ingredients",
                            skill: Some(("Survival (45/30)".into(), true)),
                            ingredients: &ingredients,
                            card: Some(&card),
                            buttons: [("Accept", Pad::Cross, false), ("Exit", Pad::Circle, true)],
                            subtitle: "",
                        };
                        draw_recipe_menu(u, &art, &m);
                    }
                    "wheel" => {
                        // The companion wheel: Boone's, Use Stimpak picked.
                        use nvv_game::wheel::{Button, WheelArt};
                        let art = WheelArt::load(&mut r, &dir);
                        let b = |l: &str, alt: bool, enabled: bool, ctx: Option<&str>| Button { label: l.into(), alt, enabled, context: ctx.map(str::to_string), reason: None };
                        let buttons = vec![
                            b("Aggressive", false, true, None),
                            b("Heal", false, true, Some("HP 214/285
Stimpak 4")),
                            b("Wait", false, true, None),
                            b("Talk", false, true, None),
                            b("Step Back", false, true, None),
                            b("Far", false, true, None),
                            b("Inventory", false, false, Some("Weight 95/150")),
                            b("Melee", true, true, None),
                        ];
                        let sel = std::env::var("NVV_SEL").ok().and_then(|s| s.parse().ok()).or(Some(1));
                        nvv_game::wheel::draw(u, &art, &buttons, sel, false, Some("Let's get moving."));
                    }
                    "message" => {
                        let text = "Welcome to the Mojave Wasteland.\n\nPress X) to wake up, then look around: the doctor's house is safe, and the town outside is waiting for you. This line runs long to show how the box wraps its text at the original's width.";
                        nvv_game::menus::draw_message(u, "Vance's Gun", text, &["OK", "Not now"], Some(0));
                    }
                    _ => {
                        let v = nvv_game::hud::HudView { health: 0.8, ap: 0.6, heading: (90.0 - heading.to_degrees()).rem_euclid(360.0), condition: Some(0.7), ammo: Some((13, 120)), ammo_label: Some("JHP".into()), alpha: 1.0, ..Default::default() };
                        nvv_game::hud::draw_hud(u, &art, &v);
                        if let Some(t) = art.crosshair {
                            let s = 64.0 * nvv_game::mainmenu::UNIT;
                            u.image(t, 480.0 - s * 0.5, 272.0 - s * 0.5, s, s, [0.0, 0.0, 1.0, 1.0], nvv_render::ui::AMBER);
                        }
                    }
                }
                u.draw(&mut r);
            } else if let Some(u) = ui.as_mut() {
                use nvv_render::ui::{Align, AMBER};
                u.rect(478.0, 271.0, 4.0, 2.0, AMBER);
                u.rect(479.0, 270.0, 2.0, 4.0, AMBER);
                let verb = u.string("sTargetTypeOpenDoor").to_string();
                u.text(3, 480.0, 300.0, 1.0, AMBER, Align::Center, &format!("X) {verb}"));
                u.text(3, 480.0, 326.0, 1.0, AMBER, Align::Center, "Casa de Doc Mitchell");
                let world_name = u.string("world").to_string();
                u.text(1, 480.0, 60.0, 1.0, AMBER, Align::Center, &world_name);
                u.text(2, 20.0, 500.0, 1.0, AMBER, Align::Left, "VIDA 100  ñ á é í ó ú ¿?");
                u.draw(&mut r);
            }
            let mut px = vec![0u8; wu * hu * 4];
            unsafe {
                r.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
            }
            let mut flipped = vec![0u8; wu * hu * 4];
            for y in 0..hu {
                flipped[y * wu * 4..(y + 1) * wu * 4].copy_from_slice(&px[(hu - 1 - y) * wu * 4..(hu - y) * wu * 4]);
            }
            let path = format!("{out}_h{:04.1}.png", h);
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), W as u32, H as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&flipped).unwrap();
            let sky_px = &flipped[(20 * wu + wu / 2) * 4..(20 * wu + wu / 2) * 4 + 3];
            let ground_px = &flipped[((hu - 40) * wu + wu / 2) * 4..((hu - 40) * wu + wu / 2) * 4 + 3];
            let ast = actors.as_ref().map(|a| a.borrow().stats);
            println!("{h:5.1} h {:24} sky {:?} ground {:?} actors {:?} -> {path}", sky.weather_name(&f), sky_px, ground_px, ast);
        }
        return;
    }
    // NVV_PIPBOY=1: the Pip-Boy over the start view, one frame per tab (`<out>_pip<tab>.png`),
    // with the markers within 20,000 units found.
    if std::env::var("NVV_PIPBOY").is_ok() {
        use nvv_game::pipboy::{Art, PipBoy, Status, Tab};
        let markers: Vec<(String, Vec3)> = std::fs::read_to_string(dir.join("places.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let mut f = l.splitn(4, ' ');
                let (x, y, z) = (f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.parse().ok()?);
                Some((f.next()?.to_string(), Vec3::new(x, y, z)))
            })
            .collect();
        let mut pip = PipBoy::new(&markers);
        pip.radio = vec![("Radio New Vegas".into(), true), ("Mojave Music Radio".into(), false), ("Black Mountain Radio".into(), false)];
        let feet = Vec3::new(eye.x, eye.y, world.height_at(eye.x, eye.y).unwrap_or(eye.z));
        for m in pip.markers.clone() {
            if std::env::var("NVV_PIPBOY_ALL").is_ok() || m.pos.truncate().distance(feet.truncate()) < 20000.0 {
                pip.discover(nvv_game::pipboy::MOJAVE, m.pos);
            }
        }
        pip.art = Art::load(&mut r, &dir);
        let map_bytes = std::fs::read(dir.join("map").join("worldmap.dds")).ok();
        let corners = std::fs::read_to_string(dir.join("map").join("map.txt")).ok().and_then(|t| nvv_game::pipboy::WorldMap::corners(&t));
        if let (Some(b), Some((nw, se))) = (map_bytes, corners) {
            let gl = &r.gl;
            if let Some(t) = r.textures.load_dds(gl, "worldmap", &b, 0) {
                pip.map = Some(nvv_game::pipboy::WorldMap { texture: t, nw, se });
            }
        }
        let mut rig = nvv_render::pipboy::PipBoyRig::load(&mut r, &dir).expect("pipboy rig");
        rig.open();
        rig.update(1.0);
        let eye_at = feet + Vec3::new(0.0, 0.0, 118.0);
        let dir_v = Vec3::new(heading.cos(), heading.sin(), 0.0);
        let light = sky.as_ref().and_then(|s| s.frame(12.0, &light)).map_or(light, |f| f.light);
        let vp = proj * Mat4::look_at_rh(eye_at, eye_at + dir_v, Vec3::Z);
        while !world.settled(eye_at) {
            world.update(&mut r, eye_at, &spawn);
        }
        let pages: Vec<(Tab, usize)> = match std::env::var("NVV_PIPBOY_PAGES") {
            Ok(_) => vec![(Tab::Stats, 0), (Tab::Stats, 1), (Tab::Stats, 2), (Tab::Items, 0), (Tab::Items, 2), (Tab::Items, 4), (Tab::Data, 0), (Tab::Data, 1), (Tab::Data, 4)],
            Err(_) => vec![(Tab::Stats, 0)],
        };
        let skills: Vec<(String, u32)> = ["Barter", "Energy Weapons", "Explosives", "Guns", "Lockpick", "Medicine", "Melee Weapons", "Repair", "Science", "Sneak", "Speech", "Survival", "Unarmed"].iter().map(|n| (n.to_string(), 15)).collect();
        for (tab, sub) in pages {
            pip.set_tab(tab);
            for _ in 0..sub {
                pip.input(nvv_game::pipboy::Buttons { sub_right: true, ..Default::default() });
            }
            while pip.page().1 != sub {
                pip.input(nvv_game::pipboy::Buttons { sub_right: true, ..Default::default() });
            }
            let env_f = sky.as_ref().and_then(|s| s.frame(12.0, &light));
            draw_world(&mut r, &world, lod.as_ref(), &vp, eye_at, &light, env_f.as_ref().map_or([0.6, 0.7, 0.8, 1.0], |f| f.clear), 3500.0, 14000.0, &Environment { sky: sky.as_ref().zip(env_f.as_ref()), water: water.as_ref(), actors: actor_env, spawn: None, seconds: 0.0 });
            let st = Status { name: "Courier", health: 178.0, max_health: 200.0, kills: 3, hour: 10.25, location: "Mojave Wasteland", weapon: "9mm Pistol", damage: 16.0, mag: 9, clip: 13, reserve: 107, ammo: "9mm", pos: feet, yaw: heading, stimpaks: 3, caps: 42, other_ammo: vec![("E_Cell".into(), 8)], level: 2, xp: 332, next_xp: Some(550), special: &[5, 5, 5, 5, 5, 5, 5], skills: &skills, points: 0, weight: (52.0, 200.0), dt: 6.0, ap: (80.0, 80.0), date: "10.19.81, 10:15" };
            let u = ui.as_mut().unwrap();
            // The world dimmed behind the Pip-Boy.
            u.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 0.45]);
            u.draw(&mut r);
            // The menu into the glass's texture, then the Pip-Boy, then the tab's button glow.
            let region = rig.screen_region();
            rig.screen.begin(&r.gl, [0.0, 0.0, 0.0, 1.0], region);
            pip.draw(u, &st);
            u.draw_to(&mut r, 1024.0, 768.0, true);
            rig.screen.end(&r.gl);
            rig.draw(&mut r, W as f32, H as f32);
            if let Some(g) = rig.glow {
                let k = nvv_game::pipboy::TABS.iter().position(|t| t.0 == pip.tab).unwrap_or(0);
                let (bx, by) = rig.layout.buttons[k];
                u.image(g, bx - 30.0, by - 30.0, 60.0, 60.0, [0.0, 0.0, 1.0, 1.0], [1.0, 0.75, 0.4, 1.0]);
                u.draw(&mut r);
            }
            let (wu, hu) = (W as usize, H as usize);
            let mut px = vec![0u8; wu * hu * 4];
            unsafe {
                r.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
            }
            let mut flipped = vec![0u8; wu * hu * 4];
            for y in 0..hu {
                flipped[y * wu * 4..(y + 1) * wu * 4].copy_from_slice(&px[(hu - 1 - y) * wu * 4..(hu - y) * wu * 4]);
            }
            let path = format!("{out}_pip{tab:?}{sub}.png");
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), W as u32, H as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&flipped).unwrap();
            println!("{tab:?} {sub} -> {path}");
        }
        return;
    }
    // NVV_TALK=<ref>: stand in front of that NPC and walk its cooked conversation (greeting,
    // choices, the first choice, its choices...), saving a frame of the box at each step.
    if let Ok(who) = std::env::var("NVV_TALK") {
        use nvv_game::dialogue::{self, Conversation, Talk};
        let npc = u32::from_str_radix(who.trim_start_matches("0x"), 16).expect("NVV_TALK=<hex ref>");
        let text = std::fs::read_to_string(dialogue::file(&dir, npc)).expect("no cooked conversation");
        let conv = Conversation::parse(&text).expect("conversation");
        let idx = actors.as_ref().unwrap().borrow().placed.iter().position(|p| p.form_id == npc).expect("NPC not in actors.txt");
        let (pos, rz) = {
            let a = actors.as_ref().unwrap().borrow();
            (a.states[idx].pos, a.states[idx].rot_z)
        };
        let facing = Vec3::new(rz.sin(), rz.cos(), 0.0);
        let feet = pos + facing * 130.0;
        let eye_at = feet + Vec3::new(0.0, 0.0, 118.0);
        let look = pos + Vec3::new(0.0, 0.0, 100.0);
        let talkers = dialogue::scan(&dir);
        println!("{} conversations cooked; in reach: {:?}", talkers.len(), dialogue::npc_in_reach(&actors.as_ref().unwrap().borrow(), nvv_cooked::interiors::Place::Exterior(WASTELAND_NV), feet, (look - eye_at).normalize(), &talkers));
        while !world.settled(eye_at) {
            world.update(&mut r, eye_at, &spawn);
        }
        let mut talk = Talk::new(conv, idx);
        let light = sky.as_ref().and_then(|s| s.frame(12.0, &light)).map_or(light, |f| f.light);
        let vp = proj * Mat4::look_at_rh(eye_at, look, Vec3::Z);
        for step in 0..8 {
            for _ in 0..20 {
                world.update(&mut r, eye_at, &spawn);
                let env_f = sky.as_ref().and_then(|s| s.frame(12.0, &light));
                draw_world(&mut r, &world, lod.as_ref(), &vp, eye_at, &light, env_f.as_ref().map_or([0.6, 0.7, 0.8, 1.0], |f| f.clear), 3500.0, 14000.0, &Environment { sky: sky.as_ref().zip(env_f.as_ref()), water: water.as_ref(), actors: actor_env, spawn: None, seconds: 0.0 });
            }
            let u = ui.as_mut().unwrap();
            dialogue::draw_box(u, &talk, true);
            u.draw(&mut r);
            match talk.view() {
                Some(dialogue::View::Line(l)) => println!("step {step}: says {l}"),
                Some(dialogue::View::Choices(cs, s)) => println!("step {step}: {} choices, selected {s}: {}", cs.len(), cs[s].text),
                None => println!("step {step}: over"),
            }
            let (wu, hu) = (W as usize, H as usize);
            let mut px = vec![0u8; wu * hu * 4];
            unsafe {
                r.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
            }
            let mut flipped = vec![0u8; wu * hu * 4];
            for y in 0..hu {
                flipped[y * wu * 4..(y + 1) * wu * 4].copy_from_slice(&px[(hu - 1 - y) * wu * 4..(hu - y) * wu * 4]);
            }
            let path = format!("{out}_talk{step}.png");
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), W as u32, H as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&flipped).unwrap();
            if matches!(talk.view(), Some(dialogue::View::Choices(..))) && step == 1 {
                talk.select(1);
            }
            if !talk.advance() {
                println!("conversation over after step {step}");
                break;
            }
        }
        return;
    }
    // NVV_FIGHT=1: stand at the start, aim at the nearest hostile actor and keep firing for
    // `seconds`, logging the fight and saving four frames.
    if std::env::var("NVV_FIGHT").is_ok() {
        let mut combat = nvv_game::combat::Combat::new();
        combat.arms = nvv_game::arms::Arms::load(&dir);
        if let Some(a) = &actors {
            let mut a = a.borrow_mut();
            for i in 0..a.placed.len() {
                if let Some(g) = combat.arms.gun_of(a.placed[i].form_id) {
                    a.held.insert(i, g.model.clone());
                }
            }
        }
        // NVV_NONAV=1: no navmesh (creatures straight at the player, as before).
        let mut nav = nvv_game::nav::NavWorld::new(&dir);
        nav.sync = true;
        let use_nav = std::env::var("NVV_NONAV").is_err();
        let mut gun = nvv_game::weapon::Gun::new(nvv_game::weapon::WeaponDef::load(&dir).unwrap_or_else(nvv_game::weapon::WeaponDef::fallback));
        let held = gun.def.model.as_ref().map(|m| nvv_render::actors::ViewModel::load(&mut r, &dir, m).expect("weapon model"));
        println!("weapon: {} ({} damage, {} rounds, {:.2} s between shots, {:.2} s reload), model {:?}", gun.def.name, gun.def.damage, gun.def.clip, gun.def.delay, gun.def.reload, held.as_ref().map(|h| h.triangles));
        let gun_proj = Mat4::perspective_rh_gl(55f32.to_radians(), W as f32 / H as f32, 1.0, 300.0);
        let mut shot_frames: Vec<usize> = Vec::new();
        let mixer = nvv_audio::Mixer::shared();
        let mut snd = nvv_game::sound::GameSound::load(&dir, mixer.clone());
        let mut pcm: Vec<i16> = Vec::new();
        let place = nvv_cooked::interiors::Place::Exterior(WASTELAND_NV);
        let feet = Vec3::new(eye.x, eye.y, world.height_at(eye.x, eye.y).unwrap_or(eye.z));
        let eye_at = feet + Vec3::new(0.0, 0.0, 118.0);
        let frames = (seconds * 30.0) as usize;
        let light = sky.as_ref().and_then(|s| s.frame(12.0, &light)).map_or(light, |f| f.light);
        for f in 0..frames {
            // Aim at the nearest living hostile.
            let aim = {
                let a = actors.as_ref().unwrap().borrow();
                (0..a.placed.len())
                    .filter(|&i| (a.placed[i].aggression >= 1 || combat.arms.hostile.contains_key(&a.placed[i].form_id)) && !a.states[i].dead && a.states[i].pos.distance(feet) < 3000.0)
                    .filter_map(|i| a.bounds(i).map(|(c, _)| c))
                    .min_by(|x, y| x.distance(feet).total_cmp(&y.distance(feet)))
            };
            let dir = aim.map_or(Vec3::new(heading.cos(), heading.sin(), 0.0), |c| (c - eye_at).normalize());
            let hold: f32 = std::env::var("NVV_HOLD").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
            // The trigger pulled every fourth frame from `hold` on.
            let pull = f as f32 / 30.0 >= hold && f % 4 == 0;
            let gev = gun.update(pull, false, combat.dead_for.is_none(), 0.0, 1.0 / 30.0);
            let mut shot = None;
            for e in &gev {
                snd.gun(&gun.def, e);
                if *e == nvv_game::weapon::GunEvent::Shot {
                    shot = Some(gun.def.damage);
                    shot_frames.push(f);
                }
                if *e != nvv_game::weapon::GunEvent::Shot {
                    println!("t {:4.1} {e:?} ({}/{})", f as f32 / 30.0, gun.mag, gun.reserve);
                }
            }
            nav.update(place, feet, &|_| {});
            let ev = combat.update(&mut actors.as_ref().unwrap().borrow_mut(), place, eye_at, dir, feet, shot, 1.0 / 30.0, &|x, y| world.height_at(x, y), use_nav.then_some(&nav), &mut |a: Vec3, b: Vec3| {
                let n = ((b - a).length() / 256.0).ceil().max(1.0) as i32;
                (1..n).all(|k| {
                    let p = a.lerp(b, k as f32 / n as f32);
                    !world.height_at(p.x, p.y).is_some_and(|h| h > p.z)
                })
            });
            for &(i, hit, dmg) in &ev.npc_shots {
                let a = actors.as_ref().unwrap().borrow();
                if let Some(g) = combat.arms.gun_of(a.placed[i].form_id) {
                    snd.effect_at(&g.files.clone(), a.states[i].pos + Vec3::new(0.0, 0.0, 110.0), g.min, g.max, eye_at, dir, 1.0);
                }
                println!("t {:4.1} {} shoots: {}", f as f32 / 30.0, a.placed[i].name, if hit { format!("hit -{dmg:.0}, player {:.0}", combat.health) } else { "miss".to_string() });
            }
            for (n, left, killed) in &ev.hits {
                println!("t {:4.1} hit {n}: {left:.0} left{}", f as f32 / 30.0, if *killed { ", killed" } else { "" });
            }
            {
                let a = actors.as_ref().unwrap().borrow();
                for &(i, killed) in &ev.hit_actors {
                    snd.player("impact_flesh", 3, 0.5);
                    snd.creature(a.placed[i].form_id, if killed { "death" } else { "hit" }, a.states[i].pos, eye_at, dir);
                }
                for &(i, _) in &ev.bite_actors {
                    snd.creature(a.placed[i].form_id, "attack", a.states[i].pos, eye_at, dir);
                }
            }
            let mut buf = vec![0i16; 2 * 1600];
            mixer.lock().unwrap().mix(&mut buf);
            pcm.extend_from_slice(&buf);
            for (n, d) in &ev.bites {
                println!("t {:4.1} {n} bites -{d:.0}: player {:.0}", f as f32 / 30.0, combat.health);
            }
            if ev.player_died {
                println!("t {:4.1} player died", f as f32 / 30.0);
            }
            let vp = proj * Mat4::look_at_rh(eye_at, eye_at + dir, Vec3::Z);
            world.update(&mut r, eye_at, &spawn);
            let env_f = sky.as_ref().and_then(|s| s.frame(12.0, &light));
            draw_world(&mut r, &world, lod.as_ref(), &vp, eye_at, &light, env_f.as_ref().map_or([0.6, 0.7, 0.8, 1.0], |f| f.clear), 3500.0, 14000.0, &Environment { sky: sky.as_ref().zip(env_f.as_ref()), water: water.as_ref(), actors: actor_env, spawn: None, seconds: f as f32 / 30.0 });
            if let Some(h) = &held {
                let gvp = gun_proj * Mat4::look_at_rh(eye_at, eye_at + dir, Vec3::Z);
                h.draw(&mut r, &gvp, &gun.held(eye_at, dir), eye_at, &light);
            }
            let extra: Vec<usize> = std::env::var("NVV_FRAMES").ok().map_or(Vec::new(), |v| v.split(',').filter_map(|x| x.parse().ok()).collect());
            if [0, frames / 3, 2 * frames / 3, frames - 1].contains(&f) || extra.contains(&f) || shot_frames.last() == Some(&f) && shot_frames.len() == 2 {
                let (wu, hu) = (W as usize, H as usize);
                let mut px = vec![0u8; wu * hu * 4];
                unsafe {
                    r.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
                }
                let mut flipped = vec![0u8; wu * hu * 4];
                for y in 0..hu {
                    flipped[y * wu * 4..(y + 1) * wu * 4].copy_from_slice(&px[(hu - 1 - y) * wu * 4..(hu - y) * wu * 4]);
                }
                let path = format!("{out}_{f:04}.png");
                let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), W as u32, H as u32);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header().unwrap().write_image_data(&flipped).unwrap();
                println!("frame {f}: player health {:.0}, kills {} -> {path}", combat.health, combat.kills);
            }
        }
        println!("navmesh: {} cells, {} triangles; paths found {}, not found {}", nav.cell_count(), nav.triangle_count(), combat.paths.0, combat.paths.1);
        std::fs::write(format!("{out}_fight.wav"), nvv_audio::wav_bytes(&pcm)).unwrap();
        println!("sound: {} creatures with sounds, {:.1} s -> {out}_fight.wav", snd.creature_count(), pcm.len() as f32 / 2.0 / nvv_audio::RATE as f32);
        return;
    }
    let frames = (seconds * 30.0) as usize;
    let dir_v = Vec3::new(heading.cos(), heading.sin(), 0.0);
    let (mut max_tris, mut max_draws, mut max_upload, mut max_cells, mut max_bytes, mut unloaded_frames) = (0u64, 0u32, 0f32, 0usize, 0usize, 0usize);
    let mut upload_ms: Vec<f32> = Vec::with_capacity(frames);
    let shots = [0, frames / 3, 2 * frames / 3, frames - 1];
    // NVV_WALK=1: walk (330 units/s) with collision instead of flying, logging every second.
    let walk = std::env::var("NVV_WALK").is_ok();
    let mut coll = nvv_phys::CollisionWorld::new(&dir, nvv_phys::Space::Exterior(WASTELAND_NV));
    let mut body = nvv_phys::Character::new(Vec3::new(eye.x, eye.y, world.height_at(eye.x, eye.y).unwrap_or(eye.z)));
    let thread_spawn = |job: Box<dyn FnOnce() + Send>| {
        std::thread::spawn(job);
    };
    if walk {
        while !coll.ready(body.pos) {
            coll.update(body.pos, &thread_spawn);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        println!("walk: collision ready, {} triangles around the start", coll.triangle_count());
    }
    for f in 0..frames {
        if walk {
            coll.update(body.pos, &thread_spawn);
            let st = body.step(&mut coll, &|x, y| world.height_at(x, y), Vec2::new(dir_v.x, dir_v.y) * nvv_phys::RUN_SPEED, false, 1.0 / 30.0);
            eye = body.eye();
            if f % 30 == 0 {
                println!(
                    "walk t {:4.1} s: feet ({:.0}, {:.0}, {:.1}) ground {} vel ({:.0}, {:.0}, {:.0}) contacts {} near tris {}",
                    f as f32 / 30.0, body.pos.x, body.pos.y, body.pos.z, body.on_ground, body.vel.x, body.vel.y, body.vel.z, st.contacts, st.triangles
                );
            }
        } else {
            eye += dir_v * (900.0 / 30.0);
            if let Some(g) = world.height_at(eye.x, eye.y) {
                eye.z = g + 180.0;
            } else {
                unloaded_frames += 1;
            }
        }
        let t = std::time::Instant::now();
        world.update(&mut r, eye, &spawn);
        if let Some(l) = lod.as_mut() {
            l.update(&mut r, eye, &spawn);
        }
        let up = t.elapsed().as_secs_f32() * 1000.0;
        upload_ms.push(up);
        let vp = proj * Mat4::look_at_rh(eye, eye + dir_v * 1000.0 + Vec3::new(0.0, 0.0, -60.0), Vec3::Z);
        let secs = f as f32 / 30.0;
        let frame = hour.and_then(|h| sky.as_ref().and_then(|s| s.frame(h, &light)));
        match (&sky, &frame) {
            (Some(s), Some(f)) => draw_world(&mut r, &world, lod.as_ref(), &vp, eye, &f.light, f.clear, 3500.0, 14000.0, &Environment { sky: Some((s, f)), water: water.as_ref(), actors: actor_env, spawn: None, seconds: secs }),
            _ => draw_world(&mut r, &world, lod.as_ref(), &vp, eye, &light, [0.62, 0.70, 0.80, 1.0], 3500.0, 14000.0, &Environment { water: water.as_ref(), actors: actor_env, spawn: None, ..Default::default() }),
        }
        max_tris = max_tris.max(r.stats.triangles);
        max_draws = max_draws.max(r.stats.draws);
        max_upload = max_upload.max(up);
        max_cells = max_cells.max(world.stats.resident);
        max_bytes = max_bytes.max(world.stats.resident_gpu_bytes);
        if shots.contains(&f) {
            let mut px = vec![0u8; (W * H * 4) as usize];
            unsafe { r.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px))) };
            let mut flipped = Vec::with_capacity(px.len());
            for row in (0..H as usize).rev() {
                flipped.extend_from_slice(&px[row * W as usize * 4..(row + 1) * W as usize * 4]);
            }
            let path = format!("{out}_{f:04}.png");
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), W as u32, H as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.write_header().unwrap().write_image_data(&flipped).unwrap();
            println!("frame {f}: cell {:?}, {} draws, {}k tris, {} cells resident -> {path}", CookedWorld::grid_of(eye), r.stats.draws, r.stats.triangles / 1000, world.stats.resident);
        }
    }
    upload_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let s = &world.stats;
    println!(
        "{frames} frames over {:.0} units: max {}k tris, {} draws | upload ms p50 {:.2} p99 {:.2} max {:.2} | resident max {} cells, {:.1} MiB GPU | loaded {} unloaded {} missing {} | frames with the camera's cell not loaded: {unloaded_frames}",
        seconds * 900.0,
        max_tris / 1000,
        max_draws,
        upload_ms[frames / 2],
        upload_ms[frames * 99 / 100],
        max_upload,
        max_cells,
        max_bytes as f32 / 1048576.0,
        s.loaded,
        s.unloaded,
        s.missing
    );
    drop(window);
}

/// Reads the frame and writes it as a PNG (the rows turned over: GL's first row is the bottom).
fn save_png(r: &Renderer, path: &str) {
    let (wu, hu) = (W as usize, H as usize);
    let mut px = vec![0u8; wu * hu * 4];
    unsafe {
        r.gl.read_pixels(0, 0, W, H, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
    }
    let mut flipped = vec![0u8; wu * hu * 4];
    for y in 0..hu {
        flipped[y * wu * 4..(y + 1) * wu * 4].copy_from_slice(&px[(hu - 1 - y) * wu * 4..(hu - y) * wu * 4]);
    }
    let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path).unwrap()), W as u32, H as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&flipped).unwrap();
    println!("prompts -> {path}");
}

/// NVV_PROMPTS: the interface's key hints with the pad's buttons, screen by screen, laid out
/// as the game draws them (src/world.rs, nvv_game::menus), over a loading picture.
fn prompt_shots(r: &mut Renderer, u: &mut nvv_render::ui::Ui, dir: &std::path::Path, out: &str) {
    use nvv_game::menus::{draw_item_menu, draw_quantity, Card, Flow, Half, ItemMenu, Pad, Row};
    use nvv_render::ui::{Align, AMBER};
    let art = nvv_game::hud::HudArt::load(r, dir);
    let pic = std::fs::read(dir.join("ui").join("loading").join("screen03.dds")).ok().and_then(|b| r.textures.load_dds(&r.gl, "screen03.dds", &b, 0));
    let faint = |a: f32| [AMBER[0], AMBER[1], AMBER[2], a];
    let back = |r: &mut Renderer, u: &mut nvv_render::ui::Ui, dim: f32| {
        unsafe {
            r.gl.clear_color(0.0, 0.0, 0.0, 1.0);
            r.gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
        }
        if let Some(t) = pic {
            let cut = (1.0 - 960.0 / 1088.0) * 0.5;
            u.image(t, 0.0, 0.0, 960.0, 544.0, [cut, 0.0, 1.0 - cut, 1.0], [1.0, 1.0, 1.0, 1.0]);
        }
        u.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, dim]);
    };

    // The world: the crosshair's prompt (world.rs: font 3 at 480, 300), a tutorial's line
    // with the rear touch pad, the repair menu's line at the bottom.
    back(r, u, 0.2);
    u.text(3, 480.0, 270.0, 1.0, AMBER, Align::Center, "Varmint Rifle");
    u.text(3, 480.0, 300.0, 1.0, AMBER, Align::Center, "X) Take");
    u.text(3, 40.0, 40.0, 0.85, AMBER, Align::Left, "Touch TOUCH) on the back to enter V.A.T.S.");
    u.text(3, 480.0, 508.0, 0.85, AMBER, Align::Center, "UP/DOWN) Choose  X) Repair  O) Leave");
    u.draw(r);
    save_png(r, &format!("{out}_prompts_world.png"));

    // V.A.T.S. (world.rs draw_vats): a label of each kind, the arrows, the queue, the rows.
    back(r, u, 0.35);
    let k = nvv_game::mainmenu::UNIT;
    for (kind, (sx, sy), text, name, cond) in [
        (3usize, (470.0f32, 150.0f32), "95%", Some("Head"), 100.0f32),
        (2, (480.0, 260.0), "87% x1", None, 60.0),
        (0, (600.0, 330.0), "64%", None, 30.0),
        (1, (360.0, 330.0), "61%", None, 90.0),
    ] {
        let (bx, by) = match kind {
            0 | 1 => (-75.0, -45.0),
            2 => (-45.0, -35.0),
            _ => (-65.0, -45.0),
        };
        let a = if name.is_some() { 215.0 / 255.0 } else { 1.0 };
        let (x0, y0) = (sx + bx * k, sy + by * k);
        let (bw, bh) = [(256.0, 128.0), (256.0, 128.0), (128.0, 64.0), (128.0, 128.0)][kind];
        if let Some(t) = art.vats_shadow[kind] {
            u.image(t, x0, y0, bw * k, bh * k, [0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 0.0, 0.6 * a]);
        }
        if let Some(t) = art.vats_bracket[kind] {
            u.image(t, x0, y0, bw * k, bh * k, [0.0, 0.0, 1.0, 1.0], faint(a));
        }
        let down = if kind == 2 { 20.0 } else { 0.0 };
        let (tx, align) = match kind {
            0 => (30.0, Align::Left),
            1 => (120.0, Align::Right),
            2 => (43.0, Align::Center),
            _ => (63.0, Align::Center),
        };
        u.text(7, x0 + tx * k, y0 + (45.0 - down) * k, k, faint(a), align, text);
        if let Some(n) = name {
            let nx = match kind {
                0 => 15.0,
                1 => 132.0,
                2 => 40.0,
                _ => 60.0,
            };
            let ny = if kind >= 2 { -15.0 - down - 32.0 } else { -15.0 - down };
            u.text(7, x0 + nx * k, y0 + ny * k, k, faint(a), align, n);
        }
        let (mw, mh) = (70.0 * k, 16.0 * k);
        let fill = cond / 100.0;
        let my = y0 + (25.0 - down) * k;
        let mx = match kind {
            0 => x0 + 26.0 * k,
            1 => x0 + 124.0 * k - mw,
            2 => x0 + 45.0 * k - mw * 0.5,
            _ => x0 + 63.0 * k - mw * 0.5,
        };
        let my = if kind >= 2 { my - 30.0 * k } else { my };
        u.rect(mx, my, mw, mh, faint(0.2 * a));
        u.rect(mx, my, mw * fill, mh, faint(a));
    }
    let (aw, ah) = (86.0 * k, 134.0 * k);
    let ay = 544.0 * 0.5 - ah * 0.5;
    for (x, pic) in [(30.0 * k, art.caps_sell), (960.0 - 30.0 * k - aw, art.caps_buy)] {
        if let Some(t) = pic {
            u.image(t, x, ay, aw, ah, [0.0, 0.0, 1.0, 1.0], AMBER);
        }
    }
    let right = 960.0 - 15.0 * k;
    u.set_button_size(1.5);
    for (j, (label, key, lit)) in [("Select", "X)", true), ("Accept", "TRIANGLE)", true), ("Return", "O)", true), ("Undo", "[])", true), ("Target", "L) R)", true)].into_iter().enumerate() {
        let y = (130.0 + 47.0 * j as f32 + 5.0) * k;
        u.text(7, right - 20.0 * k, y, k, if lit { AMBER } else { faint(0.5) }, Align::Right, &format!("{label}  {key}"));
    }
    u.set_button_size(1.0);
    let row_h = 30.0 * k;
    let bottom = 544.0 - (30.0 + 127.0 + 20.0) * k;
    let x = 960.0 - (30.0 + 65.0 - 15.0) * k;
    for (n, row) in ["Powder Ganger: Head", "Powder Ganger: Torso"].iter().enumerate() {
        u.text(7, x, bottom - (n + 1) as f32 * row_h, k, faint(0.85), Align::Right, row);
    }
    if let Some(t) = art.vats_queue {
        u.image(t, 960.0 - (30.0 + 512.0 - 123.0) * k, 544.0 - (30.0 + 64.0 + 127.0) * k, 512.0 * k, 64.0 * k, [0.0, 0.0, 1.0, 1.0], AMBER);
    }
    u.draw(r);
    save_png(r, &format!("{out}_prompts_vats.png"));

    // The container menu (nvv_game::menus).
    back(r, u, 0.2);
    let rows: Vec<Row> = ["10mm Pistol", "Stimpak", "Bottle Cap", "Purified Water"].iter().map(|n| Row { name: n.to_string(), count: 2, ..Default::default() }).collect();
    let scroll = std::cell::Cell::new(0.0);
    let scroll2 = std::cell::Cell::new(0.0);
    let card = Card::default();
    let m = ItemMenu {
        barter: false,
        left: Half { title: "Courier", figure: "41/150", rows: &rows, sel: Some(1), scroll: &scroll },
        right: Half { title: "Footlocker", figure: "", rows: &rows[..2], sel: None, scroll: &scroll2 },
        focus: 0,
        card: Some(&card),
        flow: Flow::Item { to_player: true },
        buttons: [("Take All", Pad::Cross, true), ("Exit", Pad::Circle, true)],
        subtitle: "",
    };
    draw_item_menu(u, &art, &m);
    u.draw(r);
    save_png(r, &format!("{out}_prompts_container.png"));

    back(r, u, 0.2);
    draw_quantity(u, &art, "How many?", "Accept", "Cancel", 3, 10);
    u.draw(r);
    save_png(r, &format!("{out}_prompts_quantity.png"));

    // Every other screen's line, each at its own size (src/*.rs), one under the other.
    back(r, u, 0.6);
    let lines: [(f32, &str); 13] = [
        (0.85, "LEFT/RIGHT) Ante  []) Auto match  X) Play Caravan  O) Leave"),
        (0.8, "D-PAD) Move  X) Add / take out  []) Random deck  TRIANGLE) Play Caravan  O) Back"),
        (0.7, "X) Choose / place  []) Discard card  TRIANGLE) Throw away a caravan  O) Back (twice: forfeit)"),
        (0.85, "X) Hit  []) Stay  TRIANGLE) Double  L) Split  R) Surrender"),
        (0.85, "PAD) Point  L/R) Bet  X) Place  []) Take back  TRIANGLE) Spin  O) Leave"),
        (0.85, "LEFT/RIGHT) Bet  X) Spin  O) Leave"),
        (0.85, "UP/DOWN) Choose  X) Repair  O) Leave"),
        (0.78, "L/R) Category   LEFT/RIGHT) Change   O) Back"),
        (0.85, "X) Overwrite   []) Delete   O) Back"),
        (0.85, "(R) The Vita's keyboard    05 POINTS LEFT   UP/DOWN) LEFT/RIGHT)"),
        (0.6, r"L/R) Tabs   RSTICK) Turn (or drag)   SELECT) Face    Mod SELECT)  Drop /\)  (L/R) PAGE"),
        (0.85, "Force Lock [43%]  [])     Exit  O)"),
        (0.85, "Take your chips off ([]) or spin (TRIANGLE) first"),
    ];
    for (n, (s, t)) in lines.iter().enumerate() {
        u.text(3, 24.0, 14.0 + 40.0 * n as f32, *s, AMBER, Align::Left, t);
    }
    u.draw(r);
    save_png(r, &format!("{out}_prompts_lines.png"));

    // The lockpicking screen's lock (nvv_game::lockview), as src/world.rs draws it: the room
    // dimmed, then the lock and the pin, at a few moments.
    match nvv_game::lockview::LockView::load(r, dir) {
        Ok(lv) => {
            println!("lock: {}", lv.describe());
            use nvv_game::lockview::{PinClip, Shown};
            let at = nvv_game::lockpick::CENTRE;
            for (name, s) in [
                ("opening", Shown { since_open: 0.6, clip: PinClip::In, clip_t: 0.6, turn: 0.0, full_turn: 90.0, pin_from_up: 0.0, strained: false, health: 1.0, now: 0.0 }),
                ("in", Shown { since_open: 3.0, clip: PinClip::In, clip_t: 3.0, turn: 0.0, full_turn: 90.0, pin_from_up: -35.0, strained: false, health: 1.0, now: 0.0 }),
                ("turned", Shown { since_open: 5.0, clip: PinClip::In, clip_t: 5.0, turn: 40.0, full_turn: 90.0, pin_from_up: 30.0, strained: true, health: 0.4, now: 1.3 }),
                ("broken", Shown { since_open: 5.0, clip: PinClip::Break, clip_t: 1.2, turn: 0.0, full_turn: 90.0, pin_from_up: 30.0, strained: false, health: 0.0, now: 0.0 }),
            ] {
                back(r, u, 0.72);
                u.draw(r);
                lv.draw(r, &s, at);
                u.text(7, 960.0 - 60.0 * k, 400.0, k, AMBER, Align::Right, "Force Lock [43%]  []) ");
                u.text(7, 960.0 - 60.0 * k, 427.0, k, AMBER, Align::Right, "Exit  O) ");
                u.draw(r);
                save_png(r, &format!("{out}_lock_{name}.png"));
            }
            lv.free(r);
        }
        Err(e) => println!("lock: {e}"),
    }
}
