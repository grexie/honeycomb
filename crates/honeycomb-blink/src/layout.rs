//! Blink LayoutNG-inspired Layout Engine (Block, Inline, Flexbox, Grid, Positioned, Hit-Testing).

use crate::css::{
    AlignItems, ComputedStyle, Display, FlexDirection, GridTrack, JustifyContent, Length, Position,
    TextAlign,
};
use crate::dom::{Document, NodeId, NodeKind};
use honeycomb_skia::{SkFont, SkRect};

#[derive(Debug, Clone)]
pub struct TextLine {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
}

#[derive(Debug, Clone)]
pub struct LayoutBox {
    pub node_id: NodeId,
    pub rect: SkRect,        // border box
    pub content_rect: SkRect,
    pub text_lines: Vec<TextLine>,
    pub children: Vec<LayoutBox>,
}

impl LayoutBox {
    /// Deepest hit-test in reverse paint order (topmost element wins).
    pub fn hit_test(&self, x: f32, y: f32) -> Option<NodeId> {
        for child in self.children.iter().rev() {
            if let Some(hit) = child.hit_test(x, y) {
                return Some(hit);
            }
        }
        if self.rect.contains(x, y) {
            Some(self.node_id)
        } else {
            None
        }
    }

    pub fn find_rect(&self, node_id: NodeId) -> Option<SkRect> {
        if self.node_id == node_id {
            return Some(self.rect);
        }
        for c in &self.children {
            if let Some(r) = c.find_rect(node_id) {
                return Some(r);
            }
        }
        None
    }
}

pub fn build_layout(
    doc: &Document,
    styles: &[ComputedStyle],
    viewport_w: f32,
    viewport_h: f32,
) -> LayoutBox {
    let start = doc.find_first_tag("body").or_else(|| doc.find_first_tag("html")).unwrap_or(0);
    layout_node(doc, styles, start, 0.0, 0.0, viewport_w, viewport_h, viewport_w, viewport_h)
}

#[allow(clippy::too_many_arguments)]
fn layout_node(
    doc: &Document,
    styles: &[ComputedStyle],
    node_id: NodeId,
    origin_x: f32,
    origin_y: f32,
    avail_w: f32,
    avail_h: f32,
    vw: f32,
    vh: f32,
) -> LayoutBox {
    let st = &styles[node_id];
    let pad_l = st.padding[3];
    let pad_r = st.padding[1];
    let pad_t = st.padding[0];
    let pad_b = st.padding[2];
    let bw_l = st.border_width[3];
    let bw_r = st.border_width[1];
    let bw_t = st.border_width[0];
    let bw_b = st.border_width[2];
    let horiz_extra = pad_l + pad_r + bw_l + bw_r;
    let vert_extra = pad_t + pad_b + bw_t + bw_b;

    let mut box_w = match st.width.resolve(avail_w) {
        Some(w) => {
            if st.box_sizing_border_box {
                w
            } else {
                w + horiz_extra
            }
        }
        None => {
            if matches!(st.display, Display::Inline | Display::InlineBlock) {
                estimate_intrinsic_width(doc, styles, node_id, avail_w) + horiz_extra
            } else {
                (avail_w - st.margin[3] - st.margin[1]).max(0.0)
            }
        }
    };
    if let Some(min_w) = st.min_width.resolve(avail_w) {
        box_w = box_w.max(min_w);
    }
    if let Some(max_w) = st.max_width.resolve(avail_w) {
        box_w = box_w.min(max_w);
    }
    box_w = box_w.min(avail_w.max(box_w));

    let mut box_x = origin_x + st.margin[3];
    if st.margin_left_auto && st.margin_right_auto && box_w < avail_w {
        box_x = origin_x + (avail_w - box_w) * 0.5;
    } else if st.margin_left_auto && box_w < avail_w {
        box_x = origin_x + (avail_w - box_w) - st.margin[1];
    }
    let mut box_y = origin_y + st.margin[0];

    if matches!(st.position, Position::Relative) {
        if let Some(l) = st.left.resolve(avail_w) {
            box_x += l;
        }
        if let Some(t) = st.top.resolve(avail_h) {
            box_y += t;
        }
    } else if matches!(st.position, Position::Absolute | Position::Fixed) {
        if let Some(l) = st.left.resolve(vw) {
            box_x = l;
        }
        if let Some(t) = st.top.resolve(vh) {
            box_y = t;
        }
    }

    let content_x = box_x + bw_l + pad_l;
    let content_y = box_y + bw_t + pad_t;
    let content_w = (box_w - horiz_extra).max(0.0);

    let mut children = Vec::new();
    let mut text_lines = Vec::new();
    let mut content_h = 0.0f32;

    match &doc.nodes[node_id].kind {
        NodeKind::Text(t) => {
            let trimmed = collapse_ws(t);
            if !trimmed.is_empty() {
                let font = SkFont::new(st.font_size)
                    .with_bold(st.font_bold)
                    .with_monospace(st.font_monospace);
                text_lines = wrap_text(&trimmed, content_x, content_y, content_w.max(1.0), font, st.line_height, st.text_align);
                content_h = text_lines.len() as f32 * st.line_height;
                let max_line_w = text_lines.iter().map(|l| l.width).fold(0.0f32, f32::max);
                if st.width == Length::Auto && st.display == Display::Inline {
                    box_w = max_line_w + horiz_extra;
                }
            }
        }
        NodeKind::Element { tag, .. } => {
            if tag == "input" {
                let val = doc.input_value(node_id);
                let display_text = if val.is_empty() {
                    doc.nodes[node_id].attr("placeholder").unwrap_or("").to_string()
                } else {
                    val
                };
                let font = SkFont::new(st.font_size);
                text_lines.push(TextLine {
                    text: display_text,
                    x: content_x,
                    y: content_y + 2.0,
                    width: font.measure_text(&doc.input_value(node_id)),
                });
                content_h = st.line_height.max(20.0);
            } else if tag == "hr" {
                content_h = 1.0;
            } else if tag == "br" {
                content_h = st.line_height;
            } else {
                let visible_children: Vec<NodeId> = doc.nodes[node_id]
                    .children
                    .iter()
                    .copied()
                    .filter(|&cid| {
                        styles[cid].display != Display::None
                            && !matches!(doc.nodes[cid].kind, NodeKind::Comment(_))
                    })
                    .collect();

                match st.display {
                    Display::Flex => {
                        content_h = layout_flex(
                            doc,
                            styles,
                            &visible_children,
                            st,
                            content_x,
                            content_y,
                            content_w,
                            avail_h,
                            vw,
                            vh,
                            &mut children,
                        );
                    }
                    Display::Grid if !st.grid_cols.is_empty() => {
                        content_h = layout_grid(
                            doc,
                            styles,
                            &visible_children,
                            st,
                            content_x,
                            content_y,
                            content_w,
                            avail_h,
                            vw,
                            vh,
                            &mut children,
                        );
                    }
                    _ => {
                        content_h = layout_flow(
                            doc,
                            styles,
                            &visible_children,
                            st,
                            content_x,
                            content_y,
                            content_w,
                            avail_h,
                            vw,
                            vh,
                            &mut children,
                        );
                    }
                }
            }
        }
        _ => {}
    }

    let mut box_h = match st.height.resolve(avail_h) {
        Some(h) => {
            if st.box_sizing_border_box {
                h
            } else {
                h + vert_extra
            }
        }
        None => content_h + vert_extra,
    };
    if let Some(min_h) = st.min_height.resolve(avail_h) {
        box_h = box_h.max(min_h);
    }

    LayoutBox {
        node_id,
        rect: SkRect::from_xywh(box_x, box_y, box_w, box_h),
        content_rect: SkRect::from_xywh(content_x, content_y, content_w, (box_h - vert_extra).max(0.0)),
        text_lines,
        children,
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_flow(
    doc: &Document,
    styles: &[ComputedStyle],
    kids: &[NodeId],
    parent_style: &ComputedStyle,
    cx: f32,
    cy: f32,
    cw: f32,
    ah: f32,
    vw: f32,
    vh: f32,
    out: &mut Vec<LayoutBox>,
) -> f32 {
    let mut cur_y = cy;
    let mut inline_x = cx;
    let mut row_h = 0.0f32;
    let mut row_start_idx = out.len();

    for &cid in kids {
        let cst = &styles[cid];
        let is_inline = matches!(cst.display, Display::Inline | Display::InlineBlock);

        if is_inline {
            // Skip whitespace-only text nodes between blocks
            if let NodeKind::Text(ref t) = doc.nodes[cid].kind {
                if t.trim().is_empty() && inline_x == cx {
                    continue;
                }
            }
            let remaining = (cx + cw - inline_x).max(1.0);
            let mut lb = layout_node(doc, styles, cid, inline_x, cur_y, remaining, ah, vw, vh);
            if inline_x > cx && inline_x + lb.rect.width > cx + cw + 1.0 {
                // Wrap inline box onto next line
                align_inline_row(&mut out[row_start_idx..], cx, cw, parent_style.text_align);
                cur_y += row_h;
                inline_x = cx;
                row_h = 0.0;
                row_start_idx = out.len();
                lb = layout_node(doc, styles, cid, inline_x, cur_y, cw, ah, vw, vh);
            }
            inline_x += lb.rect.width + cst.margin[3] + cst.margin[1] + 4.0;
            row_h = row_h.max(lb.rect.height + cst.margin[0] + cst.margin[2]);
            out.push(lb);
        } else {
            if row_h > 0.0 {
                align_inline_row(&mut out[row_start_idx..], cx, cw, parent_style.text_align);
                cur_y += row_h;
                inline_x = cx;
                row_h = 0.0;
            }
            let lb = layout_node(doc, styles, cid, cx, cur_y, cw, ah, vw, vh);
            if !matches!(cst.position, Position::Absolute | Position::Fixed) {
                cur_y += lb.rect.height + cst.margin[0] + cst.margin[2];
            }
            out.push(lb);
            row_start_idx = out.len();
        }
    }
    if row_h > 0.0 {
        align_inline_row(&mut out[row_start_idx..], cx, cw, parent_style.text_align);
        cur_y += row_h;
    }
    (cur_y - cy).max(0.0)
}

fn align_inline_row(row: &mut [LayoutBox], cx: f32, cw: f32, align: TextAlign) {
    if row.is_empty() || align == TextAlign::Left {
        return;
    }
    let min_x = row.iter().map(|b| b.rect.x).fold(f32::INFINITY, f32::min);
    let max_x = row.iter().map(|b| b.rect.right()).fold(0.0f32, f32::max);
    let used = (max_x - min_x).max(0.0);
    if used >= cw {
        return;
    }
    let shift = match align {
        TextAlign::Center => (cx + (cw - used) * 0.5) - min_x,
        TextAlign::Right => (cx + cw - used) - min_x,
        TextAlign::Left => 0.0,
    };
    if shift.abs() > 0.5 {
        for b in row {
            offset_layout_box(b, shift, 0.0);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_flex(
    doc: &Document,
    styles: &[ComputedStyle],
    kids: &[NodeId],
    st: &ComputedStyle,
    cx: f32,
    cy: f32,
    cw: f32,
    ah: f32,
    vw: f32,
    vh: f32,
    out: &mut Vec<LayoutBox>,
) -> f32 {
    let elem_kids: Vec<NodeId> = kids
        .iter()
        .copied()
        .filter(|&cid| {
            !matches!(&doc.nodes[cid].kind, NodeKind::Text(t) if t.trim().is_empty())
        })
        .collect();
    if elem_kids.is_empty() {
        return 0.0;
    }

    let gap = st.gap;
    match st.flex_direction {
        FlexDirection::Column => {
            let mut cur_y = cy;
            for (i, &cid) in elem_kids.iter().enumerate() {
                let lb = layout_node(doc, styles, cid, cx, cur_y, cw, ah, vw, vh);
                cur_y += lb.rect.height + styles[cid].margin[0] + styles[cid].margin[2];
                if i + 1 < elem_kids.len() {
                    cur_y += gap;
                }
                out.push(lb);
            }
            (cur_y - cy).max(0.0)
        }
        FlexDirection::Row => {
            let total_gaps = gap * (elem_kids.len().saturating_sub(1)) as f32;
            let total_grow: f32 = elem_kids.iter().map(|&cid| styles[cid].flex_grow).sum();
            let mut natural = Vec::with_capacity(elem_kids.len());
            let mut used_w = 0.0f32;
            for &cid in &elem_kids {
                let cst = &styles[cid];
                let w = match cst.width.resolve(cw) {
                    Some(w) => w,
                    None if cst.flex_grow > 0.0 => 0.0,
                    None => estimate_intrinsic_width(doc, styles, cid, cw)
                        + cst.padding[1]
                        + cst.padding[3]
                        + cst.border_width[1]
                        + cst.border_width[3],
                };
                natural.push(w);
                used_w += w + cst.margin[1] + cst.margin[3];
            }
            let free = (cw - total_gaps - used_w).max(0.0);

            let mut items = Vec::with_capacity(elem_kids.len());
            let mut max_h = 0.0f32;
            for (i, &cid) in elem_kids.iter().enumerate() {
                let cst = &styles[cid];
                let item_w = if total_grow > 0.0 && cst.flex_grow > 0.0 {
                    natural[i] + free * (cst.flex_grow / total_grow)
                } else {
                    natural[i].min(cw)
                };
                let mut lb = layout_node(doc, styles, cid, cx, cy, item_w.max(1.0), ah, vw, vh);
                if cst.flex_grow > 0.0 {
                    lb.rect.width = item_w;
                }
                max_h = max_h.max(lb.rect.height);
                items.push(lb);
            }

            let actual_used: f32 = items.iter().map(|b| b.rect.width).sum::<f32>() + total_gaps;
            let remain = (cw - actual_used).max(0.0);
            let (mut x, extra_gap) = match st.justify_content {
                JustifyContent::FlexStart => (cx, 0.0),
                JustifyContent::Center => (cx + remain * 0.5, 0.0),
                JustifyContent::FlexEnd => (cx + remain, 0.0),
                JustifyContent::SpaceBetween if items.len() > 1 => {
                    (cx, remain / (items.len() - 1) as f32)
                }
                JustifyContent::SpaceAround => {
                    let step = remain / items.len() as f32;
                    (cx + step * 0.5, step)
                }
                _ => (cx, 0.0),
            };

            for mut lb in items {
                let dy = match st.align_items {
                    AlignItems::Center => (max_h - lb.rect.height) * 0.5,
                    AlignItems::FlexEnd => max_h - lb.rect.height,
                    _ => 0.0,
                };
                let dx = x - lb.rect.x;
                offset_layout_box(&mut lb, dx, dy);
                x += lb.rect.width + gap + extra_gap;
                out.push(lb);
            }
            max_h
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_grid(
    doc: &Document,
    styles: &[ComputedStyle],
    kids: &[NodeId],
    st: &ComputedStyle,
    cx: f32,
    cy: f32,
    cw: f32,
    ah: f32,
    vw: f32,
    vh: f32,
    out: &mut Vec<LayoutBox>,
) -> f32 {
    let elem_kids: Vec<NodeId> = kids
        .iter()
        .copied()
        .filter(|&cid| matches!(doc.nodes[cid].kind, NodeKind::Element { .. }))
        .collect();
    let cols = st.grid_cols.len().max(1);
    let gap = st.gap;
    let total_gaps = gap * (cols.saturating_sub(1)) as f32;
    let fixed_w: f32 = st
        .grid_cols
        .iter()
        .map(|t| match t {
            GridTrack::Px(v) => *v,
            GridTrack::Fr(_) => 0.0,
        })
        .sum();
    let total_fr: f32 = st
        .grid_cols
        .iter()
        .map(|t| match t {
            GridTrack::Fr(f) => *f,
            GridTrack::Px(_) => 0.0,
        })
        .sum();
    let rem = (cw - total_gaps - fixed_w).max(0.0);
    let col_widths: Vec<f32> = st
        .grid_cols
        .iter()
        .map(|t| match t {
            GridTrack::Px(v) => *v,
            GridTrack::Fr(f) => {
                if total_fr > 0.0 {
                    rem * (*f / total_fr)
                } else {
                    rem / cols as f32
                }
            }
        })
        .collect();

    let mut cur_y = cy;
    for row in elem_kids.chunks(cols) {
        let mut x = cx;
        let mut row_h = 0.0f32;
        for (c_idx, &cid) in row.iter().enumerate() {
            let col_w = col_widths.get(c_idx).copied().unwrap_or(cw / cols as f32);
            let lb = layout_node(doc, styles, cid, x, cur_y, col_w, ah, vw, vh);
            row_h = row_h.max(lb.rect.height);
            x += col_w + gap;
            out.push(lb);
        }
        cur_y += row_h + gap;
    }
    (cur_y - cy).max(0.0)
}

fn offset_layout_box(lb: &mut LayoutBox, dx: f32, dy: f32) {
    lb.rect.x += dx;
    lb.rect.y += dy;
    lb.content_rect.x += dx;
    lb.content_rect.y += dy;
    for l in &mut lb.text_lines {
        l.x += dx;
        l.y += dy;
    }
    for c in &mut lb.children {
        offset_layout_box(c, dx, dy);
    }
}

fn estimate_intrinsic_width(doc: &Document, styles: &[ComputedStyle], node_id: NodeId, max_w: f32) -> f32 {
    let st = &styles[node_id];
    let font = SkFont::new(st.font_size)
        .with_bold(st.font_bold)
        .with_monospace(st.font_monospace);
    match &doc.nodes[node_id].kind {
        NodeKind::Text(t) => font.measure_text(&collapse_ws(t)).min(max_w),
        NodeKind::Element { tag, .. } if tag == "input" => 200.0,
        NodeKind::Element { .. } => {
            let text = collapse_ws(&doc.text_content(node_id));
            font.measure_text(&text).min(max_w)
        }
        _ => 0.0,
    }
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_ws = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out.trim().to_string()
}

fn wrap_text(
    text: &str,
    x: f32,
    y: f32,
    max_w: f32,
    font: SkFont,
    line_height: f32,
    align: TextAlign,
) -> Vec<TextLine> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut cur_y = y;

    for word in text.split_whitespace() {
        let candidate = if cur.is_empty() {
            word.to_string()
        } else {
            format!("{cur} {word}")
        };
        let cw = font.measure_text(&candidate);
        if !cur.is_empty() && cw > max_w {
            let lw = font.measure_text(&cur);
            let lx = align_x(x, max_w, lw, align);
            lines.push(TextLine {
                text: std::mem::take(&mut cur),
                x: lx,
                y: cur_y,
                width: lw,
            });
            cur_y += line_height;
            cur = word.to_string();
        } else {
            cur = candidate;
        }
    }
    if !cur.is_empty() {
        let lw = font.measure_text(&cur);
        let lx = align_x(x, max_w, lw, align);
        lines.push(TextLine {
            text: cur,
            x: lx,
            y: cur_y,
            width: lw,
        });
    }
    lines
}

fn align_x(x: f32, max_w: f32, line_w: f32, align: TextAlign) -> f32 {
    match align {
        TextAlign::Left => x,
        TextAlign::Center => x + ((max_w - line_w) * 0.5).max(0.0),
        TextAlign::Right => x + (max_w - line_w).max(0.0),
    }
}
