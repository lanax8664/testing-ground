//! Sample NVForever's decoded NIF emitters for the Vita's bounded billboard player.
use fnv_nif::anim::{self, BoolTrack, Keys, ValueTrack};
use fnv_nif::scene::{mesh_data, scene_objects, Decoded, Transform};
use fnv_nif::value::{Struct, Value};
use fnv_nif::NifFile;
use glam::{Affine3A, Mat3, Vec3};
use nvv_cooked::blastfx::{Catalog, Emitter, Frame, FILE, MAX_EMISSION_SECONDS, SAMPLE_HZ, TEXTURES};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

pub fn cook(forms: &fnv_combat::CombatForms, schema: &fnv_nif::schema::Schema, vfs: &mut nvv_cook::Vfs, out: &Path) -> Result<(), String> {
    let mut effects = Catalog::default();
    let mut models = HashMap::<String, Option<usize>>::new();
    let mut saved = HashMap::<String, Option<String>>::new();
    let mut missing = Vec::new();
    let mut unsupported = BTreeSet::new();
    std::fs::create_dir_all(out.join(TEXTURES)).map_err(|e| e.to_string())?;
    let mut explosions: Vec<_> = forms.explosions.iter().collect();
    explosions.sort_by_key(|(id, _)| **id);
    let mut with_model = 0;
    for (id, explosion) in explosions {
        let Some(model) = &explosion.model else { continue };
        with_model += 1;
        let model = model.replace('/', "\\").to_ascii_lowercase();
        let path = if model.starts_with("meshes\\") { model } else { format!("meshes\\{model}") };
        if path.ends_with("\\fxnullexplosionart.nif") {
            effects.explosions.insert(id.0, None);
            continue;
        }
        let index = *models.entry(path.clone()).or_insert_with(|| {
            let bytes = vfs.read(&path)?;
            let trace = std::env::var("NVV_BLAST_TRACE").is_ok_and(|query| path.contains(&query));
            if trace { eprintln!("{path}: {} bytes", bytes.len()); }
            let emitters: Vec<_> = parse(&bytes, schema, &mut unsupported, trace).into_iter().filter_map(|mut emitter| {
                let key = emitter.texture.clone();
                emitter.texture = saved.entry(key.clone()).or_insert_with(|| {
                    let bytes = vfs.read(&key);
                    if trace { eprintln!("  texture {key}: {:?}", bytes.as_ref().map(Vec::len)); }
                    let bytes = bytes?;
                    let header = fnv_dds::DdsHeader::parse(&bytes).ok()?;
                    // Cap large textures but leave small flipbooks intact.
                    let size = header.level_dims(0);
                    let mip = (0..5).find(|&i| header.level_dims(i).0.max(header.level_dims(i).1) <= 256).unwrap_or(4);
                    let bytes = if size.0.max(size.1) <= 256 { bytes } else { nvv_cook::strip_mips(&bytes, mip)? };
                    let name = nvv_cook::hash_name(&key);
                    std::fs::write(out.join(TEXTURES).join(&name), bytes).ok()?;
                    Some(name)
                }).clone()?;
                Some(emitter)
            }).collect();
            if emitters.is_empty() { return None; }
            let index = effects.models.len();
            effects.models.push(emitters);
            Some(index)
        });
        if let Some(index) = index {
            effects.explosions.insert(id.0, Some(index));
        } else {
            missing.push((id.0, path));
        }
    }
    let path = out.join(FILE);
    let file = std::fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    effects.write(file).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("Explosion FX: {} of {with_model} modelled records with sprites, {} intentionally invisible, {} unique NIFs with sprites, {} emitters, {} textures",
        effects.explosions.values().filter(|e| e.is_some()).count(), effects.explosions.values().filter(|e| e.is_none()).count(),
        effects.models.len(), effects.models.iter().map(Vec::len).sum::<usize>(), saved.values().filter(|x| x.is_some()).count());
    println!("Fallback records: {missing:?}");
    println!("Unmodelled particle modifiers: {unsupported:?}");
    Ok(())
}

fn finite(v: f32, fallback: f32) -> f32 {
    if v.is_finite() && v > -1e30 { v } else { fallback }
}

fn float(s: &Struct, name: &str, fallback: f32) -> f32 {
    finite(s.float(name).unwrap_or(fallback), fallback)
}

fn affine(t: &Transform) -> Affine3A {
    Affine3A::from_mat3_translation(Mat3::from_cols_array(&t.rotation).transpose() * t.scale, t.translation.into())
}

fn parse(bytes: &[u8], schema: &fnv_nif::schema::Schema, unsupported: &mut BTreeSet<String>, trace: bool) -> Vec<Emitter> {
    let Ok(file) = NifFile::parse(bytes, Some(schema)) else { return Vec::new() };
    let dec = Decoded::new(&file, bytes, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<_, _> = objects.iter().map(|o| (o.block, o)).collect();
    let type_of = |i: i32| file.blocks.get(i as usize).map_or("", |b| b.type_name.as_str());
    let place = |block: i32| {
        let mut out = Affine3A::IDENTITY;
        let mut node = by_block.get(&(block as usize));
        for _ in 0..128 {
            let Some(o) = node.filter(|o| o.parent.is_some()) else { break };
            out = affine(&o.transform) * out;
            node = o.parent.and_then(|p| by_block.get(&p));
        }
        out
    };
    let mut out = Vec::new();
    for (i, b) in file.blocks.iter().enumerate() {
        if !matches!(b.type_name.as_str(), "NiParticleSystem" | "BSStripParticleSystem") { continue; }
        let Ok(ps) = &dec.blocks[i] else { continue };
        let Some(data) = ps.block_ref("data").and_then(|r| dec.get(r)) else { continue };
        let max = data.int("bs_max_vertices").unwrap_or(0).clamp(0, 96) as u16;
        if trace { eprintln!("  {}: capacity {max}; props {:?}; modifiers {:?}", ps.text("name").unwrap_or("?"), ps.refs("properties"), ps.refs("modifiers").unwrap_or_default().iter().map(|&r| type_of(r)).collect::<Vec<_>>()); }
        if max == 0 { continue; }
        let parent = objects.iter().find(|o| o.is_node && o.children.contains(&i)).map_or(-1, |o| o.block as i32);
        let k = float(ps, "scale", 1.0).abs() * place(parent).transform_vector3(Vec3::X).length();
        let mut props = Vec::new();
        let mut node = Some(i);
        for _ in 0..128 {
            let Some(j) = node else { break };
            if let Some(s) = dec.get(j as i32) {
                props.extend(s.refs("properties").unwrap_or_default());
                props.extend(s.block_ref("shader_property"));
                props.extend(s.block_ref("alpha_property"));
            }
            node = if j == i { usize::try_from(parent).ok() } else { by_block.get(&j).and_then(|o| o.parent) };
        }
        let texture = props.iter().filter_map(|&p| {
            let s = dec.get(p)?;
            let direct = s.text("file_name");
            let legacy = s.strukt("base_texture").and_then(|b| dec.get(b.block_ref("source")?)).and_then(|t| t.text("file_name"));
            let atlas = s.block_ref("texture_set").and_then(|r| dec.get(r)).and_then(|v| v.list("textures")).and_then(|a| a.first())
                .and_then(|v| match v { Value::Str { text, .. } => text.as_deref(), _ => None });
            direct.or(legacy).or(atlas).and_then(nvv_mesh::normalize_texture)
        }).next();
        if trace { eprintln!("    material {texture:?}; property types {:?}", props.iter().map(|&r| type_of(r)).collect::<Vec<_>>()); }
        let Some(texture) = texture else { continue };
        let blend = props.iter().find(|&&r| type_of(r) == "NiAlphaProperty").and_then(|&r| dec.get(r)?.int("flags"))
            .filter(|flags| flags & 1 != 0).map_or([6, 7], |f| [((f >> 1) & 15) as u8, ((f >> 5) & 15) as u8]);
        let uv: Vec<[f32; 4]> = data.floats("subtexture_offsets").unwrap_or_default().chunks_exact(4)
            .filter(|r| r.iter().all(|v| v.is_finite()) && r[1] > 0.0 && r[3] > 0.0)
            .map(|r| [r[0], r[2], r[0] + r[1], r[2] + r[3]]).collect();
        let modifiers = ps.refs("modifiers").unwrap_or_default();
        for &em in modifiers {
            let shape = match type_of(em) {
                "NiPSysBoxEmitter" => 1, "NiPSysSphereEmitter" => 2, "NiPSysCylinderEmitter" => 3,
                "NiPSysMeshEmitter" => 4, _ => continue,
            };
            let Some(emitter) = dec.get(em) else { continue };
            let emitter_name = emitter.text("name").unwrap_or_default();
            let origin = emitter.block_ref("emitter_object").unwrap_or(parent);
            let m = place(origin);
            let axes = [Vec3::X, Vec3::Y, Vec3::Z].map(|d| m.transform_vector3(d).normalize_or(d).to_array());
            let f = |s, d| float(emitter, s, d);
            let r = f("radius", 0.0);
            let volume = if shape == 1 { [f("width", 0.0), f("height", 0.0), f("depth", 0.0)] } else { [r, r, f("height", 0.0)] };
            let points = if shape == 4 {
                let mut points = Vec::new();
                for &g in emitter.refs("emitter_meshes").unwrap_or_default() {
                    let Some(geom) = dec.get(g).and_then(|s| dec.get(s.block_ref("data")?)) else { continue };
                    let md = mesh_data(geom);
                    for p in md.positions.iter().step_by((md.positions.len() / 64).max(1)).take(64) {
                        points.push((place(g).transform_point3((*p).into()) - Vec3::from(m.translation)).to_array());
                    }
                }
                points
            } else {
                Vec::new()
            };
            let mut rate = None;
            let mut active: Option<BoolTrack> = None;
            let mut tracks = BTreeMap::new();
            let mut start = 0.0;
            let mut stop = 0.0f32;
            let track = |idx: i32| match anim::value_track(&dec, idx, type_of(idx)) {
                Some(ValueTrack::Float(track)) => Some(track),
                _ => None,
            };
            let mut c = ps.block_ref("controller").unwrap_or(-1);
            for _ in 0..64 {
                let Some(ctl) = dec.get(c) else { break };
                let kind = type_of(c);
                let name_matches = ctl.text("modifier_name").is_none_or(|name| name == emitter_name);
                if name_matches && matches!(kind, "NiPSysEmitterCtlr" | "BSPSysMultiTargetEmitterCtlr") {
                    rate = ctl.block_ref("interpolator").and_then(track).or(rate);
                    active = ctl.block_ref("visibility_interpolator").and_then(|r| anim::bool_track(&dec, r)).or(active);
                    start = float(ctl, "start_time", 0.0);
                    stop = float(ctl, "stop_time", stop);
                } else if name_matches && kind.starts_with("NiPSysEmitter") {
                    if let Some(t) = ctl.block_ref("interpolator").and_then(track) { tracks.insert(kind, t); }
                }
                c = ctl.block_ref("next_controller").unwrap_or(-1);
            }
            // Explosions play the model's first effect sequence. Use its linked
            // interpolators when the system's controller is a blend placeholder.
            for (j, _) in file.blocks.iter().enumerate().filter(|(_, b)| b.type_name == "NiControllerSequence") {
                let Some(s) = dec.get(j as i32) else { continue };
                let mut drives = false;
                for cb in s.list("controlled_blocks").unwrap_or_default() {
                    let Value::Struct(cb) = cb else { continue };
                    if cb.text("node_name") != ps.text("name") { continue; }
                    let kind = cb.text("controller_type").unwrap_or_default();
                    let interp = cb.block_ref("interpolator").unwrap_or(-1);
                    if kind == "NiPSysEmitterCtlr" {
                        match cb.text("interpolator_id") {
                            Some("BirthRate") => { rate = track(interp).or(rate); drives = true; }
                            Some("EmitterActive") => { active = anim::bool_track(&dec, interp).or(active); drives = true; }
                            _ => {}
                        }
                    } else if kind.starts_with("NiPSysEmitter") && cb.text("controller_id") == Some(emitter_name) {
                        if let Some(t) = track(interp) { tracks.insert(kind, t); }
                    }
                }
                if drives {
                    start = float(s, "start_time", 0.0);
                    stop = float(s, "stop_time", stop);
                    break;
                }
            }
            let Some(rate) = rate else { continue };
            let stored_on = !matches!(emitter.get("active"), Some(Value::Bool(false)));
            if stop <= start { stop = start + 0.35; }
            let n = ((stop - start).clamp(1.0 / SAMPLE_HZ, MAX_EMISSION_SECONDS) * SAMPLE_HZ).ceil() as usize;
            let mut frames = Vec::with_capacity(n);
            for i in 0..n {
                let from = start + i as f32 / SAMPLE_HZ;
                let to = (start + (i + 1) as f32 / SAMPLE_HZ).min(stop);
                let t = (from + to) * 0.5;
                let at = |controller, field, default| tracks.get(controller).and_then(|k| k.sample(t)).map_or_else(|| f(field, default), |[v]| finite(v, f(field, default)));
                // Vanilla's frag explosion is on for 10 microseconds at a very high
                // birth rate. Integrate the controller's on intervals before resampling.
                let hz = interval_births(active.as_ref(), stored_on, from, to, |t| {
                    rate.sample(t).map_or(0.0, |[v]| finite(v, 0.0)).max(0.0)
                }) * SAMPLE_HZ;
                frames.push(Frame { rate: hz, offset: m.translation.into(), axis: axes,
                    speed: k * at("NiPSysEmitterSpeedCtlr", "speed", 0.0),
                    radius: k * at("NiPSysEmitterInitialRadiusCtlr", "initial_radius", 1.0),
                    life: at("NiPSysEmitterLifeSpanCtlr", "life_span", 1.0),
                    declination: at("NiPSysEmitterDeclinationCtlr", "declination", 0.0),
                    planar_angle: at("NiPSysEmitterPlanarAngleCtlr", "planar_angle", 0.0) });
            }
            frames.truncate(frames.iter().rposition(|f| f.rate > 0.0).map_or(0, |n| n+1));
            if trace { eprintln!("    {emitter_name}: {start}..{stop}, stored={stored_on}, active={active:?}, emitted frames {}", frames.len()); }
            if frames.is_empty() { continue; }
            let initial = rgba(emitter, "initial_color", [1.0; 4]);
            let mut out_emitter = Emitter {
                texture: texture.clone(), blend, max, shape, volume: volume.map(|x| x * k), points,
                variation: [f("speed_variation", 0.0) * k, f("radius_variation", 0.0) * k, f("life_span_variation", 0.0), f("declination_variation", 0.0), f("planar_angle_variation", 0.0)],
                spin: [0.0; 4], spin_random_sign: false, gravity: [0.0; 3], drag: 0.0, grow_fade: [0.0, 0.0, 1.0],
                color: vec![[1.0; 4]], uv: uv.clone(), frames,
            };
            for &r in modifiers {
                let Some(s) = dec.get(r) else { continue };
                if matches!(s.get("active"), Some(Value::Bool(false))) { continue; }
                let f = |key, d| float(s, key, d);
                match type_of(r) {
                    "NiPSysGrowFadeModifier" => out_emitter.grow_fade = [f("grow_time", 0.0), f("fade_time", 0.0), f("base_scale", 1.0)],
                    "NiPSysRotationModifier" => {
                        out_emitter.spin = [f("rotation_angle", 0.0), f("rotation_angle_variation", 0.0), f("rotation_speed", 0.0), f("rotation_speed_variation", 0.0)];
                        out_emitter.spin_random_sign = matches!(s.get("random_rot_speed_sign"), Some(Value::Bool(true)));
                    }
                    "NiPSysGravityModifier" if s.int("force_type").unwrap_or(0) == 0 => {
                        let axis = s.floats("gravity_axis").and_then(|v| <[f32; 3]>::try_from(v).ok()).unwrap_or([0.0, 0.0, -1.0]);
                        let force = place(s.block_ref("gravity_object").unwrap_or(-1)).transform_vector3(axis.into()).normalize_or_zero() * k * f("strength", 0.0);
                        out_emitter.gravity = (Vec3::from(out_emitter.gravity) + force).to_array();
                    }
                    "NiPSysDragModifier" => out_emitter.drag = (out_emitter.drag + f("percentage", 0.0)).clamp(0.0, 1.0),
                    "NiPSysColorModifier" => {
                        if let Some(keys) = s.block_ref("data").and_then(|d| dec.get(d)).and_then(|d| d.strukt("data")).and_then(Keys::<4>::from_group) {
                            out_emitter.color = (0..=24).map(|i| keys.sample(i as f32 / 24.0).unwrap_or([1.0; 4])).collect();
                        }
                    }
                    "BSPSysSimpleColorModifier" => {
                        if let Some(colors) = s.floats("colors").filter(|c| c.len() >= 12) {
                            let colors = std::array::from_fn::<_, 3, _>(|i| <[f32; 4]>::try_from(&colors[i*4..i*4+4]).unwrap());
                            let marks = ["color1_end_percent","color1_start_percent","color2_end_percent","color2_start_percent"].map(|x| f(x, 0.0));
                            let (fade_in, fade_out) = (f("fade_in_percent", 0.0), f("fade_out_percent", 1.0));
                            out_emitter.color = (0..=24).map(|i| simple_color(colors, marks, fade_in, fade_out, i as f32 / 24.0)).collect();
                        }
                    }
                    "NiPSysBoxEmitter" | "NiPSysSphereEmitter" | "NiPSysCylinderEmitter" | "NiPSysMeshEmitter" |
                    "NiPSysAgeDeathModifier" | "NiPSysPositionModifier" | "NiPSysBoundUpdateModifier" => {}
                    kind => { unsupported.insert(kind.to_string()); }
                }
            }
            for color in &mut out_emitter.color {
                for i in 0..4 { color[i] = finite(color[i] * initial[i], 0.0); }
            }
            out.push(out_emitter);
        }
    }
    out
}

fn interval_births(track: Option<&BoolTrack>, default: bool, from: f32, to: f32, rate: impl Fn(f32) -> f32) -> f32 {
    let keys = track.map_or(&[][..], |t| t.keys.as_slice());
    let mut on = keys.iter().rev().find(|(time, _)| *time <= from).or(keys.first())
        .map_or_else(|| track.and_then(|t| t.value).unwrap_or(default), |&(_, on)| on);
    let mut previous = from;
    let mut births = 0.0;
    for (time, next) in keys.iter().copied().filter(|(time, _)| *time > from && *time < to).chain([(to, false)]) {
        if on { births += (time - previous).max(0.0) * rate((time + previous) * 0.5); }
        previous = time;
        on = next;
    }
    births.clamp(0.0, 100.0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn preserves_a_burst_shorter_than_one_vita_frame() {
        let track = fnv_nif::anim::BoolTrack { value: None, keys: vec![(0.0, true), (1e-5, false)] };
        let births = super::interval_births(Some(&track), true, 0.0, 1.0 / 60.0, |_| 400_000.0);
        assert!((births - 4.0).abs() < 1e-5);
        assert_eq!(super::interval_births(Some(&track), true, 1.0 / 60.0, 2.0 / 60.0, |_| 400_000.0), 0.0);
    }
}

fn rgba(s: &Struct, name: &str, fallback: [f32; 4]) -> [f32; 4] {
    s.floats(name).and_then(|v| v.try_into().ok()).unwrap_or(fallback)
}

fn simple_color(c: [[f32; 4]; 3], [a, b, d, e]: [f32; 4], fade_in: f32, fade_out: f32, t: f32) -> [f32; 4] {
    let mix = |i: usize, j: usize, k: f32| std::array::from_fn(|n| c[i][n] + (c[j][n] - c[i][n]) * k.clamp(0.0, 1.0));
    let mut color = if t < b && b > a { mix(0, 1, (t-a)/(b-a)) } else if t > d && e > d { mix(1, 2, (t-d)/(e-d)) } else { c[1] };
    if fade_in > 0.0 && t < fade_in { color[3] *= t / fade_in; }
    if fade_out < 1.0 && t > fade_out { color[3] *= ((1.0-t)/(1.0-fade_out)).max(0.0); }
    color
}
