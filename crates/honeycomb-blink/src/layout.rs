//! Blink LayoutNG-inspired Layout Engine (Block, Inline, Flexbox, Grid, Positioned, Hit-Testing).

use crate::css::{
    AlignItems, ComputedStyle, Display, FlexDirection, FloatMode, GridTrack, JustifyContent,
    Length, Position, TextAlign, TextTransform,
};
use crate::dom::{Document, NodeId, NodeKind};
use honeycomb_skia::{SkFont, SkImage, SkRect};
use std::collections::HashMap;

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
    images: &HashMap<String, SkImage>,
    viewport_w: f32,
    viewport_h: f32,
) -> LayoutBox {
    let start = doc.find_first_tag("body").or_else(|| doc.find_first_tag("html")).unwrap_or(0);
    let root_cb = SkRect::from_xywh(0.0, 0.0, viewport_w, viewport_h);
    layout_node(doc, styles, images, start, 0.0, 0.0, viewport_w, Some(viewport_h), root_cb, viewport_w, viewport_h)
}

/// Resolves a CSS height Length per CSS2.1 §10.5: percentage heights against an auto-height
/// (indefinite) containing block compute to `None` (`auto`), while explicit `px`/`vh` lengths always resolve.
fn resolve_height_len(len: &Length, definite_ref_h: Option<f32>) -> Option<f32> {
    match len {
        Length::Auto => None,
        Length::Px(v) => Some(*v),
        Length::Percent(p) => definite_ref_h.map(|r| r * (*p / 100.0)),
        Length::Calc {
            expr,
            font_size,
            vw,
            vh,
        } => definite_ref_h.map(|r| crate::css::eval_math_expr_with_ref(expr, *font_size, *vw, *vh, r)),
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_node(
    doc: &Document,
    styles: &[ComputedStyle],
    images: &HashMap<String, SkImage>,
    node_id: NodeId,
    origin_x: f32,
    origin_y: f32,
    avail_w: f32,
    definite_avail_h: Option<f32>,
    cb: SkRect,
    vw: f32,
    vh: f32,
) -> LayoutBox {
    let st = &styles[node_id];
    let is_abs = matches!(st.position, Position::Absolute | Position::Fixed);
    let ref_w = if is_abs { cb.width } else { avail_w };
    let pad_t = st.padding_pct[0].map(|p| ref_w * p / 100.0).unwrap_or(st.padding[0]);
    let pad_r = st.padding_pct[1].map(|p| ref_w * p / 100.0).unwrap_or(st.padding[1]);
    let pad_b = st.padding_pct[2].map(|p| ref_w * p / 100.0).unwrap_or(st.padding[2]);
    let pad_l = st.padding_pct[3].map(|p| ref_w * p / 100.0).unwrap_or(st.padding[3]);
    let bw_l = st.border_width[3];
    let bw_r = st.border_width[1];
    let bw_t = st.border_width[0];
    let bw_b = st.border_width[2];
    let horiz_extra = pad_l + pad_r + bw_l + bw_r;
    let vert_extra = pad_t + pad_b + bw_t + bw_b;

    let definite_ref_h = if st.position == Position::Fixed {
        Some(vh)
    } else if is_abs {
        if cb.height > 0.0 { Some(cb.height) } else { None }
    } else {
        definite_avail_h
    };
    let ref_h_fallback = definite_ref_h.unwrap_or(vh);

    let is_img = doc.nodes[node_id].tag() == Some("img");
    let mut box_w = match st.width.resolve(ref_w) {
        Some(w) => {
            if st.box_sizing_border_box { w } else { w + horiz_extra }
        }
        None => {
            if is_img {
                let attr_w = doc.nodes[node_id]
                    .attr("width")
                    .and_then(|s| s.parse::<f32>().ok());
                let src = doc.nodes[node_id].attr("src").unwrap_or("");
                let img_w = images.get(src).map(|im| im.width as f32);
                attr_w.or(img_w).unwrap_or(0.0).min(ref_w) + horiz_extra
            } else if is_abs && st.left != Length::Auto && st.right != Length::Auto {
                let l = st.left.resolve(cb.width).unwrap_or(0.0);
                let r = st.right.resolve(cb.width).unwrap_or(0.0);
                (cb.width - l - r).max(0.0)
            } else if matches!(st.display, Display::Inline | Display::InlineBlock) {
                estimate_intrinsic_width(doc, styles, images, node_id, avail_w) + horiz_extra
            } else {
                (ref_w - st.margin[3] - st.margin[1]).max(0.0)
            }
        }
    };
    if let Some(min_w) = st.min_width.resolve(ref_w) {
        box_w = box_w.max(min_w);
    }
    if let Some(max_w) = st.max_width.resolve(ref_w) {
        box_w = box_w.min(max_w);
    }

    let mut box_x = origin_x + st.margin[3];
    if st.margin_left_auto && st.margin_right_auto && box_w < avail_w {
        box_x = origin_x + (avail_w - box_w) * 0.5;
    } else if st.margin_left_auto && box_w < avail_w {
        box_x = origin_x + (avail_w - box_w) - st.margin[1];
    }
    let mut box_y = origin_y + st.margin[0];

    if matches!(st.position, Position::Relative) {
        if let Some(l) = st.left.resolve(cb.width) { box_x += l; }
        if let Some(t) = st.top.resolve(cb.height) { box_y += t; }
    } else if is_abs {
        let base_cb = if st.position == Position::Fixed {
            SkRect::from_xywh(0.0, 0.0, vw, vh)
        } else {
            cb
        };
        let resolved_l = st.left.resolve(base_cb.width);
        let resolved_r = st.right.resolve(base_cb.width);
        if let (Some(l), Some(r)) = (resolved_l, resolved_r) {
            box_x = base_cb.x + l;
            if st.width == Length::Auto {
                box_w = (base_cb.width - l - r).max(0.0);
            }
        } else if let Some(l) = resolved_l {
            box_x = base_cb.x + l;
        } else if let Some(r) = resolved_r {
            box_x = base_cb.right() - r - box_w;
        } else {
            box_x = base_cb.x;
        }
        if let Some(t) = st.top.resolve(base_cb.height) {
            box_y = base_cb.y + t;
        } else {
            box_y = base_cb.y;
        }
    }

    let content_x = box_x + bw_l + pad_l;
    let content_y = box_y + bw_t + pad_t;
    let content_w = (box_w - horiz_extra).max(0.0);

    // Pre-resolve explicit height per CSS2.1 §10.5 (percent height on indefinite parent is auto)
    let explicit_h = resolve_height_len(&st.height, definite_ref_h)
        .map(|h| {
            if st.box_sizing_border_box { h.max(vert_extra) } else { h + vert_extra }
        })
        .or_else(|| {
            st.aspect_ratio.and_then(|ar| {
                if ar > 0.0 && box_w > 0.0 {
                    Some((box_w / ar).max(vert_extra))
                } else {
                    None
                }
            })
        });
    let inner_definite_h = explicit_h.map(|h| (h - vert_extra).max(0.0));
    let child_cb = if st.position != Position::Static {
        SkRect::from_xywh(
            box_x,
            box_y,
            box_w,
            explicit_h.unwrap_or(0.0),
        )
    } else {
        cb
    };

    let mut children = Vec::new();
    let mut text_lines = Vec::new();
    let mut content_h = 0.0f32;

    match &doc.nodes[node_id].kind {
        NodeKind::Text(t) => {
            if st.white_space_pre {
                let mut trimmed = t.to_string();
                match st.text_transform {
                    TextTransform::Uppercase => trimmed = trimmed.to_uppercase(),
                    TextTransform::Lowercase => trimmed = trimmed.to_lowercase(),
                    TextTransform::None => {}
                }
                if !trimmed.trim().is_empty() {
                    let font = SkFont::new(st.font_size)
                        .with_bold(st.font_bold)
                        .with_monospace(st.font_monospace);
                    text_lines = wrap_text_pre(&trimmed, content_x, content_y, content_w.max(1.0), font, st.line_height, st.text_align);
                    content_h = text_lines.len() as f32 * st.line_height;
                    let max_line_w = text_lines.iter().map(|l| l.width).fold(0.0f32, f32::max);
                    if st.width == Length::Auto && st.display == Display::Inline {
                        box_w = max_line_w + horiz_extra;
                    }
                }
            } else {
                let mut trimmed = collapse_ws(t);
                match st.text_transform {
                    TextTransform::Uppercase => trimmed = trimmed.to_uppercase(),
                    TextTransform::Lowercase => trimmed = trimmed.to_lowercase(),
                    TextTransform::None => {}
                }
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
        }
        NodeKind::Element { tag, .. } => {
            if tag == "img" {
                let src = doc.nodes[node_id].attr("src").unwrap_or("");
                let attr_w = doc.nodes[node_id].attr("width").and_then(|s| s.parse::<f32>().ok());
                let attr_h = doc.nodes[node_id].attr("height").and_then(|s| s.parse::<f32>().ok());
                let (iw, ih) = if let Some(img) = images.get(src) {
                    (img.width as f32, img.height as f32)
                } else {
                    (attr_w.unwrap_or(0.0), attr_h.unwrap_or(0.0))
                };
                if iw > 0.0 && ih > 0.0 {
                    let css_w = st.width.resolve(ref_w);
                    let css_h = resolve_height_len(&st.height, definite_ref_h);
                    let mut target_w = css_w
                        .or(attr_w)
                        .unwrap_or_else(|| iw.min(content_w.max(iw)));
                    if let Some(mw) = st.max_width.resolve(ref_w) {
                        target_w = target_w.min(mw);
                    }
                    let target_h = if let Some(ch) = css_h {
                        ch
                    } else if css_w.is_some() || st.max_width != Length::Auto {
                        target_w * (ih / iw)
                    } else {
                        attr_h.unwrap_or_else(|| target_w * (ih / iw))
                    };
                    box_w = target_w + horiz_extra;
                    content_h = target_h;
                }
            } else if tag == "svg" {
                let attr_w = doc.nodes[node_id].attr("width").and_then(|s| s.trim_end_matches("px").parse::<f32>().ok());
                let attr_h = doc.nodes[node_id].attr("height").and_then(|s| s.trim_end_matches("px").parse::<f32>().ok());
                let target_w = st.width.resolve(ref_w).or(attr_w).unwrap_or(24.0);
                let target_h = resolve_height_len(&st.height, definite_ref_h).or(attr_h).unwrap_or(target_w);
                box_w = target_w + horiz_extra;
                content_h = target_h;
            } else if tag == "canvas" {
                let attr_w = doc.nodes[node_id].attr("width").and_then(|s| s.parse::<f32>().ok());
                let attr_h = doc.nodes[node_id].attr("height").and_then(|s| s.parse::<f32>().ok());
                let target_w = st.width.resolve(ref_w).or(attr_w).unwrap_or(300.0);
                let target_h = resolve_height_len(&st.height, definite_ref_h).or(attr_h).unwrap_or(150.0);
                box_w = target_w + horiz_extra;
                content_h = target_h;
            } else if tag == "input" {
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
                            doc, styles, images, &visible_children, st,
                            content_x, content_y, content_w, inner_definite_h, child_cb, vw, vh, &mut children,
                        );
                    }
                    Display::Grid if !st.grid_cols.is_empty() || !st.grid_template_areas.is_empty() => {
                        content_h = layout_grid(
                            doc, styles, images, &visible_children, st,
                            content_x, content_y, content_w, inner_definite_h, child_cb, vw, vh, &mut children,
                        );
                    }
                    _ => {
                        content_h = layout_flow(
                            doc, styles, images, &visible_children, st,
                            content_x, content_y, content_w, inner_definite_h, child_cb, vw, vh, &mut children,
                        );
                    }
                }
            }
        }
        _ => {}
    }

    let mut box_h = explicit_h.unwrap_or(content_h + vert_extra);
    if let Some(min_h) = resolve_height_len(&st.min_height, definite_ref_h) {
        box_h = box_h.max(min_h);
    }
    if let Some(max_h) = resolve_height_len(&st.max_height, definite_ref_h) {
        box_h = box_h.min(max_h);
    }
    let _ = ref_h_fallback;

    // Bottom-anchored absolute positioning once height is known
    let mut final_box = LayoutBox {
        node_id,
        rect: SkRect::from_xywh(box_x, box_y, box_w, box_h),
        content_rect: SkRect::from_xywh(content_x, content_y, content_w, (box_h - vert_extra).max(0.0)),
        text_lines,
        children,
    };
    if is_abs && st.top == Length::Auto && st.bottom != Length::Auto {
        let base_cb = if st.position == Position::Fixed {
            SkRect::from_xywh(0.0, 0.0, vw, vh)
        } else {
            cb
        };
        if let Some(b) = st.bottom.resolve(base_cb.height) {
            let target_y = base_cb.bottom() - b - box_h;
            let dy = target_y - final_box.rect.y;
            if dy.abs() > 0.5 {
                offset_layout_box(&mut final_box, 0.0, dy);
            }
        }
    }
    final_box
}

#[allow(clippy::too_many_arguments)]
fn layout_flow(
    doc: &Document,
    styles: &[ComputedStyle],
    images: &HashMap<String, SkImage>,
    kids: &[NodeId],
    parent_style: &ComputedStyle,
    cx: f32,
    cy: f32,
    cw: f32,
    definite_h: Option<f32>,
    cb: SkRect,
    vw: f32,
    vh: f32,
    out: &mut Vec<LayoutBox>,
) -> f32 {
    // True inline formatting context for paragraphs/headings with mixed text + inline spans (`code`, `strong`, `a`, `br`).
    if let Some(h) = try_layout_inline_paragraph(doc, styles, kids, parent_style, cx, cy, cw, out) {
        return h;
    }

    let mut cur_y = cy;
    let mut inline_x = cx;
    let mut row_h = 0.0f32;
    let mut row_start_idx = out.len();
    // Active CSS2.1 floats: (occupied_width_including_margin, bottom_y)
    let mut right_float: Option<(f32, f32)> = None;
    let mut left_float: Option<(f32, f32)> = None;
    let mut max_float_bottom = cy;

    for &cid in kids {
        if doc.nodes[cid].tag() == Some("br") {
            align_inline_row(&mut out[row_start_idx..], cx, cw, parent_style.text_align);
            cur_y += row_h.max(parent_style.line_height);
            inline_x = cx;
            row_h = 0.0;
            row_start_idx = out.len();
            continue;
        }
        let cst = &styles[cid];
        let is_abs = matches!(cst.position, Position::Absolute | Position::Fixed);
        let is_float = !is_abs && cst.float_mode != FloatMode::None;

        if cst.clear_float && !is_abs {
            if let Some((_, rb)) = right_float {
                cur_y = cur_y.max(rb);
                right_float = None;
            }
            if let Some((_, lb)) = left_float {
                cur_y = cur_y.max(lb);
                left_float = None;
            }
        }
        if let Some((_, rb)) = right_float {
            if cur_y >= rb {
                right_float = None;
            }
        }
        if let Some((_, lb)) = left_float {
            if cur_y >= lb {
                left_float = None;
            }
        }

        if is_float {
            if row_h > 0.0 {
                align_inline_row(&mut out[row_start_idx..], cx, cw, parent_style.text_align);
                cur_y += row_h;
                inline_x = cx;
                row_h = 0.0;
            }
            let max_fw = (cw * 0.48).max(1.0);
            let float_avail = cst
                .width
                .resolve(cw)
                .unwrap_or_else(|| {
                    (estimate_intrinsic_width(doc, styles, images, cid, max_fw)
                        + cst.padding[1]
                        + cst.padding[3]
                        + cst.border_width[1]
                        + cst.border_width[3])
                        .min(max_fw)
                })
                .min(cw);
            let mut lb = layout_node(doc, styles, images, cid, cx, cur_y, float_avail, definite_h, cb, vw, vh);
            if lb.rect.width < cw * 0.65 {
                let fy_bottom = cur_y + lb.rect.height + cst.margin[0] + cst.margin[2];
                max_float_bottom = max_float_bottom.max(fy_bottom);
                if cst.float_mode == FloatMode::Right {
                    let target_x = cx + cw - lb.rect.width - cst.margin[1];
                    let dx = target_x - lb.rect.x;
                    if dx.abs() > 0.5 {
                        offset_layout_box(&mut lb, dx, 0.0);
                    }
                    let occ_w = lb.rect.width + cst.margin[1] + cst.margin[3].max(16.0);
                    right_float = Some((occ_w, fy_bottom));
                } else {
                    let occ_w = lb.rect.width + cst.margin[3] + cst.margin[1].max(16.0);
                    left_float = Some((occ_w, fy_bottom));
                }
                out.push(lb);
                row_start_idx = out.len();
                continue;
            } else {
                cur_y += lb.rect.height + cst.margin[0] + cst.margin[2];
                out.push(lb);
                row_start_idx = out.len();
                continue;
            }
        }

        let eff_left = cx + left_float.map(|(w, _)| w).unwrap_or(0.0);
        let eff_right_sub = right_float.map(|(w, _)| w).unwrap_or(0.0);
        let eff_w = (cw - (eff_left - cx) - eff_right_sub).max(cw * 0.35);
        if inline_x < eff_left {
            inline_x = eff_left;
        }
        let is_inline = !is_abs && matches!(cst.display, Display::Inline | Display::InlineBlock);

        if is_inline {
            if let NodeKind::Text(ref t) = doc.nodes[cid].kind {
                if t.trim().is_empty() && inline_x <= eff_left {
                    continue;
                }
            }
            let remaining = (eff_left + eff_w - inline_x).max(1.0);
            let mut lb = layout_node(doc, styles, images, cid, inline_x, cur_y, remaining, definite_h, cb, vw, vh);
            if inline_x > eff_left && inline_x + lb.rect.width > eff_left + eff_w + 1.0 {
                align_inline_row(&mut out[row_start_idx..], eff_left, eff_w, parent_style.text_align);
                cur_y += row_h;
                inline_x = eff_left;
                row_h = 0.0;
                row_start_idx = out.len();
                lb = layout_node(doc, styles, images, cid, inline_x, cur_y, eff_w, definite_h, cb, vw, vh);
            }
            let trailing_space = match &doc.nodes[cid].kind {
                NodeKind::Text(t) if t.chars().last().map(|c| c.is_whitespace()).unwrap_or(false) => {
                    SkFont::new(cst.font_size).char_advance(' ')
                }
                _ => 0.0,
            };
            let leading_space = if inline_x > eff_left {
                match &doc.nodes[cid].kind {
                    NodeKind::Text(t) if t.chars().next().map(|c| c.is_whitespace()).unwrap_or(false) => {
                        SkFont::new(cst.font_size).char_advance(' ')
                    }
                    _ => 0.0,
                }
            } else {
                0.0
            };
            if leading_space > 0.0 {
                offset_layout_box(&mut lb, leading_space, 0.0);
                inline_x += leading_space;
            }
            inline_x += lb.rect.width + cst.margin[3] + cst.margin[1] + trailing_space;
            row_h = row_h.max(lb.rect.height + cst.margin[0] + cst.margin[2]);
            out.push(lb);
        } else {
            if row_h > 0.0 && !is_abs {
                align_inline_row(&mut out[row_start_idx..], eff_left, eff_w, parent_style.text_align);
                cur_y += row_h;
                inline_x = eff_left;
                row_h = 0.0;
            }
            let block_x = if is_abs { cx } else { eff_left };
            let block_w = if is_abs { cw } else { eff_w };
            let mut lb = layout_node(doc, styles, images, cid, block_x, cur_y, block_w, definite_h, cb, vw, vh);
            if !is_abs {
                // Honor <center> centering of narrower block children (e.g. <center><table width="85%">)
                if parent_style.text_align == TextAlign::Center
                    && !cst.margin_left_auto
                    && !cst.margin_right_auto
                    && lb.rect.width < block_w - 1.0
                    && doc.nodes[cid].tag() == Some("table")
                {
                    let dx = (block_x + (block_w - lb.rect.width) * 0.5) - lb.rect.x;
                    if dx.abs() > 0.5 {
                        offset_layout_box(&mut lb, dx, 0.0);
                    }
                }
                cur_y += lb.rect.height + cst.margin[0] + cst.margin[2];
                row_start_idx = out.len() + 1;
            }
            out.push(lb);
        }
    }
    if row_h > 0.0 {
        align_inline_row(&mut out[row_start_idx..], cx, cw, parent_style.text_align);
        cur_y += row_h;
    }
    (cur_y.max(max_float_bottom) - cy).max(0.0)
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
    images: &HashMap<String, SkImage>,
    kids: &[NodeId],
    st: &ComputedStyle,
    cx: f32,
    cy: f32,
    cw: f32,
    definite_h: Option<f32>,
    cb: SkRect,
    vw: f32,
    vh: f32,
    out: &mut Vec<LayoutBox>,
) -> f32 {
    let mut elem_kids: Vec<NodeId> = kids
        .iter()
        .copied()
        .filter(|&cid| {
            !matches!(&doc.nodes[cid].kind, NodeKind::Text(t) if t.trim().is_empty())
        })
        .collect();
    if elem_kids.is_empty() {
        return 0.0;
    }
    elem_kids.sort_by_key(|&cid| styles[cid].flex_order);

    match st.flex_direction {
        FlexDirection::Column => {
            let gap = st.row_gap.max(st.gap);
            let mut cur_y = cy;
            let mut col_boxes = Vec::with_capacity(elem_kids.len());
            for (i, &cid) in elem_kids.iter().enumerate() {
                let cst = &styles[cid];
                let item_avail_w = if cst.width == Length::Auto
                    && matches!(st.align_items, AlignItems::Center | AlignItems::FlexEnd)
                {
                    let iw = estimate_intrinsic_width(doc, styles, images, cid, cw)
                        + cst.padding[1]
                        + cst.padding[3]
                        + cst.border_width[1]
                        + cst.border_width[3];
                    if iw > 1.0 && iw < cw { iw } else { cw }
                } else {
                    cw
                };
                let mut lb = layout_node(doc, styles, images, cid, cx, cur_y, item_avail_w, definite_h, cb, vw, vh);
                if !matches!(cst.position, Position::Absolute | Position::Fixed) {
                    if lb.rect.width < cw {
                        let dx = match st.align_items {
                            AlignItems::Center => (cx + (cw - lb.rect.width) * 0.5) - lb.rect.x,
                            AlignItems::FlexEnd => (cx + cw - lb.rect.width) - lb.rect.x,
                            _ => 0.0,
                        };
                        if dx.abs() > 0.5 {
                            offset_layout_box(&mut lb, dx, 0.0);
                        }
                    }
                    cur_y += lb.rect.height + cst.margin[0] + cst.margin[2];
                    if i + 1 < elem_kids.len() {
                        cur_y += gap;
                    }
                }
                col_boxes.push(lb);
            }
            // Distribute remaining vertical space to `flex-grow` children ONLY when container height is definite
            let used_h = (cur_y - cy).max(0.0);
            let total_grow: f32 = elem_kids.iter().map(|&cid| styles[cid].flex_grow).sum();
            if let Some(target_h) = definite_h {
                if total_grow > 0.0 && target_h > used_h + 1.0 {
                    let extra = target_h - used_h;
                    let mut dy_acc = 0.0f32;
                    for (i, lb) in col_boxes.iter_mut().enumerate() {
                        if dy_acc > 0.5 {
                            offset_layout_box(lb, 0.0, dy_acc);
                        }
                        let g = styles[elem_kids[i]].flex_grow;
                        if g > 0.0 {
                            let add = extra * (g / total_grow);
                            lb.rect.height += add;
                            lb.content_rect.height += add;
                            dy_acc += add;
                        }
                    }
                    out.extend(col_boxes);
                    return target_h;
                }
            }
            out.extend(col_boxes);
            used_h
        }
        FlexDirection::Row => {
            let gap = st.col_gap.max(st.gap);
            let mut flow_kids = Vec::with_capacity(elem_kids.len());
            let mut abs_kids = Vec::new();
            for &cid in &elem_kids {
                if matches!(styles[cid].position, Position::Absolute | Position::Fixed) {
                    abs_kids.push(cid);
                } else {
                    flow_kids.push(cid);
                }
            }
            for cid in abs_kids {
                let lb = layout_node(doc, styles, images, cid, cx, cy, cw, definite_h, cb, vw, vh);
                out.push(lb);
            }
            if flow_kids.is_empty() {
                return 0.0;
            }
            let total_gaps = gap * (flow_kids.len().saturating_sub(1)) as f32;
            let total_grow: f32 = flow_kids.iter().map(|&cid| styles[cid].flex_grow).sum();
            let mut natural = Vec::with_capacity(flow_kids.len());
            let mut used_w = 0.0f32;
            for &cid in &flow_kids {
                let cst = &styles[cid];
                let w = match cst.width.resolve(cw) {
                    Some(w) => w,
                    None if cst.flex_grow > 0.0 => 0.0,
                    None => estimate_intrinsic_width(doc, styles, images, cid, cw)
                        + cst.padding[1]
                        + cst.padding[3]
                        + cst.border_width[1]
                        + cst.border_width[3],
                };
                natural.push(w);
                used_w += w + cst.margin[1] + cst.margin[3];
            }
            let avail_items_w = (cw - total_gaps).max(0.0);
            let shrink_scale = if used_w > avail_items_w && used_w > 1.0 && !st.flex_wrap {
                avail_items_w / used_w
            } else {
                1.0
            };
            let free = (avail_items_w - used_w).max(0.0);

            let mut items = Vec::with_capacity(flow_kids.len());
            let mut max_h = 0.0f32;
            for (i, &cid) in flow_kids.iter().enumerate() {
                let cst = &styles[cid];
                let item_w = if total_grow > 0.0 && cst.flex_grow > 0.0 {
                    natural[i] + free * (cst.flex_grow / total_grow)
                } else {
                    (natural[i] * shrink_scale).min(cw)
                };
                let mut lb = layout_node(doc, styles, images, cid, cx, cy, item_w.max(1.0), definite_h, cb, vw, vh);
                if cst.flex_grow > 0.0 {
                    lb.rect.width = item_w;
                }
                max_h = max_h.max(lb.rect.height + cst.margin[0] + cst.margin[2]);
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

            let row_cross_h = max_h.max(
                resolve_height_len(&st.min_height, definite_h)
                    .map(|mh| (mh - st.padding[0] - st.padding[2] - st.border_width[0] - st.border_width[2]).max(0.0))
                    .unwrap_or(0.0),
            );
            for mut lb in items {
                let dy = match st.align_items {
                    AlignItems::Center => (row_cross_h - lb.rect.height) * 0.5,
                    AlignItems::FlexEnd => row_cross_h - lb.rect.height,
                    _ => 0.0,
                };
                let dx = x - lb.rect.x;
                offset_layout_box(&mut lb, dx, dy);
                x += lb.rect.width + gap + extra_gap;
                out.push(lb);
            }
            row_cross_h
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_grid(
    doc: &Document,
    styles: &[ComputedStyle],
    images: &HashMap<String, SkImage>,
    kids: &[NodeId],
    st: &ComputedStyle,
    cx: f32,
    cy: f32,
    cw: f32,
    definite_h: Option<f32>,
    cb: SkRect,
    vw: f32,
    vh: f32,
    out: &mut Vec<LayoutBox>,
) -> f32 {
    let elem_kids: Vec<NodeId> = kids
        .iter()
        .copied()
        .filter(|&cid| matches!(doc.nodes[cid].kind, NodeKind::Element { .. }))
        .collect();
    let area_cols = st.grid_template_areas.iter().map(|r| r.len()).max().unwrap_or(0);
    let cols = st.grid_cols.len().max(area_cols).max(1);
    let mut track_defs = st.grid_cols.clone();
    while track_defs.len() < cols {
        track_defs.push(GridTrack::Fr(1.0));
    }
    let cgap = st.col_gap.max(st.gap);
    let rgap = st.row_gap.max(st.gap);
    let total_gaps = cgap * (cols.saturating_sub(1)) as f32;

    // Build named grid-template-areas rectangle lookup: name -> (col_start, col_span, row_start, row_span)
    let mut area_map: HashMap<&str, (usize, usize, usize, usize)> = HashMap::new();
    for (r_idx, row) in st.grid_template_areas.iter().enumerate() {
        for (c_idx, cell) in row.iter().enumerate() {
            if cell == "." || cell.is_empty() {
                continue;
            }
            area_map
                .entry(cell.as_str())
                .and_modify(|(c0, c1, r0, r1)| {
                    *c0 = (*c0).min(c_idx);
                    *c1 = (*c1).max(c_idx);
                    *r0 = (*r0).min(r_idx);
                    *r1 = (*r1).max(r_idx);
                })
                .or_insert((c_idx, c_idx, r_idx, r_idx));
        }
    }

    // Placed items: (row_start, row_span, col_start, col_span, cid)
    let mut placed: Vec<(usize, usize, usize, usize, NodeId)> = Vec::with_capacity(elem_kids.len());
    let mut abs_kids: Vec<NodeId> = Vec::new();
    let mut occupied: Vec<Vec<bool>> = vec![vec![false; cols]; st.grid_template_areas.len().max(1)];
    let mark_occ = |occ: &mut Vec<Vec<bool>>, r0: usize, rspan: usize, c0: usize, cspan: usize, cols: usize| {
        while occ.len() < r0 + rspan {
            occ.push(vec![false; cols]);
        }
        for r in r0..(r0 + rspan) {
            for c in c0..(c0 + cspan).min(cols) {
                occ[r][c] = true;
            }
        }
    };

    // First place explicitly named grid-area items
    let mut auto_kids: Vec<NodeId> = Vec::new();
    for &cid in &elem_kids {
        if matches!(styles[cid].position, Position::Absolute | Position::Fixed) {
            abs_kids.push(cid);
            continue;
        }
        if let Some(ref area) = styles[cid].grid_area {
            if let Some(&(c0, c1, r0, r1)) = area_map.get(area.as_str()) {
                let cspan = (c1 - c0 + 1).clamp(1, cols.saturating_sub(c0).max(1));
                let rspan = (r1 - r0 + 1).max(1);
                mark_occ(&mut occupied, r0, rspan, c0, cspan, cols);
                placed.push((r0, rspan, c0, cspan, cid));
                continue;
            }
        }
        auto_kids.push(cid);
    }

    // Auto-place remaining items into the first unoccupied slot
    let mut auto_r = 0usize;
    let mut auto_c = 0usize;
    for cid in auto_kids {
        let span = styles[cid].grid_col_span.clamp(1, cols);
        loop {
            while occupied.len() <= auto_r {
                occupied.push(vec![false; cols]);
            }
            if auto_c + span > cols {
                auto_r += 1;
                auto_c = 0;
                continue;
            }
            let fits = (auto_c..(auto_c + span)).all(|c| !occupied[auto_r][c]);
            if fits {
                mark_occ(&mut occupied, auto_r, 1, auto_c, span, cols);
                placed.push((auto_r, 1, auto_c, span, cid));
                auto_c += span;
                if auto_c >= cols {
                    auto_r += 1;
                    auto_c = 0;
                }
                break;
            }
            auto_c += 1;
        }
    }

    for cid in abs_kids {
        let lb = layout_node(doc, styles, images, cid, cx, cy, cw, definite_h, cb, vw, vh);
        out.push(lb);
    }

    let mut fixed_widths = vec![0.0f32; cols];
    let mut total_fr = 0.0f32;
    for (ci, t) in track_defs.iter().enumerate() {
        match *t {
            GridTrack::Px(v) => fixed_widths[ci] = v,
            GridTrack::Percent(p) => fixed_widths[ci] = cw * (p / 100.0),
            GridTrack::Auto => {
                let mut auto_w = 0.0f32;
                for &(_, _, sc, sp, cid) in &placed {
                    if sc == ci && sp == 1 {
                        let cst = &styles[cid];
                        let w = cst.width.resolve(cw).unwrap_or_else(|| {
                            estimate_intrinsic_width(doc, styles, images, cid, cw)
                                + cst.padding[1]
                                + cst.padding[3]
                                + cst.border_width[1]
                                + cst.border_width[3]
                        });
                        auto_w = auto_w.max(w);
                    }
                }
                fixed_widths[ci] = auto_w.min(cw * 0.65);
            }
            GridTrack::Fr(f) => total_fr += f,
        }
    }
    let fixed_w: f32 = fixed_widths.iter().sum();
    let rem = (cw - total_gaps - fixed_w).max(0.0);
    let col_widths: Vec<f32> = track_defs
        .iter()
        .enumerate()
        .map(|(ci, t)| match *t {
            GridTrack::Px(_) | GridTrack::Percent(_) | GridTrack::Auto => fixed_widths[ci],
            GridTrack::Fr(f) => {
                if total_fr > 0.0 {
                    rem * (f / total_fr)
                } else {
                    rem / cols as f32
                }
            }
        })
        .collect();

    let mut col_xs = Vec::with_capacity(cols);
    let mut acc_x = cx;
    for &w in &col_widths {
        col_xs.push(acc_x);
        acc_x += w + cgap;
    }

    let num_rows = placed.iter().map(|&(r0, rspan, _, _, _)| r0 + rspan).max().unwrap_or(0);
    if num_rows == 0 {
        return 0.0;
    }

    // Lay out every placed item at its column width first to measure natural heights
    let mut laid_out: Vec<(usize, usize, NodeId, LayoutBox)> = Vec::with_capacity(placed.len());
    let mut row_heights = vec![0.0f32; num_rows];
    for &(r0, rspan, c0, cspan, cid) in &placed {
        let x = col_xs.get(c0).copied().unwrap_or(cx);
        let mut col_w = 0.0f32;
        for k in 0..cspan {
            col_w += col_widths.get(c0 + k).copied().unwrap_or(cw / cols as f32);
            if k + 1 < cspan {
                col_w += cgap;
            }
        }
        let lb = layout_node(doc, styles, images, cid, x, cy, col_w, definite_h, cb, vw, vh);
        if rspan == 1 {
            row_heights[r0] = row_heights[r0].max(lb.rect.height);
        }
        laid_out.push((r0, rspan, cid, lb));
    }

    // Ensure multi-row items fit within their spanned rows
    for &(r0, rspan, _, ref lb) in &laid_out {
        if rspan > 1 {
            let mut spanned_h = 0.0f32;
            for r in r0..(r0 + rspan).min(num_rows) {
                spanned_h += row_heights[r];
                if r + 1 < r0 + rspan {
                    spanned_h += rgap;
                }
            }
            if lb.rect.height > spanned_h {
                let last_r = (r0 + rspan - 1).min(num_rows - 1);
                row_heights[last_r] += lb.rect.height - spanned_h;
            }
        }
    }

    // Compute exact row Y origins (skipping gap after zero-height empty rows like empty #siteNotice)
    let mut row_ys = vec![cy; num_rows];
    let mut cur_y = cy;
    for r in 0..num_rows {
        row_ys[r] = cur_y;
        cur_y += row_heights[r];
        if row_heights[r] > 0.0 {
            cur_y += rgap;
        }
    }

    for (r0, rspan, cid, mut lb) in laid_out {
        let target_y = row_ys[r0];
        let dy = target_y - lb.rect.y;
        if dy.abs() > 0.5 {
            offset_layout_box(&mut lb, 0.0, dy);
        }
        let mut cell_h = 0.0f32;
        for r in r0..(r0 + rspan).min(num_rows) {
            cell_h += row_heights[r];
            if r + 1 < r0 + rspan && row_heights[r] > 0.0 {
                cell_h += rgap;
            }
        }
        let extra = cell_h - lb.rect.height;
        if extra > 1.0
            && styles[cid].display == Display::Flex
            && styles[cid].flex_direction == FlexDirection::Column
        {
            let total_grow: f32 = lb
                .children
                .iter()
                .map(|c| styles[c.node_id].flex_grow)
                .sum();
            if total_grow > 0.0 {
                let mut dy_acc = 0.0f32;
                for child in &mut lb.children {
                    if dy_acc > 0.5 {
                        offset_layout_box(child, 0.0, dy_acc);
                    }
                    let g = styles[child.node_id].flex_grow;
                    if g > 0.0 {
                        let add = extra * (g / total_grow);
                        child.rect.height += add;
                        child.content_rect.height += add;
                        dy_acc += add;
                    }
                }
            }
            lb.rect.height = cell_h;
            lb.content_rect.height += extra;
        }
        out.push(lb);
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

fn visible_text_content(doc: &Document, styles: &[ComputedStyle], node_id: NodeId, out: &mut String) {
    if styles[node_id].display == Display::None || styles[node_id].clip_hidden {
        return;
    }
    match &doc.nodes[node_id].kind {
        NodeKind::Text(t) => out.push_str(t),
        NodeKind::Element { .. } | NodeKind::Document => {
            for &c in &doc.nodes[node_id].children {
                visible_text_content(doc, styles, c, out);
            }
        }
        _ => {}
    }
}

fn estimate_intrinsic_width(
    doc: &Document,
    styles: &[ComputedStyle],
    images: &HashMap<String, SkImage>,
    node_id: NodeId,
    max_w: f32,
) -> f32 {
    let st = &styles[node_id];
    if st.display == Display::None || st.clip_hidden {
        return 0.0;
    }
    let font = SkFont::new(st.font_size)
        .with_bold(st.font_bold)
        .with_monospace(st.font_monospace);
    let measure = |raw: &str| -> f32 {
        let mut s = collapse_ws(raw);
        match st.text_transform {
            TextTransform::Uppercase => s = s.to_uppercase(),
            TextTransform::Lowercase => s = s.to_lowercase(),
            TextTransform::None => {}
        }
        if s.is_empty() { 0.0 } else { (font.measure_text(&s).ceil() + 8.0).min(max_w) }
    };
    match &doc.nodes[node_id].kind {
        NodeKind::Text(t) => measure(t),
        NodeKind::Element { tag, .. } if tag == "input" => 200.0,
        NodeKind::Element { tag, .. } if tag == "svg" => {
            let attr_w = doc.nodes[node_id].attr("width").and_then(|s| s.trim_end_matches("px").parse::<f32>().ok());
            st.width.resolve(max_w).or(attr_w).unwrap_or(24.0).min(max_w)
        }
        NodeKind::Element { tag, .. } if tag == "canvas" => {
            let attr_w = doc.nodes[node_id].attr("width").and_then(|s| s.parse::<f32>().ok());
            st.width.resolve(max_w).or(attr_w).unwrap_or(300.0).min(max_w)
        }
        NodeKind::Element { tag, .. } if tag == "img" => {
            let attr_w = doc.nodes[node_id].attr("width").and_then(|s| s.parse::<f32>().ok());
            let src = doc.nodes[node_id].attr("src").unwrap_or("");
            let img_w = images.get(src).map(|img| img.width as f32);
            st.width.resolve(max_w).or(attr_w).or(img_w).unwrap_or(0.0).min(max_w)
        }
        NodeKind::Element { .. } => {
            if st.display == Display::Flex && st.flex_direction == FlexDirection::Row {
                let kids: Vec<NodeId> = doc.nodes[node_id]
                    .children
                    .iter()
                    .copied()
                    .filter(|&c| {
                        styles[c].display != Display::None
                            && !styles[c].clip_hidden
                            && !matches!(&doc.nodes[c].kind, NodeKind::Text(t) if t.trim().is_empty())
                            && !matches!(doc.nodes[c].kind, NodeKind::Comment(_))
                    })
                    .collect();
                let gap = st.col_gap.max(st.gap);
                let mut sum = 0.0f32;
                for (i, &c) in kids.iter().enumerate() {
                    let cst = &styles[c];
                    let cw = cst.width.resolve(max_w).unwrap_or_else(|| {
                        estimate_intrinsic_width(doc, styles, images, c, max_w)
                            + cst.padding[1]
                            + cst.padding[3]
                            + cst.border_width[1]
                            + cst.border_width[3]
                    });
                    sum += cw + cst.margin[1] + cst.margin[3];
                    if i + 1 < kids.len() {
                        sum += gap;
                    }
                }
                sum.min(max_w)
            } else {
                let mut text = String::new();
                visible_text_content(doc, styles, node_id, &mut text);
                let mut best = measure(&text);
                for &c in &doc.nodes[node_id].children {
                    let cst = &styles[c];
                    if cst.display == Display::None
                        || cst.clip_hidden
                        || matches!(cst.position, Position::Absolute | Position::Fixed)
                    {
                        continue;
                    }
                    let cw = cst.width.resolve(max_w).unwrap_or_else(|| {
                        estimate_intrinsic_width(doc, styles, images, c, max_w)
                            + cst.padding[1]
                            + cst.padding[3]
                            + cst.border_width[1]
                            + cst.border_width[3]
                    });
                    best = best.max(cw + cst.margin[1] + cst.margin[3]);
                }
                best.min(max_w)
            }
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

fn wrap_text_pre(
    text: &str,
    x: f32,
    y: f32,
    max_w: f32,
    font: SkFont,
    line_height: f32,
    align: TextAlign,
) -> Vec<TextLine> {
    let mut lines = Vec::new();
    let mut cur_y = y;
    for raw_line in text.split('\n') {
        if raw_line.is_empty() {
            cur_y += line_height;
            continue;
        }
        let lw = font.measure_text(raw_line);
        if lw <= max_w {
            let lx = align_x(x, max_w, lw, align);
            lines.push(TextLine {
                text: raw_line.to_string(),
                x: lx,
                y: cur_y,
                width: lw,
            });
            cur_y += line_height;
        } else {
            let sub = wrap_text(raw_line, x, cur_y, max_w, font, line_height, align);
            cur_y += sub.len() as f32 * line_height;
            lines.extend(sub);
        }
    }
    lines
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

fn is_plain_inline_tree(doc: &Document, styles: &[ComputedStyle], nid: NodeId) -> bool {
    let st = &styles[nid];
    if st.display == Display::None || st.clip_hidden {
        return true;
    }
    if matches!(st.position, Position::Absolute | Position::Fixed) {
        return false;
    }
    match &doc.nodes[nid].kind {
        NodeKind::Text(_) | NodeKind::Comment(_) => true,
        NodeKind::Element { tag, .. } => {
            if tag == "br" {
                return true;
            }
            if matches!(tag.as_str(), "img" | "svg" | "canvas" | "input" | "button" | "hr") {
                return false;
            }
            if st.display != Display::Inline {
                return false;
            }
            if st.background_color.a > 0
                || st.background_gradient.is_some()
                || st.mask_image.is_some()
                || st.border_width.iter().any(|&w| w > 0.0)
                || st.padding.iter().any(|&p| p > 0.0)
                || st.width != Length::Auto
            {
                return false;
            }
            doc.nodes[nid]
                .children
                .iter()
                .all(|&c| is_plain_inline_tree(doc, styles, c))
        }
        NodeKind::Document => false,
    }
}

enum InlineAtom {
    Br,
    Word {
        node_id: NodeId,
        text: String,
        leading_space: bool,
        font: SkFont,
        line_height: f32,
    },
}

fn collect_inline_atoms(
    doc: &Document,
    styles: &[ComputedStyle],
    nid: NodeId,
    atoms: &mut Vec<InlineAtom>,
    pending_space: &mut bool,
) {
    let st = &styles[nid];
    if st.display == Display::None || st.clip_hidden {
        return;
    }
    match &doc.nodes[nid].kind {
        NodeKind::Text(raw) => {
            if raw.is_empty() {
                return;
            }
            let starts_ws = raw.chars().next().map(|c| c.is_whitespace()).unwrap_or(false);
            let ends_ws = raw.chars().last().map(|c| c.is_whitespace()).unwrap_or(false);
            if starts_ws {
                *pending_space = true;
            }
            let font = SkFont::new(st.font_size)
                .with_bold(st.font_bold)
                .with_monospace(st.font_monospace);
            let mut had_word = false;
            for word in raw.split_whitespace() {
                let mut w = word.to_string();
                match st.text_transform {
                    TextTransform::Uppercase => w = w.to_uppercase(),
                    TextTransform::Lowercase => w = w.to_lowercase(),
                    TextTransform::None => {}
                }
                atoms.push(InlineAtom::Word {
                    node_id: nid,
                    text: w,
                    leading_space: had_word || *pending_space,
                    font,
                    line_height: st.line_height,
                });
                had_word = true;
                *pending_space = false;
            }
            if ends_ws {
                *pending_space = true;
            }
        }
        NodeKind::Element { tag, .. } if tag == "br" => {
            atoms.push(InlineAtom::Br);
            *pending_space = false;
        }
        NodeKind::Element { .. } => {
            for &c in &doc.nodes[nid].children {
                collect_inline_atoms(doc, styles, c, atoms, pending_space);
            }
        }
        _ => {}
    }
}

/// Flows mixed inline text + formatting elements (`<code>`, `<strong>`, `<a>`, `<span>`, `<br>`)
/// along a shared word-wrapping line cursor so words never collide or break into separate columns.
#[allow(clippy::too_many_arguments)]
fn try_layout_inline_paragraph(
    doc: &Document,
    styles: &[ComputedStyle],
    kids: &[NodeId],
    parent_style: &ComputedStyle,
    cx: f32,
    cy: f32,
    cw: f32,
    out: &mut Vec<LayoutBox>,
) -> Option<f32> {
    if kids.len() < 2 {
        return None;
    }
    let has_inline_elem = kids.iter().any(|&c| {
        matches!(doc.nodes[c].kind, NodeKind::Element { .. })
            && doc.nodes[c].tag() != Some("br")
    });
    if !has_inline_elem {
        return None;
    }
    if !kids.iter().all(|&c| is_plain_inline_tree(doc, styles, c)) {
        return None;
    }

    let mut atoms = Vec::new();
    let mut pending_space = false;
    for &cid in kids {
        collect_inline_atoms(doc, styles, cid, &mut atoms, &mut pending_space);
    }
    if atoms.is_empty() {
        return Some(0.0);
    }

    // Group adjacent words of the same node on the same visual line into coalesced TextLine runs.
    struct Seg {
        node_id: NodeId,
        text: String,
        x: f32,
        y: f32,
        width: f32,
        line_h: f32,
    }
    let mut visual_lines: Vec<(Vec<Seg>, f32, f32)> = Vec::new(); // (segs, line_w, line_h)
    let mut cur_segs: Vec<Seg> = Vec::new();
    let mut line_x = 0.0f32;
    let mut line_h = parent_style.line_height;
    let mut cur_y = cy;

    let flush_line = |visual_lines: &mut Vec<(Vec<Seg>, f32, f32)>,
                      cur_segs: &mut Vec<Seg>,
                      line_x: &mut f32,
                      line_h: &mut f32,
                      cur_y: &mut f32,
                      default_lh: f32| {
        if !cur_segs.is_empty() {
            visual_lines.push((std::mem::take(cur_segs), *line_x, *line_h));
            *cur_y += *line_h;
        } else {
            *cur_y += default_lh;
        }
        *line_x = 0.0;
        *line_h = default_lh;
    };

    for atom in atoms {
        match atom {
            InlineAtom::Br => {
                flush_line(
                    &mut visual_lines,
                    &mut cur_segs,
                    &mut line_x,
                    &mut line_h,
                    &mut cur_y,
                    parent_style.line_height,
                );
            }
            InlineAtom::Word {
                node_id,
                text,
                leading_space,
                font,
                line_height,
            } => {
                let space_w = if leading_space && !cur_segs.is_empty() {
                    font.char_advance(' ')
                } else {
                    0.0
                };
                let ww = font.measure_text(&text);
                if !cur_segs.is_empty() && line_x + space_w + ww > cw + 0.5 {
                    flush_line(
                        &mut visual_lines,
                        &mut cur_segs,
                        &mut line_x,
                        &mut line_h,
                        &mut cur_y,
                        parent_style.line_height,
                    );
                }
                let eff_space = if leading_space && !cur_segs.is_empty() {
                    font.char_advance(' ')
                } else {
                    0.0
                };
                if let Some(last) = cur_segs.last_mut() {
                    if last.node_id == node_id {
                        if leading_space {
                            last.text.push(' ');
                        }
                        last.text.push_str(&text);
                        last.width = font.measure_text(&last.text);
                        line_x = last.x + last.width;
                        line_h = line_h.max(line_height);
                        continue;
                    }
                }
                let sx = line_x + eff_space;
                cur_segs.push(Seg {
                    node_id,
                    text,
                    x: sx,
                    y: cur_y,
                    width: ww,
                    line_h: line_height,
                });
                line_x = sx + ww;
                line_h = line_h.max(line_height);
            }
        }
    }
    if !cur_segs.is_empty() {
        visual_lines.push((cur_segs, line_x, line_h));
        cur_y += line_h;
    }

    // Apply horizontal alignment per visual line and emit LayoutBoxes per text node so colors/fonts/click hit-testing all work.
    for (segs, total_w, _lh) in visual_lines {
        let base_x = align_x(cx, cw, total_w, parent_style.text_align);
        for seg in segs {
            let abs_x = base_x + seg.x;
            let r = SkRect::from_xywh(abs_x, seg.y, seg.width, seg.line_h);
            out.push(LayoutBox {
                node_id: seg.node_id,
                rect: r,
                content_rect: r,
                text_lines: vec![TextLine {
                    text: seg.text,
                    x: abs_x,
                    y: seg.y,
                    width: seg.width,
                }],
                children: Vec::new(),
            });
        }
    }

    Some((cur_y - cy).max(0.0))
}
