//! Every format is checked against a picture with four known colours.
#![allow(clippy::disallowed_methods)]
use decode::*;
use std::{path::PathBuf, sync::Arc, time::Duration};

const RED: [u8; 3] = [200, 40, 40];
const GREEN: [u8; 3] = [40, 180, 60];
const BLUE: [u8; 3] = [40, 60, 200];
const LIGHT: [u8; 3] = [230, 230, 230];

fn samples() -> Vec<(String, Vec<u8>)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/samples");
    let mut v: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| { let e = e.unwrap(); (e.file_name().into_string().unwrap(), std::fs::read(e.path()).unwrap()) }).collect();
    v.sort();
    v
}
fn sample(name: &str) -> Vec<u8> { samples().into_iter().find(|s| s.0 == name).unwrap().1 }
fn format(name: &str, data: &[u8]) -> Format { sniff(&data[..data.len().min(4096)], name.rsplit('.').next().unwrap()) }

/// The middle of each quarter: top left, top right, bottom left, bottom right.
fn quarters(p: &Pixels) -> [[u8; 4]; 4] {
    assert_eq!(p.rgba.len(), p.w as usize * p.h as usize * 4);
    [(1, 1), (3, 1), (1, 3), (3, 3)].map(|(x, y)| { let i = ((p.h * y / 4) * p.w + p.w * x / 4) as usize * 4; p.rgba[i..i + 4].try_into().unwrap() })
}
fn close(a: [u8; 4], b: [u8; 3], by: u8) -> bool { (0..3).all(|i| a[i].abs_diff(b[i]) <= by) && a[3] == 255 }
fn gray([r, g, b]: [u8; 3]) -> [u8; 3] { [(r as f32 * 0.299 + g as f32 * 0.587 + b as f32 * 0.114) as u8; 3] }

#[test]
fn all_formats_show_the_right_colours() {
    let mut bad = Vec::new();
    for (name, data) in samples() {
        let f = format(&name, &data);
        let p = match decode(&data, f, Options::default()) { Ok(p) => p, Err(e) => { bad.push(format!("{name} ({f:?}): {e}")); continue } };
        let shown = p.shown_size();
        let px = p.pixels.orient(p.orientation);
        if (px.w, px.h) != shown { bad.push(format!("{name}: size {}x{} but {shown:?} promised", px.w, px.h)) }
        if !name.contains("sizes") && px.w * 3 != px.h * 4 { bad.push(format!("{name}: shape {}x{}", px.w, px.h)) }
        let q = quarters(&px);
        let want = if name.contains("gray") { [RED, GREEN, BLUE, LIGHT].map(gray) } else if name.contains("bilevel") { [[0; 3], [255; 3], [0; 3], [255; 3]] } else { [RED, GREEN, BLUE, LIGHT] };
        // CMYK without a profile has no exact answer.
        let by = if name.contains("cmyk") { 30 } else { 9 };
        for i in 0..4 {
            if name.contains("alpha") && i == 3 { if q[i] != [0; 4] { bad.push(format!("{name}: transparent part is {:?}", q[i])) } continue }
            if !close(q[i], want[i], by) { bad.push(format!("{name}: quarter {i} is {:?}, expected {:?}", q[i], want[i])) }
        }
        if px.opaque == name.contains("alpha") { bad.push(format!("{name}: opaque is {}", px.opaque)) }
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

#[test]
fn thumbnails_are_small_and_upright() {
    let mut bad = Vec::new();
    for (name, data) in samples() {
        match thumbnail(&data, format(&name, &data), 32) {
            Ok(t) => {
                if t.w.max(t.h) != 32 { bad.push(format!("{name}: {}x{}", t.w, t.h)) }
                if name.starts_with("exif") && !close(quarters(&t)[0], RED, 12) { bad.push(format!("{name}: turned the wrong way")) }
                let back = pack(&t).and_then(|b| unpack(&b));
                if back.is_none_or(|b| (b.w, b.h, b.opaque) != (t.w, t.h, t.opaque)) { bad.push(format!("{name}: not the same after the cache")) }
            }
            Err(e) => bad.push(format!("{name}: {e}")),
        }
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

#[test]
fn animations_have_the_right_frames_and_times() {
    for name in ["moving.gif", "moving.png", "moving.webp", "moving.avif"] {
        let data: Arc<[u8]> = sample(name).into();
        let mut a = open_animation(data.clone(), format(name, &data)).unwrap().unwrap_or_else(|| panic!("{name} does not move"));
        assert_eq!(a.size(), (64, 48), "{name}");
        assert_eq!(a.loops(), (name == "moving.png").then_some(2), "{name}");
        assert_eq!(a.total(), (name != "moving.avif").then_some(3), "{name}");
        let times: &[u64] = if name == "moving.avif" { &[100, 100, 100] } else { &[50, 200, 70] };
        for round in 0..2 {
            for (i, ms) in times.iter().enumerate() {
                let (p, d) = a.next().unwrap().unwrap_or_else(|| panic!("{name} ends at frame {i} in round {round}"));
                assert_eq!(d, Duration::from_millis(*ms), "{name} frame {i}");
                let q = quarters(&p);
                assert!(close(q[0], if i == 1 { LIGHT } else { RED }, 9), "{name} frame {i}: {:?}", q[0]);
            }
            assert!(a.next().unwrap().is_none(), "{name} has too many frames");
            a.rewind().unwrap();
        }
    }
    for name in ["rgb.gif", "rgb.png", "lossy.webp", "rgb.avif", "rgb.jpg"] {
        let data: Arc<[u8]> = sample(name).into();
        assert!(open_animation(data.clone(), format(name, &data)).unwrap().is_none(), "{name} should be still");
    }
}

#[test]
fn pages_can_be_chosen() {
    let tif = sample("pages.tif");
    let p = decode(&tif, Format::Tiff, Options { page: 1, ..Default::default() }).unwrap();
    assert_eq!((p.page, p.pages), (1, 3));
    assert!(close(quarters(&p.pixels)[0], LIGHT, 1));
    let ico = sample("sizes.ico");
    for (page, edge) in [(0, 256), (1, 48), (2, 16)] {
        let p = decode(&ico, Format::Ico, Options { page, ..Default::default() }).unwrap();
        assert_eq!((p.pixels.w, p.pages), (edge, 3));
    }
}

#[test]
fn metadata_is_found() {
    let d = sample("meta.jpg");
    let m = metadata(&d, Format::Jpeg);
    let (lat, lon) = m.gps.unwrap();
    assert!((lat + 33.5).abs() < 1e-6 && (lon - 151.25).abs() < 1e-6, "{lat} {lon}");
    assert!(m.taken.unwrap().starts_with("2024-05-06 07:08:09"));
    let exif = &m.groups.iter().find(|g| g.0 == "EXIF").unwrap().1;
    let get = |n: &str| exif.iter().find(|e| e.0 == n).map(|e| e.1.as_str());
    assert_eq!(get("Model"), Some("Model"));
    assert_eq!(get("Exposure Time"), Some("1/250 s"));
    assert!(get("F Number").unwrap().contains("2.8"));
}

/// Damaged files must give an error or a partial picture. They must never crash or hang.
#[test]
fn damaged_files_do_no_harm() {
    std::panic::set_hook(Box::new(|_| {}));
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; seed };
    for (name, data) in samples() {
        let f = format(&name, &data);
        for round in 0..60 {
            let mut d = data.clone();
            if round % 3 == 0 { d.truncate(rnd() as usize % d.len()) } else { for _ in 0..1 + rnd() % 6 { let i = rnd() as usize % d.len(); d[i] = rnd() as u8 } }
            let start = std::time::Instant::now();
            let _ = decode(&d, f, Options::default());
            let _ = thumbnail(&d, f, 32);
            let _ = metadata(&d, f);
            if name.starts_with("moving") && let Ok(Some(mut a)) = open_animation(d.into(), f) { for _ in 0..10 { if !matches!(a.next(), Ok(Some(_))) { break } } }
            assert!(start.elapsed() < Duration::from_secs(5), "{name} round {round} took {:?}", start.elapsed());
        }
    }
}
