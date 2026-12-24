//! Decodes one large JPEG on all cores.
//!
//! The picture data of a JPEG is one long run of bits. Where a block begins is only known after reading all blocks
//! before it. But a reader that starts anywhere soon falls into step with the real blocks, because wrong guesses run
//! into codes that lead back. So several readers start at different places, and each checks where it meets the next.
//! After that the place of every row is known, and the picture can be cut into strips. Each strip becomes a small JPEG
//! for libjpeg-turbo. The result is exactly what it makes of the whole file.
//!
//! Anything unusual returns `None`, and the file is then decoded in the normal way.
use rayon::prelude::*;
use turbojpeg::{Decompressor, Image, PixelFormat};

const FAST: usize = 10;
/// Reading a block can run past the end of damaged data by this much at most.
const PAD: usize = 512;

/// Looks up a code from the next 16 bits. For DC codes an entry holds the code length and the size of the value.
/// For AC codes it holds the length of code and value together, and how many places to move on. 0 is not a code.
struct Table { fast: Vec<u16>, full: Vec<u16>, /** Code and length for each symbol. */ codes: Vec<(u8, u16, u8)> }
/// Moves past the last place of a block, also from the first one.
const END: u16 = 127;
impl Table {
    fn new(counts: &[u8], symbols: &[u8], dc: bool) -> Option<Self> {
        let (mut fast, mut full, mut codes) = (vec![0; 1 << FAST], vec![0; 1 << 16], Vec::new());
        let (mut code, mut at) = (0u32, 0);
        for len in 1..=16u32 {
            for _ in 0..counts[len as usize - 1] {
                let s = *symbols.get(at)?;
                at += 1;
                if code >= 1 << len { return None }
                let (run, size) = (s >> 4, s & 15);
                let e = if dc { if s > 11 { return None } len as u16 | (s as u16) << 5 } else {
                    match (run, size) { (0, 0) => len as u16 | END << 5, (15, 0) => len as u16 | 16 << 5, (_, 1..=10) => (len as u16 + size as u16) | (run as u16 + 1) << 5, _ => 0 }
                };
                full[(code << (16 - len)) as usize..((code + 1) << (16 - len)) as usize].fill(e);
                if len as usize <= FAST { fast[(code << (FAST as u32 - len)) as usize..((code + 1) << (FAST as u32 - len)) as usize].fill(e) }
                codes.push((s, code as u16, len as u8));
                code += 1;
            }
            code <<= 1;
        }
        Some(Self { fast, full, codes })
    }
    #[inline(always)]
    fn look(&self, next: u64) -> u16 { let e = self.fast[(next >> (64 - FAST)) as usize]; if e != 0 { e } else { self.full[(next >> 48) as usize] } }
}

/// The next bits from a position, at least 57 of them.
#[inline(always)]
fn peek(d: &[u8], at: usize) -> u64 { let i = at >> 3; u64::from_be_bytes(d[i..i + 8].try_into().unwrap()) << (at & 7) }

/// Reads one block and returns the change of its DC value and the position after it.
#[inline(always)]
fn block(d: &[u8], mut at: usize, dc: &Table, ac: &Table) -> Option<(i32, usize)> {
    let mut v = peek(d, at);
    let e = dc.look(v);
    if e == 0 { return None }
    let (len, size) = ((e & 31) as usize, (e >> 5) as usize);
    let change = if size == 0 { 0 } else { let x = (v << len >> (64 - size)) as i32; if x < 1 << (size - 1) { x - (1 << size) + 1 } else { x } };
    let (mut used, mut k) = (len + size, 1);
    while k < 64 {
        if used > 31 { at += used; v = peek(d, at); used = 0 }
        let e = ac.look(v << used);
        if e == 0 { return None }
        used += (e & 31) as usize;
        k += e >> 5;
    }
    (k == 64 || k > END).then_some((change, at + used))
}

/// The start of an MCU, the smallest group of blocks with all colours, and the DC values summed up so far.
#[derive(Clone, Copy)]
struct Start { at: usize, dc: [i32; 3] }
struct Reader { starts: Vec<Start>, at: usize, next: usize, dc: [i32; 3], /** The data is damaged. */ wrong: bool }

struct Head {
    width: usize, height: usize, mcu: (usize, usize), /** Component of each block in an MCU. */ blocks: Vec<usize>,
    tables: Vec<(usize, usize)>, dc: [Option<Table>; 4], ac: [Option<Table>; 4],
    restart: usize, /** What each strip needs from the header, and where its height goes. */ keep: Vec<u8>, height_at: usize, data: usize, tall: bool,
}

fn head(d: &[u8]) -> Option<Head> {
    let word = |i: usize| Some(u16::from_be_bytes([*d.get(i)?, *d.get(i + 1)?]) as usize);
    let mut h = Head { width: 0, height: 0, mcu: (0, 0), blocks: Vec::new(), tables: Vec::new(), dc: Default::default(), ac: Default::default(), restart: 0, keep: vec![0xff, 0xd8], height_at: 0, data: 0, tall: false };
    let mut parts: Vec<(u8, usize, usize)> = Vec::new();
    let mut i = 2;
    loop {
        while *d.get(i)? == 0xff && *d.get(i + 1)? == 0xff { i += 1 }
        if d[i] != 0xff { return None }
        let (m, n) = (*d.get(i + 1)?, word(i + 2)?);
        let s = d.get(i + 4..i + 2 + n)?;
        match m {
            0xc0 | 0xc1 => {
                if !parts.is_empty() || s.len() != 15 || s[0] != 8 || s[5] != 3 { return None }
                (h.height, h.width) = (word(i + 5)?, word(i + 7)?);
                for c in s[6..].chunks_exact(3) { parts.push((c[0], (c[1] >> 4) as usize, (c[1] & 15) as usize)) }
                if parts.iter().any(|p| !(1..=2).contains(&p.1) || !(1..=2).contains(&p.2)) { return None }
                h.height_at = h.keep.len() + 5;
            }
            0xc4 => {
                let mut t = s;
                while !t.is_empty() {
                    let count: usize = t.get(1..17)?.iter().map(|c| *c as usize).sum();
                    let (class, id) = (t[0] >> 4, (t[0] & 15) as usize);
                    if class > 1 || id > 3 { return None }
                    let (mut counts, mut symbols) = (t[1..17].to_vec(), t.get(17..17 + count)?.to_vec());
                    let mut table = Table::new(&counts, &symbols, class == 0)?;
                    // A strip begins with a whole DC value, and the table may have no code for one that large.
                    // The missing codes go behind the longest one, which leaves all others as they are.
                    let longest = counts.iter().rposition(|c| *c > 0)?;
                    let missing: Vec<u8> = (0..=11).filter(|v| class == 0 && !symbols.contains(v)).collect();
                    if !missing.is_empty() && longest + missing.len() < 16 {
                        for (n, v) in missing.iter().enumerate() { counts[longest + 1 + n] = 1; symbols.push(*v) }
                        table.codes = Table::new(&counts, &symbols, true)?.codes;
                    }
                    h.keep.extend([0xff, 0xc4]);
                    h.keep.extend((19 + symbols.len() as u16).to_be_bytes());
                    h.keep.push(t[0]);
                    h.keep.extend(counts);
                    h.keep.extend(symbols);
                    if class == 0 { h.dc[id] = Some(table) } else { h.ac[id] = Some(table) }
                    t = &t[17 + count..];
                }
            }
            0xdd => h.restart = word(i + 4)?,
            0xda => {
                if parts.len() != 3 || s.len() != 10 || s[0] != 3 || s[7..] != [0, 63, 0] || h.width == 0 || h.height == 0 { return None }
                let (mh, mv) = (parts.iter().map(|p| p.1).max()?, parts.iter().map(|p| p.2).max()?);
                for (c, p) in parts.iter().enumerate() {
                    if s[1 + 2 * c] != p.0 { return None }
                    let t = s[2 + 2 * c];
                    if h.dc.get((t >> 4) as usize)?.is_none() || h.ac.get((t & 15) as usize)?.is_none() { return None }
                    h.tables.push(((t >> 4) as usize, (t & 15) as usize));
                    h.blocks.extend(std::iter::repeat_n(c, p.1 * p.2));
                }
                h.mcu = (mh * 8, mv * 8);
                h.tall = mv > 1;
            }
            // Other ways to compress, and heights given later.
            0xc2..=0xcf | 0xdc | 0xde | 0xdf => return None,
            _ => {}
        }
        // JFIF and Adobe markers say how the colours are stored.
        if m != 0xc4 && !(0xe0..=0xfe).contains(&m) || m == 0xe0 || m == 0xee { h.keep.extend_from_slice(&d[i..i + 2 + n]) }
        i += 2 + n;
        if m == 0xda { h.data = i; return Some(h) }
    }
}

impl Head {
    fn table(&self, part: usize) -> (&Table, &Table) { let (d, a) = self.tables[part]; (self.dc[d].as_ref().unwrap(), self.ac[a].as_ref().unwrap()) }

    /// Reads from the reader's position until `stop`, or until `meet` says so at the start of an MCU.
    /// With `search`, a wrong code only means that the reader is not in step yet.
    fn read(&self, d: &[u8], r: &mut Reader, search: bool, stop: usize, bits: usize, limit: usize, mut meet: impl FnMut(usize) -> bool) -> bool {
        let t: Vec<(usize, &Table, &Table)> = self.blocks.iter().map(|c| { let (a, b) = self.table(*c); (*c, a, b) }).collect();
        while r.at < stop && !r.wrong {
            if r.next == 0 {
                if meet(r.at) { return true }
                if r.starts.len() > limit { return false }
                r.starts.push(Start { at: r.at, dc: r.dc });
            }
            let (c, dc, ac) = t[r.next];
            match block(d, r.at, dc, ac) {
                Some((change, at)) => { r.dc[c] = r.dc[c].wrapping_add(change); r.at = at; r.next = if r.next + 1 == t.len() { 0 } else { r.next + 1 } }
                // Less than a byte is left: filler bits after the last MCU.
                None if r.starts.last().is_some_and(|s| bits - s.at < 8) => return false,
                None if search => { r.starts.clear(); r.at += 1; r.next = 0 }
                None => r.wrong = true,
            }
        }
        false
    }

    /// Finds the start of all MCUs. The last entry is the end of the data.
    fn starts(&self, d: &[u8], bits: usize, total: usize, readers: usize) -> Option<Vec<Start>> {
        // Readers that are not in step yet find a few starts too many.
        let limit = total * 2 + 64;
        let from = |k: usize| bits / 8 * k / readers * 8;
        let to = |k: usize| if k + 1 >= readers { bits } else { from(k + 1) };
        let mut all: Vec<Reader> = (0..readers).into_par_iter().map(|k| {
            let mut r = Reader { starts: Vec::with_capacity(total / readers * 5 / 4), at: from(k), next: 0, dc: [0; 3], wrong: false };
            self.read(d, &mut r, k > 0, to(k), bits, limit, |_| false);
            r
        }).collect();
        // Each reader goes on until it meets a start that the next one found. From there on both agree.
        let first: Vec<Vec<usize>> = all.iter().map(|r| r.starts.iter().map(|s| s.at).collect()).collect();
        let meet = |r: &mut Reader, next: usize| {
            let (theirs, mut i) = (&first[next], 0);
            self.read(d, r, false, to(next), bits, limit, |at| { while i < theirs.len() && theirs[i] < at { i += 1 } theirs.get(i) == Some(&at) }).then_some(i)
        };
        let met: Vec<Option<usize>> = all[..readers - 1].par_iter_mut().enumerate().map(|(k, r)| meet(r, k + 1)).collect();
        let mut out: Vec<Start> = Vec::with_capacity(total + 1);
        let (mut k, mut skip, mut sum) = (0, 0, [0i32; 3]);
        loop {
            // Flat pictures can keep two readers out of step. The first one is right, so it goes on and the other is left out.
            let (mut next, mut found) = (k + 1, met.get(k).copied().flatten());
            while found.is_none() && next + 1 < readers { next += 1; found = meet(&mut all[k], next) }
            let r = &all[k];
            if r.wrong { return None }
            let zero = r.starts.get(skip).map_or(r.dc, |s| s.dc);
            let real = |dc: [i32; 3]| std::array::from_fn(|c| sum[c].wrapping_add(dc[c]).wrapping_sub(zero[c]));
            out.extend(r.starts.get(skip..)?.iter().map(|s| Start { at: s.at, dc: real(s.dc) }));
            sum = real(r.dc);
            let Some(i) = found else { if r.next == 0 { out.push(Start { at: r.at, dc: sum }) } break };
            (k, skip) = (next, i);
        }
        (out.len() > total && out[total].at <= bits && bits - out[total].at < 8).then_some(out)
    }

    /// The data for MCUs `a..b` as if the picture began there.
    fn cut(&self, d: &[u8], starts: &[Start], a: usize, b: usize, out: &mut Vec<u8>) -> Option<()> {
        let mut w = Writer { out, bits: 0, n: 0 };
        let mut at = starts[a].at;
        let mut seen = [false; 3];
        for &c in &self.blocks {
            let (dc, ac) = self.table(c);
            let (change, end) = block(d, at, dc, ac)?;
            if !std::mem::replace(&mut seen[c], true) {
                // DC values are stored as the change from the block before. The first one needs the whole value.
                let v = starts[a].dc[c] + change;
                let size = 32 - v.unsigned_abs().leading_zeros();
                let &(_, code, len) = dc.codes.iter().find(|x| x.0 as u32 == size)?;
                w.put(code as u64, len as usize);
                if size > 0 { w.put((if v < 0 { v - 1 } else { v }) as u64 & ((1 << size) - 1), size as usize) }
                let e = dc.look(peek(d, at));
                at += (e & 31) as usize + (e >> 5) as usize;
            }
            w.copy(d, at, end);
            at = end;
        }
        w.copy(d, at, starts[b].at);
        w.finish();
        Some(())
    }
}

/// Writes bits. A zero byte goes after each 0xff, as JPEG demands.
struct Writer<'a> { out: &'a mut Vec<u8>, bits: u64, n: usize }
impl Writer<'_> {
    fn byte(&mut self, b: u8) { self.out.push(b); if b == 0xff { self.out.push(0) } }
    fn put(&mut self, v: u64, n: usize) {
        self.bits = self.bits << n | v;
        self.n += n;
        while self.n >= 8 { self.n -= 8; self.byte((self.bits >> self.n) as u8) }
        self.bits &= (1 << self.n) - 1;
    }
    fn copy(&mut self, d: &[u8], mut at: usize, end: usize) {
        while at < end && self.n != 0 { let n = (8 - self.n).min(end - at); self.put(peek(d, at) >> (64 - n), n); at += n }
        // Whole bytes from here, seven at a time.
        while at + 56 <= end {
            let v = peek(d, at) >> 8;
            let b = &v.to_be_bytes()[1..];
            if b.contains(&0xff) { for x in b { self.byte(*x) } } else { self.out.extend_from_slice(b) }
            at += 56;
        }
        while at < end { let n = 8.min(end - at); self.put(peek(d, at) >> (64 - n), n); at += n }
    }
    fn finish(mut self) { if self.n > 0 { let n = 8 - self.n; self.put((1 << n) - 1, n) } }
}

/// Splits the data at its markers. Returns the pieces between restart markers, or `None` when it does not end properly.
fn pieces(d: &[u8], from: usize) -> Option<Vec<(usize, usize)>> {
    let (mut out, mut start) = (Vec::new(), from);
    for i in memchr::memchr_iter(0xff, &d[from..]) {
        let i = from + i;
        match *d.get(i + 1)? {
            0 => {}
            0xd0..=0xd7 => { out.push((start, i)); start = i + 2 }
            0xd9 => { out.push((start, i)); return Some(out) }
            _ => return None,
        }
    }
    None
}

/// Width, height and RGBA pixels.
pub fn decode(data: &[u8], strips: usize) -> Option<(usize, usize, Vec<u8>)> {
    let h = head(data)?;
    let (per_row, rows) = (h.width.div_ceil(h.mcu.0), h.height.div_ceil(h.mcu.1));
    let total = per_row * rows;
    let strips = strips.min(rows / 4);
    if strips < 2 { return None }
    let pieces = pieces(data, h.data)?;

    // How to make the data for a range of rows.
    type Cut<'a> = Box<dyn Fn(usize, usize, &mut Vec<u8>) -> Option<()> + Sync + 'a>;
    let clean: Vec<u8>;
    let (cut, step): (Cut, usize) = if h.restart > 0 {
        // Each piece stands on its own, so rows that begin with a piece can be cut out directly.
        if pieces.len() != total.div_ceil(h.restart) { return None }
        let step = (1..=8).find(|n| (n * per_row).is_multiple_of(h.restart))?;
        let (r, p) = (h.restart, &pieces);
        (Box::new(move |a, b, out| {
            for (n, (from, to)) in p[a * per_row / r..(b * per_row).div_ceil(r).min(p.len())].iter().enumerate() {
                if n > 0 { out.extend([0xff, 0xd0 + ((n - 1) % 8) as u8]) }
                out.extend_from_slice(&data[*from..*to]);
            }
            Some(())
        }), step)
    } else {
        let &[(from, to)] = &pieces[..] else { return None };
        // Without the zero bytes after 0xff, any bit can be reached directly.
        let parts: Vec<Vec<u8>> = (0..strips).into_par_iter().map(|k| {
            let edge = |k: usize| { let i = from + (to - from) * k / strips; if k > 0 && k < strips && data[i - 1] == 0xff { i + 1 } else { i } };
            let (mut s, mut out) = (&data[edge(k)..edge(k + 1)], Vec::with_capacity((to - from) / strips + PAD));
            while let Some(i) = memchr::memchr(0xff, s) { out.extend_from_slice(&s[..=i]); s = s.get(i + 2..).unwrap_or_default() }
            out.extend_from_slice(s);
            out
        }).collect();
        let mut all = parts.concat();
        let bits = all.len() * 8;
        all.resize(all.len() + PAD, 0);
        clean = all;
        let (starts, h, clean) = (h.starts(&clean, bits, total, strips)?, &h, &clean);
        (Box::new(move |a, b, out| h.cut(clean, &starts, a * per_row, b * per_row, out)), 1)
    };

    let line = h.width * 4;
    let mut out = vec![0u8; line * h.height];
    // Colour at half height is smoothed with the rows above and below, so those are decoded too and then dropped.
    let more = if h.tall { 1 } else { 0 };
    let mut jobs = Vec::new();
    let mut rest = &mut out[..];
    for k in 0..strips {
        let (a, b) = (rows * k / strips, rows * (k + 1) / strips);
        let (mine, r) = rest.split_at_mut((b * h.mcu.1).min(h.height) * line - a * h.mcu.1 * line);
        rest = r;
        jobs.push((a, b, mine));
    }
    jobs.into_par_iter().map(|(a, b, mine)| {
        let (first, last) = (a.saturating_sub(more) / step * step, (b + more).min(rows));
        let (top, tall) = (first * h.mcu.1, (last * h.mcu.1).min(h.height) - first * h.mcu.1);
        let mut small = Vec::with_capacity(data.len() / rows * (last - first) * 3 / 2 + 4096);
        small.extend_from_slice(&h.keep);
        small[h.height_at..h.height_at + 2].copy_from_slice(&(tall as u16).to_be_bytes());
        cut(first, last, &mut small)?;
        small.extend([0xff, 0xd9]);
        let mut d = Decompressor::new().ok()?;
        let mut read = |to: &mut [u8]| d.decompress(&small, Image { pixels: to, width: h.width, pitch: line, height: tall, format: PixelFormat::RGBA }).ok();
        let skip = (a * h.mcu.1 - top) * line;
        if skip == 0 && mine.len() == tall * line { return read(mine) }
        let mut buf = vec![0u8; tall * line];
        read(&mut buf)?;
        mine.copy_from_slice(&buf[skip..skip + mine.len()]);
        Some(())
    }).collect::<Option<Vec<()>>>()?;
    Some((h.width, h.height, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use turbojpeg::{Compressor, Subsamp};

    fn picture(w: usize, h: usize, noise: u32) -> Vec<u8> {
        let mut r = 12345u32;
        (0..w * h).flat_map(|i| {
            let (x, y) = (i % w, i / w);
            r ^= r << 13; r ^= r >> 17; r ^= r << 5;
            let n = r % noise.max(1);
            [(x * 255 / w) as u8 ^ n as u8, (y * 255 / h) as u8 ^ (n >> 1) as u8, ((x / 16 + y / 16) % 2 * 200) as u8 ^ n as u8, 255]
        }).collect()
    }
    fn normal(d: &[u8]) -> Option<Vec<u8>> {
        let mut t = Decompressor::new().unwrap();
        let h = t.read_header(d).ok()?;
        let mut b = vec![0; h.width * h.height * 4];
        t.decompress(d, Image { pixels: &mut b[..], width: h.width, pitch: h.width * 4, height: h.height, format: PixelFormat::RGBA }).ok()?;
        Some(b)
    }
    fn jpeg(px: &[u8], w: usize, h: usize, s: Subsamp, quality: i32, set: impl Fn(&mut Compressor)) -> Vec<u8> {
        let mut c = Compressor::new().unwrap();
        c.set_quality(quality).unwrap();
        c.set_subsamp(s).unwrap();
        set(&mut c);
        c.compress_to_vec(Image { pixels: px, width: w, pitch: w * 4, height: h, format: PixelFormat::RGBA }).unwrap()
    }

    #[test]
    fn same_pixels_as_the_normal_way() {
        for (w, h) in [(1003, 777), (640, 480), (333, 1201), (64, 2000)] {
            for noise in [0, 6, 64, 256] {
                let px = picture(w, h, noise);
                for s in [Subsamp::None, Subsamp::Sub2x1, Subsamp::Sub2x2, Subsamp::Sub1x2] {
                    for quality in [25, 90, 100] {
                        for optimize in [false, true] {
                            let d = jpeg(&px, w, h, s, quality, |c| c.set_optimize(optimize).unwrap());
                            for strips in [2, 5, 16] {
                                let what = format!("{w}x{h} noise {noise} {s:?} quality {quality} optimize {optimize} strips {strips}");
                                if let Some(p) = decode(&d, strips) { assert!((p.0, p.1) == (w, h) && p.2 == normal(&d).unwrap(), "{what}: other pixels") }
                                else { panic!("{what}: not decoded, {} bytes", d.len()) }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn damaged_files_are_left_to_the_normal_way() {
        let (w, h) = (800, 600);
        let good = jpeg(&picture(w, h, 64), w, h, Subsamp::Sub2x2, 90, |_| {});
        assert!(decode(&good, 8).is_some());
        assert!(decode(&good[..good.len() / 2], 8).is_none());
        let mut r = 99u32;
        for _ in 0..3000 {
            let mut d = good.clone();
            for _ in 0..1 + r % 4 { r ^= r << 13; r ^= r >> 17; r ^= r << 5; let i = r as usize % d.len(); d[i] = (r >> 24) as u8 }
            // It must not panic, and a picture that it does accept must be the right one.
            if let Some(p) = decode(&d, 8) && let Some(n) = normal(&d) { assert!(p.2 == n, "other pixels") }
        }
    }
}
