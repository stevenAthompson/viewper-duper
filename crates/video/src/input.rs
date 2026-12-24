use crate::{AvBuffer, AvCodec, Error, Result, check, ff};
use std::{ffi::{CStr, c_void}, fs::File, io::{Read, Seek, SeekFrom}, os::raw::c_int, ptr, sync::{Arc, atomic::{AtomicBool, Ordering}}};
use windows::{Win32::Graphics::Direct3D12::ID3D12Device, core::Interface};

struct Source { file: File, stop: Arc<AtomicBool> }

unsafe extern "C" fn read(opaque: *mut c_void, buf: *mut u8, len: c_int) -> c_int {
    let s = unsafe { &mut *(opaque as *mut Source) };
    if s.stop.load(Ordering::Relaxed) { return ff::AVERROR_EXIT }
    match s.file.read(unsafe { std::slice::from_raw_parts_mut(buf, len as usize) }) {
        Ok(0) => ff::AVERROR_EOF,
        Ok(n) => n as c_int,
        Err(_) => ff::AVERROR(ff::EIO),
    }
}
unsafe extern "C" fn seek(opaque: *mut c_void, offset: i64, whence: c_int) -> i64 {
    let s = unsafe { &mut *(opaque as *mut Source) };
    if s.stop.load(Ordering::Relaxed) { return ff::AVERROR_EXIT as i64 }
    let to = match whence & !0x20000 {
        ff::AVSEEK_SIZE => return s.file.metadata().map_or(-1, |m| m.len() as i64),
        0 => SeekFrom::Start(offset.max(0) as u64),
        1 => SeekFrom::Current(offset),
        2 => SeekFrom::End(offset),
        _ => return -1,
    };
    s.file.seek(to).map_or(-1, |p| p as i64)
}
/// Some files point at other files or addresses. Those are never opened.
unsafe extern "C" fn refuse(_: *mut ff::AVFormatContext, _: *mut *mut ff::AVIOContext, _: *const libc_char, _: c_int, _: *mut *mut ff::AVDictionary) -> c_int { ff::AVERROR(ff::EPERM) }
#[allow(non_camel_case_types)]
type libc_char = std::os::raw::c_char;
unsafe extern "C" fn interrupted(opaque: *mut c_void) -> c_int { unsafe { (*(opaque as *const AtomicBool)).load(Ordering::Relaxed) as c_int } }

/// An open media file.
pub(crate) struct Input { pub ctx: *mut ff::AVFormatContext, io: *mut ff::AVIOContext, source: *mut Source, _stop: Arc<AtomicBool> }
unsafe impl Send for Input {}
impl Drop for Input {
    fn drop(&mut self) {
        unsafe {
            ff::avformat_close_input(&mut self.ctx);
            if !self.io.is_null() { ff::av_freep(&raw mut (*self.io).buffer as *mut c_void); ff::avio_context_free(&mut self.io); }
            drop(Box::from_raw(self.source));
        }
    }
}

impl Input {
    pub fn open(file: File, stop: Arc<AtomicBool>) -> Result<Self> {
        const BUF: usize = 256 * 1024;
        crate::quiet();
        unsafe {
            let source = Box::into_raw(Box::new(Source { file, stop: stop.clone() }));
            let io = ff::avio_alloc_context(ff::av_malloc(BUF) as *mut u8, BUF as c_int, 0, source as *mut c_void, Some(read), None, Some(seek));
            let ctx = ff::avformat_alloc_context();
            (*ctx).pb = io;
            (*ctx).flags |= ff::AVFMT_FLAG_CUSTOM_IO;
            (*ctx).io_open = Some(refuse);
            (*ctx).interrupt_callback = ff::AVIOInterruptCB { callback: Some(interrupted), opaque: Arc::as_ptr(&stop) as *mut c_void };
            // From here on, dropping `this` frees everything. A failed open sets `ctx` to null.
            let mut this = Self { ctx, io, source, _stop: stop };
            check(ff::avformat_open_input(&mut this.ctx, ptr::null(), ptr::null(), ptr::null_mut()), "This video cannot be opened")?;
            check(ff::avformat_find_stream_info(this.ctx, ptr::null_mut()), "This video cannot be read")?;
            Ok(this)
        }
    }

    pub fn stream(&self, i: usize) -> *mut ff::AVStream { unsafe { *(*self.ctx).streams.add(i) } }
    fn streams(&self) -> impl Iterator<Item = (usize, *mut ff::AVStream)> + '_ { (0..unsafe { (*self.ctx).nb_streams } as usize).map(|i| (i, self.stream(i))) }

    pub fn best_video(&self) -> Option<usize> {
        self.streams().filter(|(_, s)| unsafe { (*(**s).codecpar).codec_type == ff::AVMediaType::AVMEDIA_TYPE_VIDEO && (**s).disposition & ff::AV_DISPOSITION_ATTACHED_PIC == 0 })
            .max_by_key(|(i, s)| unsafe { let p = (**s).codecpar; ((*p).width as i64 * (*p).height as i64, std::cmp::Reverse(*i)) }).map(|(i, _)| i)
    }
    pub fn start(&self) -> f64 { unsafe { if (*self.ctx).start_time == ff::AV_NOPTS_VALUE { 0.0 } else { (*self.ctx).start_time as f64 / 1e6 } } }

    pub fn info(&self) -> Result<Info> {
        let v = self.best_video().ok_or_else(|| Error("This file has no video.".into()))?;
        unsafe {
            let s = self.stream(v);
            let p = (*s).codecpar;
            let rate = ff::av_guess_frame_rate(self.ctx, s, ptr::null_mut());
            let sar = ff::av_guess_sample_aspect_ratio(self.ctx, s, ptr::null_mut());
            let matrix = ff::av_packet_side_data_get((*p).coded_side_data, (*p).nb_coded_side_data, ff::AVPacketSideDataType::AV_PKT_DATA_DISPLAYMATRIX);
            let rotation = if matrix.is_null() || (*matrix).size < 36 { 0 } else {
                let a = ff::av_display_rotation_get((*matrix).data as *const i32);
                // FFmpeg counts counter-clockwise. The viewer turns clockwise.
                if a.is_nan() { 0 } else { (-a / 90.0).round().rem_euclid(4.0) as u8 }
            };
            let tracks = |ty| self.streams().filter(|(_, s)| (*(*(*s)).codecpar).codec_type == ty).enumerate().map(|(n, (i, s))| {
                let tag = |k: &CStr| { let e = ff::av_dict_get((*s).metadata, k.as_ptr(), ptr::null(), 0); (!e.is_null()).then(|| text((*e).value)) };
                let mut name = tag(c"language").filter(|l| l != "und").unwrap_or_else(|| format!("Track {}", n + 1));
                if let Some(t) = tag(c"title") { name = format!("{name}: {t}") }
                Track { stream: i, name, codec: codec_name((*(*s).codecpar).codec_id), default: (*s).disposition & 1 != 0 }
            }).collect::<Vec<_>>();
            let mut tags = Vec::new();
            let mut e = ptr::null();
            loop {
                e = ff::av_dict_iterate((*self.ctx).metadata, e);
                if e.is_null() { break }
                tags.push((text((*e).key), text((*e).value)));
            }
            check_size((*p).width, (*p).height)?;
            Ok(Info {
                width: (*p).width as u32, height: (*p).height as u32,
                aspect: if sar.num > 0 && sar.den > 0 { sar.num as f64 / sar.den as f64 } else { 1.0 }, rotation,
                duration: if (*self.ctx).duration > 0 { (*self.ctx).duration as f64 / 1e6 } else { 0.0 },
                fps: if rate.num > 0 && rate.den > 0 { rate.num as f64 / rate.den as f64 } else { 0.0 },
                codec: codec_name((*p).codec_id), container: text((*(*self.ctx).iformat).long_name), bit_rate: (*self.ctx).bit_rate.max(0) as u64,
                video: v, audio: tracks(ff::AVMediaType::AVMEDIA_TYPE_AUDIO), subtitles: tracks(ff::AVMediaType::AVMEDIA_TYPE_SUBTITLE), tags,
            })
        }
    }

    /// Opens a decoder. `gpu` asks for hardware decoding; the result says whether the codec can do it.
    pub fn decoder(&self, stream: usize, gpu: Option<&AvBuffer>, threads: i32) -> Result<(AvCodec, bool)> {
        unsafe {
            let s = self.stream(stream);
            let id = (*(*s).codecpar).codec_id;
            let mut codec = ff::avcodec_find_decoder(id);
            let mut hw = false;
            if gpu.is_some() {
                // For AV1 the default decoder is dav1d, which has no hardware support, so look at all of them.
                let mut it = ptr::null_mut();
                loop {
                    let c = ff::av_codec_iterate(&mut it);
                    if c.is_null() { break }
                    if (*c).id == id && ff::av_codec_is_decoder(c) != 0 && supports_d3d12(c) { codec = c; hw = true; break }
                }
            }
            if codec.is_null() { return Err(Error(format!("There is no decoder for {}.", codec_name(id)))) }
            let c = AvCodec(ff::avcodec_alloc_context3(codec));
            check(ff::avcodec_parameters_to_context(c.0, (*s).codecpar), "The codec settings are damaged")?;
            (*c.0).pkt_timebase = (*s).time_base;
            (*c.0).thread_count = threads;
            if hw && let Some(gpu) = gpu {
                (*c.0).hw_device_ctx = ff::av_buffer_ref(gpu.0);
                (*c.0).get_format = Some(pick_d3d12);
                (*c.0).extra_hw_frames = 10;
                (*c.0).thread_count = 1;
            }
            check(ff::avcodec_open2(c.0, codec, ptr::null_mut()), "The decoder cannot start")?;
            Ok((c, hw))
        }
    }
}

unsafe fn supports_d3d12(c: *const ff::AVCodec) -> bool {
    (0..).map_while(|i| unsafe { ff::avcodec_get_hw_config(c, i).as_ref() }).any(|h| h.pix_fmt == ff::AVPixelFormat::AV_PIX_FMT_D3D12 && h.methods & 1 != 0)
}

/// FFmpeg calls this again without the hardware format if the hardware refuses, so the CPU takes over by itself.
unsafe extern "C" fn pick_d3d12(_: *mut ff::AVCodecContext, list: *const ff::AVPixelFormat) -> ff::AVPixelFormat {
    let mut p = list;
    let mut first_soft = ff::AVPixelFormat::AV_PIX_FMT_NONE;
    unsafe {
        while *p != ff::AVPixelFormat::AV_PIX_FMT_NONE {
            if *p == ff::AVPixelFormat::AV_PIX_FMT_D3D12 { return *p }
            let d = ff::av_pix_fmt_desc_get(*p);
            if first_soft == ff::AVPixelFormat::AV_PIX_FMT_NONE && !d.is_null() && (*d).flags & ff::AV_PIX_FMT_FLAG_HWACCEL as u64 == 0 { first_soft = *p }
            p = p.add(1);
        }
    }
    first_soft
}

/// Lets FFmpeg decode on the same GPU device that draws the window.
pub(crate) fn share_device(device: &ID3D12Device) -> Result<AvBuffer> {
    const ALLOW_SIMULTANEOUS_ACCESS: i32 = 0x20;
    unsafe {
        let b = AvBuffer(ff::av_hwdevice_ctx_alloc(ff::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D12VA));
        if b.0.is_null() { return Err(Error("Hardware decoding is not available.".into())) }
        let hw = (*((*b.0).data as *mut ff::AVHWDeviceContext)).hwctx as *mut ff::AVD3D12VADeviceContext;
        // FFmpeg releases this reference when it is done.
        (*hw).device = device.clone().into_raw() as *mut _;
        // The screen may read a frame while the decoder still uses it as a reference.
        (*hw).resource_flags = ALLOW_SIMULTANEOUS_ACCESS as _;
        check(ff::av_hwdevice_ctx_init(b.0), "Hardware decoding cannot start")?;
        Ok(b)
    }
}

pub(crate) fn check_size(w: i32, h: i32) -> Result<()> { if w > 0 && h > 0 && w <= 16384 && h <= 16384 { Ok(()) } else { Err(Error(format!("The video size {w} x {h} is not supported."))) } }
pub(crate) unsafe fn text(p: *const std::os::raw::c_char) -> String { if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() } }
fn codec_name(id: ff::AVCodecID) -> String {
    let n = unsafe { text(ff::avcodec_get_name(id)) };
    match n.as_str() { "h264" => "H.264".into(), "hevc" => "HEVC".into(), "av1" => "AV1".into(), "vp9" => "VP9".into(), "vp8" => "VP8".into(), _ => n }
}

#[derive(Clone, Debug)]
pub struct Track { pub stream: usize, pub name: String, pub codec: String, pub default: bool }

#[derive(Clone, Debug)]
pub struct Info {
    pub width: u32,
    pub height: u32,
    /// Width of one pixel divided by its height.
    pub aspect: f64,
    /// Quarter turns clockwise.
    pub rotation: u8,
    pub duration: f64,
    pub fps: f64,
    pub codec: String,
    pub container: String,
    pub bit_rate: u64,
    pub video: usize,
    pub audio: Vec<Track>,
    pub subtitles: Vec<Track>,
    pub tags: Vec<(String, String)>,
}
impl Info {
    /// Size as shown, with square pixels and rotation applied.
    pub fn shown_size(&self) -> (u32, u32) {
        let w = (self.width as f64 * self.aspect).round().max(1.0) as u32;
        if self.rotation % 2 == 1 { (self.height, w) } else { (w, self.height) }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Matrix { Bt601, Bt709, Bt2020 }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Transfer { Sdr, Pq, Hlg }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ColorInfo { pub matrix: Matrix, pub transfer: Transfer, pub full_range: bool }
impl ColorInfo {
    pub(crate) unsafe fn of(f: *const ff::AVFrame) -> Self {
        use ff::{AVColorRange::*, AVColorSpace::*, AVColorTransferCharacteristic::*};
        let f = unsafe { &*f };
        Self {
            matrix: match f.colorspace {
                AVCOL_SPC_BT2020_NCL | AVCOL_SPC_BT2020_CL => Matrix::Bt2020,
                AVCOL_SPC_BT470BG | AVCOL_SPC_SMPTE170M | AVCOL_SPC_FCC => Matrix::Bt601,
                AVCOL_SPC_BT709 => Matrix::Bt709,
                // Files that do not say follow the old habit: standard definition uses 601.
                _ if f.height <= 576 => Matrix::Bt601,
                _ => Matrix::Bt709,
            },
            transfer: match f.color_trc { AVCOL_TRC_SMPTE2084 => Transfer::Pq, AVCOL_TRC_ARIB_STD_B67 => Transfer::Hlg, _ => Transfer::Sdr },
            full_range: f.color_range == AVCOL_RANGE_JPEG,
        }
    }
}
