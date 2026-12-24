use crate::{AvCodec, AvFrame, AvPacket, ColorInfo, Error, Info, Result, Sws, Transfer, check, ff, input::Input};
use std::{fs::File, ptr, sync::{Arc, atomic::AtomicBool}};

/// Single pictures from a video, for thumbnails and the preview above the seek bar.
pub struct Still { input: Input, codec: AvCodec, info: Info }

pub struct Shot {
    pub width: u32,
    pub height: u32,
    /// Quarter turns clockwise still to be applied.
    pub rotation: u8,
    /// Three 16-bit values per pixel when the video is HDR, otherwise empty.
    pub rgb48: Vec<u16>,
    pub rgba: Vec<u8>,
    pub transfer: Transfer,
}

impl Still {
    pub fn open(file: File, stop: Arc<AtomicBool>) -> Result<Self> {
        let input = Input::open(file, stop)?;
        let info = input.info()?;
        let (codec, _) = input.decoder(info.video, None, 4)?;
        unsafe { (*codec.0).skip_frame = ff::AVDiscard::AVDISCARD_NONKEY; }
        Ok(Self { input, codec, info })
    }
    pub fn info(&self) -> &Info { &self.info }

    /// The key frame at or before `t`, no longer than `edge` on its longer side.
    pub fn at(&mut self, t: f64, edge: u32) -> Result<Shot> {
        unsafe {
            let ts = ((t + self.input.start()) * 1e6) as i64;
            if ff::avformat_seek_file(self.input.ctx, -1, i64::MIN, ts, ts, ff::AVSEEK_FLAG_BACKWARD) < 0 { ff::avformat_seek_file(self.input.ctx, -1, i64::MIN, 0, i64::MAX, 0); }
            ff::avcodec_flush_buffers(self.codec.0);
            let (p, f) = (AvPacket::new(), AvFrame::new());
            for _ in 0..5000 {
                let code = ff::av_read_frame(self.input.ctx, p.0);
                if code >= 0 && (*p.0).stream_index as usize != self.info.video { ff::av_packet_unref(p.0); continue }
                ff::avcodec_send_packet(self.codec.0, if code < 0 { ptr::null() } else { p.0 });
                ff::av_packet_unref(p.0);
                if ff::avcodec_receive_frame(self.codec.0, f.0) >= 0 { return self.shot(&f, edge) }
                if code < 0 { break }
            }
            Err(Error("This video has no picture here.".into()))
        }
    }

    unsafe fn shot(&self, f: &AvFrame, edge: u32) -> Result<Shot> {
        use ff::AVPixelFormat::*;
        unsafe {
            let r = &*f.0;
            crate::input::check_size(r.width, r.height)?;
            let color = ColorInfo::of(f.0);
            let (fw, fh) = (r.width as f64 * self.info.aspect, r.height as f64);
            let k = (edge as f64 / fw.max(fh)).min(1.0);
            let (w, h) = ((fw * k).round().max(1.0) as i32, (fh * k).round().max(1.0) as i32);
            let hdr = color.transfer != Transfer::Sdr;
            let s = Sws(ff::sws_getContext(r.width, r.height, std::mem::transmute::<i32, ff::AVPixelFormat>(r.format), w, h, if hdr { AV_PIX_FMT_RGB48LE } else { AV_PIX_FMT_RGBA }, 2, ptr::null_mut(), ptr::null_mut(), ptr::null()));
            if s.0.is_null() { return Err(Error("This pixel format is not supported.".into())) }
            let table = ff::sws_getCoefficients(match color.matrix { crate::Matrix::Bt601 => 5, crate::Matrix::Bt709 => 1, crate::Matrix::Bt2020 => 9 });
            ff::sws_setColorspaceDetails(s.0, table, color.full_range as i32, table, 1, 0, 1 << 16, 1 << 16);
            let n = w as usize * h as usize;
            let (mut rgb48, mut rgba) = (vec![0u16; if hdr { n * 3 } else { 0 }], vec![0u8; if hdr { 0 } else { n * 4 }]);
            let dst = [if hdr { rgb48.as_mut_ptr() as *mut u8 } else { rgba.as_mut_ptr() }, ptr::null_mut(), ptr::null_mut(), ptr::null_mut()];
            check(ff::sws_scale(s.0, r.data.as_ptr() as *const *const u8, r.linesize.as_ptr(), 0, r.height, dst.as_ptr(), [w * if hdr { 6 } else { 4 }, 0, 0, 0].as_ptr()), "The picture cannot be converted")?;
            Ok(Shot { width: w as u32, height: h as u32, rotation: self.info.rotation, rgb48, rgba, transfer: color.transfer })
        }
    }
}
