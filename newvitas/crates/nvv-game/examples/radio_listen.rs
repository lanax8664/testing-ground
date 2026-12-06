//! Tunes the Pip-Boy radio to a station for a while (lines change as the programme goes on)
//! and mixes it into a WAV; logs the lines and the mixer's cost.
//! Usage: radio_listen <cooked dir> <out.wav> [station number] [seconds] [start second]
use glam::Vec3;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::Path::new(&a[1]);
    let station: usize = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(2);
    let seconds: f32 = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(70.0);
    let skip: f32 = a.get(5).and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let mixer = nvv_audio::Mixer::shared();
    let mut radio = nvv_game::radio::Radio::load(dir, mixer.clone());
    for (k, s) in radio.stations.iter().enumerate() {
        println!("{k}: {} ({})", s.name, if s.radius > 0.0 { format!("{:.0} units", s.radius) } else { "everywhere".into() });
    }
    let spawn = |job: Box<dyn FnOnce() + Send>| {
        std::thread::spawn(job);
    };
    let pos = Vec3::new(-70000.0, 3000.0, 8000.0);
    radio.update(skip, pos, true, &spawn, None);
    radio.tune(Some(station));
    let frames = (seconds * 30.0) as usize;
    let (mut pcm, mut mix_us) = (Vec::new(), 0u128);
    for f in 0..frames {
        if let Some(l) = radio.update(1.0 / 30.0, pos, true, &spawn, None) {
            println!("t {:5.1} {l}", f as f32 / 30.0);
        }
        let mut buf = vec![0i16; 2 * 1600];
        let t = std::time::Instant::now();
        mixer.lock().unwrap().mix(&mut buf);
        mix_us += t.elapsed().as_micros();
        if f % 300 == 299 {
            println!("t {:5.1}: peak {}", f as f32 / 30.0, buf.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0));
        }
        pcm.extend_from_slice(&buf);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    std::fs::write(&a[2], nvv_audio::wav_bytes(&pcm)).unwrap();
    println!("mix: {:.2} ms per second of sound (PC)", mix_us as f32 / 1000.0 / seconds);
}
