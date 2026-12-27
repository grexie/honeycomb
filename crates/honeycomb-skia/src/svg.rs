//! Zero-dependency SVG 1.1/2 vector parser & hardware-antialiased rasterizer for `honeycomb-skia`.
//!
//! Supports `<svg viewBox>`, `<style>` class rules, `<defs><linearGradient>`, `<g>`, `<rect>`,
//! `<circle>`, `<ellipse>`, `<line>`, `<polyline>`, `<polygon>`, full `<path d="...">`
//! (`M/m L/l H/h V/v C/c S/s Q/q T/t A/a Z/z`), `currentColor`, `url(#grad)`, `opacity`,
//! `stroke-linecap`, `stroke-linejoin`, and CSS `rotate`. Uses macOS CoreGraphics `CGPath`
//! for subpixel-antialiased Retina output on macOS and pure-Rust `SkCanvas` on WASI/Linux.

use crate::canvas::{SkImage, SkSurface};
use crate::color::{SkColor, SkPoint, SkRRect, SkRect};
use crate::paint::{GradientStop, SkPaint, SkShader};
use crate::path::SkPath;
use std::collections::HashMap;

/// Returns `true` if `bytes` looks like an SVG XML document.
pub fn is_svg_bytes(bytes: &[u8]) -> bool {
    let prefix = std::str::from_utf8(&bytes[..bytes.len().min(512)]).unwrap_or("");
    let trimmed = prefix.trim_start_matches('\u{feff}').trim_start();
    trimmed.starts_with("<svg")
        || (trimmed.starts_with("<?xml") && prefix.contains("<svg"))
        || (trimmed.starts_with("<!--") && prefix.contains("<svg"))
}

/// Rasterizes an SVG XML string into an [`SkImage`] of size `out_w × out_h` pixels.
/// `current_color` substitutes `currentColor`; `rotate_deg` rotates around the center.
pub fn rasterize_svg(
    svg_xml: &str,
    out_w: u32,
    out_h: u32,
    current_color: SkColor,
    rotate_deg: f32,
) -> Result<SkImage, String> {
    let nodes = parse_xml_nodes(svg_xml);
    let svg_root = nodes
        .iter()
        .find(|n| n.tag == "svg")
        .ok_or_else(|| "missing <svg> root".to_string())?;

    let (vb_x, vb_y, vb_w, vb_h) = parse_viewbox(svg_root);
    let target_w = if out_w > 0 {
        out_w
    } else {
        (vb_w.ceil().max(16.0) as u32).clamp(16, 1024)
    };
    let target_h = if out_h > 0 {
        out_h
    } else {
        (vb_h.ceil().max(16.0) as u32).clamp(16, 1024)
    };

    let mut class_styles: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut gradients: HashMap<String, SvgLinearGrad> = HashMap::new();
    collect_defs(svg_root, &mut class_styles, &mut gradients);

    let mut cmds = Vec::new();
    let root_state = SvgState::default_with_color(current_color);
    let root_state = apply_node_state(svg_root, &root_state, &class_styles, &gradients, current_color);
    for child in &svg_root.children {
        collect_draw_cmds(child, &root_state, &class_styles, &gradients, current_color, &mut cmds);
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(rgba) =
            macos_cg::rasterize_cmds_cg(target_w, target_h, vb_x, vb_y, vb_w, vb_h, rotate_deg, &cmds)
        {
            return Ok(SkImage {
                width: target_w,
                height: target_h,
                rgba,
            });
        }
    }

    // Portable pure-Rust Skia fallback (used on WASI / Linux)
    let mut surface = SkSurface::new(target_w, target_h);
    surface.pixels.fill(0);
    let sx = target_w as f32 / vb_w.max(1e-3);
    let sy = target_h as f32 / vb_h.max(1e-3);
    let scale = sx.min(sy);
    let ox = (target_w as f32 - vb_w * scale) * 0.5 - vb_x * scale;
    let oy = (target_h as f32 - vb_h * scale) * 0.5 - vb_y * scale;
    {
        let mut canvas = surface.canvas();
        for cmd in &cmds {
            draw_cmd_software(&mut canvas, cmd, scale, ox, oy);
        }
    }
    Ok(SkImage {
        width: target_w,
        height: target_h,
        rgba: surface.pixels,
    })
}

/// Applies a solid tint color using the alpha channel of `mask_img` (for CSS `mask: url(...)`).
pub fn tint_mask_image(mask_img: &SkImage, tint: SkColor) -> SkImage {
    let mut out = vec![0u8; mask_img.rgba.len()];
    for i in (0..mask_img.rgba.len()).step_by(4) {
        let ma = mask_img.rgba[i + 3];
        let a = ((ma as u32 * tint.a as u32) / 255) as u8;
        out[i] = tint.r;
        out[i + 1] = tint.g;
        out[i + 2] = tint.b;
        out[i + 3] = a;
    }
    SkImage {
        width: mask_img.width,
        height: mask_img.height,
        rgba: out,
    }
}

// ---------------------------------------------------------------------------
// Minimal XML parser for SVG trees
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct XmlNode {
    tag: String,
    attrs: HashMap<String, String>,
    text: String,
    children: Vec<XmlNode>,
}

impl XmlNode {
    fn attr(&self, k: &str) -> Option<&str> {
        self.attrs.get(k).map(|s| s.as_str())
    }
}

fn parse_xml_nodes(src: &str) -> Vec<XmlNode> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<XmlNode> = vec![XmlNode {
        tag: "__root".into(),
        attrs: HashMap::new(),
        text: String::new(),
        children: Vec::new(),
    }];

    while i < bytes.len() {
        if bytes[i] == b'<' {
            if src[i..].starts_with("<!--") {
                if let Some(end) = src[i + 4..].find("-->") {
                    i += 4 + end + 3;
                    continue;
                } else {
                    break;
                }
            }
            if src[i..].starts_with("<?") {
                if let Some(end) = src[i + 2..].find("?>") {
                    i += 2 + end + 2;
                    continue;
                } else {
                    break;
                }
            }
            if src[i..].starts_with("<!") {
                if let Some(end) = src[i + 2..].find('>') {
                    i += 2 + end + 1;
                    continue;
                } else {
                    break;
                }
            }
            if src[i..].starts_with("</") {
                if let Some(end) = src[i + 2..].find('>') {
                    let close_tag = src[i + 2..i + 2 + end].trim().to_ascii_lowercase();
                    if stack.len() > 1 {
                        if let Some(pos) = stack.iter().rposition(|n| n.tag == close_tag) {
                            if pos > 0 {
                                while stack.len() > pos {
                                    let done = stack.pop().unwrap();
                                    stack.last_mut().unwrap().children.push(done);
                                }
                            }
                        }
                    }
                    i += 2 + end + 1;
                    continue;
                } else {
                    break;
                }
            }
            // Opening tag
            i += 1;
            let tag_start = i;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'>'
                && bytes[i] != b'/'
            {
                i += 1;
            }
            let tag = src[tag_start..i].to_ascii_lowercase();
            let mut attrs = HashMap::new();
            let mut self_closing = false;

            while i < bytes.len() {
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i >= bytes.len() {
                    break;
                }
                if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'>' {
                    self_closing = true;
                    i += 2;
                    break;
                }
                if bytes[i] == b'>' {
                    i += 1;
                    break;
                }
                let k_start = i;
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && bytes[i] != b'='
                    && bytes[i] != b'>'
                    && bytes[i] != b'/'
                {
                    i += 1;
                }
                let key = src[k_start..i].to_ascii_lowercase();
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let mut val = String::new();
                if i < bytes.len() && bytes[i] == b'=' {
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                        let q = bytes[i];
                        i += 1;
                        let v_start = i;
                        while i < bytes.len() && bytes[i] != q {
                            i += 1;
                        }
                        val = src[v_start..i].to_string();
                        if i < bytes.len() {
                            i += 1;
                        }
                    } else {
                        let v_start = i;
                        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>'
                        {
                            i += 1;
                        }
                        val = src[v_start..i].to_string();
                    }
                }
                if !key.is_empty() {
                    attrs.insert(key, val);
                }
            }

            let node = XmlNode {
                tag,
                attrs,
                text: String::new(),
                children: Vec::new(),
            };
            if self_closing {
                stack.last_mut().unwrap().children.push(node);
            } else {
                stack.push(node);
            }
        } else {
            let t_start = i;
            while i < bytes.len() && bytes[i] != b'<' {
                i += 1;
            }
            if let Some(top) = stack.last_mut() {
                top.text.push_str(&src[t_start..i]);
            }
        }
    }

    while stack.len() > 1 {
        let done = stack.pop().unwrap();
        stack.last_mut().unwrap().children.push(done);
    }
    stack.pop().map(|r| r.children).unwrap_or_default()
}

fn parse_viewbox(svg: &XmlNode) -> (f32, f32, f32, f32) {
    if let Some(vb) = svg.attr("viewbox") {
        let nums: Vec<f32> = vb
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<f32>().ok())
            .collect();
        if nums.len() == 4 && nums[2] > 0.0 && nums[3] > 0.0 {
            return (nums[0], nums[1], nums[2], nums[3]);
        }
    }
    let w = svg
        .attr("width")
        .and_then(|s| s.trim_end_matches("px").parse::<f32>().ok())
        .unwrap_or(64.0);
    let h = svg
        .attr("height")
        .and_then(|s| s.trim_end_matches("px").parse::<f32>().ok())
        .unwrap_or(64.0);
    (0.0, 0.0, w.max(1.0), h.max(1.0))
}

#[derive(Debug, Clone)]
struct SvgLinearGrad {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    object_bbox: bool,
    stops: Vec<(f32, SkColor)>,
}

fn collect_defs(
    node: &XmlNode,
    class_styles: &mut HashMap<String, HashMap<String, String>>,
    gradients: &mut HashMap<String, SvgLinearGrad>,
) {
    if node.tag == "style" {
        parse_svg_css(&node.text, class_styles);
    } else if node.tag == "lineargradient" {
        if let Some(id) = node.attr("id") {
            let object_bbox = node.attr("gradientunits") != Some("userSpaceOnUse");
            let x1 = parse_grad_coord(node.attr("x1"), 0.0);
            let y1 = parse_grad_coord(node.attr("y1"), 0.0);
            let x2 = parse_grad_coord(node.attr("x2"), 1.0);
            let y2 = parse_grad_coord(node.attr("y2"), 0.0);
            let mut stops = Vec::new();
            for c in &node.children {
                if c.tag == "stop" {
                    let off = parse_grad_coord(c.attr("offset"), 0.0).clamp(0.0, 1.0);
                    let mut sc = c.attr("stop-color").unwrap_or("#000");
                    let mut so = c
                        .attr("stop-opacity")
                        .and_then(|s| s.parse::<f32>().ok())
                        .unwrap_or(1.0);
                    if let Some(st) = c.attr("style") {
                        for decl in st.split(';') {
                            if let Some((k, v)) = decl.split_once(':') {
                                match k.trim() {
                                    "stop-color" => sc = v.trim(),
                                    "stop-opacity" => {
                                        so = v.trim().parse::<f32>().unwrap_or(so);
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    if let Some(col) = parse_svg_color(sc, SkColor::BLACK) {
                        stops.push((off, col.mul_alpha(so)));
                    }
                }
            }
            if !stops.is_empty() {
                gradients.insert(
                    id.to_string(),
                    SvgLinearGrad {
                        x1,
                        y1,
                        x2,
                        y2,
                        object_bbox,
                        stops,
                    },
                );
            }
        }
    }
    for ch in &node.children {
        collect_defs(ch, class_styles, gradients);
    }
}

fn parse_grad_coord(raw: Option<&str>, default: f32) -> f32 {
    let Some(s) = raw.map(str::trim) else {
        return default;
    };
    if let Some(p) = s.strip_suffix('%') {
        p.parse::<f32>().unwrap_or(default * 100.0) / 100.0
    } else {
        s.parse::<f32>().unwrap_or(default)
    }
}

fn parse_svg_css(css: &str, out: &mut HashMap<String, HashMap<String, String>>) {
    let mut s = css;
    while let Some(open) = s.find('{') {
        let sel_part = s[..open].trim();
        let rest = &s[open + 1..];
        let Some(close) = rest.find('}') else { break };
        let body = &rest[..close];
        let mut decls = HashMap::new();
        for item in body.split(';') {
            if let Some((k, v)) = item.split_once(':') {
                let k = k.trim().to_ascii_lowercase();
                let v = v.trim().to_string();
                if !k.is_empty() && !v.is_empty() {
                    decls.insert(k, v);
                }
            }
        }
        for sel in sel_part.split(',') {
            let sel = sel.trim();
            if let Some(cls) = sel.strip_prefix('.') {
                out.entry(cls.to_string()).or_default().extend(decls.clone());
            }
        }
        s = &rest[close + 1..];
    }
}

// ---------------------------------------------------------------------------
// SVG Paint State & Vector Commands
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum SvgPaint {
    None,
    Color(SkColor),
    LinearGrad(SvgLinearGrad),
}

#[derive(Debug, Clone)]
struct SvgState {
    fill: SvgPaint,
    fill_opacity: f32,
    stroke: SvgPaint,
    stroke_width: f32,
    stroke_opacity: f32,
    stroke_linecap: u8,  // 0=butt, 1=round, 2=square
    stroke_linejoin: u8, // 0=miter, 1=round, 2=bevel
    opacity: f32,
    evenodd: bool,
}

impl SvgState {
    fn default_with_color(cur: SkColor) -> Self {
        Self {
            fill: SvgPaint::Color(cur),
            fill_opacity: 1.0,
            stroke: SvgPaint::None,
            stroke_width: 1.0,
            stroke_opacity: 1.0,
            stroke_linecap: 0,
            stroke_linejoin: 0,
            opacity: 1.0,
            evenodd: false,
        }
    }
}

#[derive(Debug, Clone)]
enum PathOp {
    MoveTo(f32, f32),
    LineTo(f32, f32),
    CubicTo(f32, f32, f32, f32, f32, f32),
    QuadTo(f32, f32, f32, f32),
    Close,
}

#[derive(Debug, Clone)]
enum SvgShape {
    Rect { x: f32, y: f32, w: f32, h: f32, rx: f32, ry: f32 },
    Circle { cx: f32, cy: f32, r: f32 },
    Ellipse { cx: f32, cy: f32, rx: f32, ry: f32 },
    Line { x1: f32, y1: f32, x2: f32, y2: f32 },
    Path(Vec<PathOp>),
}

#[derive(Debug, Clone)]
struct SvgDrawCmd {
    shape: SvgShape,
    state: SvgState,
}

fn apply_node_state(
    node: &XmlNode,
    parent: &SvgState,
    class_styles: &HashMap<String, HashMap<String, String>>,
    gradients: &HashMap<String, SvgLinearGrad>,
    current_color: SkColor,
) -> SvgState {
    let mut st = parent.clone();
    // Apply class rules first, then direct attributes, then inline style="..."
    let mut props: Vec<(String, String)> = Vec::new();
    if let Some(cls) = node.attr("class") {
        for c in cls.split_whitespace() {
            if let Some(map) = class_styles.get(c) {
                for (k, v) in map {
                    props.push((k.clone(), v.clone()));
                }
            }
        }
    }
    for key in [
        "fill",
        "fill-opacity",
        "fill-rule",
        "stroke",
        "stroke-width",
        "stroke-opacity",
        "stroke-linecap",
        "stroke-linejoin",
        "opacity",
    ] {
        if let Some(v) = node.attr(key) {
            props.push((key.to_string(), v.to_string()));
        }
    }
    if let Some(inline) = node.attr("style") {
        for item in inline.split(';') {
            if let Some((k, v)) = item.split_once(':') {
                props.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
            }
        }
    }

    for (k, v) in props {
        let vl = v.trim();
        match k.as_str() {
            "fill" => st.fill = parse_svg_paint(vl, gradients, current_color),
            "fill-opacity" => {
                if let Ok(f) = vl.parse::<f32>() {
                    st.fill_opacity = f.clamp(0.0, 1.0);
                }
            }
            "fill-rule" => st.evenodd = vl.eq_ignore_ascii_case("evenodd"),
            "stroke" => st.stroke = parse_svg_paint(vl, gradients, current_color),
            "stroke-width" => {
                if let Ok(f) = vl.trim_end_matches("px").parse::<f32>() {
                    st.stroke_width = f.max(0.0);
                }
            }
            "stroke-opacity" => {
                if let Ok(f) = vl.parse::<f32>() {
                    st.stroke_opacity = f.clamp(0.0, 1.0);
                }
            }
            "stroke-linecap" => {
                st.stroke_linecap = match vl {
                    "round" => 1,
                    "square" => 2,
                    _ => 0,
                };
            }
            "stroke-linejoin" => {
                st.stroke_linejoin = match vl {
                    "round" => 1,
                    "bevel" => 2,
                    _ => 0,
                };
            }
            "opacity" => {
                if let Ok(f) = vl.parse::<f32>() {
                    st.opacity = (st.opacity * f.clamp(0.0, 1.0)).clamp(0.0, 1.0);
                }
            }
            _ => {}
        }
    }
    st
}

fn parse_svg_paint(
    raw: &str,
    gradients: &HashMap<String, SvgLinearGrad>,
    current_color: SkColor,
) -> SvgPaint {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("transparent") {
        return SvgPaint::None;
    }
    if let Some(inner) = s.strip_prefix("url(").and_then(|x| x.strip_suffix(')')) {
        let id = inner.trim().trim_matches(|c| c == '"' || c == '\'' || c == '#');
        if let Some(g) = gradients.get(id) {
            return SvgPaint::LinearGrad(g.clone());
        }
    }
    if let Some(c) = parse_svg_color(s, current_color) {
        return SvgPaint::Color(c);
    }
    SvgPaint::None
}

fn parse_svg_color(raw: &str, current_color: SkColor) -> Option<SkColor> {
    let s = raw.trim().to_ascii_lowercase();
    if s == "currentcolor" {
        return Some(current_color);
    }
    if let Some(hex) = s.strip_prefix('#') {
        return match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some(SkColor::rgb(r, g, b))
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(SkColor::rgb(r, g, b))
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
                Some(SkColor::rgba(r, g, b, a))
            }
            _ => None,
        };
    }
    if let Some(inner) = s
        .strip_prefix("rgba(")
        .or_else(|| s.strip_prefix("rgb("))
        .and_then(|x| x.strip_suffix(')'))
    {
        let p: Vec<&str> = inner
            .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
            .filter(|x| !x.is_empty())
            .collect();
        if p.len() >= 3 {
            let r = p[0].parse::<f32>().ok()?.clamp(0.0, 255.0) as u8;
            let g = p[1].parse::<f32>().ok()?.clamp(0.0, 255.0) as u8;
            let b = p[2].parse::<f32>().ok()?.clamp(0.0, 255.0) as u8;
            let a = p
                .get(3)
                .and_then(|x| x.parse::<f32>().ok())
                .map(|af| if af <= 1.0 { (af * 255.0).round() as u8 } else { af as u8 })
                .unwrap_or(255);
            return Some(SkColor::rgba(r, g, b, a));
        }
    }
    match s.as_str() {
        "black" => Some(SkColor::BLACK),
        "white" => Some(SkColor::WHITE),
        "red" => Some(SkColor::rgb(255, 0, 0)),
        "green" => Some(SkColor::rgb(0, 128, 0)),
        "blue" => Some(SkColor::rgb(0, 0, 255)),
        "none" | "transparent" => None,
        _ => None,
    }
}

fn f32_attr(node: &XmlNode, k: &str, default: f32) -> f32 {
    node.attr(k)
        .and_then(|s| s.trim().trim_end_matches("px").parse::<f32>().ok())
        .unwrap_or(default)
}

fn collect_draw_cmds(
    node: &XmlNode,
    parent: &SvgState,
    class_styles: &HashMap<String, HashMap<String, String>>,
    gradients: &HashMap<String, SvgLinearGrad>,
    current_color: SkColor,
    out: &mut Vec<SvgDrawCmd>,
) {
    if matches!(node.tag.as_str(), "defs" | "style" | "title" | "desc" | "metadata") {
        return;
    }
    let st = apply_node_state(node, parent, class_styles, gradients, current_color);
    match node.tag.as_str() {
        "rect" => {
            let x = f32_attr(node, "x", 0.0);
            let y = f32_attr(node, "y", 0.0);
            let w = f32_attr(node, "width", 0.0);
            let h = f32_attr(node, "height", 0.0);
            let rx = f32_attr(node, "rx", f32_attr(node, "ry", 0.0));
            let ry = f32_attr(node, "ry", rx);
            if w > 0.0 && h > 0.0 {
                out.push(SvgDrawCmd {
                    shape: SvgShape::Rect { x, y, w, h, rx, ry },
                    state: st,
                });
            }
        }
        "circle" => {
            let cx = f32_attr(node, "cx", 0.0);
            let cy = f32_attr(node, "cy", 0.0);
            let r = f32_attr(node, "r", 0.0);
            if r > 0.0 {
                out.push(SvgDrawCmd {
                    shape: SvgShape::Circle { cx, cy, r },
                    state: st,
                });
            }
        }
        "ellipse" => {
            let cx = f32_attr(node, "cx", 0.0);
            let cy = f32_attr(node, "cy", 0.0);
            let rx = f32_attr(node, "rx", 0.0);
            let ry = f32_attr(node, "ry", 0.0);
            if rx > 0.0 && ry > 0.0 {
                out.push(SvgDrawCmd {
                    shape: SvgShape::Ellipse { cx, cy, rx, ry },
                    state: st,
                });
            }
        }
        "line" => {
            out.push(SvgDrawCmd {
                shape: SvgShape::Line {
                    x1: f32_attr(node, "x1", 0.0),
                    y1: f32_attr(node, "y1", 0.0),
                    x2: f32_attr(node, "x2", 0.0),
                    y2: f32_attr(node, "y2", 0.0),
                },
                state: st,
            });
        }
        "polyline" | "polygon" => {
            if let Some(pts_str) = node.attr("points") {
                let nums = parse_number_list(pts_str);
                let mut ops = Vec::new();
                for pair in nums.chunks_exact(2) {
                    if ops.is_empty() {
                        ops.push(PathOp::MoveTo(pair[0], pair[1]));
                    } else {
                        ops.push(PathOp::LineTo(pair[0], pair[1]));
                    }
                }
                if node.tag == "polygon" && !ops.is_empty() {
                    ops.push(PathOp::Close);
                }
                if !ops.is_empty() {
                    out.push(SvgDrawCmd {
                        shape: SvgShape::Path(ops),
                        state: st,
                    });
                }
            }
        }
        "path" => {
            if let Some(d) = node.attr("d") {
                let ops = parse_svg_path_data(d);
                if !ops.is_empty() {
                    out.push(SvgDrawCmd {
                        shape: SvgShape::Path(ops),
                        state: st,
                    });
                }
            }
        }
        _ => {
            for ch in &node.children {
                collect_draw_cmds(ch, &st, class_styles, gradients, current_color, out);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Complete SVG Path `d="..."` Parser (M/L/H/V/C/S/Q/T/A/Z)
// ---------------------------------------------------------------------------

struct PathScanner<'a> {
    bytes: &'a [u8],
    i: usize,
}

impl<'a> PathScanner<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            bytes: s.as_bytes(),
            i: 0,
        }
    }

    fn skip_sep(&mut self) {
        while self.i < self.bytes.len()
            && (self.bytes[self.i].is_ascii_whitespace() || self.bytes[self.i] == b',')
        {
            self.i += 1;
        }
    }

    fn peek_cmd(&mut self) -> Option<char> {
        self.skip_sep();
        let b = *self.bytes.get(self.i)?;
        if b.is_ascii_alphabetic() {
            Some(b as char)
        } else {
            None
        }
    }

    fn next_number(&mut self) -> Option<f32> {
        self.skip_sep();
        let start = self.i;
        if self.i >= self.bytes.len() {
            return None;
        }
        if matches!(self.bytes[self.i], b'+' | b'-') {
            self.i += 1;
        }
        let mut saw_digit = false;
        while self.i < self.bytes.len() && self.bytes[self.i].is_ascii_digit() {
            saw_digit = true;
            self.i += 1;
        }
        if self.i < self.bytes.len() && self.bytes[self.i] == b'.' {
            self.i += 1;
            while self.i < self.bytes.len() && self.bytes[self.i].is_ascii_digit() {
                saw_digit = true;
                self.i += 1;
            }
        }
        if !saw_digit {
            self.i = start;
            return None;
        }
        if self.i < self.bytes.len() && matches!(self.bytes[self.i], b'e' | b'E') {
            let exp_save = self.i;
            self.i += 1;
            if self.i < self.bytes.len() && matches!(self.bytes[self.i], b'+' | b'-') {
                self.i += 1;
            }
            let mut exp_digits = false;
            while self.i < self.bytes.len() && self.bytes[self.i].is_ascii_digit() {
                exp_digits = true;
                self.i += 1;
            }
            if !exp_digits {
                self.i = exp_save;
            }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.i]).ok()?;
        s.parse::<f32>().ok()
    }

    fn next_flag(&mut self) -> Option<bool> {
        self.skip_sep();
        match *self.bytes.get(self.i)? {
            b'0' => {
                self.i += 1;
                Some(false)
            }
            b'1' => {
                self.i += 1;
                Some(true)
            }
            _ => None,
        }
    }
}

fn parse_number_list(s: &str) -> Vec<f32> {
    let mut sc = PathScanner::new(s);
    let mut out = Vec::new();
    while let Some(v) = sc.next_number() {
        out.push(v);
    }
    out
}

fn parse_svg_path_data(d: &str) -> Vec<PathOp> {
    let mut sc = PathScanner::new(d);
    let mut ops = Vec::new();
    let mut cx = 0.0f32;
    let mut cy = 0.0f32;
    let mut sx = 0.0f32;
    let mut sy = 0.0f32;
    let mut last_cp: Option<(f32, f32)> = None;
    let mut last_cmd = '\0';
    let mut cmd = '\0';

    while sc.i < sc.bytes.len() {
        if let Some(c) = sc.peek_cmd() {
            cmd = c;
            sc.i += 1;
        } else if cmd == '\0' {
            break;
        } else {
            // Implicit repeated command (`M` repeats as `L`, `m` repeats as `l`)
            if cmd == 'M' {
                cmd = 'L';
            } else if cmd == 'm' {
                cmd = 'l';
            }
        }

        match cmd {
            'M' | 'm' => {
                let (Some(x), Some(y)) = (sc.next_number(), sc.next_number()) else { break };
                if cmd == 'm' {
                    cx += x;
                    cy += y;
                } else {
                    cx = x;
                    cy = y;
                }
                sx = cx;
                sy = cy;
                ops.push(PathOp::MoveTo(cx, cy));
                last_cp = None;
            }
            'L' | 'l' => {
                let (Some(x), Some(y)) = (sc.next_number(), sc.next_number()) else { break };
                if cmd == 'l' {
                    cx += x;
                    cy += y;
                } else {
                    cx = x;
                    cy = y;
                }
                ops.push(PathOp::LineTo(cx, cy));
                last_cp = None;
            }
            'H' | 'h' => {
                let Some(x) = sc.next_number() else { break };
                if cmd == 'h' { cx += x; } else { cx = x; }
                ops.push(PathOp::LineTo(cx, cy));
                last_cp = None;
            }
            'V' | 'v' => {
                let Some(y) = sc.next_number() else { break };
                if cmd == 'v' { cy += y; } else { cy = y; }
                ops.push(PathOp::LineTo(cx, cy));
                last_cp = None;
            }
            'C' | 'c' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                    sc.next_number(),
                    sc.next_number(),
                    sc.next_number(),
                    sc.next_number(),
                    sc.next_number(),
                    sc.next_number(),
                ) else { break };
                let (ax1, ay1, ax2, ay2, ax, ay) = if cmd == 'c' {
                    (cx + x1, cy + y1, cx + x2, cy + y2, cx + x, cy + y)
                } else {
                    (x1, y1, x2, y2, x, y)
                };
                ops.push(PathOp::CubicTo(ax1, ay1, ax2, ay2, ax, ay));
                last_cp = Some((ax2, ay2));
                cx = ax;
                cy = ay;
            }
            'S' | 's' => {
                let (Some(x2), Some(y2), Some(x), Some(y)) = (
                    sc.next_number(),
                    sc.next_number(),
                    sc.next_number(),
                    sc.next_number(),
                ) else { break };
                let (ax1, ay1) = if matches!(last_cmd, 'C' | 'c' | 'S' | 's') {
                    if let Some((px, py)) = last_cp {
                        (2.0 * cx - px, 2.0 * cy - py)
                    } else {
                        (cx, cy)
                    }
                } else {
                    (cx, cy)
                };
                let (ax2, ay2, ax, ay) = if cmd == 's' {
                    (cx + x2, cy + y2, cx + x, cy + y)
                } else {
                    (x2, y2, x, y)
                };
                ops.push(PathOp::CubicTo(ax1, ay1, ax2, ay2, ax, ay));
                last_cp = Some((ax2, ay2));
                cx = ax;
                cy = ay;
            }
            'Q' | 'q' => {
                let (Some(x1), Some(y1), Some(x), Some(y)) = (
                    sc.next_number(),
                    sc.next_number(),
                    sc.next_number(),
                    sc.next_number(),
                ) else { break };
                let (ax1, ay1, ax, ay) = if cmd == 'q' {
                    (cx + x1, cy + y1, cx + x, cy + y)
                } else {
                    (x1, y1, x, y)
                };
                ops.push(PathOp::QuadTo(ax1, ay1, ax, ay));
                last_cp = Some((ax1, ay1));
                cx = ax;
                cy = ay;
            }
            'T' | 't' => {
                let (Some(x), Some(y)) = (sc.next_number(), sc.next_number()) else { break };
                let (ax1, ay1) = if matches!(last_cmd, 'Q' | 'q' | 'T' | 't') {
                    if let Some((px, py)) = last_cp {
                        (2.0 * cx - px, 2.0 * cy - py)
                    } else {
                        (cx, cy)
                    }
                } else {
                    (cx, cy)
                };
                let (ax, ay) = if cmd == 't' { (cx + x, cy + y) } else { (x, y) };
                ops.push(PathOp::QuadTo(ax1, ay1, ax, ay));
                last_cp = Some((ax1, ay1));
                cx = ax;
                cy = ay;
            }
            'A' | 'a' => {
                let (Some(rx), Some(ry), Some(rot), Some(large), Some(sweep), Some(x), Some(y)) = (
                    sc.next_number(),
                    sc.next_number(),
                    sc.next_number(),
                    sc.next_flag(),
                    sc.next_flag(),
                    sc.next_number(),
                    sc.next_number(),
                ) else { break };
                let (ax, ay) = if cmd == 'a' { (cx + x, cy + y) } else { (x, y) };
                arc_to_cubics(cx, cy, rx, ry, rot, large, sweep, ax, ay, &mut ops);
                cx = ax;
                cy = ay;
                last_cp = None;
            }
            'Z' | 'z' => {
                ops.push(PathOp::Close);
                cx = sx;
                cy = sy;
                last_cp = None;
                cmd = '\0';
            }
            _ => break,
        }
        last_cmd = cmd;
    }
    ops
}

fn arc_to_cubics(
    x1: f32,
    y1: f32,
    mut rx: f32,
    mut ry: f32,
    x_rot_deg: f32,
    large_arc: bool,
    sweep: bool,
    x2: f32,
    y2: f32,
    ops: &mut Vec<PathOp>,
) {
    rx = rx.abs();
    ry = ry.abs();
    if rx < 1e-4 || ry < 1e-4 || ((x1 - x2).abs() < 1e-4 && (y1 - y2).abs() < 1e-4) {
        ops.push(PathOp::LineTo(x2, y2));
        return;
    }
    let phi = x_rot_deg.to_radians();
    let (sin_p, cos_p) = phi.sin_cos();
    let dx2 = (x1 - x2) * 0.5;
    let dy2 = (y1 - y2) * 0.5;
    let x1p = cos_p * dx2 + sin_p * dy2;
    let y1p = -sin_p * dx2 + cos_p * dy2;
    let lam = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lam > 1.0 {
        let s = lam.sqrt();
        rx *= s;
        ry *= s;
    }
    let num = (rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p).max(0.0);
    let den = (rx * rx * y1p * y1p + ry * ry * x1p * x1p).max(1e-9);
    let sign = if large_arc == sweep { -1.0 } else { 1.0 };
    let coef = sign * (num / den).sqrt();
    let cxp = coef * (rx * y1p / ry);
    let cyp = coef * -(ry * x1p / rx);
    let cx = cos_p * cxp - sin_p * cyp + (x1 + x2) * 0.5;
    let cy = sin_p * cxp + cos_p * cyp + (y1 + y2) * 0.5;

    let ang = |ux: f32, uy: f32, vx: f32, vy: f32| -> f32 {
        let dot = ux * vx + uy * vy;
        let len = ((ux * ux + uy * uy) * (vx * vx + vy * vy)).sqrt().max(1e-9);
        let a = (dot / len).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 { -a } else { a }
    };
    let theta1 = ang(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
    let mut dtheta = ang(
        (x1p - cxp) / rx,
        (y1p - cyp) / ry,
        (-x1p - cxp) / rx,
        (-y1p - cyp) / ry,
    );
    if !sweep && dtheta > 0.0 {
        dtheta -= std::f32::consts::TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += std::f32::consts::TAU;
    }
    let segs = ((dtheta.abs() / (std::f32::consts::FRAC_PI_2)).ceil() as usize).max(1);
    let dt = dtheta / segs as f32;
    let alpha = (4.0 / 3.0) * (dt * 0.25).tan();
    for s in 0..segs {
        let t1 = theta1 + s as f32 * dt;
        let t2 = t1 + dt;
        let (s1, c1) = t1.sin_cos();
        let (s2, c2) = t2.sin_cos();
        let map = |ex: f32, ey: f32| -> (f32, f32) {
            (
                cx + cos_p * rx * ex - sin_p * ry * ey,
                cy + sin_p * rx * ex + cos_p * ry * ey,
            )
        };
        let (cp1x, cp1y) = map(c1 - alpha * s1, s1 + alpha * c1);
        let (cp2x, cp2y) = map(c2 + alpha * s2, s2 - alpha * c2);
        let (ex, ey) = map(c2, s2);
        ops.push(PathOp::CubicTo(cp1x, cp1y, cp2x, cp2y, ex, ey));
    }
}

// ---------------------------------------------------------------------------
// Portable pure-Rust software fallback rasterizer (WASI / Linux)
// ---------------------------------------------------------------------------

fn draw_cmd_software(
    canvas: &mut crate::canvas::SkCanvas<'_>,
    cmd: &SvgDrawCmd,
    scale: f32,
    ox: f32,
    oy: f32,
) {
    let st = &cmd.state;
    let make_paint = |p: &SvgPaint, is_stroke: bool, alpha_mul: f32| -> Option<SkPaint> {
        let a = st.opacity * alpha_mul;
        match p {
            SvgPaint::None => None,
            SvgPaint::Color(c) => {
                let c = c.mul_alpha(a);
                Some(if is_stroke {
                    SkPaint::stroke(c, (st.stroke_width * scale).max(1.0))
                } else {
                    SkPaint::fill(c)
                })
            }
            SvgPaint::LinearGrad(g) => {
                let stops: Vec<GradientStop> = g
                    .stops
                    .iter()
                    .map(|(off, c)| GradientStop {
                        offset: *off,
                        color: c.mul_alpha(a),
                    })
                    .collect();
                let shader = SkShader::LinearGradient {
                    start: SkPoint::new(ox + g.x1 * 64.0 * scale, oy + g.y1 * 64.0 * scale),
                    end: SkPoint::new(ox + g.x2 * 64.0 * scale, oy + g.y2 * 64.0 * scale),
                    stops,
                };
                let mut paint = if is_stroke {
                    SkPaint::stroke(SkColor::WHITE, (st.stroke_width * scale).max(1.0))
                } else {
                    SkPaint::fill(SkColor::WHITE)
                };
                paint = paint.with_shader(shader);
                Some(paint)
            }
        }
    };

    match &cmd.shape {
        SvgShape::Rect { x, y, w, h, rx, ry } => {
            let rr = SkRRect::from_rect_xy(
                SkRect::from_xywh(ox + x * scale, oy + y * scale, w * scale, h * scale),
                rx * scale,
                ry * scale,
            );
            if let Some(p) = make_paint(&st.fill, false, st.fill_opacity) {
                canvas.draw_rrect(rr, &p);
            }
            if let Some(p) = make_paint(&st.stroke, true, st.stroke_opacity) {
                canvas.draw_rrect(rr, &p);
            }
        }
        SvgShape::Circle { cx, cy, r } => {
            if let Some(p) = make_paint(&st.fill, false, st.fill_opacity) {
                canvas.draw_circle(ox + cx * scale, oy + cy * scale, r * scale, &p);
            }
            if let Some(p) = make_paint(&st.stroke, true, st.stroke_opacity) {
                canvas.draw_circle(ox + cx * scale, oy + cy * scale, r * scale, &p);
            }
        }
        SvgShape::Line { x1, y1, x2, y2 } => {
            if let Some(p) = make_paint(&st.stroke, true, st.stroke_opacity) {
                canvas.draw_line(
                    SkPoint::new(ox + x1 * scale, oy + y1 * scale),
                    SkPoint::new(ox + x2 * scale, oy + y2 * scale),
                    &p,
                );
            }
        }
        SvgShape::Ellipse { cx, cy, rx, ry } => {
            let rr = SkRRect::from_rect_xy(
                SkRect::from_xywh(
                    ox + (cx - rx) * scale,
                    oy + (cy - ry) * scale,
                    rx * 2.0 * scale,
                    ry * 2.0 * scale,
                ),
                rx * scale,
                ry * scale,
            );
            if let Some(p) = make_paint(&st.fill, false, st.fill_opacity) {
                canvas.draw_rrect(rr, &p);
            }
            if let Some(p) = make_paint(&st.stroke, true, st.stroke_opacity) {
                canvas.draw_rrect(rr, &p);
            }
        }
        SvgShape::Path(ops) => {
            let mut path = SkPath::new();
            let (mut px, mut py) = (0.0f32, 0.0f32);
            for op in ops {
                match *op {
                    PathOp::MoveTo(x, y) => {
                        px = x;
                        py = y;
                        path.move_to(ox + x * scale, oy + y * scale);
                    }
                    PathOp::LineTo(x, y) => {
                        px = x;
                        py = y;
                        path.line_to(ox + x * scale, oy + y * scale);
                    }
                    PathOp::QuadTo(x1, y1, x, y) => {
                        for step in 1..=8 {
                            let t = step as f32 / 8.0;
                            let mt = 1.0 - t;
                            let bx = mt * mt * px + 2.0 * mt * t * x1 + t * t * x;
                            let by = mt * mt * py + 2.0 * mt * t * y1 + t * t * y;
                            path.line_to(ox + bx * scale, oy + by * scale);
                        }
                        px = x;
                        py = y;
                    }
                    PathOp::CubicTo(x1, y1, x2, y2, x, y) => {
                        for step in 1..=12 {
                            let t = step as f32 / 12.0;
                            let mt = 1.0 - t;
                            let bx = mt * mt * mt * px
                                + 3.0 * mt * mt * t * x1
                                + 3.0 * mt * t * t * x2
                                + t * t * t * x;
                            let by = mt * mt * mt * py
                                + 3.0 * mt * mt * t * y1
                                + 3.0 * mt * t * t * y2
                                + t * t * t * y;
                            path.line_to(ox + bx * scale, oy + by * scale);
                        }
                        px = x;
                        py = y;
                    }
                    PathOp::Close => {
                        path.close();
                    }
                }
            }
            if let Some(p) = make_paint(&st.fill, false, st.fill_opacity) {
                canvas.draw_path(&path, &p);
            }
            if let Some(p) = make_paint(&st.stroke, true, st.stroke_opacity) {
                canvas.draw_path(&path, &p);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Native macOS CoreGraphics CGPath Hardware-Antialiased SVG Rasterizer
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod macos_cg {
    use super::*;
    use std::ffi::c_void;

    type CGContextRef = *mut c_void;
    type CGColorSpaceRef = *mut c_void;
    type CGMutablePathRef = *mut c_void;
    type CGPathRef = *const c_void;
    type CGGradientRef = *mut c_void;
    type CGFloat = f64;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: CGFloat,
        y: CGFloat,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        x: CGFloat,
        y: CGFloat,
        w: CGFloat,
        h: CGFloat,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
        fn CGColorSpaceRelease(space: CGColorSpaceRef);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bpc: usize,
            bpr: usize,
            space: CGColorSpaceRef,
            bitmap_info: u32,
        ) -> CGContextRef;
        fn CGContextRelease(c: CGContextRef);
        fn CGContextSaveGState(c: CGContextRef);
        fn CGContextRestoreGState(c: CGContextRef);
        fn CGContextTranslateCTM(c: CGContextRef, tx: CGFloat, ty: CGFloat);
        fn CGContextScaleCTM(c: CGContextRef, sx: CGFloat, sy: CGFloat);
        fn CGContextRotateCTM(c: CGContextRef, angle: CGFloat);
        fn CGContextSetShouldAntialias(c: CGContextRef, should: bool);
        fn CGContextSetRGBFillColor(c: CGContextRef, r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat);
        fn CGContextSetRGBStrokeColor(c: CGContextRef, r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat);
        fn CGContextSetLineWidth(c: CGContextRef, width: CGFloat);
        fn CGContextSetLineCap(c: CGContextRef, cap: i32);
        fn CGContextSetLineJoin(c: CGContextRef, join: i32);
        fn CGContextAddPath(c: CGContextRef, path: CGPathRef);
        fn CGContextFillPath(c: CGContextRef);
        fn CGContextEOFillPath(c: CGContextRef);
        fn CGContextStrokePath(c: CGContextRef);
        fn CGContextClip(c: CGContextRef);
        fn CGContextEOClip(c: CGContextRef);
        fn CGGradientCreateWithColorComponents(
            space: CGColorSpaceRef,
            components: *const CGFloat,
            locations: *const CGFloat,
            count: usize,
        ) -> CGGradientRef;
        fn CGGradientRelease(g: CGGradientRef);
        fn CGContextDrawLinearGradient(
            c: CGContextRef,
            grad: CGGradientRef,
            start: CGPoint,
            end: CGPoint,
            options: u32,
        );
        fn CGPathCreateMutable() -> CGMutablePathRef;
        fn CGPathRelease(path: CGPathRef);
        fn CGPathMoveToPoint(path: CGMutablePathRef, m: *const c_void, x: CGFloat, y: CGFloat);
        fn CGPathAddLineToPoint(path: CGMutablePathRef, m: *const c_void, x: CGFloat, y: CGFloat);
        fn CGPathAddCurveToPoint(
            path: CGMutablePathRef,
            m: *const c_void,
            cp1x: CGFloat,
            cp1y: CGFloat,
            cp2x: CGFloat,
            cp2y: CGFloat,
            x: CGFloat,
            y: CGFloat,
        );
        fn CGPathAddQuadCurveToPoint(
            path: CGMutablePathRef,
            m: *const c_void,
            cpx: CGFloat,
            cpy: CGFloat,
            x: CGFloat,
            y: CGFloat,
        );
        fn CGPathAddRoundedRect(
            path: CGMutablePathRef,
            m: *const c_void,
            rect: CGRect,
            corner_w: CGFloat,
            corner_h: CGFloat,
        );
        fn CGPathAddRect(path: CGMutablePathRef, m: *const c_void, rect: CGRect);
        fn CGPathAddEllipseInRect(path: CGMutablePathRef, m: *const c_void, rect: CGRect);
        fn CGPathCloseSubpath(path: CGMutablePathRef);
        fn CGPathGetBoundingBox(path: CGPathRef) -> CGRect;
    }

    pub fn rasterize_cmds_cg(
        width: u32,
        height: u32,
        vb_x: f32,
        vb_y: f32,
        vb_w: f32,
        vb_h: f32,
        rotate_deg: f32,
        cmds: &[SvgDrawCmd],
    ) -> Option<Vec<u8>> {
        let w = width as usize;
        let h = height as usize;
        let mut pixels = vec![0u8; w * h * 4];
        unsafe {
            let cs = CGColorSpaceCreateDeviceRGB();
            // kCGImageAlphaPremultipliedLast (1) | kCGBitmapByteOrder32Big (0x4000)
            let ctx = CGBitmapContextCreate(
                pixels.as_mut_ptr() as *mut c_void,
                w,
                h,
                8,
                w * 4,
                cs,
                1 | (4 << 12),
            );
            if ctx.is_null() {
                CGColorSpaceRelease(cs);
                return None;
            }
            CGContextSetShouldAntialias(ctx, true);

            // Flip Y to SVG top-left coordinates
            CGContextTranslateCTM(ctx, 0.0, h as CGFloat);
            CGContextScaleCTM(ctx, 1.0, -1.0);

            if rotate_deg.abs() > 0.01 {
                CGContextTranslateCTM(ctx, w as CGFloat * 0.5, h as CGFloat * 0.5);
                CGContextRotateCTM(ctx, (rotate_deg as CGFloat).to_radians());
                CGContextTranslateCTM(ctx, -(w as CGFloat * 0.5), -(h as CGFloat * 0.5));
            }

            let sx = w as CGFloat / vb_w.max(1e-3) as CGFloat;
            let sy = h as CGFloat / vb_h.max(1e-3) as CGFloat;
            let scale = sx.min(sy);
            let ox = (w as CGFloat - vb_w as CGFloat * scale) * 0.5;
            let oy = (h as CGFloat - vb_h as CGFloat * scale) * 0.5;
            CGContextTranslateCTM(ctx, ox, oy);
            CGContextScaleCTM(ctx, scale, scale);
            CGContextTranslateCTM(ctx, -(vb_x as CGFloat), -(vb_y as CGFloat));

            for cmd in cmds {
                let path = build_cg_path(&cmd.shape);
                let st = &cmd.state;

                // Fill
                match &st.fill {
                    SvgPaint::None => {}
                    SvgPaint::Color(c) => {
                        let a = (c.a as f32 / 255.0) * st.fill_opacity * st.opacity;
                        CGContextSaveGState(ctx);
                        CGContextSetRGBFillColor(
                            ctx,
                            c.r as CGFloat / 255.0,
                            c.g as CGFloat / 255.0,
                            c.b as CGFloat / 255.0,
                            a as CGFloat,
                        );
                        CGContextAddPath(ctx, path as CGPathRef);
                        if st.evenodd {
                            CGContextEOFillPath(ctx);
                        } else {
                            CGContextFillPath(ctx);
                        }
                        CGContextRestoreGState(ctx);
                    }
                    SvgPaint::LinearGrad(g) => {
                        CGContextSaveGState(ctx);
                        CGContextAddPath(ctx, path as CGPathRef);
                        if st.evenodd {
                            CGContextEOClip(ctx);
                        } else {
                            CGContextClip(ctx);
                        }
                        let bb = CGPathGetBoundingBox(path as CGPathRef);
                        let (p0, p1) = if g.object_bbox {
                            (
                                CGPoint {
                                    x: bb.x + g.x1 as CGFloat * bb.w,
                                    y: bb.y + g.y1 as CGFloat * bb.h,
                                },
                                CGPoint {
                                    x: bb.x + g.x2 as CGFloat * bb.w,
                                    y: bb.y + g.y2 as CGFloat * bb.h,
                                },
                            )
                        } else {
                            (
                                CGPoint { x: g.x1 as CGFloat, y: g.y1 as CGFloat },
                                CGPoint { x: g.x2 as CGFloat, y: g.y2 as CGFloat },
                            )
                        };
                        let mut comps = Vec::with_capacity(g.stops.len() * 4);
                        let mut locs = Vec::with_capacity(g.stops.len());
                        for (off, c) in &g.stops {
                            locs.push(*off as CGFloat);
                            comps.push(c.r as CGFloat / 255.0);
                            comps.push(c.g as CGFloat / 255.0);
                            comps.push(c.b as CGFloat / 255.0);
                            comps.push(
                                ((c.a as f32 / 255.0) * st.fill_opacity * st.opacity) as CGFloat,
                            );
                        }
                        let grad = CGGradientCreateWithColorComponents(
                            cs,
                            comps.as_ptr(),
                            locs.as_ptr(),
                            locs.len(),
                        );
                        if !grad.is_null() {
                            // kCGGradientDrawsBeforeStartLocation (1) | AfterEndLocation (2)
                            CGContextDrawLinearGradient(ctx, grad, p0, p1, 3);
                            CGGradientRelease(grad);
                        }
                        CGContextRestoreGState(ctx);
                    }
                }

                // Stroke
                if st.stroke_width > 0.0 {
                    if let SvgPaint::Color(c) = &st.stroke {
                        let a = (c.a as f32 / 255.0) * st.stroke_opacity * st.opacity;
                        CGContextSaveGState(ctx);
                        CGContextSetRGBStrokeColor(
                            ctx,
                            c.r as CGFloat / 255.0,
                            c.g as CGFloat / 255.0,
                            c.b as CGFloat / 255.0,
                            a as CGFloat,
                        );
                        CGContextSetLineWidth(ctx, st.stroke_width as CGFloat);
                        CGContextSetLineCap(ctx, st.stroke_linecap as i32);
                        CGContextSetLineJoin(ctx, st.stroke_linejoin as i32);
                        CGContextAddPath(ctx, path as CGPathRef);
                        CGContextStrokePath(ctx);
                        CGContextRestoreGState(ctx);
                    }
                }

                CGPathRelease(path as CGPathRef);
            }

            CGContextRelease(ctx);
            CGColorSpaceRelease(cs);
        }

        // Unpremultiply alpha back to straight RGBA8888 for SkCanvas::blend_pixel
        for px in pixels.chunks_exact_mut(4) {
            let a = px[3];
            if a > 0 && a < 255 {
                let af = 255.0 / a as f32;
                px[0] = (px[0] as f32 * af).min(255.0) as u8;
                px[1] = (px[1] as f32 * af).min(255.0) as u8;
                px[2] = (px[2] as f32 * af).min(255.0) as u8;
            }
        }
        Some(pixels)
    }

    unsafe fn build_cg_path(shape: &SvgShape) -> CGMutablePathRef {
        let p = CGPathCreateMutable();
        match *shape {
            SvgShape::Rect { x, y, w, h, rx, ry } => {
                let r = CGRect {
                    x: x as CGFloat,
                    y: y as CGFloat,
                    w: w as CGFloat,
                    h: h as CGFloat,
                };
                let crx = rx.min(w * 0.5) as CGFloat;
                let cry = ry.min(h * 0.5) as CGFloat;
                if crx > 0.01 || cry > 0.01 {
                    CGPathAddRoundedRect(p, std::ptr::null(), r, crx, cry);
                } else {
                    CGPathAddRect(p, std::ptr::null(), r);
                }
            }
            SvgShape::Circle { cx, cy, r } => {
                CGPathAddEllipseInRect(
                    p,
                    std::ptr::null(),
                    CGRect {
                        x: (cx - r) as CGFloat,
                        y: (cy - r) as CGFloat,
                        w: (r * 2.0) as CGFloat,
                        h: (r * 2.0) as CGFloat,
                    },
                );
            }
            SvgShape::Ellipse { cx, cy, rx, ry } => {
                CGPathAddEllipseInRect(
                    p,
                    std::ptr::null(),
                    CGRect {
                        x: (cx - rx) as CGFloat,
                        y: (cy - ry) as CGFloat,
                        w: (rx * 2.0) as CGFloat,
                        h: (ry * 2.0) as CGFloat,
                    },
                );
            }
            SvgShape::Line { x1, y1, x2, y2 } => {
                CGPathMoveToPoint(p, std::ptr::null(), x1 as CGFloat, y1 as CGFloat);
                CGPathAddLineToPoint(p, std::ptr::null(), x2 as CGFloat, y2 as CGFloat);
            }
            SvgShape::Path(ref ops) => {
                for op in ops {
                    match *op {
                        PathOp::MoveTo(x, y) => {
                            CGPathMoveToPoint(p, std::ptr::null(), x as CGFloat, y as CGFloat)
                        }
                        PathOp::LineTo(x, y) => {
                            CGPathAddLineToPoint(p, std::ptr::null(), x as CGFloat, y as CGFloat)
                        }
                        PathOp::CubicTo(x1, y1, x2, y2, x, y) => CGPathAddCurveToPoint(
                            p,
                            std::ptr::null(),
                            x1 as CGFloat,
                            y1 as CGFloat,
                            x2 as CGFloat,
                            y2 as CGFloat,
                            x as CGFloat,
                            y as CGFloat,
                        ),
                        PathOp::QuadTo(x1, y1, x, y) => CGPathAddQuadCurveToPoint(
                            p,
                            std::ptr::null(),
                            x1 as CGFloat,
                            y1 as CGFloat,
                            x as CGFloat,
                            y as CGFloat,
                        ),
                        PathOp::Close => CGPathCloseSubpath(p),
                    }
                }
            }
        }
        p
    }
}
