//! Blink Paint Layer -> Skia `SkPicture` Display List Generation.

use crate::css::ComputedStyle;
use crate::dom::{Document, NodeKind};
use crate::layout::LayoutBox;
use honeycomb_skia::{
    DrawCmd, SkColor, SkFont, SkPaint, SkPicture, SkPoint, SkRRect, SkRect, SkShader,
};

pub fn paint_layout(
    doc: &Document,
    styles: &[ComputedStyle],
    root: &LayoutBox,
    scroll_y: f32,
) -> SkPicture {
    let mut pic = SkPicture::new();
    pic.push(DrawCmd::Save);
    if scroll_y != 0.0 {
        pic.push(DrawCmd::Translate(0.0, -scroll_y));
    }
    paint_box(doc, styles, root, &mut pic);
    pic.push(DrawCmd::Restore);
    pic
}

fn paint_box(doc: &Document, styles: &[ComputedStyle], lb: &LayoutBox, pic: &mut SkPicture) {
    let st = &styles[lb.node_id];
    let r = lb.rect;
    let rr = SkRRect::from_rect_xy(r, st.border_radius, st.border_radius);

    // 1. Box shadow
    if let Some(ref sh) = st.box_shadow {
        pic.push(DrawCmd::BoxShadow {
            rrect: rr,
            dx: sh.dx,
            dy: sh.dy,
            blur: sh.blur,
            color: sh.color.mul_alpha(st.opacity),
        });
    }

    // 2. Background (gradient or solid color)
    if let Some(ref grad) = st.background_gradient {
        let rad = (grad.angle_deg - 90.0).to_radians();
        let cx = r.x + r.width * 0.5;
        let cy = r.y + r.height * 0.5;
        let dx = rad.cos() * r.width * 0.5;
        let dy = rad.sin() * r.height * 0.5;
        let shader = SkShader::LinearGradient {
            start: SkPoint::new(cx - dx, cy - dy),
            end: SkPoint::new(cx + dx, cy + dy),
            stops: grad.stops.clone(),
        };
        let paint = SkPaint::fill(SkColor::WHITE).with_shader(shader);
        pic.push(DrawCmd::RRect(rr, paint));
    } else if st.background_color.a > 0 {
        let paint = SkPaint::fill(st.background_color.mul_alpha(st.opacity));
        pic.push(DrawCmd::RRect(rr, paint));
    }

    // 3. Borders
    let bw = st.border_width[0]
        .max(st.border_width[1])
        .max(st.border_width[2])
        .max(st.border_width[3]);
    if bw > 0.0 {
        let paint = SkPaint::stroke(st.border_color.mul_alpha(st.opacity), bw);
        pic.push(DrawCmd::RRect(rr, paint));
    }

    // 4. Focus ring on focused interactive elements
    if doc.focused_node == Some(lb.node_id) {
        let focus_r = SkRect::from_xywh(r.x - 1.0, r.y - 1.0, r.width + 2.0, r.height + 2.0);
        pic.push(DrawCmd::RRect(
            SkRRect::from_rect_xy(focus_r, st.border_radius + 1.0, st.border_radius + 1.0),
            SkPaint::stroke(SkColor::rgb(0, 113, 227), 2.0),
        ));
    }

    // 5. Text lines
    if !lb.text_lines.is_empty() {
        let font = SkFont::new(st.font_size)
            .with_bold(st.font_bold)
            .with_monospace(st.font_monospace);
        let is_placeholder = matches!(&doc.nodes[lb.node_id].kind, NodeKind::Element { tag, .. } if tag == "input")
            && doc.input_value(lb.node_id).is_empty();
        let color = if is_placeholder {
            SkColor::rgb(142, 142, 147)
        } else {
            st.color.mul_alpha(st.opacity)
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
                let uy = line.y + st.font_size * 0.92;
                pic.push(DrawCmd::Line(
                    SkPoint::new(line.x, uy),
                    SkPoint::new(line.x + line.width, uy),
                    SkPaint::stroke(color, 1.0),
                ));
            }
        }
    }

    // 6. Children (clipped when overflow: hidden)
    if st.overflow_hidden {
        pic.push(DrawCmd::Save);
        pic.push(DrawCmd::ClipRect(lb.content_rect));
    }
    for child in &lb.children {
        paint_box(doc, styles, child, pic);
    }
    if st.overflow_hidden {
        pic.push(DrawCmd::Restore);
    }
}
