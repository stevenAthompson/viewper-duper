//! Plays a file without a window and reports timing. With a second argument it saves nothing but compares
//! the picture at that time with raw RGBA bytes made by another decoder.
//! Usage: video_check FILE SECONDS [--soft] [--at T REFERENCE.rgba]
use render::{Gpu, VIDEO_FEATURES, VideoTexture, read_back};
use std::time::{Duration, Instant};
use wgpu::*;

#[allow(clippy::disallowed_methods)]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let seconds: f64 = args[2].parse().unwrap();
    let mut id = InstanceDescriptor::new_without_display_handle();
    id.backends = Backends::DX12;
    let adapter = pollster::block_on(Instance::new(id).request_adapter(&RequestAdapterOptions { power_preference: PowerPreference::HighPerformance, ..Default::default() })).unwrap();
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor { required_features: adapter.features() & VIDEO_FEATURES, ..Default::default() })).unwrap();
    device.on_uncaptured_error(std::sync::Arc::new(|e| { eprintln!("GPU ERROR {e}"); std::process::exit(2) }));
    let gpu = Gpu::new(&device, &queue);
    let soft = args.iter().any(|a| a == "--soft");
    let t = Instant::now();
    let o = video::Options { device: if soft { None } else { gpu.raw_device() }, muted: true, volume: 0.0, paused: false, repeat: true, ..Default::default() };
    let mut p = video::Player::open(std::fs::File::open(&args[1]).unwrap(), o).unwrap();
    let info = p.info().clone();
    println!("{} {}x{} {:.2} fps {:.1} s, sound {}, opened in {:.0} ms", info.codec, info.width, info.height, info.fps, info.duration, p.has_sound(), t.elapsed().as_secs_f64() * 1e3);
    let mut tex = VideoTexture::new(&gpu);

    if let Some(i) = args.iter().position(|a| a == "--at") {
        p.pause();
        p.seek(args[i + 1].parse().unwrap(), true);
        let s = Instant::now();
        let f = loop { if let Some(f) = p.frame() && p.next_change().is_none() { break f } if s.elapsed().as_secs() > 10 { panic!("no picture: {:?}", p.error()) } std::thread::sleep(Duration::from_millis(1)) };
        println!("exact seek took {:.0} ms, frame at {:.4} s, hardware {}", s.elapsed().as_secs_f64() * 1e3, f.pts, p.hardware());
        tex.draw(&f, false);
        let got = read_back(&gpu, tex.texture().unwrap());
        let want = std::fs::read(&args[i + 2]).unwrap();
        assert_eq!(got.len(), want.len(), "size");
        let (mut sum, mut max, mut over) = (0u64, 0u8, 0u64);
        for (a, b) in got.chunks_exact(4).zip(want.chunks_exact(4)) { for c in 0..3 { let d = a[c].abs_diff(b[c]); sum += d as u64; max = max.max(d); over += (d > 24) as u64 } }
        println!("difference from reference: mean {:.3}, max {max}, over 24: {:.4}%", sum as f64 / (got.len() / 4 * 3) as f64, over as f64 * 100.0 / (got.len() / 4 * 3) as f64);
        return;
    }

    let start = Instant::now();
    let (mut worst, mut slow, mut last, mut first) = (Duration::ZERO, 0u32, f64::NAN, None);
    let mut order_errors = 0;
    while start.elapsed().as_secs_f64() < seconds {
        let t = Instant::now();
        if let Some(f) = p.frame() && f.pts != last {
            if first.is_none() { first = Some(start.elapsed()) }
            if f.pts < last && last - f.pts < info.duration * 0.5 { order_errors += 1 }
            last = f.pts;
            tex.draw(&f, true);
            let _ = device.poll(PollType::Poll);
        }
        let d = t.elapsed();
        worst = worst.max(d);
        slow += (d > Duration::from_millis(4)) as u32;
        if let Some(e) = p.error() { println!("ERROR {e}"); std::process::exit(1) }
        std::thread::sleep(p.next_change().unwrap_or(Duration::from_millis(5)).min(Duration::from_millis(5)));
    }
    let (shown, dropped, _) = p.counts();
    println!("hardware {}, first picture after {:.0} ms, shown {shown}, dropped {dropped}, expected about {:.0}, out of order {order_errors}, UI-side time per frame: worst {:.1} ms, over 4 ms: {slow}", p.hardware(), first.unwrap_or_default().as_secs_f64() * 1e3, seconds * info.fps, worst.as_secs_f64() * 1e3);
    drop(tex);
    let t = Instant::now();
    let ok = p.close().wait(Duration::from_secs(5));
    println!("closed {ok} in {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
    let _ = device.poll(PollType::wait_indefinitely());
}
