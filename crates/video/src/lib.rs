//! Video playback on FFmpeg. FFmpeg is built without protocols, so it reads only through the file handle it is given.
mod audio;
mod input;
mod player;
mod still;
mod subs;

pub use input::{ColorInfo, Info, Matrix, Track, Transfer};
pub use player::{Closing, Frame, FrameData, GpuFrame, Options, Player, State};
pub use still::{Shot, Still};
pub use subs::{Cue, Picture};

use ffmpeg_sys_next as ff;
use std::{ffi::CStr, fmt};

#[derive(Debug, Clone)]
pub struct Error(pub String);
impl fmt::Display for Error { fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { f.write_str(&self.0) } }
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn check(code: i32, what: &str) -> Result<i32> {
    if code >= 0 { return Ok(code) }
    let mut buf = [0i8; 128];
    let text = unsafe { ff::av_strerror(code, buf.as_mut_ptr(), buf.len()); CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned() };
    Err(Error(format!("{what}: {text}")))
}

/// Stops FFmpeg from printing. Messages could contain file names.
pub fn quiet() { unsafe { ff::av_log_set_level(ff::AV_LOG_QUIET) } }

/// Owns one FFmpeg object and frees it when dropped.
macro_rules! owned {
    ($name:ident, $ty:ty, $free:expr) => {
        pub(crate) struct $name(pub *mut $ty);
        impl Drop for $name { fn drop(&mut self) { if !self.0.is_null() { #[allow(unused_unsafe)] unsafe { $free(&mut self.0) } } } }
        unsafe impl Send for $name {}
    };
}
owned!(AvFrame, ff::AVFrame, ff::av_frame_free);
owned!(AvPacket, ff::AVPacket, ff::av_packet_free);
owned!(AvCodec, ff::AVCodecContext, ff::avcodec_free_context);
owned!(AvBuffer, ff::AVBufferRef, ff::av_buffer_unref);
owned!(Swr, ff::SwrContext, ff::swr_free);
owned!(Sws, ff::SwsContext, |p: &mut *mut ff::SwsContext| ff::sws_freeContext(*p));
unsafe impl Sync for AvFrame {}

impl AvFrame { pub fn new() -> Self { Self(unsafe { ff::av_frame_alloc() }) } }
impl AvPacket { pub fn new() -> Self { Self(unsafe { ff::av_packet_alloc() }) } }
