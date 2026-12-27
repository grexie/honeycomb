//! Skia 2D Canvas (`SkCanvas`), Surface (`SkSurface`), Image (`SkImage`), and Display List (`SkPicture`).

use crate::color::{BlendMode, SkColor, SkMatrix, SkPoint, SkRRect, SkRect};
use crate::font::{glyph_5x7, SkFont};
use crate::paint::{PaintStyle, SkPaint};
use crate::path::SkPath;
use crate::png::encode_png_rgba;

/// Decoded RGBA8888 bitmap image.
#[derive(Debug, Clone)]
pub struct SkImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Recorded display list command for Blink -> Skia replay.
#[derive(Debug, Clone)]
pub enum DrawCmd {
    Save,
    Restore,
    Translate(f32, f32),
    ClipRect(SkRect),
    Rect(SkRect, SkPaint),
    RRect(SkRRect, SkPaint),
    Circle(f32, f32, f32, SkPaint),
    Line(SkPoint, SkPoint, SkPaint),
    Path(SkPath, SkPaint),
    Text {
        text: String,
        x: f32,
        y: f32,
        font: SkFont,
        color: SkColor,
    },
    Image {
        image: SkImage,
        dest: SkRect,
        radius: f32,
    },
    BoxShadow {
        rrect: SkRRect,
        dx: f32,
        dy: f32,
        blur: f32,
        color: SkColor,
    },
}

/// Recorded Skia display list.
#[derive(Debug, Clone, Default)]
pub struct SkPicture {
    pub commands: Vec<DrawCmd>,
}

impl SkPicture {
    pub fn new() -> Self {
        Self {
            commands: Vec::new(),
        }
    }

    pub fn push(&mut self, cmd: DrawCmd) {
        self.commands.push(cmd);
    }

    pub fn replay(&self, canvas: &mut SkCanvas<'_>) {
        for cmd in &self.commands {
            match cmd {
                DrawCmd::Save => canvas.save(),
                DrawCmd::Restore => canvas.restore(),
                DrawCmd::Translate(dx, dy) => canvas.translate(*dx, *dy),
                DrawCmd::ClipRect(r) => canvas.clip_rect(*r),
                DrawCmd::Rect(r, p) => canvas.draw_rect(*r, p),
                DrawCmd::RRect(rr, p) => canvas.draw_rrect(*rr, p),
                DrawCmd::Circle(cx, cy, rad, p) => canvas.draw_circle(*cx, *cy, *rad, p),
                DrawCmd::Line(a, b, p) => canvas.draw_line(*a, *b, p),
                DrawCmd::Path(path, p) => canvas.draw_path(path, p),
                DrawCmd::Text {
                    text,
                    x,
                    y,
                    font,
                    color,
                } => canvas.draw_text(text, *x, *y, *font, *color),
                DrawCmd::Image { image, dest, radius } => canvas.draw_image_rounded(image, *dest, *radius),
                DrawCmd::BoxShadow {
                    rrect,
                    dx,
                    dy,
                    blur,
                    color,
                } => canvas.draw_box_shadow(*rrect, *dx, *dy, *blur, *color),
            }
        }
    }
}

/// RGBA8888 backing pixel surface matching `solid-ui`'s `present_rgba` format.
#[derive(Debug, Clone)]
pub struct SkSurface {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl SkSurface {
    pub fn new(width: u32, height: u32) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        Self {
            width: w,
            height: h,
            pixels: vec![255; (w as usize) * (h as usize) * 4],
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if self.width != w || self.height != h {
            self.width = w;
            self.height = h;
            self.pixels.resize((w as usize) * (h as usize) * 4, 255);
        }
    }

    pub fn canvas(&mut self) -> SkCanvas<'_> {
        let clip = SkRect::from_xywh(0.0, 0.0, self.width as f32, self.height as f32);
        SkCanvas {
            surface: self,
            matrix: SkMatrix::identity(),
            clip,
            stack: Vec::new(),
        }
    }

    pub fn encode_png(&self) -> Result<Vec<u8>, String> {
        encode_png_rgba(self.width, self.height, &self.pixels)
    }

    #[inline]
    pub fn pixel(&self, x: u32, y: u32) -> SkColor {
        if x >= self.width || y >= self.height {
            return SkColor::TRANSPARENT;
        }
        let off = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        SkColor::rgba(
            self.pixels[off],
            self.pixels[off + 1],
            self.pixels[off + 2],
            self.pixels[off + 3],
        )
    }
}

#[derive(Clone, Copy)]
struct SaveState {
    matrix: SkMatrix,
    clip: SkRect,
}

/// Stateful 2D rasterizing canvas over an [`SkSurface`].
pub struct SkCanvas<'a> {
    surface: &'a mut SkSurface,
    matrix: SkMatrix,
    clip: SkRect,
    stack: Vec<SaveState>,
}

impl<'a> SkCanvas<'a> {
    pub fn save(&mut self) {
        self.stack.push(SaveState {
            matrix: self.matrix,
            clip: self.clip,
        });
    }

    pub fn restore(&mut self) {
        if let Some(st) = self.stack.pop() {
            self.matrix = st.matrix;
            self.clip = st.clip;
        }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        self.matrix = self.matrix.concat(SkMatrix::translate(dx, dy));
    }

    pub fn scale(&mut self, sx: f32, sy: f32) {
        self.matrix = self.matrix.concat(SkMatrix::scale(sx, sy));
    }

    pub fn clip_rect(&mut self, rect: SkRect) {
        let mapped = self.matrix.map_rect(rect);
        self.clip = self.clip.intersect(mapped);
    }

    pub fn clear(&mut self, color: SkColor) {
        for px in self.surface.pixels.chunks_exact_mut(4) {
            px[0] = color.r;
            px[1] = color.g;
            px[2] = color.b;
            px[3] = color.a;
        }
    }

    #[inline]
    fn blend_pixel(&mut self, x: i32, y: i32, src: SkColor, cov: f32, mode: BlendMode) {
        if x < 0
            || y < 0
            || x >= self.surface.width as i32
            || y >= self.surface.height as i32
            || cov <= 0.001
        {
            return;
        }
        let fx = x as f32 + 0.5;
        let fy = y as f32 + 0.5;
        if !self.clip.contains(fx, fy) {
            return;
        }
        let sa = ((src.a as f32 / 255.0) * cov.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        if sa <= 0.001 && mode == BlendMode::SrcOver {
            return;
        }
        let off = ((y as usize) * (self.surface.width as usize) + (x as usize)) * 4;
        let dst = &mut self.surface.pixels[off..off + 4];
        match mode {
            BlendMode::Clear => {
                dst[0] = 0;
                dst[1] = 0;
                dst[2] = 0;
                dst[3] = 0;
            }
            BlendMode::Src => {
                dst[0] = src.r;
                dst[1] = src.g;
                dst[2] = src.b;
                dst[3] = (sa * 255.0).round() as u8;
            }
            BlendMode::Multiply => {
                let mr = (src.r as u16 * dst[0] as u16 / 255) as f32;
                let mg = (src.g as u16 * dst[1] as u16 / 255) as f32;
                let mb = (src.b as u16 * dst[2] as u16 / 255) as f32;
                let inv = 1.0 - sa;
                dst[0] = (mr * sa + dst[0] as f32 * inv).round() as u8;
                dst[1] = (mg * sa + dst[1] as f32 * inv).round() as u8;
                dst[2] = (mb * sa + dst[2] as f32 * inv).round() as u8;
                dst[3] = 255;
            }
            BlendMode::SrcOver => {
                if sa >= 0.996 {
                    dst[0] = src.r;
                    dst[1] = src.g;
                    dst[2] = src.b;
                    dst[3] = 255;
                } else {
                    let inv = 1.0 - sa;
                    dst[0] = (src.r as f32 * sa + dst[0] as f32 * inv).round() as u8;
                    dst[1] = (src.g as f32 * sa + dst[1] as f32 * inv).round() as u8;
                    dst[2] = (src.b as f32 * sa + dst[2] as f32 * inv).round() as u8;
                    dst[3] = ((sa + (dst[3] as f32 / 255.0) * inv).min(1.0) * 255.0).round() as u8;
                }
            }
        }
    }

    pub fn draw_rect(&mut self, rect: SkRect, paint: &SkPaint) {
        if rect.is_empty() {
            return;
        }
        let r = self.matrix.map_rect(rect);
        if paint.style == PaintStyle::Stroke {
            let sw = paint.stroke_width.max(1.0);
            self.fill_rect_clipped(SkRect::from_xywh(r.x, r.y, r.width, sw), paint);
            self.fill_rect_clipped(SkRect::from_xywh(r.x, r.bottom() - sw, r.width, sw), paint);
            self.fill_rect_clipped(SkRect::from_xywh(r.x, r.y, sw, r.height), paint);
            self.fill_rect_clipped(SkRect::from_xywh(r.right() - sw, r.y, sw, r.height), paint);
        } else {
            self.fill_rect_clipped(r, paint);
        }
    }

    fn fill_rect_clipped(&mut self, r: SkRect, paint: &SkPaint) {
        let vis = r.intersect(self.clip);
        if vis.is_empty() {
            return;
        }
        let x0 = vis.x.floor().max(0.0) as usize;
        let y0 = vis.y.floor().max(0.0) as usize;
        let x1 = (vis.right().ceil().min(self.surface.width as f32) as usize).min(self.surface.width as usize);
        let y1 = (vis.bottom().ceil().min(self.surface.height as f32) as usize).min(self.surface.height as usize);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let sw = self.surface.width as usize;
        if paint.shader.is_none() {
            let c = paint.color;
            if c.a == 0 && paint.blend_mode == BlendMode::SrcOver {
                return;
            }
            if c.a == 255 || paint.blend_mode == BlendMode::Src {
                let px = [c.r, c.g, c.b, if paint.blend_mode == BlendMode::Src { c.a } else { 255 }];
                for y in y0..y1 {
                    let row = &mut self.surface.pixels[(y * sw + x0) * 4..(y * sw + x1) * 4];
                    for chunk in row.chunks_exact_mut(4) {
                        chunk.copy_from_slice(&px);
                    }
                }
                return;
            }
            // Fast integer SrcOver alpha blend
            let sa = c.a as u16;
            let inv = 255 - sa;
            let sr = c.r as u16 * sa;
            let sg = c.g as u16 * sa;
            let sb = c.b as u16 * sa;
            for y in y0..y1 {
                let row = &mut self.surface.pixels[(y * sw + x0) * 4..(y * sw + x1) * 4];
                for dst in row.chunks_exact_mut(4) {
                    dst[0] = ((sr + dst[0] as u16 * inv + 127) / 255) as u8;
                    dst[1] = ((sg + dst[1] as u16 * inv + 127) / 255) as u8;
                    dst[2] = ((sb + dst[2] as u16 * inv + 127) / 255) as u8;
                    dst[3] = (sa + (dst[3] as u16 * inv + 127) / 255).min(255) as u8;
                }
            }
            return;
        }
        for y in y0..y1 {
            for x in x0..x1 {
                let c = paint.color_at(x as f32, y as f32);
                self.blend_pixel(x as i32, y as i32, c, 1.0, paint.blend_mode);
            }
        }
    }

    pub fn draw_rrect(&mut self, rrect: SkRRect, paint: &SkPaint) {
        if rrect.rect.is_empty() {
            return;
        }
        if rrect.rx <= 0.5 && rrect.ry <= 0.5 {
            self.draw_rect(rrect.rect, paint);
            return;
        }
        let r = self.matrix.map_rect(rrect.rect);
        let vis = r.intersect(self.clip);
        if vis.is_empty() {
            return;
        }
        let rx = (rrect.rx * self.matrix.sx.abs()).min(r.width * 0.5);
        let ry = (rrect.ry * self.matrix.sy.abs()).min(r.height * 0.5);
        let rad = rx.min(ry);
        let x0 = vis.x.floor().max(0.0) as i32;
        let y0 = vis.y.floor().max(0.0) as i32;
        let x1 = vis.right().ceil().min(self.surface.width as f32) as i32;
        let y1 = vis.bottom().ceil().min(self.surface.height as f32) as i32;

        let cx = r.x + r.width * 0.5;
        let cy = r.y + r.height * 0.5;
        let hx = r.width * 0.5 - rad;
        let hy = r.height * 0.5 - rad;
        let sw = paint.stroke_width.max(1.0);
        let solid = paint.shader.is_none();
        let surf_w = self.surface.width as usize;

        // Interior x-bounds where pixels are completely inside the flat region (no corner SDF needed!)
        let inner_x0 = ((cx - hx + 1.0).ceil() as i32).clamp(x0, x1);
        let inner_x1 = ((cx + hx - 1.0).floor() as i32).clamp(inner_x0, x1);
        let stroke_skip_y_min = r.y + rad.max(sw + 1.5);
        let stroke_skip_y_max = r.bottom() - rad.max(sw + 1.5);
        let stroke_skip_x0 = ((r.x + sw + 1.5).ceil() as i32).clamp(x0, x1);
        let stroke_skip_x1 = ((r.right() - sw - 1.5).floor() as i32).clamp(stroke_skip_x0, x1);

        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let qy = (py - cy).abs() - hy;

            // Fast path 1: Stroke middle rows — skip empty interior completely!
            if paint.style == PaintStyle::Stroke && py > stroke_skip_y_min && py < stroke_skip_y_max {
                for x in (x0..stroke_skip_x0).chain(stroke_skip_x1..x1) {
                    let px = x as f32 + 0.5;
                    let qx = (px - cx).abs() - hx;
                    let dist = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt()
                        + qx.max(qy).min(0.0)
                        - rad;
                    let outer = (0.5 - dist).clamp(0.0, 1.0);
                    let inner = (0.5 - (dist + sw)).clamp(0.0, 1.0);
                    let cov = (outer - inner).clamp(0.0, 1.0);
                    if cov > 0.001 {
                        let c = paint.color_at(px, py);
                        self.blend_pixel(x, y, c, cov, paint.blend_mode);
                    }
                }
                continue;
            }

            // Fast path 2: Solid Fill interior span (skip per-pixel sqrt!)
            if paint.style == PaintStyle::Fill && solid && qy <= rad - 1.0 && inner_x0 < inner_x1 {
                // If completely inside vertical middle band, even left/right up to r.x+1..r.right()-1 is flat!
                let (fx0, fx1) = if qy <= 0.0 {
                    (
                        ((r.x + 1.0).ceil() as i32).clamp(x0, x1),
                        ((r.right() - 1.0).floor() as i32).clamp(x0, x1),
                    )
                } else {
                    (inner_x0, inner_x1)
                };
                if fx0 < fx1 {
                    let c = paint.color;
                    let row = &mut self.surface.pixels
                        [(y as usize * surf_w + fx0 as usize) * 4..(y as usize * surf_w + fx1 as usize) * 4];
                    if c.a == 255 || paint.blend_mode == BlendMode::Src {
                        let px = [c.r, c.g, c.b, if paint.blend_mode == BlendMode::Src { c.a } else { 255 }];
                        for dst in row.chunks_exact_mut(4) {
                            dst.copy_from_slice(&px);
                        }
                    } else if c.a > 0 {
                        let sa = c.a as u16;
                        let inv = 255 - sa;
                        let sr = c.r as u16 * sa;
                        let sg = c.g as u16 * sa;
                        let sb = c.b as u16 * sa;
                        for dst in row.chunks_exact_mut(4) {
                            dst[0] = ((sr + dst[0] as u16 * inv + 127) / 255) as u8;
                            dst[1] = ((sg + dst[1] as u16 * inv + 127) / 255) as u8;
                            dst[2] = ((sb + dst[2] as u16 * inv + 127) / 255) as u8;
                            dst[3] = (sa + (dst[3] as u16 * inv + 127) / 255).min(255) as u8;
                        }
                    }
                    // Render only the two AA/corner edge segments [x0..fx0) and [fx1..x1)
                    for x in (x0..fx0).chain(fx1..x1) {
                        let px = x as f32 + 0.5;
                        let qx = (px - cx).abs() - hx;
                        let dist = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt()
                            + qx.max(qy).min(0.0)
                            - rad;
                        let cov = (0.5 - dist).clamp(0.0, 1.0);
                        if cov > 0.001 {
                            self.blend_pixel(x, y, c, cov, paint.blend_mode);
                        }
                    }
                    continue;
                }
            }

            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let qx = (px - cx).abs() - hx;
                let dist = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt()
                    + qx.max(qy).min(0.0)
                    - rad;
                let cov = match paint.style {
                    PaintStyle::Fill => (0.5 - dist).clamp(0.0, 1.0),
                    PaintStyle::Stroke => {
                        let outer = (0.5 - dist).clamp(0.0, 1.0);
                        let inner = (0.5 - (dist + sw)).clamp(0.0, 1.0);
                        (outer - inner).clamp(0.0, 1.0)
                    }
                };
                if cov > 0.001 {
                    let c = paint.color_at(px, py);
                    self.blend_pixel(x, y, c, cov, paint.blend_mode);
                }
            }
        }
    }

    pub fn draw_circle(&mut self, cx: f32, cy: f32, radius: f32, paint: &SkPaint) {
        let r = SkRect::from_xywh(cx - radius, cy - radius, radius * 2.0, radius * 2.0);
        self.draw_rrect(SkRRect::from_rect_xy(r, radius, radius), paint);
    }

    pub fn draw_line(&mut self, a: SkPoint, b: SkPoint, paint: &SkPaint) {
        let p0 = self.matrix.map_point(a);
        let p1 = self.matrix.map_point(b);
        let dx = p1.x - p0.x;
        let dy = p1.y - p0.y;
        let len = (dx * dx + dy * dy).sqrt();
        if len < 0.01 {
            return;
        }
        let steps = (len * 1.5).ceil() as i32;
        let half = (paint.stroke_width * 0.5).max(0.5);
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let px = p0.x + dx * t;
            let py = p0.y + dy * t;
            let x0 = (px - half).floor() as i32;
            let y0 = (py - half).floor() as i32;
            let x1 = (px + half).ceil() as i32;
            let y1 = (py + half).ceil() as i32;
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let d = ((x as f32 + 0.5 - px).powi(2) + (y as f32 + 0.5 - py).powi(2)).sqrt();
                    let cov = (half + 0.5 - d).clamp(0.0, 1.0);
                    if cov > 0.001 {
                        self.blend_pixel(x, y, paint.color_at(px, py), cov, paint.blend_mode);
                    }
                }
            }
        }
    }

    pub fn draw_path(&mut self, path: &SkPath, paint: &SkPaint) {
        let contours = path.flatten(self.matrix);
        if contours.is_empty() {
            return;
        }
        if paint.style == PaintStyle::Stroke {
            let saved = self.matrix;
            self.matrix = SkMatrix::identity();
            for c in &contours {
                for seg in c.windows(2) {
                    self.draw_line(seg[0], seg[1], paint);
                }
            }
            self.matrix = saved;
            return;
        }
        // Scanline even-odd polygon fill with 2x vertical supersampling
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for c in &contours {
            for p in c {
                min_y = min_y.min(p.y);
                max_y = max_y.max(p.y);
            }
        }
        let y0 = min_y.floor().max(self.clip.y.floor()).max(0.0) as i32;
        let y1 = max_y
            .ceil()
            .min(self.clip.bottom().ceil())
            .min(self.surface.height as f32) as i32;

        let mut xs = Vec::new();
        for y in y0..y1 {
            for sub in 0..2 {
                let sy = y as f32 + if sub == 0 { 0.25 } else { 0.75 };
                xs.clear();
                for c in &contours {
                    for seg in c.windows(2) {
                        let (a, b) = (seg[0], seg[1]);
                        if (a.y <= sy && b.y > sy) || (b.y <= sy && a.y > sy) {
                            let t = (sy - a.y) / (b.y - a.y);
                            xs.push(a.x + t * (b.x - a.x));
                        }
                    }
                }
                xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                for pair in xs.chunks_exact(2) {
                    let x_start = pair[0].floor().max(self.clip.x.floor()).max(0.0) as i32;
                    let x_end = pair[1]
                        .ceil()
                        .min(self.clip.right().ceil())
                        .min(self.surface.width as f32) as i32;
                    for x in x_start..x_end {
                        let c = paint.color_at(x as f32, sy);
                        self.blend_pixel(x, y, c, 0.5, paint.blend_mode);
                    }
                }
            }
        }
    }

    pub fn draw_box_shadow(
        &mut self,
        rrect: SkRRect,
        dx: f32,
        dy: f32,
        blur: f32,
        color: SkColor,
    ) {
        let steps = (blur.clamp(1.0, 12.0) / 2.0).ceil() as i32;
        for i in (0..steps).rev() {
            let expand = (i as f32) * 2.0;
            let alpha = (color.a as f32) / ((steps + 1) as f32 * 1.4);
            let sr = SkRect::from_xywh(
                rrect.rect.x + dx - expand,
                rrect.rect.y + dy - expand,
                rrect.rect.width + expand * 2.0,
                rrect.rect.height + expand * 2.0,
            );
            let srr = SkRRect::from_rect_xy(sr, rrect.rx + expand * 0.5, rrect.ry + expand * 0.5);
            self.draw_rrect(srr, &SkPaint::fill(color.with_alpha(alpha.round() as u8)));
        }
    }

    pub fn draw_text(&mut self, text: &str, x: f32, y: f32, font: SkFont, color: SkColor) {
        #[cfg(target_os = "macos")]
        {
            let scale = self.matrix.sx.abs().clamp(1.0, 4.0);
            let origin = self.matrix.map_point(SkPoint::new(x, y));
            let est_h = (font.size * scale * 1.6).max(16.0);
            if origin.y + est_h < self.clip.y || origin.y - est_h > self.clip.bottom() {
                return;
            }
            if let Some(bmp) =
                crate::macos_native::rasterize_text_coretext(text, font, color, scale)
            {
                let (bw, bh, pad, ref buf) = *bmp;
                let dst_x0 = (origin.x - pad).round() as i32;
                let dst_y0 = (origin.y - pad * 0.5).round() as i32;
                let surf_w = self.surface.width as i32;
                let surf_h = self.surface.height as i32;
                for sy in 0..bh as i32 {
                    let py = dst_y0 + sy;
                    if py < 0 || py >= surf_h {
                        continue;
                    }
                    let fy = py as f32 + 0.5;
                    if fy < self.clip.y || fy > self.clip.bottom() {
                        continue;
                    }
                    let src_row = (sy as usize) * (bw as usize) * 4;
                    let dst_row = (py as usize) * (surf_w as usize) * 4;
                    for sx in 0..bw as i32 {
                        let px = dst_x0 + sx;
                        if px < 0 || px >= surf_w {
                            continue;
                        }
                        let fx = px as f32 + 0.5;
                        if fx < self.clip.x || fx > self.clip.right() {
                            continue;
                        }
                        let soff = src_row + (sx as usize) * 4;
                        let sa = buf[soff + 3];
                        if sa == 0 {
                            continue;
                        }
                        let doff = dst_row + (px as usize) * 4;
                        let dst = &mut self.surface.pixels[doff..doff + 4];
                        if sa == 255 {
                            dst[0] = buf[soff];
                            dst[1] = buf[soff + 1];
                            dst[2] = buf[soff + 2];
                            dst[3] = 255;
                        } else {
                            // CoreGraphics output is premultiplied RGBA
                            let inv = 255u16 - sa as u16;
                            dst[0] = (buf[soff] as u16 + (dst[0] as u16 * inv + 127) / 255).min(255) as u8;
                            dst[1] = (buf[soff + 1] as u16 + (dst[1] as u16 * inv + 127) / 255).min(255) as u8;
                            dst[2] = (buf[soff + 2] as u16 + (dst[2] as u16 * inv + 127) / 255).min(255) as u8;
                            dst[3] = (sa as u16 + (dst[3] as u16 * inv + 127) / 255).min(255) as u8;
                        }
                    }
                }
                return;
            }
        }
        let mut cursor_x = x;
        let glyph_h = (font.size * 0.78).max(7.0);
        let glyph_w = (font.size * 0.52).max(5.0);
        let sx = glyph_w / 5.0;
        let sy = glyph_h / 7.0;
        let origin_y = y;

        for ch in text.chars() {
            if ch != ' ' {
                let rows = glyph_5x7(ch);
                let top_left = self.matrix.map_point(SkPoint::new(cursor_x, origin_y));
                let pw = (sx * self.matrix.sx.abs()).max(1.0);
                let ph = (sy * self.matrix.sy.abs()).max(1.0);
                let bold_w = if font.bold { (pw * 1.25).max(pw + 0.6) } else { pw };
                for (ry, &bits) in rows.iter().enumerate() {
                    if bits == 0 {
                        continue;
                    }
                    for rx in 0..5 {
                        if (bits & (1 << (4 - rx))) != 0 {
                            let gx = top_left.x + rx as f32 * pw;
                            let gy = top_left.y + ry as f32 * ph;
                            let x0 = gx.floor() as i32;
                            let y0 = gy.floor() as i32;
                            let x1 = (gx + bold_w).ceil() as i32;
                            let y1 = (gy + ph).ceil() as i32;
                            for py in y0..y1 {
                                let cy_cov = ((py as f32 + 1.0).min(gy + ph) - (py as f32).max(gy))
                                    .clamp(0.0, 1.0);
                                for px in x0..x1 {
                                    let cx_cov = ((px as f32 + 1.0).min(gx + bold_w)
                                        - (px as f32).max(gx))
                                    .clamp(0.0, 1.0);
                                    self.blend_pixel(
                                        px,
                                        py,
                                        color,
                                        cx_cov * cy_cov,
                                        BlendMode::SrcOver,
                                    );
                                }
                            }
                        }
                    }
                }
            }
            cursor_x += font.char_advance(ch);
        }
    }

    pub fn draw_image(&mut self, image: &SkImage, dest: SkRect) {
        self.draw_image_rounded(image, dest, 0.0);
    }

    pub fn draw_image_rounded(&mut self, image: &SkImage, dest: SkRect, radius: f32) {
        if image.width == 0 || image.height == 0 || dest.is_empty() {
            return;
        }
        let r = self.matrix.map_rect(dest);
        let vis = r.intersect(self.clip);
        if vis.is_empty() {
            return;
        }
        let rad = (radius * self.matrix.sx.abs()).min(r.width * 0.5).min(r.height * 0.5);
        let cx = r.x + r.width * 0.5;
        let cy = r.y + r.height * 0.5;
        let hx = r.width * 0.5 - rad;
        let hy = r.height * 0.5 - rad;
        let x0 = vis.x.floor().max(0.0) as i32;
        let y0 = vis.y.floor().max(0.0) as i32;
        let x1 = vis.right().ceil().min(self.surface.width as f32) as i32;
        let y1 = vis.bottom().ceil().min(self.surface.height as f32) as i32;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let qy = (py - cy).abs() - hy;
            let v = ((py - r.y) / r.height).clamp(0.0, 0.9999);
            let sy = (v * image.height as f32) as usize;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let cov = if rad > 0.5 {
                    let qx = (px - cx).abs() - hx;
                    let dist = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt()
                        + qx.max(qy).min(0.0)
                        - rad;
                    (0.5 - dist).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                if cov <= 0.001 {
                    continue;
                }
                let u = ((px - r.x) / r.width).clamp(0.0, 0.9999);
                let sx = (u * image.width as f32) as usize;
                let off = (sy * image.width as usize + sx) * 4;
                if off + 4 <= image.rgba.len() {
                    let c = SkColor::rgba(
                        image.rgba[off],
                        image.rgba[off + 1],
                        image.rgba[off + 2],
                        image.rgba[off + 3],
                    );
                    self.blend_pixel(x, y, c, cov, BlendMode::SrcOver);
                }
            }
        }
    }
}
