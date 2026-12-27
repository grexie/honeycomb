//! Blink Paint Layer -> Skia `SkPicture` Display List Generation.

use crate::css::{ComputedStyle, ObjectFit};
use crate::dom::{Document, NodeId, NodeKind};
use crate::layout::LayoutBox;
use honeycomb_skia::{
    rasterize_svg, tint_mask_image, DrawCmd, SkColor, SkFont, SkImage, SkPaint, SkPicture, SkPoint,
    SkRRect, SkRect, SkShader,
};
use std::collections::HashMap;

pub fn paint_layout(
    doc: &Document,
    styles: &[ComputedStyle],
    images: &HashMap<String, SkImage>,
    canvases: &HashMap<NodeId, SkImage>,
    root: &LayoutBox,
    scroll_y: f32,
    viewport_h: f32,
) -> SkPicture {
    let mut pic = SkPicture::new();
    pic.push(DrawCmd::Save);
    if scroll_y != 0.0 {
        pic.push(DrawCmd::Translate(0.0, -scroll_y));
    }
    paint_box(doc, styles, images, canvases, root, 1.0, scroll_y, viewport_h, &mut pic);
    pic.push(DrawCmd::Restore);
    pic
}

#[allow(clippy::too_many_arguments)]
fn paint_box(
    doc: &Document,
    styles: &[ComputedStyle],
    images: &HashMap<String, SkImage>,
    canvases: &HashMap<NodeId, SkImage>,
    lb: &LayoutBox,
    parent_opacity: f32,
    scroll_y: f32,
    viewport_h: f32,
    pic: &mut SkPicture,
) {
    let st = &styles[lb.node_id];
    let eff_opacity = parent_opacity * st.opacity;
    if st.visibility_hidden || st.clip_hidden || st.translate_y_offscreen || eff_opacity <= 0.005 {
        return;
    }
    let r = lb.rect;
    let rr = SkRRect::from_rect_xy(r, st.border_radius, st.border_radius);
    let shadow_pad = st.box_shadow.as_ref().map(|s| s.blur.min(24.0) + s.dy.abs() + 8.0).unwrap_or(8.0);
    let visible_y = r.bottom() + shadow_pad >= scroll_y && r.y - shadow_pad <= scroll_y + viewport_h;

    if visible_y {
    // 1. Box shadow
    if let Some(ref sh) = st.box_shadow {
        pic.push(DrawCmd::BoxShadow {
            rrect: rr,
            dx: sh.dx,
            dy: sh.dy,
            blur: sh.blur,
            color: sh.color.mul_alpha(eff_opacity),
        });
    }

    // 2. Background (CSS mask, gradient, or solid color)
    if let Some(ref mask_url) = st.mask_image {
        if let Some(mask_img) = images.get(mask_url) {
            let tint_col = if st.background_color.a > 0 {
                st.background_color.mul_alpha(eff_opacity)
            } else {
                st.color.mul_alpha(eff_opacity)
            };
            let tinted = tint_mask_image(mask_img, tint_col);
            let dest = compute_image_dest(r, tinted.width as f32, tinted.height as f32, ObjectFit::Contain);
            pic.push(DrawCmd::Image {
                image: tinted,
                dest,
                radius: st.border_radius,
            });
        }
    } else if let Some(ref grad) = st.background_gradient {
        let rad = (grad.angle_deg - 90.0).to_radians();
        let cx = r.x + r.width * 0.5;
        let cy = r.y + r.height * 0.5;
        let dx = rad.cos() * r.width * 0.5;
        let dy = rad.sin() * r.height * 0.5;
        let stops = grad
            .stops
            .iter()
            .map(|s| honeycomb_skia::GradientStop {
                offset: s.offset,
                color: s.color.mul_alpha(eff_opacity),
            })
            .collect();
        let shader = SkShader::LinearGradient {
            start: SkPoint::new(cx - dx, cy - dy),
            end: SkPoint::new(cx + dx, cy + dy),
            stops,
        };
        let paint = SkPaint::fill(SkColor::WHITE).with_shader(shader);
        pic.push(DrawCmd::RRect(rr, paint));
    } else if st.background_color.a > 0 {
        let paint = SkPaint::fill(st.background_color.mul_alpha(eff_opacity));
        pic.push(DrawCmd::RRect(rr, paint));
    }

    // 3. Per-side borders (or uniform rounded border)
    let [bt, br, bb, bl] = st.border_width;
    let bcol = st.border_color.mul_alpha(eff_opacity);
    if bt > 0.0 && bt == br && br == bb && bb == bl {
        pic.push(DrawCmd::RRect(rr, SkPaint::stroke(bcol, bt)));
    } else {
        if bt > 0.0 {
            pic.push(DrawCmd::Rect(SkRect::from_xywh(r.x, r.y, r.width, bt), SkPaint::fill(bcol)));
        }
        if bb > 0.0 {
            pic.push(DrawCmd::Rect(SkRect::from_xywh(r.x, r.bottom() - bb, r.width, bb), SkPaint::fill(bcol)));
        }
        if bl > 0.0 {
            pic.push(DrawCmd::Rect(SkRect::from_xywh(r.x, r.y, bl, r.height), SkPaint::fill(bcol)));
        }
        if br > 0.0 {
            pic.push(DrawCmd::Rect(SkRect::from_xywh(r.right() - br, r.y, br, r.height), SkPaint::fill(bcol)));
        }
    }

    // 4. <img>, inline <svg>, and <canvas> (WebGL / 2D) rasterization
    if let NodeKind::Element { tag, .. } = &doc.nodes[lb.node_id].kind {
        if tag == "img" {
            if let Some(src) = doc.nodes[lb.node_id].attr("src") {
                if let Some(img) = images.get(src) {
                    let dest = compute_image_dest(lb.content_rect, img.width as f32, img.height as f32, st.object_fit);
                    pic.push(DrawCmd::Image {
                        image: img.clone(),
                        dest,
                        radius: st.border_radius,
                    });
                }
            }
        } else if tag == "svg" {
            let xml = doc.outer_html(lb.node_id);
            let rw = (lb.content_rect.width * 2.0).round().clamp(16.0, 512.0) as u32;
            let rh = (lb.content_rect.height * 2.0).round().clamp(16.0, 512.0) as u32;
            if let Ok(img) = rasterize_svg(&xml, rw, rh, st.color.mul_alpha(eff_opacity), st.rotate_deg) {
                pic.push(DrawCmd::Image {
                    image: img,
                    dest: lb.content_rect,
                    radius: st.border_radius,
                });
            }
        } else if tag == "canvas" {
            if let Some(img) = canvases.get(&lb.node_id) {
                pic.push(DrawCmd::Image {
                    image: img.clone(),
                    dest: lb.content_rect,
                    radius: st.border_radius,
                });
            }
        }
    }

    // 5. Focus ring
    if doc.focused_node == Some(lb.node_id) {
        let focus_r = SkRect::from_xywh(r.x - 1.0, r.y - 1.0, r.width + 2.0, r.height + 2.0);
        pic.push(DrawCmd::RRect(
            SkRRect::from_rect_xy(focus_r, st.border_radius + 1.0, st.border_radius + 1.0),
            SkPaint::stroke(SkColor::rgb(0, 113, 227), 2.0),
        ));
    }

    // 6. Text lines
    if !lb.text_lines.is_empty() {
        let font = SkFont::new(st.font_size)
            .with_bold(st.font_bold)
            .with_monospace(st.font_monospace);
        let is_placeholder = matches!(&doc.nodes[lb.node_id].kind, NodeKind::Element { tag, .. } if tag == "input")
            && doc.input_value(lb.node_id).is_empty();
        let color = if is_placeholder {
            SkColor::rgb(142, 142, 147)
        } else {
            st.color.mul_alpha(eff_opacity)
        };
        for line in &lb.text_lines {
            pic.push(DrawCmd::Text {
                text: line.text.clone(),
                x: line.x,
                y: line.y,
                font,
                color,
            });
                if st.underline {
                    let uy = line.y + st.font_size * 1.08;
                    pic.push(DrawCmd::Line(
                        SkPoint::new(line.x, uy),
                        SkPoint::new(line.x + line.width, uy),
                        SkPaint::stroke(color, 1.0),
                    ));
                }
            }
        }
    }

    // 7. Children (clipped when overflow: hidden)
    let is_svg = matches!(&doc.nodes[lb.node_id].kind, NodeKind::Element { tag, .. } if tag == "svg");
    if !is_svg {
        if st.overflow_hidden {
            pic.push(DrawCmd::Save);
            pic.push(DrawCmd::ClipRect(lb.content_rect));
        }
        for child in &lb.children {
            paint_box(doc, styles, images, canvases, child, eff_opacity, scroll_y, viewport_h, pic);
        }
        if st.overflow_hidden {
            pic.push(DrawCmd::Restore);
        }
    }
}

fn compute_image_dest(box_r: SkRect, iw: f32, ih: f32, fit: ObjectFit) -> SkRect {
    if iw <= 0.0 || ih <= 0.0 || box_r.is_empty() || fit == ObjectFit::Fill {
        return box_r;
    }
    let scale = match fit {
        ObjectFit::Contain => (box_r.width / iw).min(box_r.height / ih),
        ObjectFit::Cover => (box_r.width / iw).max(box_r.height / ih),
        ObjectFit::Fill => 1.0,
    };
    let dw = iw * scale;
    let dh = ih * scale;
    SkRect::from_xywh(
        box_r.x + (box_r.width - dw) * 0.5,
        box_r.y + (box_r.height - dh) * 0.5,
        dw,
        dh,
    )
}
