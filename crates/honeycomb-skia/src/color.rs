//! Skia geometric primitives, RGBA colors, blend modes, and 2D affine transforms.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SkColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl SkColor {
    pub const TRANSPARENT: Self = Self::rgba(0, 0, 0, 0);
    pub const BLACK: Self = Self::rgb(0, 0, 0);
    pub const WHITE: Self = Self::rgb(255, 255, 255);

    #[inline]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    #[inline]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    #[inline]
    pub const fn from_hex(rgb: u32) -> Self {
        Self {
            r: ((rgb >> 16) & 0xff) as u8,
            g: ((rgb >> 8) & 0xff) as u8,
            b: (rgb & 0xff) as u8,
            a: 255,
        }
    }

    #[inline]
    pub fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    #[inline]
    pub fn mul_alpha(self, factor: f32) -> Self {
        let na = ((self.a as f32) * factor.clamp(0.0, 1.0)).round() as u8;
        Self { a: na, ..self }
    }

    #[inline]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let inv = 1.0 - t;
        Self {
            r: (self.r as f32 * inv + other.r as f32 * t).round() as u8,
            g: (self.g as f32 * inv + other.g as f32 * t).round() as u8,
            b: (self.b as f32 * inv + other.b as f32 * t).round() as u8,
            a: (self.a as f32 * inv + other.a as f32 * t).round() as u8,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlendMode {
    #[default]
    SrcOver,
    Src,
    Clear,
    Multiply,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SkPoint {
    pub x: f32,
    pub y: f32,
}

impl SkPoint {
    #[inline]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SkRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl SkRect {
    #[inline]
    pub const fn from_xywh(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self { x, y, width, height }
    }

    #[inline]
    pub fn right(self) -> f32 {
        self.x + self.width
    }

    #[inline]
    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    #[inline]
    pub fn is_empty(self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }

    #[inline]
    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.right() && py >= self.y && py <= self.bottom()
    }

    #[inline]
    pub fn intersect(self, other: Self) -> Self {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        Self {
            x: x0,
            y: y0,
            width: (x1 - x0).max(0.0),
            height: (y1 - y0).max(0.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SkRRect {
    pub rect: SkRect,
    pub rx: f32,
    pub ry: f32,
}

impl SkRRect {
    #[inline]
    pub fn from_rect_xy(rect: SkRect, rx: f32, ry: f32) -> Self {
        let max_rx = (rect.width * 0.5).max(0.0);
        let max_ry = (rect.height * 0.5).max(0.0);
        Self {
            rect,
            rx: rx.clamp(0.0, max_rx),
            ry: ry.clamp(0.0, max_ry),
        }
    }
}

/// 2D affine matrix `[sx, kx, tx; ky, sy, ty; 0, 0, 1]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkMatrix {
    pub sx: f32,
    pub kx: f32,
    pub tx: f32,
    pub ky: f32,
    pub sy: f32,
    pub ty: f32,
}

impl Default for SkMatrix {
    fn default() -> Self {
        Self::identity()
    }
}

impl SkMatrix {
    pub const fn identity() -> Self {
        Self {
            sx: 1.0,
            kx: 0.0,
            tx: 0.0,
            ky: 0.0,
            sy: 1.0,
            ty: 0.0,
        }
    }

    pub fn translate(dx: f32, dy: f32) -> Self {
        Self {
            tx: dx,
            ty: dy,
            ..Self::identity()
        }
    }

    pub fn scale(sx: f32, sy: f32) -> Self {
        Self {
            sx,
            sy,
            ..Self::identity()
        }
    }

    pub fn concat(self, other: Self) -> Self {
        Self {
            sx: self.sx * other.sx + self.kx * other.ky,
            kx: self.sx * other.kx + self.kx * other.sy,
            tx: self.sx * other.tx + self.kx * other.ty + self.tx,
            ky: self.ky * other.sx + self.sy * other.ky,
            sy: self.ky * other.kx + self.sy * other.sy,
            ty: self.ky * other.tx + self.sy * other.ty + self.ty,
        }
    }

    #[inline]
    pub fn map_point(self, p: SkPoint) -> SkPoint {
        SkPoint {
            x: self.sx * p.x + self.kx * p.y + self.tx,
            y: self.ky * p.x + self.sy * p.y + self.ty,
        }
    }

    #[inline]
    pub fn map_rect(self, r: SkRect) -> SkRect {
        let p0 = self.map_point(SkPoint::new(r.x, r.y));
        let p1 = self.map_point(SkPoint::new(r.right(), r.bottom()));
        let x0 = p0.x.min(p1.x);
        let y0 = p0.y.min(p1.y);
        SkRect::from_xywh(x0, y0, (p0.x.max(p1.x) - x0).max(0.0), (p0.y.max(p1.y) - y0).max(0.0))
    }
}
