//! Skia 2D Vector Paths (`SkPath`) with Bezier flattening for analytic scanline rasterization.

use crate::color::{SkMatrix, SkPoint, SkRRect, SkRect};

#[derive(Debug, Clone)]
pub enum PathVerb {
    MoveTo(SkPoint),
    LineTo(SkPoint),
    QuadTo(SkPoint, SkPoint),
    CubicTo(SkPoint, SkPoint, SkPoint),
    Close,
}

#[derive(Debug, Clone, Default)]
pub struct SkPath {
    pub verbs: Vec<PathVerb>,
}

impl SkPath {
    pub fn new() -> Self {
        Self { verbs: Vec::new() }
    }

    pub fn move_to(&mut self, x: f32, y: f32) -> &mut Self {
        self.verbs.push(PathVerb::MoveTo(SkPoint::new(x, y)));
        self
    }

    pub fn line_to(&mut self, x: f32, y: f32) -> &mut Self {
        self.verbs.push(PathVerb::LineTo(SkPoint::new(x, y)));
        self
    }

    pub fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) -> &mut Self {
        self.verbs
            .push(PathVerb::QuadTo(SkPoint::new(cx, cy), SkPoint::new(x, y)));
        self
    }

    pub fn cubic_to(
        &mut self,
        c1x: f32,
        c1y: f32,
        c2x: f32,
        c2y: f32,
        x: f32,
        y: f32,
    ) -> &mut Self {
        self.verbs.push(PathVerb::CubicTo(
            SkPoint::new(c1x, c1y),
            SkPoint::new(c2x, c2y),
            SkPoint::new(x, y),
        ));
        self
    }

    pub fn close(&mut self) -> &mut Self {
        self.verbs.push(PathVerb::Close);
        self
    }

    pub fn add_rect(&mut self, r: SkRect) -> &mut Self {
        self.move_to(r.x, r.y)
            .line_to(r.right(), r.y)
            .line_to(r.right(), r.bottom())
            .line_to(r.x, r.bottom())
            .close()
    }

    pub fn add_rrect(&mut self, rr: SkRRect) -> &mut Self {
        let r = rr.rect;
        if rr.rx <= 0.0 || rr.ry <= 0.0 {
            return self.add_rect(r);
        }
        let k = 0.552_284_8;
        let rx = rr.rx;
        let ry = rr.ry;
        let ox = rx * k;
        let oy = ry * k;
        let x0 = r.x;
        let y0 = r.y;
        let x1 = r.right();
        let y1 = r.bottom();
        self.move_to(x0 + rx, y0)
            .line_to(x1 - rx, y0)
            .cubic_to(x1 - rx + ox, y0, x1, y0 + ry - oy, x1, y0 + ry)
            .line_to(x1, y1 - ry)
            .cubic_to(x1, y1 - ry + oy, x1 - rx + ox, y1, x1 - rx, y1)
            .line_to(x0 + rx, y1)
            .cubic_to(x0 + rx - ox, y1, x0, y1 - ry + oy, x0, y1 - ry)
            .line_to(x0, y0 + ry)
            .cubic_to(x0, y0 + ry - oy, x0 + rx - ox, y0, x0 + rx, y0)
            .close()
    }

    pub fn add_oval(&mut self, cx: f32, cy: f32, rx: f32, ry: f32) -> &mut Self {
        let k = 0.552_284_8;
        let ox = rx * k;
        let oy = ry * k;
        self.move_to(cx, cy - ry)
            .cubic_to(cx + ox, cy - ry, cx + rx, cy - oy, cx + rx, cy)
            .cubic_to(cx + rx, cy + oy, cx + ox, cy + ry, cx, cy + ry)
            .cubic_to(cx - ox, cy + ry, cx - rx, cy + oy, cx - rx, cy)
            .cubic_to(cx - rx, cy - oy, cx - ox, cy - ry, cx, cy - ry)
            .close()
    }

    /// Flattens path curves into closed contours of transformed line segments.
    pub fn flatten(&self, matrix: SkMatrix) -> Vec<Vec<SkPoint>> {
        let mut contours: Vec<Vec<SkPoint>> = Vec::new();
        let mut cur = SkPoint::default();
        let mut start = SkPoint::default();
        let mut active: Vec<SkPoint> = Vec::new();

        for verb in &self.verbs {
            match *verb {
                PathVerb::MoveTo(p) => {
                    if active.len() >= 2 {
                        contours.push(std::mem::take(&mut active));
                    } else {
                        active.clear();
                    }
                    let tp = matrix.map_point(p);
                    cur = tp;
                    start = tp;
                    active.push(tp);
                }
                PathVerb::LineTo(p) => {
                    let tp = matrix.map_point(p);
                    active.push(tp);
                    cur = tp;
                }
                PathVerb::QuadTo(c, p) => {
                    let tc = matrix.map_point(c);
                    let tp = matrix.map_point(p);
                    let steps = 10;
                    for i in 1..=steps {
                        let t = i as f32 / steps as f32;
                        let u = 1.0 - t;
                        let x = u * u * cur.x + 2.0 * u * t * tc.x + t * t * tp.x;
                        let y = u * u * cur.y + 2.0 * u * t * tc.y + t * t * tp.y;
                        active.push(SkPoint::new(x, y));
                    }
                    cur = tp;
                }
                PathVerb::CubicTo(c1, c2, p) => {
                    let tc1 = matrix.map_point(c1);
                    let tc2 = matrix.map_point(c2);
                    let tp = matrix.map_point(p);
                    let steps = 12;
                    for i in 1..=steps {
                        let t = i as f32 / steps as f32;
                        let u = 1.0 - t;
                        let x = u * u * u * cur.x
                            + 3.0 * u * u * t * tc1.x
                            + 3.0 * u * t * t * tc2.x
                            + t * t * t * tp.x;
                        let y = u * u * u * cur.y
                            + 3.0 * u * u * t * tc1.y
                            + 3.0 * u * t * t * tc2.y
                            + t * t * t * tp.y;
                        active.push(SkPoint::new(x, y));
                    }
                    cur = tp;
                }
                PathVerb::Close => {
                    if !active.is_empty() && active.last() != Some(&start) {
                        active.push(start);
                    }
                    if active.len() >= 2 {
                        contours.push(std::mem::take(&mut active));
                    } else {
                        active.clear();
                    }
                    cur = start;
                }
            }
        }
        if active.len() >= 2 {
            contours.push(active);
        }
        contours
    }
}
