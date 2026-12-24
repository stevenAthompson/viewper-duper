use crate::{AvCodec, AvPacket, ff, input::text};
use std::sync::Arc;

/// One subtitle: text, or pictures placed on a canvas of the given size.
#[derive(Clone, Debug, Default)]
pub struct Cue { pub start: f64, pub end: f64, pub text: String, pub canvas: (u32, u32), pub images: Vec<Arc<Picture>> }
#[derive(Debug)]
pub struct Picture { pub x: u32, pub y: u32, pub w: u32, pub h: u32, pub rgba: Vec<u8> }

pub(crate) fn decode(codec: &AvCodec, p: &AvPacket, base: f64, start: f64) -> Vec<Cue> {
    unsafe {
        let mut sub: ff::AVSubtitle = std::mem::zeroed();
        let mut got = 0;
        if ff::avcodec_decode_subtitle2(codec.0, &mut sub, &mut got, p.0) < 0 || got == 0 { return Vec::new() }
        let at = (*p.0).pts as f64 * base - start;
        let from = at + sub.start_display_time as f64 / 1000.0;
        let length = (*p.0).duration as f64 * base;
        let to = if length > 0.0 { at + length } else if sub.end_display_time != u32::MAX && sub.end_display_time > 0 { at + sub.end_display_time as f64 / 1000.0 } else { from + 5.0 };
        let mut cue = Cue { start: from, end: to, canvas: ((*codec.0).width.max(0) as u32, (*codec.0).height.max(0) as u32), ..Default::default() };
        for i in 0..sub.num_rects as usize {
            let r = &**sub.rects.add(i);
            if !r.ass.is_null() { push_line(&mut cue.text, &plain(&text(r.ass))) } else if !r.text.is_null() { push_line(&mut cue.text, &text(r.text)) }
            else if !r.data[0].is_null() && !r.data[1].is_null() && r.w > 0 && r.h > 0 {
                let (w, h) = (r.w as usize, r.h as usize);
                let palette = std::slice::from_raw_parts(r.data[1], 1024);
                let mut rgba = Vec::with_capacity(w * h * 4);
                for y in 0..h { for x in 0..w {
                    let c = &palette[*r.data[0].add(y * r.linesize[0] as usize + x) as usize * 4..][..4];
                    let a = c[3] as u32;
                    rgba.extend([c[2], c[1], c[0]].map(|v| (v as u32 * a / 255) as u8));
                    rgba.push(c[3]);
                } }
                cue.images.push(Arc::new(Picture { x: r.x.max(0) as u32, y: r.y.max(0) as u32, w: w as u32, h: h as u32, rgba }));
            }
        }
        ff::avsubtitle_free(&mut sub);
        if cue.text.is_empty() && cue.images.is_empty() { Vec::new() } else { vec![cue] }
    }
}

fn push_line(out: &mut String, line: &str) { if !line.trim().is_empty() { if !out.is_empty() { out.push('\n') } out.push_str(line.trim()) } }

/// Drops the styling from an ASS event line. The text is the ninth field.
fn plain(ass: &str) -> String {
    let body = ass.splitn(9, ',').nth(8).unwrap_or(ass);
    let (mut out, mut depth) = (String::new(), 0);
    let mut it = body.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '{' => depth += 1,
            '}' if depth > 0 => depth -= 1,
            _ if depth > 0 => {}
            '\\' => match it.peek() { Some('N' | 'n') => { it.next(); out.push('\n') } Some('h') => { it.next(); out.push(' ') } _ => out.push(c) },
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn ass_styles_are_removed() {
        assert_eq!(super::plain(r"0,0,Default,,0,0,0,,{\i1}Hello,{\i0} you\Nthere"), "Hello, you\nthere");
    }
}
