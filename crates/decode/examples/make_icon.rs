//! Draws the program's icon from its SVG.
//!
//!     cargo run --release -p decode --example make_icon -- Viewper-Duper.svg crates/app/assets
#![allow(clippy::disallowed_methods)] // The rule keeps the viewer from writing files. This is a tool for developers, and never part of it.
use resvg::{tiny_skia::{Pixmap, Transform}, usvg::{Options, Resolvers, Tree}};
use std::path::Path;

/// Every size that Windows asks for, from 100% to 250% display scaling.
const SIZES: [u32; 10] = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];

/// Small icons have too few pixels for the whole drawing. They get a straight frame, larger eyes and a darker edge, and the smile only where it fits.
fn simpler(svg: &str, size: u32) -> String {
    let mut s = svg.to_string();
    let mut change = |from: &str, to: &str| { assert_eq!(s.matches(from).count(), 1, "the SVG no longer has {from}"); s = s.replace(from, to) };
    change("</defs>", r##"</defs><g transform="rotate(7.5 627 640)">"##);
    change("</svg>", "</g></svg>");
    change(r##"<g id="eyes" "##, r##"<g id="eyes" transform="translate(625 330) scale(1.34) translate(-625 -318)" "##);
    change(r##"<g id="print">"##, r##"<g id="print" stroke="#12113e" stroke-width="26">"##);
    change(r##"<g clip-path="url(#crop)">"##, r##"<g clip-path="url(#crop)" stroke="none">"##);
    change(r##"<use xlink:href="#frame" fill="url(#paper)"/>"##, r##"<use xlink:href="#frame" fill="url(#paper)" stroke="none"/>"##);
    change(r##"stroke-width="44""##, if size < 24 { r##"stroke-width="0""## } else { r##"stroke-width="62""## });
    s
}

/// Where the drawing really is, without the empty border: left, top, width, height.
fn painted(t: &Tree) -> [f32; 4] {
    const EDGE: u32 = 300; // the simpler drawing reaches outside the page
    let (w, h) = (t.size().width() as u32 + 2 * EDGE, t.size().height() as u32 + 2 * EDGE);
    let mut p = Pixmap::new(w, h).unwrap();
    resvg::render(t, Transform::from_translate(EDGE as f32, EDGE as f32), &mut p.as_mut());
    let (mut l, mut o, mut r, mut u) = (w, h, 0, 0);
    for (i, c) in p.data().chunks_exact(4).enumerate() {
        if c[3] > 8 { let (x, y) = (i as u32 % w, i as u32 / w); (l, o, r, u) = (l.min(x), o.min(y), r.max(x + 1), u.max(y + 1)) }
    }
    [l as f32 - EDGE as f32, o as f32 - EDGE as f32, (r - l) as f32, (u - o) as f32]
}

fn draw(t: &Tree, [left, top, w, h]: [f32; 4], size: u32) -> image::RgbaImage {
    // Draw large and scale down once, which keeps thin lines cleaner than drawing small.
    let big = size * 8;
    let s = big as f32 / w.max(h);
    let mut p = Pixmap::new(big, big).unwrap();
    let at = Transform::from_translate(-left, -top).post_scale(s, s).post_translate((big as f32 - w * s) / 2.0, (big as f32 - h * s) / 2.0);
    resvg::render(t, at, &mut p.as_mut());
    // Averaging must happen before the colours are separated from the transparency.
    let n = (size * size) as usize;
    let mut sum = vec![[0u32; 4]; n];
    for (i, c) in p.data().chunks_exact(4).enumerate() {
        let (x, y) = (i as u32 % big / 8, i as u32 / big / 8);
        for k in 0..4 { sum[(y * size + x) as usize][k] += c[k] as u32 }
    }
    image::RgbaImage::from_fn(size, size, |x, y| {
        let c = sum[(y * size + x) as usize];
        if c[3] == 0 { return image::Rgba([0; 4]) }
        let un = |v: u32| ((v * 255 + c[3] / 2) / c[3]).min(255) as u8;
        image::Rgba([un(c[0]), un(c[1]), un(c[2]), ((c[3] + 32) / 64) as u8])
    })
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (svg, out) = (std::fs::read_to_string(&a[0]).unwrap(), Path::new(&a[1]));
    let mut ico = vec![0, 0, 1, 0, SIZES.len() as u8, 0];
    let mut data = Vec::new();
    for size in SIZES {
        let text = if size <= 24 { simpler(&svg, size) } else { svg.clone() };
        let t = Tree::from_str(&text, &Options::default(), &Resolvers::default()).expect("not a valid SVG");
        let area = painted(&t);
        let mut png = Vec::new();
        draw(&t, area, size).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        if size == 256 { std::fs::write(out.join("icon.png"), &png).unwrap() }
        let at = 6 + 16 * SIZES.len() + data.len();
        ico.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]); // 256 is written as 0
        ico.extend((png.len() as u32).to_le_bytes());
        ico.extend((at as u32).to_le_bytes());
        data.extend(png);
    }
    ico.extend(data);
    std::fs::write(out.join("icon.ico"), &ico).unwrap();
    println!("{} sizes, {} bytes", SIZES.len(), ico.len());
}
