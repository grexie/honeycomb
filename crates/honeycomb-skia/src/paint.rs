//! Skia Paint and Gradient Shaders.

use crate::color::{BlendMode, SkColor, SkPoint};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PaintStyle {
    #[default]
    Fill,
    Stroke,
}

#[derive(Debug, Clone)]
pub struct GradientStop {
    pub offset: f32,
    pub color: SkColor,
}

#[derive(Debug, Clone)]
pub enum SkShader {
    LinearGradient {
        start: SkPoint,
        end: SkPoint,
        stops: Vec<GradientStop>,
    },
    RadialGradient {
        center: SkPoint,
        radius: f32,
        stops: Vec<GradientStop>,
    },
}

impl SkShader {
    pub fn sample(&self, x: f32, y: f32) -> SkColor {
        match self {
            SkShader::LinearGradient { start, end, stops } => {
                let dx = end.x - start.x;
                let dy = end.y - start.y;
                let len_sq = dx * dx + dy * dy;
                let t = if len_sq <= 1e-6 {
                    0.0
                } else {
                    (((x - start.x) * dx + (y - start.y) * dy) / len_sq).clamp(0.0, 1.0)
                };
                sample_stops(stops, t)
            }
            SkShader::RadialGradient {
                center,
                radius,
                stops,
            } => {
                let d = ((x - center.x).powi(2) + (y - center.y).powi(2)).sqrt();
                let t = if *radius <= 1e-6 {
                    1.0
                } else {
                    (d / *radius).clamp(0.0, 1.0)
                };
                sample_stops(stops, t)
            }
        }
    }
}

fn sample_stops(stops: &[GradientStop], t: f32) -> SkColor {
    if stops.is_empty() {
        return SkColor::TRANSPARENT;
    }
    if stops.len() == 1 || t <= stops[0].offset {
        return stops[0].color;
    }
    for w in stops.windows(2) {
        if t <= w[1].offset {
            let span = (w[1].offset - w[0].offset).max(1e-6);
            let local_t = (t - w[0].offset) / span;
            return w[0].color.lerp(w[1].color, local_t);
        }
    }
    stops.last().unwrap().color
}

#[derive(Debug, Clone)]
pub struct SkPaint {
    pub color: SkColor,
    pub style: PaintStyle,
    pub stroke_width: f32,
    pub blend_mode: BlendMode,
    pub anti_alias: bool,
    pub shader: Option<SkShader>,
}

impl Default for SkPaint {
    fn default() -> Self {
        Self {
            color: SkColor::BLACK,
            style: PaintStyle::Fill,
            stroke_width: 1.0,
            blend_mode: BlendMode::SrcOver,
            anti_alias: true,
            shader: None,
        }
    }
}

impl SkPaint {
    pub fn fill(color: SkColor) -> Self {
        Self {
            color,
            style: PaintStyle::Fill,
            ..Self::default()
        }
    }

    pub fn stroke(color: SkColor, width: f32) -> Self {
        Self {
            color,
            style: PaintStyle::Stroke,
            stroke_width: width,
            ..Self::default()
        }
    }

    pub fn with_shader(mut self, shader: SkShader) -> Self {
        self.shader = Some(shader);
        self
    }

    #[inline]
    pub fn color_at(&self, x: f32, y: f32) -> SkColor {
        match &self.shader {
            Some(s) => s.sample(x, y),
            None => self.color,
        }
    }
}
