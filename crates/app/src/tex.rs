//! Hands GPU textures to egui and takes them back when nobody draws them any more.
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::{egui::{self, Color32, Mesh, Pos2, Rect, Vec2, pos2}, egui_wgpu::RenderState, wgpu};
use render::ImageTexture;

pub struct TexId { pub id: egui::TextureId, free: Sender<egui::TextureId> }
impl Drop for TexId { fn drop(&mut self) { let _ = self.free.send(self.id); } }

pub struct Textures { state: RenderState, free: Sender<egui::TextureId>, freed: Receiver<egui::TextureId> }
fn sampler(sharp: bool) -> wgpu::SamplerDescriptor<'static> {
    wgpu::SamplerDescriptor { mag_filter: if sharp { wgpu::FilterMode::Nearest } else { wgpu::FilterMode::Linear }, min_filter: wgpu::FilterMode::Linear, mipmap_filter: wgpu::MipmapFilterMode::Linear, ..Default::default() }
}
impl Textures {
    pub fn new(state: RenderState) -> Self { let (free, freed) = unbounded(); Self { state, free, freed } }
    pub fn add(&self, view: &wgpu::TextureView, sharp: bool) -> TexId {
        TexId { id: self.state.renderer.write().register_native_texture_with_sampler_options(&self.state.device, view, sampler(sharp)), free: self.free.clone() }
    }
    pub fn replace(&self, id: &TexId, view: &wgpu::TextureView, sharp: bool) {
        self.state.renderer.write().update_egui_texture_from_wgpu_texture_with_sampler_options(&self.state.device, view, sampler(sharp), id.id);
    }
    /// Call once at the start of a frame, when the last one has been drawn.
    pub fn collect(&self) {
        if self.freed.is_empty() { return }
        let mut r = self.state.renderer.write();
        for id in self.freed.try_iter() { r.free_texture(&id) }
    }
}

/// A picture that egui can draw.
pub struct Drawable { pub tex: ImageTexture, tiles: Vec<TexId>, sharp: std::cell::Cell<bool> }
impl Drawable {
    pub fn new(t: &Textures, tex: ImageTexture) -> Self { Self { tiles: tex.tiles.iter().map(|x| t.add(&x.view, false)).collect(), tex, sharp: false.into() } }
    pub fn size(&self) -> Vec2 { Vec2::new(self.tex.width as f32, self.tex.height as f32) }

    pub fn draw(&self, t: &Textures, painter: &egui::Painter, place: &Place, tint: Color32) {
        // Show real pixels when zoomed in a lot.
        let sharp = place.scale * painter.pixels_per_point() * place.size.x / self.tex.width as f32 >= 4.0;
        if self.sharp.replace(sharp) != sharp { for (id, x) in self.tiles.iter().zip(&self.tex.tiles) { t.replace(id, &x.view, sharp) } }
        let k = place.size / self.size();
        for (id, x) in self.tiles.iter().zip(&self.tex.tiles) {
            let [ax, ay, aw, ah] = x.area.map(|v| v as f32);
            place.draw(painter, id.id, Rect::from_min_size(pos2(ax * k.x, ay * k.y), Vec2::new(aw * k.x, ah * k.y)), x.uv, tint);
        }
    }
    /// Draws the whole picture into `rect`.
    pub fn fill(&self, t: &Textures, painter: &egui::Painter, rect: Rect, turn: Turn, tint: Color32) {
        let size = self.size();
        self.draw(t, painter, &Place { size, turn, scale: rect.width() / turn.turned(size).x, origin: rect.min }, tint)
    }
}

/// How a picture is turned: first mirrored left to right if `flip`, then rotated by quarters clockwise.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Turn { pub quarters: u8, pub flip: bool }
impl Turn {
    pub fn exif(o: u8) -> Self { let (quarters, flip) = [(0, false), (0, true), (2, false), (2, true), (3, true), (1, false), (1, true), (3, false)][(o.clamp(1, 8) - 1) as usize]; Self { quarters, flip } }
    pub fn then(self, next: Self) -> Self {
        if next.flip { Self { quarters: (next.quarters + 4 - self.quarters) % 4, flip: !self.flip } } else { Self { quarters: (next.quarters + self.quarters) % 4, flip: self.flip } }
    }
    pub fn turned(self, s: Vec2) -> Vec2 { if self.quarters % 2 == 1 { Vec2::new(s.y, s.x) } else { s } }
    /// Where a point of a picture of size `s` ends up.
    pub fn point(self, p: Pos2, s: Vec2) -> Pos2 {
        let x = if self.flip { s.x - p.x } else { p.x };
        match self.quarters { 0 => pos2(x, p.y), 1 => pos2(s.y - p.y, x), 2 => pos2(s.x - x, s.y - p.y), _ => pos2(p.y, s.x - x) }
    }
    /// The opposite of `point`.
    pub fn back(self, p: Pos2, s: Vec2) -> Pos2 {
        let q = match self.quarters { 0 => p, 1 => pos2(p.y, s.y - p.x), 2 => pos2(s.x - p.x, s.y - p.y), _ => pos2(s.x - p.y, p.x) };
        if self.flip { pos2(s.x - q.x, q.y) } else { q }
    }
}

/// Where a picture lies on the screen.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    /// Size of the full picture in its own pixels, before turning.
    pub size: Vec2,
    pub turn: Turn,
    /// Screen points per picture pixel.
    pub scale: f32,
    pub origin: Pos2,
}
impl Place {
    pub fn to_screen(&self, p: Pos2) -> Pos2 { self.origin + self.turn.point(p, self.size).to_vec2() * self.scale }
    pub fn to_picture(&self, p: Pos2) -> Pos2 { self.turn.back(((p - self.origin) / self.scale).to_pos2(), self.size) }
    pub fn rect(&self) -> Rect { Rect::from_min_size(self.origin, self.turn.turned(self.size) * self.scale) }
    fn draw(&self, painter: &egui::Painter, id: egui::TextureId, area: Rect, uv: [f32; 4], tint: Color32) {
        let corners = [(area.left_top(), pos2(uv[0], uv[1])), (area.right_top(), pos2(uv[2], uv[1])), (area.right_bottom(), pos2(uv[2], uv[3])), (area.left_bottom(), pos2(uv[0], uv[3]))];
        let on = corners.map(|c| self.to_screen(c.0));
        if !Rect::from_points(&on).intersects(painter.clip_rect()) { return }
        let mut m = Mesh::with_texture(id);
        for (p, c) in on.iter().zip(corners) { m.vertices.push(egui::epaint::Vertex { pos: *p, uv: c.1, color: tint }) }
        m.indices.extend([0, 1, 2, 0, 2, 3]);
        painter.add(m);
    }
    pub fn draw_whole(&self, painter: &egui::Painter, id: egui::TextureId, tint: Color32) { self.draw(painter, id, Rect::from_min_size(Pos2::ZERO, self.size), [0.0, 0.0, 1.0, 1.0], tint) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn turns_match_the_exif_table() {
        // Where the top left and top right corners of a 4x2 picture go for each EXIF value.
        let s = Vec2::new(4.0, 2.0);
        let want = [((0., 0.), (4., 0.)), ((4., 0.), (0., 0.)), ((4., 2.), (0., 2.)), ((0., 2.), (4., 2.)), ((0., 0.), (0., 4.)), ((2., 0.), (2., 4.)), ((2., 4.), (2., 0.)), ((0., 4.), (0., 0.))];
        for (i, (a, b)) in want.into_iter().enumerate() {
            let t = Turn::exif(i as u8 + 1);
            assert_eq!((t.point(pos2(0., 0.), s), t.point(pos2(4., 0.), s)), (pos2(a.0, a.1), pos2(b.0, b.1)), "{}", i + 1);
        }
    }
    #[test]
    fn turns_combine_and_reverse() {
        let (s, p) = (Vec2::new(5.0, 3.0), pos2(1.0, 2.5));
        let all: Vec<Turn> = (0..8).map(|i| Turn { quarters: i % 4, flip: i > 3 }).collect();
        for a in &all {
            assert_eq!(a.back(a.point(p, s), s), p);
            for b in &all { assert_eq!(a.then(*b).point(p, s), b.point(a.point(p, s), a.turned(s)), "{a:?} {b:?}") }
        }
    }
}
