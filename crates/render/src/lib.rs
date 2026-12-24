//! Puts pictures and video frames into GPU textures that the interface can draw.
use bytemuck::{Pod, Zeroable};
use std::sync::{Arc, Mutex, mpsc::{Sender, channel}};
use video::{Frame, FrameData, Matrix, Transfer};
use wgpu::{hal::api::Dx12, *};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::{D3D12CreateDevice, ID3D12CommandQueue, ID3D12Device, D3D12_RESOURCE_DESC};
use windows::Win32::Graphics::Dxgi::{Common::DXGI_FORMAT_P010, CreateDXGIFactory1, IDXGIFactory1};

pub const FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;
/// GPU features needed for video. Ask for the ones the adapter has.
pub const VIDEO_FEATURES: Features = Features::TEXTURE_FORMAT_NV12.union(Features::TEXTURE_FORMAT_P010).union(Features::TEXTURE_FORMAT_16BIT_NORM);

/// Longest side of one tile. A tile of this size needs a 64 MB upload buffer.
const TILE: u32 = 4096;
/// Pixels shared by neighbouring tiles, so seams stay hidden when scaled down.
const EDGE: u32 = 16;

/// Starts the graphics drivers of all graphics cards at once, while the window is being made. Without this they start
/// one after the other, which takes most of the time until the window appears. Keep the result until then.
pub fn warm_up() -> Sender<()> {
    let (tx, rx) = channel();
    let rx = Arc::new(Mutex::new(rx));
    std::thread::spawn(move || unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return };
        for a in (0..).map_while(|i| factory.EnumAdapters1(i).ok()) {
            let rx = rx.clone();
            std::thread::spawn(move || {
                let mut d: Option<ID3D12Device> = None;
                let _ = D3D12CreateDevice(&a, D3D_FEATURE_LEVEL_11_0, &mut d);
                // Windows has one device for each card, so this one is found again as long as it is kept.
                let _ = rx.lock().unwrap().recv();
            });
        }
    });
    tx
}

/// Can be used from any thread.
#[derive(Clone)]
pub struct Gpu(Arc<Inner>);
struct Inner { device: Device, queue: Queue, yuv: RenderPipeline, half: RenderPipeline, clip: RenderPipeline, linear: Sampler, later: Mutex<Later> }
#[derive(Default)]
struct Later { on: bool, work: Vec<CommandBuffer>, done: Vec<Sender<()>> }

pub struct Tile {
    pub texture: Texture,
    pub view: TextureView,
    /// The part of the picture this tile covers, in pixels: x, y, width, height.
    pub area: [u32; 4],
    /// Where that part lies in the texture, 0 to 1: left, top, right, bottom.
    pub uv: [f32; 4],
}
pub struct ImageTexture { pub width: u32, pub height: u32, pub tiles: Vec<Tile>, pub opaque: bool }
impl ImageTexture {
    /// Another handle to the same picture, for use on another thread.
    pub fn share(&self) -> Self { Self { width: self.width, height: self.height, opaque: self.opaque, tiles: self.tiles.iter().map(|t| Tile { texture: t.texture.clone(), view: t.view.clone(), area: t.area, uv: t.uv }).collect() } }
    pub fn bytes(&self) -> u64 { self.tiles.iter().map(|t| t.texture.width() as u64 * t.texture.height() as u64 * 16 / 3).sum() }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct VideoUniform { luma: [f32; 2], chroma: [f32; 2], k: [f32; 2], size: [f32; 2], transfer: u32, wide: u32, pad: [u32; 2] }

fn levels(w: u32, h: u32) -> u32 { 32 - w.max(h).leading_zeros() }

impl Gpu {
    pub fn new(device: &Device, queue: &Queue) -> Self {
        let module = device.create_shader_module(include_wgsl!("shaders.wgsl"));
        let pipe = |entry: &str| device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some(entry), layout: None,
            vertex: VertexState { module: &module, entry_point: Some("full"), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(), depth_stencil: None, multisample: Default::default(),
            fragment: Some(FragmentState { module: &module, entry_point: Some(entry), compilation_options: Default::default(), targets: &[Some(FORMAT.into())] }),
            multiview_mask: None, cache: None,
        });
        let linear = device.create_sampler(&SamplerDescriptor { mag_filter: FilterMode::Linear, min_filter: FilterMode::Linear, ..Default::default() });
        // Compiling takes a while, so do it side by side.
        let (yuv, half, clip) = std::thread::scope(|s| { let (a, b) = (s.spawn(|| pipe("yuv")), s.spawn(|| pipe("half"))); let c = pipe("clip"); (a.join().unwrap(), b.join().unwrap(), c) });
        Self(Arc::new(Inner { yuv, half, clip, linear, device: device.clone(), queue: queue.clone(), later: Default::default() }))
    }

    pub fn device(&self) -> &Device { &self.0.device }

    /// From now on, GPU work waits for [`Gpu::flush`]. A window must do this: resizing it fails when another thread sends work to the GPU at that moment.
    pub fn defer(&self) { self.0.later.lock().unwrap().on = true }
    /// Sends the waiting work to the GPU. Only the thread of the window may call this.
    pub fn flush(&self) {
        let (work, done) = { let mut l = self.0.later.lock().unwrap(); (std::mem::take(&mut l.work), std::mem::take(&mut l.done)) };
        if !work.is_empty() { self.0.queue.submit(work); }
        for d in done { let _ = d.send(()); }
    }
    fn submit(&self, c: CommandBuffer) { let mut l = self.0.later.lock().unwrap(); if l.on { l.work.push(c) } else { drop(l); self.0.queue.submit([c]); } }
    /// Submits, and returns once the GPU has the work. Never call this on the thread that flushes.
    fn submit_now(&self, c: CommandBuffer) {
        let mut l = self.0.later.lock().unwrap();
        if !l.on { drop(l); self.0.queue.submit([c]); return }
        let (tx, rx) = channel();
        l.work.push(c);
        l.done.push(tx);
        drop(l);
        let _ = rx.recv();
    }

    /// The DirectX 12 device, so the video decoder can share it. `None` if the GPU cannot draw video textures.
    pub fn raw_device(&self) -> Option<ID3D12Device> {
        if !self.0.device.features().contains(VIDEO_FEATURES) { return None }
        unsafe { Some(self.0.device.as_hal::<Dx12>()?.raw_device().clone()) }
    }

    fn texture(&self, w: u32, h: u32, mips: u32, usage: TextureUsages) -> Texture {
        self.0.device.create_texture(&TextureDescriptor { label: None, size: Extent3d { width: w, height: h, depth_or_array_layers: 1 }, mip_level_count: mips, sample_count: 1, dimension: TextureDimension::D2, format: FORMAT, usage, view_formats: &[] })
    }

    fn pass(&self, e: &mut CommandEncoder, pipe: &RenderPipeline, entries: &[BindGroupEntry], to: &TextureView) {
        let group = self.0.device.create_bind_group(&BindGroupDescriptor { label: None, layout: &pipe.get_bind_group_layout(0), entries });
        let mut p = e.begin_render_pass(&RenderPassDescriptor {
            color_attachments: &[Some(RenderPassColorAttachment { view: to, depth_slice: None, resolve_target: None, ops: Operations { load: LoadOp::Clear(Color::TRANSPARENT), store: StoreOp::Store } })], ..Default::default()
        });
        p.set_pipeline(pipe);
        p.set_bind_group(0, &group, &[]);
        p.draw(0..3, 0..1);
    }

    fn mips(&self, e: &mut CommandEncoder, t: &Texture) {
        let level = |n| t.create_view(&TextureViewDescriptor { base_mip_level: n, mip_level_count: Some(1), ..Default::default() });
        for n in 1..t.mip_level_count() { self.pass(e, &self.0.half, &[BindGroupEntry { binding: 0, resource: BindingResource::TextureView(&level(n - 1)) }], &level(n)) }
    }

    /// Copies a picture to the GPU. `rgba` has alpha multiplied in. Call it from a worker thread, because large pictures take a while.
    /// Returns `None` when graphics memory is full.
    pub fn upload(&self, w: u32, h: u32, rgba: &[u8], opaque: bool) -> Option<ImageTexture> {
        let scope = self.0.device.push_error_scope(ErrorFilter::OutOfMemory);
        let t = self.upload_tiles(w, h, rgba, opaque);
        pollster::block_on(scope.pop()).is_none().then_some(t)
    }

    /// The pixels of a picture, copied back from the GPU. Call it from a worker thread.
    pub fn read_image(&self, i: &ImageTexture) -> Vec<u8> {
        let (w, h) = (i.width as usize, i.height as usize);
        let mut out = vec![0; w * h * 4];
        for t in &i.tiles {
            let px = read_back(self, &t.texture);
            let (tw, [x, y, cw, ch]) = (t.texture.width() as usize, t.area.map(|v| v as usize));
            let (ox, oy) = ((t.uv[0] * tw as f32).round() as usize, (t.uv[1] * t.texture.height() as f32).round() as usize);
            for r in 0..ch { let from = ((oy + r) * tw + ox) * 4; out[((y + r) * w + x) * 4..][..cw * 4].copy_from_slice(&px[from..from + cw * 4]) }
        }
        out
    }

    fn upload_tiles(&self, w: u32, h: u32, rgba: &[u8], opaque: bool) -> ImageTexture {
        assert_eq!(rgba.len(), w as usize * h as usize * 4);
        let max = self.0.device.limits().max_texture_dimension_2d;
        let single = w <= max && h <= max && w as u64 * h as u64 <= TILE as u64 * TILE as u64;
        let (tw, th) = if single { (w, h) } else { (TILE - 2 * EDGE, TILE - 2 * EDGE) };
        let mut tiles = Vec::new();
        for y in (0..h).step_by(th as usize) { for x in (0..w).step_by(tw as usize) {
            let (cw, ch) = (tw.min(w - x), th.min(h - y));
            let (x0, y0) = (x.saturating_sub(EDGE), y.saturating_sub(EDGE));
            let (x1, y1) = ((x + cw + EDGE).min(w), (y + ch + EDGE).min(h));
            let (fw, fh) = (x1 - x0, y1 - y0);
            let texture = self.tile(rgba, w, [x0, y0, fw, fh]);
            let u = |v: u32, o: u32, f: u32| (v - o) as f32 / f as f32;
            tiles.push(Tile { view: texture.create_view(&Default::default()), texture, area: [x, y, cw, ch], uv: [u(x, x0, fw), u(y, y0, fh), u(x + cw, x0, fw), u(y + ch, y0, fh)] });
        } }
        ImageTexture { width: w, height: h, tiles, opaque }
    }

    fn tile(&self, rgba: &[u8], stride: u32, [x, y, w, h]: [u32; 4]) -> Texture {
        let t = self.texture(w, h, levels(w, h), TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::COPY_SRC | TextureUsages::RENDER_ATTACHMENT);
        let row = (w * 4).next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT);
        // Filling a mapped buffer keeps the queue free for the interface while the bytes are copied.
        let buf = self.0.device.create_buffer(&BufferDescriptor { label: None, size: row as u64 * h as u64, usage: BufferUsages::COPY_SRC | BufferUsages::MAP_WRITE, mapped_at_creation: true });
        if let Ok(mut m) = buf.slice(..).get_mapped_range_mut() {
            for r in 0..h as usize {
                let from = ((y as usize + r) * stride as usize + x as usize) * 4;
                m.slice(r * row as usize..r * row as usize + w as usize * 4).copy_from_slice(&rgba[from..from + w as usize * 4]);
            }
        }
        buf.unmap();
        let mut e = self.0.device.create_command_encoder(&Default::default());
        e.copy_buffer_to_texture(TexelCopyBufferInfo { buffer: &buf, layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None } }, t.as_image_copy(), Extent3d { width: w, height: h, depth_or_array_layers: 1 });
        self.mips(&mut e, &t);
        self.submit(e.finish());
        t
    }

    /// Same shape as `image`, coloured where shadows or highlights are clipped and clear elsewhere.
    pub fn clipping(&self, image: &ImageTexture) -> ImageTexture {
        let mut e = self.0.device.create_command_encoder(&Default::default());
        let tiles = image.tiles.iter().map(|t| {
            let (w, h) = (t.texture.width(), t.texture.height());
            let texture = self.texture(w, h, levels(w, h), TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT);
            let base = |t: &Texture| t.create_view(&TextureViewDescriptor { mip_level_count: Some(1), ..Default::default() });
            self.pass(&mut e, &self.0.clip, &[BindGroupEntry { binding: 0, resource: BindingResource::TextureView(&base(&t.texture)) }], &base(&texture));
            self.mips(&mut e, &texture);
            Tile { view: texture.create_view(&Default::default()), texture, area: t.area, uv: t.uv }
        }).collect();
        self.submit(e.finish());
        ImageTexture { width: image.width, height: image.height, tiles, opaque: false }
    }
}

/// The picture of a playing video. One texture is reused for all frames.
pub struct VideoTexture { gpu: Gpu, target: Option<(Texture, TextureView)>, uniform: Buffer }

impl VideoTexture {
    pub fn new(gpu: &Gpu) -> Self {
        let uniform = gpu.0.device.create_buffer(&BufferDescriptor { label: None, size: size_of::<VideoUniform>() as u64, usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST, mapped_at_creation: false });
        Self { gpu: gpu.clone(), target: None, uniform }
    }
    pub fn view(&self) -> Option<&TextureView> { self.target.as_ref().map(|t| &t.1) }
    pub fn texture(&self) -> Option<&Texture> { self.target.as_ref().map(|t| &t.0) }

    /// Draws a frame into the texture. Returns true when the texture was replaced and must be registered again.
    /// `mips` makes scaling down smoother and costs a little GPU time.
    pub fn draw(&mut self, frame: &Arc<Frame>, mips: bool) -> bool {
        let g = self.gpu.clone();
        let (w, h) = (frame.width, frame.height);
        let replaced = self.target.as_ref().is_none_or(|(t, _)| t.width() != w || t.height() != h);
        if replaced {
            let t = g.texture(w, h, levels(w, h), TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_DST | TextureUsages::COPY_SRC);
            let v = t.create_view(&Default::default());
            self.target = Some((t, v));
        }
        let target = self.target.as_ref().unwrap().0.clone();
        let mut e = g.0.device.create_command_encoder(&Default::default());
        let planes = |t: &Texture, layer: u32| [TextureAspect::Plane0, TextureAspect::Plane1].map(|aspect| t.create_view(&TextureViewDescriptor { aspect, dimension: Some(TextureViewDimension::D2), base_array_layer: layer, array_layer_count: Some(1), ..Default::default() }));
        let mut lent = None;
        let views = match &frame.data {
            FrameData::Rgba(px) => {
                g.0.queue.write_texture(target.as_image_copy(), px, TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None }, target_size(w, h));
                None
            }
            FrameData::Planes { y, uv, ten_bit } => {
                let make = |w, h, format, data: &[u8], row| {
                    let t = g.0.device.create_texture(&TextureDescriptor { label: None, size: target_size(w, h), mip_level_count: 1, sample_count: 1, dimension: TextureDimension::D2, format, usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST, view_formats: &[] });
                    g.0.queue.write_texture(t.as_image_copy(), data, TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None }, target_size(w, h));
                    t.create_view(&Default::default())
                };
                let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
                let row = cw * 2 * if *ten_bit { 2 } else { 1 };
                let (a, b) = if *ten_bit { (TextureFormat::R16Unorm, TextureFormat::Rg16Unorm) } else { (TextureFormat::R8Unorm, TextureFormat::Rg8Unorm) };
                Some(([make(w, h, a, y, row), make(cw, ch, b, uv, row)], *ten_bit))
            }
            FrameData::Gpu(_) => {
                let Some((texture, layer, fence, value)) = frame.gpu() else { return replaced };
                let d: D3D12_RESOURCE_DESC = unsafe { texture.GetDesc() };
                let ten = d.Format == DXGI_FORMAT_P010;
                let format = if ten { TextureFormat::P010 } else { TextureFormat::NV12 };
                let size = Extent3d { width: d.Width as u32, height: d.Height, depth_or_array_layers: d.DepthOrArraySize as u32 };
                let t = unsafe {
                    // The GPU itself waits for the decoder. The CPU does not.
                    let queue: Option<ID3D12CommandQueue> = g.0.device.as_hal::<Dx12>().map(|d| d.raw_queue().clone());
                    if queue.is_none_or(|q| q.Wait(&fence, value).is_err()) { return replaced }
                    g.0.device.create_texture_from_hal::<Dx12>(
                        hal::dx12::Device::texture_from_raw(texture, format, TextureDimension::D2, size, 1, 1),
                        &TextureDescriptor { label: None, size, mip_level_count: 1, sample_count: 1, dimension: TextureDimension::D2, format, usage: TextureUsages::TEXTURE_BINDING, view_formats: &[] },
                        TextureUses::PRESENT,
                    )
                };
                let v = planes(&t, layer);
                lent = Some(t);
                Some((v, ten))
            }
        };
        if let Some((views, ten)) = views {
            let c = frame.color;
            // Sample values come in as 0 to 1. `one` turns them into 10-bit code values.
            let one = if ten { 65535.0 / 64.0 } else { 255.0 * 4.0 };
            let full = if ten { 1023.0 } else { 1020.0 };
            let u = VideoUniform {
                luma: if c.full_range { [one / full, 0.0] } else { [one / 876.0, -64.0 / 876.0] },
                chroma: if c.full_range { [one / full, -512.0 / full] } else { [one / 896.0, -512.0 / 896.0] },
                k: match c.matrix { Matrix::Bt601 => [0.299, 0.114], Matrix::Bt709 => [0.2126, 0.0722], Matrix::Bt2020 => [0.2627, 0.0593] },
                size: [w as f32, h as f32],
                transfer: match c.transfer { Transfer::Sdr => 0, Transfer::Pq => 1, Transfer::Hlg => 2 },
                wide: (c.matrix == Matrix::Bt2020) as u32, pad: [0; 2],
            };
            g.0.queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&u));
            let base = target.create_view(&TextureViewDescriptor { mip_level_count: Some(1), ..Default::default() });
            g.pass(&mut e, &g.0.yuv, &[
                BindGroupEntry { binding: 0, resource: self.uniform.as_entire_binding() },
                BindGroupEntry { binding: 1, resource: BindingResource::TextureView(&views[0]) },
                BindGroupEntry { binding: 2, resource: BindingResource::TextureView(&views[1]) },
                BindGroupEntry { binding: 3, resource: BindingResource::Sampler(&g.0.linear) },
            ], &base);
        }
        if mips { g.mips(&mut e, &target) }
        // Give the texture back in the state the decoder expects.
        if let Some(t) = &lent { e.transition_resources(std::iter::empty::<BufferTransition<&Buffer>>(), std::iter::once(TextureTransition { texture: t, selector: None, state: TextureUses::PRESENT })) }
        g.0.queue.submit([e.finish()]);
        if lent.is_some() {
            // The decoder may reuse the texture once the last reference is gone, so hold on until the GPU has read it.
            let keep = frame.clone();
            g.0.queue.on_submitted_work_done(move || drop(keep));
        }
        replaced
    }
}

fn target_size(width: u32, height: u32) -> Extent3d { Extent3d { width, height, depth_or_array_layers: 1 } }

/// Reads the largest level of a texture back.
pub fn read_back(gpu: &Gpu, t: &Texture) -> Vec<u8> {
    let (w, h) = (t.width(), t.height());
    let row = (w * 4).next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT);
    let d = &gpu.0.device;
    let buf = d.create_buffer(&BufferDescriptor { label: None, size: row as u64 * h as u64, usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ, mapped_at_creation: false });
    let mut e = d.create_command_encoder(&Default::default());
    e.copy_texture_to_buffer(t.as_image_copy(), TexelCopyBufferInfo { buffer: &buf, layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None } }, target_size(w, h));
    gpu.submit_now(e.finish());
    buf.slice(..).map_async(MapMode::Read, |_| {});
    let _ = d.poll(PollType::wait_indefinitely());
    let Ok(m) = buf.slice(..).get_mapped_range() else { return vec![0; w as usize * h as usize * 4] };
    let bytes = m.to_vec();
    (0..h as usize).flat_map(|y| bytes[y * row as usize..][..w as usize * 4].to_vec()).collect()
}
