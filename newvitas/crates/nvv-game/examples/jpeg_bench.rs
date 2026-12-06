//! Decodes the JPEGs of a folder and tells the time a picture takes; with a raw RGB file of
//! the first picture, how close it is to the reference decoder.
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = &args[0];
    let mut names: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jpg")).collect();
    names.sort();
    let files: Vec<Vec<u8>> = names.iter().map(|p| std::fs::read(p).unwrap()).collect();
    let t = Instant::now();
    let mut first = None;
    for f in &files {
        let img = nvv_game::jpeg::decode(f).expect("decode");
        if first.is_none() {
            first = Some(img);
        }
    }
    let ms = t.elapsed().as_secs_f64() * 1000.0 / files.len() as f64;
    println!("{} pictures, {ms:.2} ms each", files.len());
    let t = Instant::now();
    for f in &files {
        let _ = nvv_game::jpeg::decode_sized(f, true).expect("half");
    }
    println!("half size: {:.2} ms each", t.elapsed().as_secs_f64() * 1000.0 / files.len() as f64);
    {
        let (full, half) = (nvv_game::jpeg::decode(&files[files.len() / 2]).unwrap(), nvv_game::jpeg::decode_sized(&files[files.len() / 2], true).unwrap());
        let mut se = 0f64;
        for y in 0..half.h {
            for x in 0..half.w {
                for c in 0..3 {
                    let at = |xx: usize, yy: usize| f64::from(full.rgba[(yy.min(full.h - 1) * full.w + xx.min(full.w - 1)) * 4 + c]);
                    let avg = (at(2 * x, 2 * y) + at(2 * x + 1, 2 * y) + at(2 * x, 2 * y + 1) + at(2 * x + 1, 2 * y + 1)) / 4.0;
                    let d = avg - f64::from(half.rgba[(y * half.w + x) * 4 + c]);
                    se += d * d;
                }
            }
        }
        let mse = se / (half.w * half.h * 3) as f64;
        println!("half vs the full averaged: PSNR {:.1} dB ({}x{})", 10.0 * (255.0f64 * 255.0 / mse.max(1e-9)).log10(), half.w, half.h);
    }
    if let (Some(raw), Some(img)) = (args.get(1), first) {
        let rgb = std::fs::read(raw).unwrap();
        let mut se = 0f64;
        for i in 0..img.w * img.h {
            for c in 0..3 {
                let d = f64::from(img.rgba[i * 4 + c]) - f64::from(rgb[i * 3 + c]);
                se += d * d;
            }
        }
        let mse = se / (img.w * img.h * 3) as f64;
        println!("{}x{}: PSNR {:.1} dB", img.w, img.h, 10.0 * (255.0f64 * 255.0 / mse.max(1e-9)).log10());
    }
}
