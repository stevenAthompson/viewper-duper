//! Decodes files, prints times and saves a small PNG of each result. Usage: decode_check OUT_DIR FILE...
use decode::*;
use std::{path::Path, time::Instant};
#[allow(clippy::disallowed_methods)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    for f in &args[1..] {
        let data = std::fs::read(f).unwrap();
        let p = Path::new(f);
        let (name, ext) = (p.file_name().unwrap().to_string_lossy(), p.extension().unwrap_or_default().to_string_lossy());
        let k = sniff(&data[..data.len().min(4096)], &ext);
        let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
        let mut line = format!("{name} {k:?} {} KB:", data.len() / 1024);
        for (what, o) in [("view", Options::default()), ("thumb", Options { edge: Some(256), ..Default::default() }), ("develop", Options { develop: true, ..Default::default() })] {
            if what == "develop" && k != Format::Raw { continue }
            let t = Instant::now();
            match decode(&data, k, o) {
                Ok(r) => {
                    line += &format!(" {what} {}x{} of {:?} o{} {:.0} ms;", r.pixels.w, r.pixels.h, r.full, r.orientation, ms(t));
                    let s = r.pixels.shrink(400).orient(r.orientation);
                    image::save_buffer(Path::new(&args[0]).join(format!("{name}_{what}.png")), &s.rgba, s.w, s.h, image::ColorType::Rgba8).unwrap();
                }
                Err(e) => line += &format!(" {what} ERROR {e};"),
            }
        }
        let m = metadata(&data, k);
        println!("{line} taken {:?}, {} fields", m.taken, m.groups.iter().map(|g| g.1.len()).sum::<usize>());
    }
}
