//! Walks a straight line through the Goodsprings music marker at 330 units/s (from outside
//! its radius to its centre), running the location music and mixing it into a WAV file; logs
//! the changes and the mixer's cost; a battle from 40 s to 50 s (battle music over it).
//! Usage: music_walk <cooked dir> <out.wav> [hour]
use glam::Vec3;
use nvv_cooked::interiors::Place;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::Path::new(&a[1]);
    let hour: f32 = a.get(3).and_then(|h| h.parse().ok()).unwrap_or(12.0);
    let mixer = nvv_audio::Mixer::shared();
    let mut music = nvv_game::music::Music::load(dir, mixer.clone()).expect("music.txt");
    println!("{} markers", music.marker_count());
    let spawn = |job: Box<dyn FnOnce() + Send>| {
        std::thread::spawn(job);
    };
    let (from, to) = (Vec3::new(-70849.0 + 15000.0, 3430.0, 9501.0), Vec3::new(-70849.0, 3430.0, 9501.0));
    let place = Place::Exterior(0x000D_A726);
    let seconds = 75.0;
    let frames = (seconds * 30.0) as usize;
    let mut pcm = Vec::new();
    let mut mix_us = 0u128;
    for f in 0..frames {
        let t = f as f32 / 30.0;
        let pos = from + (to - from) * (t * 330.0 / from.distance(to)).min(1.0);
        if let Some(l) = music.update(place, pos, hour, (40.0..50.0).contains(&t), 1.0 / 30.0, &spawn) {
            println!("t {t:5.1} at {:.0} from the centre: {l}", pos.distance(to));
        }
        let mut buf = vec![0i16; 2 * 1600];
        let t0 = std::time::Instant::now();
        mixer.lock().unwrap().mix(&mut buf);
        mix_us += t0.elapsed().as_micros();
        pcm.extend_from_slice(&buf);
        if f % 150 == 149 {
            let peak = buf.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
            println!("t {t:5.1}: {} sounds, peak {peak}, place music level {:.5}, battle {}", mixer.lock().unwrap().count(), music.place_level(), music.in_battle());
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    std::fs::write(&a[2], nvv_audio::wav_bytes(&pcm)).unwrap();
    println!("mix: {:.2} ms per second of sound (PC)", mix_us as f32 / 1000.0 / seconds);
}
