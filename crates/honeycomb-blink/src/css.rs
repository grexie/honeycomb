//! CSS3 Parser, Cascade, Specificity, Custom Properties (`var(--x)`), `@media`, and ComputedStyle.

use crate::dom::{Document, NodeId, NodeKind};
use honeycomb_skia::{GradientStop, SkColor};
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct Declaration {
    pub property: String,
    pub value: String,
    pub important: bool,
}

#[derive(Debug, Clone)]
pub struct CssRule {
    pub selector: String,
    pub declarations: Vec<Declaration>,
    pub order: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Stylesheet {
    pub rules: Vec<CssRule>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Display {
    #[default]
    Inline,
    Block,
    InlineBlock,
    Flex,
    Grid,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Position {
    #[default]
    Static,
    Relative,
    Absolute,
    Fixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlexDirection {
    #[default]
    Row,
    Column,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JustifyContent {
    #[default]
    FlexStart,
    Center,
    FlexEnd,
    SpaceBetween,
    SpaceAround,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlignItems {
    #[default]
    Stretch,
    FlexStart,
    Center,
    FlexEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Length {
    #[default]
    Auto,
    Px(f32),
    Percent(f32),
}

impl Length {
    pub fn resolve(self, reference: f32) -> Option<f32> {
        match self {
            Length::Auto => None,
            Length::Px(v) => Some(v),
            Length::Percent(p) => Some(reference * (p / 100.0)),
        }
    }

    pub fn resolve_or(self, reference: f32, default: f32) -> f32 {
        self.resolve(reference).unwrap_or(default)
    }
}

#[derive(Debug, Clone)]
pub struct BoxShadow {
    pub dx: f32,
    pub dy: f32,
    pub blur: f32,
    pub color: SkColor,
}

#[derive(Debug, Clone)]
pub struct LinearGradientSpec {
    pub angle_deg: f32,
    pub stops: Vec<GradientStop>,
}

#[derive(Debug, Clone)]
pub struct ComputedStyle {
    pub display: Display,
    pub position: Position,
    pub box_sizing_border_box: bool,
    pub width: Length,
    pub height: Length,
    pub min_width: Length,
    pub max_width: Length,
    pub min_height: Length,
    pub margin: [f32; 4], // top, right, bottom, left
    pub margin_left_auto: bool,
    pub margin_right_auto: bool,
    pub padding: [f32; 4],
    pub border_width: [f32; 4],
    pub border_color: SkColor,
    pub border_radius: f32,
    pub background_color: SkColor,
    pub background_gradient: Option<LinearGradientSpec>,
    pub box_shadow: Option<BoxShadow>,
    pub color: SkColor,
    pub opacity: f32,
    pub font_size: f32,
    pub font_bold: bool,
    pub font_monospace: bool,
    pub line_height: f32,
    pub text_align: TextAlign,
    pub underline: bool,
    pub flex_direction: FlexDirection,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    pub flex_grow: f32,
    pub flex_wrap: bool,
    pub gap: f32,
    pub grid_cols: Vec<GridTrack>,
    pub top: Length,
    pub left: Length,
    pub right: Length,
    pub bottom: Length,
    pub overflow_hidden: bool,
    pub cursor_pointer: bool,
    pub z_index: i32,
    pub custom_vars: HashMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GridTrack {
    Px(f32),
    Fr(f32),
}

impl Default for ComputedStyle {
    fn default() -> Self {
        Self {
            display: Display::Inline,
            position: Position::Static,
            box_sizing_border_box: false,
            width: Length::Auto,
            height: Length::Auto,
            min_width: Length::Auto,
            max_width: Length::Auto,
            min_height: Length::Auto,
            margin: [0.0; 4],
            margin_left_auto: false,
            margin_right_auto: false,
            padding: [0.0; 4],
            border_width: [0.0; 4],
            border_color: SkColor::rgb(200, 200, 200),
            border_radius: 0.0,
            background_color: SkColor::TRANSPARENT,
            background_gradient: None,
            box_shadow: None,
            color: SkColor::rgb(29, 29, 31),
            opacity: 1.0,
            font_size: 16.0,
            font_bold: false,
            font_monospace: false,
            line_height: 22.0,
            text_align: TextAlign::Left,
            underline: false,
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::FlexStart,
            align_items: AlignItems::Stretch,
            flex_grow: 0.0,
            flex_wrap: false,
            gap: 0.0,
            grid_cols: Vec::new(),
            top: Length::Auto,
            left: Length::Auto,
            right: Length::Auto,
            bottom: Length::Auto,
            overflow_hidden: false,
            cursor_pointer: false,
            z_index: 0,
            custom_vars: HashMap::new(),
        }
    }
}

/// Chromium-aligned default User-Agent stylesheet.
pub const UA_STYLESHEET: &str = r#"
html, body, div, section, article, main, header, footer, nav, aside, p, h1, h2, h3, h4, h5, h6, ul, ol, li, pre, blockquote, form, hr, table { display: block; }
head, style, script, title, meta, link { display: none; }
body { margin: 8px; background-color: #ffffff; color: #1d1d1f; font-size: 16px; }
h1 { font-size: 32px; font-weight: bold; margin: 16px 0; }
h2 { font-size: 24px; font-weight: bold; margin: 14px 0; }
h3 { font-size: 20px; font-weight: bold; margin: 12px 0; }
h4 { font-size: 16px; font-weight: bold; margin: 10px 0; }
p { margin: 10px 0; }
ul, ol { padding: 0 0 0 24px; margin: 10px 0; }
li { margin: 4px 0; }
a { color: #0066cc; text-decoration: underline; cursor: pointer; }
strong, b { font-weight: bold; }
code, pre { font-family: monospace; }
pre { background-color: #f4f4f6; padding: 12px; border-radius: 6px; margin: 10px 0; }
hr { border-width: 1px; border-color: #d2d2d7; margin: 14px 0; height: 1px; }
button { display: inline-block; padding: 8px 16px; background-color: #0071e3; color: #ffffff; border-radius: 8px; cursor: pointer; font-size: 14px; }
input { display: inline-block; padding: 8px 12px; background-color: #ffffff; color: #1d1d1f; border-width: 1px; border-color: #c7c7cc; border-radius: 6px; font-size: 14px; min-width: 180px; }
"#;

pub fn parse_stylesheet(css: &str, viewport_w: f32, viewport_h: f32, base_order: usize) -> Stylesheet {
    let cleaned = strip_css_comments(css);
    let mut rules = Vec::new();
    let mut order = base_order;
    parse_css_block(&cleaned, viewport_w, viewport_h, &mut rules, &mut order);
    Stylesheet { rules }
}

fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let b = css.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        let ch = css[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn parse_css_block(
    input: &str,
    vw: f32,
    vh: f32,
    out: &mut Vec<CssRule>,
    order: &mut usize,
) {
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let head_start = i;
        while i < bytes.len() && bytes[i] != b'{' && bytes[i] != b';' {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let header = input[head_start..i].trim();
        if bytes[i] == b';' {
            i += 1;
            continue;
        }
        // Read balanced `{ ... }`
        i += 1;
        let body_start = i;
        let mut depth = 1;
        while i < bytes.len() && depth > 0 {
            if bytes[i] == b'{' {
                depth += 1;
            } else if bytes[i] == b'}' {
                depth -= 1;
            }
            if depth > 0 {
                i += 1;
            }
        }
        let body = &input[body_start..i.min(bytes.len())];
        if i < bytes.len() {
            i += 1;
        }

        if let Some(query) = header.strip_prefix("@media") {
            if eval_media_query(query.trim(), vw, vh) {
                parse_css_block(body, vw, vh, out, order);
            }
        } else if !header.starts_with('@') && !header.is_empty() {
            let decls = parse_declarations(body);
            for sel in header.split(',') {
                let s = sel.trim();
                if !s.is_empty() {
                    *order += 1;
                    out.push(CssRule {
                        selector: s.to_string(),
                        declarations: decls.clone(),
                        order: *order,
                    });
                }
            }
        }
    }
}

fn eval_media_query(query: &str, vw: f32, _vh: f32) -> bool {
    let q = query.to_ascii_lowercase();
    if let Some(pos) = q.find("max-width:") {
        let rest = &q[pos + 10..];
        let num = rest
            .trim()
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .next()
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(f32::INFINITY);
        return vw <= num;
    }
    if let Some(pos) = q.find("min-width:") {
        let rest = &q[pos + 10..];
        let num = rest
            .trim()
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .next()
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(0.0);
        return vw >= num;
    }
    if q.contains("prefers-color-scheme: dark") {
        return false;
    }
    true
}

pub fn parse_declarations(input: &str) -> Vec<Declaration> {
    let mut out = Vec::new();
    for part in input.split(';') {
        let p = part.trim();
        if let Some(colon) = p.find(':') {
            let prop = p[..colon].trim().to_ascii_lowercase();
            let raw_val = p[colon + 1..].trim();
            let (val, important) = if let Some(stripped) = raw_val.strip_suffix("!important") {
                (stripped.trim().to_string(), true)
            } else {
                (raw_val.to_string(), false)
            };
            if !prop.is_empty() && !val.is_empty() {
                out.push(Declaration {
                    property: prop,
                    value: val,
                    important,
                });
            }
        }
    }
    out
}

fn selector_specificity(sel: &str) -> (u32, u32, u32) {
    let mut ids = 0u32;
    let mut classes = 0u32;
    let mut tags = 0u32;
    let b = sel.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'#' => {
                ids += 1;
                i += 1;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-' || b[i] == b'_') {
                    i += 1;
                }
            }
            b'.' | b':' => {
                classes += 1;
                i += 1;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-' || b[i] == b'_') {
                    i += 1;
                }
            }
            b'[' => {
                classes += 1;
                while i < b.len() && b[i] != b']' {
                    i += 1;
                }
                i += 1;
            }
            c if c.is_ascii_alphabetic() => {
                tags += 1;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-') {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    (ids, classes, tags)
}

/// Computes styles for every node in `doc` using UA + document `<style>` sheets + inline styles.
pub fn compute_styles(doc: &Document, vw: f32, vh: f32) -> Vec<ComputedStyle> {
    let mut rules = parse_stylesheet(UA_STYLESHEET, vw, vh, 0).rules;
    let mut order = rules.len() + 1;
    // Collect `<style>` elements
    for node in &doc.nodes {
        if node.tag() == Some("style") {
            let css = doc.text_content(node.id);
            let sheet = parse_stylesheet(&css, vw, vh, order);
            order += sheet.rules.len() + 1;
            rules.extend(sheet.rules);
        }
    }

    let mut styles = vec![ComputedStyle::default(); doc.nodes.len()];
    compute_node_style(doc, 0, None, &rules, vw, vh, &mut styles);
    styles
}

fn compute_node_style(
    doc: &Document,
    node_id: NodeId,
    parent_style: Option<&ComputedStyle>,
    rules: &[CssRule],
    vw: f32,
    vh: f32,
    styles: &mut [ComputedStyle],
) {
    let mut st = ComputedStyle::default();
    if let Some(p) = parent_style {
        // Inherited CSS properties
        st.color = p.color;
        st.font_size = p.font_size;
        st.font_bold = p.font_bold;
        st.font_monospace = p.font_monospace;
        st.line_height = p.line_height;
        st.text_align = p.text_align;
        st.underline = p.underline;
        st.cursor_pointer = p.cursor_pointer;
        st.custom_vars = p.custom_vars.clone();
    }

    if matches!(doc.nodes[node_id].kind, NodeKind::Element { .. }) {
        let mut matched: Vec<((u8, u32, u32, u32, usize), &Declaration)> = Vec::new();
        for rule in rules {
            if doc.matches_complex(node_id, &rule.selector) {
                let (a, b, c) = selector_specificity(&rule.selector);
                for decl in &rule.declarations {
                    let imp = if decl.important { 1 } else { 0 };
                    matched.push(((imp, a, b, c, rule.order), decl));
                }
            }
        }
        // Inline style=""
        let inline_decls = doc.nodes[node_id]
            .attr("style")
            .map(parse_declarations)
            .unwrap_or_default();
        for (idx, decl) in inline_decls.iter().enumerate() {
            let imp = if decl.important { 1 } else { 0 };
            matched.push(((imp, 1000, 0, 0, 1_000_000 + idx), decl));
        }
        matched.sort_by_key(|(k, _)| *k);

        // Pass 1: custom properties `--*`
        for (_, d) in &matched {
            if d.property.starts_with("--") {
                st.custom_vars.insert(d.property.clone(), d.value.clone());
            }
        }
        // Pass 2: standard properties (with `var(--name)` expansion)
        for (_, d) in &matched {
            if !d.property.starts_with("--") {
                let resolved = resolve_css_vars(&d.value, &st.custom_vars);
                apply_declaration(&mut st, &d.property, &resolved, vw, vh);
            }
        }
    }

    styles[node_id] = st.clone();
    for &child in &doc.nodes[node_id].children {
        compute_node_style(doc, child, Some(&st), rules, vw, vh, styles);
    }
}

fn resolve_css_vars(val: &str, vars: &HashMap<String, String>) -> String {
    if !val.contains("var(") {
        return val.to_string();
    }
    let mut out = val.to_string();
    for _ in 0..8 {
        let Some(pos) = out.find("var(") else { break };
        let Some(end_rel) = out[pos..].find(')') else { break };
        let inner = &out[pos + 4..pos + end_rel];
        let (vname, fallback) = match inner.find(',') {
            Some(c) => (inner[..c].trim(), Some(inner[c + 1..].trim())),
            None => (inner.trim(), None),
        };
        let replacement = vars
            .get(vname)
            .map(|s| s.as_str())
            .or(fallback)
            .unwrap_or("")
            .to_string();
        out.replace_range(pos..pos + end_rel + 1, &replacement);
    }
    out
}

fn apply_declaration(st: &mut ComputedStyle, prop: &str, val: &str, vw: f32, vh: f32) {
    let v = val.trim();
    match prop {
        "display" => {
            st.display = match v {
                "block" => Display::Block,
                "inline" => Display::Inline,
                "inline-block" => Display::InlineBlock,
                "flex" | "inline-flex" => Display::Flex,
                "grid" | "inline-grid" => Display::Grid,
                "none" => Display::None,
                _ => st.display,
            };
        }
        "position" => {
            st.position = match v {
                "relative" => Position::Relative,
                "absolute" => Position::Absolute,
                "fixed" => Position::Fixed,
                _ => Position::Static,
            };
        }
        "box-sizing" => st.box_sizing_border_box = v == "border-box",
        "width" => st.width = parse_length(v, st.font_size, vw, vh),
        "height" => st.height = parse_length(v, st.font_size, vw, vh),
        "min-width" => st.min_width = parse_length(v, st.font_size, vw, vh),
        "max-width" => st.max_width = parse_length(v, st.font_size, vw, vh),
        "min-height" => st.min_height = parse_length(v, st.font_size, vw, vh),
        "top" => st.top = parse_length(v, st.font_size, vw, vh),
        "left" => st.left = parse_length(v, st.font_size, vw, vh),
        "right" => st.right = parse_length(v, st.font_size, vw, vh),
        "bottom" => st.bottom = parse_length(v, st.font_size, vw, vh),
        "margin" => {
            let parts: Vec<&str> = v.split_whitespace().collect();
            let vals = parse_box_edges(&parts, st.font_size, vw, vh);
            st.margin = vals;
            if parts.len() == 2 && parts[1] == "auto" {
                st.margin_left_auto = true;
                st.margin_right_auto = true;
            } else if parts.len() == 1 && parts[0] == "auto" {
                st.margin_left_auto = true;
                st.margin_right_auto = true;
            }
        }
        "margin-top" => st.margin[0] = parse_px(v, st.font_size, vw, vh),
        "margin-right" => {
            if v == "auto" {
                st.margin_right_auto = true;
            } else {
                st.margin[1] = parse_px(v, st.font_size, vw, vh);
            }
        }
        "margin-bottom" => st.margin[2] = parse_px(v, st.font_size, vw, vh),
        "margin-left" => {
            if v == "auto" {
                st.margin_left_auto = true;
            } else {
                st.margin[3] = parse_px(v, st.font_size, vw, vh);
            }
        }
        "padding" => {
            let parts: Vec<&str> = v.split_whitespace().collect();
            st.padding = parse_box_edges(&parts, st.font_size, vw, vh);
        }
        "padding-top" => st.padding[0] = parse_px(v, st.font_size, vw, vh),
        "padding-right" => st.padding[1] = parse_px(v, st.font_size, vw, vh),
        "padding-bottom" => st.padding[2] = parse_px(v, st.font_size, vw, vh),
        "padding-left" => st.padding[3] = parse_px(v, st.font_size, vw, vh),
        "border" => {
            if v == "none" || v == "0" {
                st.border_width = [0.0; 4];
            } else {
                for tok in v.split_whitespace() {
                    if let Some(c) = parse_color(tok) {
                        st.border_color = c;
                    } else if tok.ends_with("px") || tok.chars().all(|c| c.is_ascii_digit()) {
                        let w = parse_px(tok, st.font_size, vw, vh);
                        st.border_width = [w; 4];
                    }
                }
            }
        }
        "border-width" => {
            let w = parse_px(v, st.font_size, vw, vh);
            st.border_width = [w; 4];
        }
        "border-color" => {
            if let Some(c) = parse_color(v) {
                st.border_color = c;
            }
        }
        "border-radius" => st.border_radius = parse_px(v.split_whitespace().next().unwrap_or("0"), st.font_size, vw, vh),
        "background" | "background-color" | "background-image" => {
            if v.starts_with("linear-gradient(") {
                if let Some(g) = parse_linear_gradient(v) {
                    st.background_gradient = Some(g);
                }
            } else if let Some(c) = parse_color(v) {
                st.background_color = c;
                st.background_gradient = None;
            }
        }
        "box-shadow" => {
            if v == "none" {
                st.box_shadow = None;
            } else {
                st.box_shadow = parse_box_shadow(v, st.font_size, vw, vh);
            }
        }
        "color" => {
            if let Some(c) = parse_color(v) {
                st.color = c;
            }
        }
        "opacity" => {
            if let Ok(o) = v.parse::<f32>() {
                st.opacity = o.clamp(0.0, 1.0);
            }
        }
        "font-size" => {
            let sz = parse_px(v, st.font_size, vw, vh);
            if sz > 0.0 {
                st.font_size = sz;
                st.line_height = sz * 1.38;
            }
        }
        "font-weight" => {
            st.font_bold = v == "bold"
                || v == "bolder"
                || v.parse::<u32>().map(|w| w >= 600).unwrap_or(false);
        }
        "font-family" => {
            st.font_monospace = v.to_ascii_lowercase().contains("mono")
                || v.to_ascii_lowercase().contains("courier")
                || v.to_ascii_lowercase().contains("menlo");
        }
        "line-height" => {
            if let Ok(mult) = v.parse::<f32>() {
                st.line_height = st.font_size * mult;
            } else {
                let px = parse_px(v, st.font_size, vw, vh);
                if px > 0.0 {
                    st.line_height = px;
                }
            }
        }
        "text-align" => {
            st.text_align = match v {
                "center" => TextAlign::Center,
                "right" => TextAlign::Right,
                _ => TextAlign::Left,
            };
        }
        "text-decoration" => st.underline = v.contains("underline"),
        "flex-direction" => {
            st.flex_direction = if v.starts_with("column") {
                FlexDirection::Column
            } else {
                FlexDirection::Row
            };
        }
        "justify-content" => {
            st.justify_content = match v {
                "center" => JustifyContent::Center,
                "flex-end" | "end" => JustifyContent::FlexEnd,
                "space-between" => JustifyContent::SpaceBetween,
                "space-around" => JustifyContent::SpaceAround,
                _ => JustifyContent::FlexStart,
            };
        }
        "align-items" => {
            st.align_items = match v {
                "center" => AlignItems::Center,
                "flex-start" | "start" => AlignItems::FlexStart,
                "flex-end" | "end" => AlignItems::FlexEnd,
                _ => AlignItems::Stretch,
            };
        }
        "flex-grow" | "flex" => {
            if let Some(first) = v.split_whitespace().next() {
                if let Ok(g) = first.parse::<f32>() {
                    st.flex_grow = g.max(0.0);
                }
            }
        }
        "flex-wrap" => st.flex_wrap = v == "wrap",
        "gap" | "grid-gap" => st.gap = parse_px(v.split_whitespace().next().unwrap_or("0"), st.font_size, vw, vh),
        "grid-template-columns" => st.grid_cols = parse_grid_cols(v),
        "overflow" | "overflow-x" | "overflow-y" => {
            st.overflow_hidden = v == "hidden" || v == "clip";
        }
        "cursor" => st.cursor_pointer = v == "pointer",
        "z-index" => {
            if let Ok(z) = v.parse::<i32>() {
                st.z_index = z;
            }
        }
        _ => {}
    }
}

fn parse_box_edges(parts: &[&str], font_size: f32, vw: f32, vh: f32) -> [f32; 4] {
    let p: Vec<f32> = parts
        .iter()
        .map(|s| parse_px(s, font_size, vw, vh))
        .collect();
    match p.len() {
        1 => [p[0], p[0], p[0], p[0]],
        2 => [p[0], p[1], p[0], p[1]],
        3 => [p[0], p[1], p[2], p[1]],
        n if n >= 4 => [p[0], p[1], p[2], p[3]],
        _ => [0.0; 4],
    }
}

fn parse_length(s: &str, font_size: f32, vw: f32, vh: f32) -> Length {
    let t = s.trim();
    if t == "auto" {
        return Length::Auto;
    }
    if let Some(pct) = t.strip_suffix('%') {
        if let Ok(v) = pct.parse::<f32>() {
            return Length::Percent(v);
        }
    }
    Length::Px(parse_px(t, font_size, vw, vh))
}

fn parse_px(s: &str, font_size: f32, vw: f32, vh: f32) -> f32 {
    let t = s.trim();
    if let Some(n) = t.strip_suffix("px") {
        n.parse::<f32>().unwrap_or(0.0)
    } else if let Some(n) = t.strip_suffix("rem") {
        n.parse::<f32>().unwrap_or(0.0) * 16.0
    } else if let Some(n) = t.strip_suffix("em") {
        n.parse::<f32>().unwrap_or(0.0) * font_size
    } else if let Some(n) = t.strip_suffix("vw") {
        n.parse::<f32>().unwrap_or(0.0) * vw / 100.0
    } else if let Some(n) = t.strip_suffix("vh") {
        n.parse::<f32>().unwrap_or(0.0) * vh / 100.0
    } else {
        t.parse::<f32>().unwrap_or(0.0)
    }
}

fn parse_grid_cols(v: &str) -> Vec<GridTrack> {
    let mut tracks = Vec::new();
    let t = v.trim();
    if let Some(inner) = t.strip_prefix("repeat(").and_then(|s| s.strip_suffix(')')) {
        if let Some(comma) = inner.find(',') {
            let count = inner[..comma].trim().parse::<usize>().unwrap_or(1).min(24);
            let unit = inner[comma + 1..].trim();
            let tr = if let Some(fr) = unit.strip_suffix("fr") {
                GridTrack::Fr(fr.parse::<f32>().unwrap_or(1.0))
            } else {
                GridTrack::Px(parse_px(unit, 16.0, 1280.0, 800.0))
            };
            for _ in 0..count {
                tracks.push(tr);
            }
            return tracks;
        }
    }
    for tok in t.split_whitespace() {
        if let Some(fr) = tok.strip_suffix("fr") {
            tracks.push(GridTrack::Fr(fr.parse::<f32>().unwrap_or(1.0)));
        } else if tok.ends_with("px") {
            tracks.push(GridTrack::Px(parse_px(tok, 16.0, 1280.0, 800.0)));
        } else {
            tracks.push(GridTrack::Fr(1.0));
        }
    }
    tracks
}

fn parse_box_shadow(v: &str, font_size: f32, vw: f32, vh: f32) -> Option<BoxShadow> {
    let mut nums = Vec::new();
    let mut color = SkColor::rgba(0, 0, 0, 40);
    // Split respecting parentheses for rgba(...)
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut depth = 0;
    for ch in v.chars() {
        if ch == '(' {
            depth += 1;
            cur.push(ch);
        } else if ch == ')' {
            depth -= 1;
            cur.push(ch);
        } else if ch.is_whitespace() && depth == 0 {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    for tok in &tokens {
        if let Some(c) = parse_color(tok) {
            color = c;
        } else {
            nums.push(parse_px(tok, font_size, vw, vh));
        }
    }
    if nums.len() >= 2 {
        Some(BoxShadow {
            dx: nums[0],
            dy: nums[1],
            blur: nums.get(2).copied().unwrap_or(4.0),
            color,
        })
    } else {
        None
    }
}

fn parse_linear_gradient(v: &str) -> Option<LinearGradientSpec> {
    let inner = v.strip_prefix("linear-gradient(")?.strip_suffix(')')?;
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut depth = 0;
    for ch in inner.chars() {
        match ch {
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth -= 1;
                cur.push(ch);
            }
            ',' if depth == 0 => {
                parts.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur.trim().to_string());
    }
    let mut angle_deg = 180.0f32;
    let mut start_idx = 0;
    if let Some(first) = parts.first() {
        if let Some(deg) = first.strip_suffix("deg") {
            angle_deg = deg.parse::<f32>().unwrap_or(180.0);
            start_idx = 1;
        } else if first.starts_with("to ") {
            angle_deg = match first.as_str() {
                "to right" => 90.0,
                "to left" => 270.0,
                "to top" => 0.0,
                "to bottom right" => 135.0,
                _ => 180.0,
            };
            start_idx = 1;
        }
    }
    let color_parts = &parts[start_idx..];
    if color_parts.len() < 2 {
        return None;
    }
    let mut stops = Vec::new();
    for (i, cp) in color_parts.iter().enumerate() {
        let tok = cp.split_whitespace().next().unwrap_or(cp);
        if let Some(c) = parse_color(tok) {
            let off = i as f32 / (color_parts.len() - 1) as f32;
            stops.push(GradientStop {
                offset: off,
                color: c,
            });
        }
    }
    if stops.len() >= 2 {
        Some(LinearGradientSpec { angle_deg, stops })
    } else {
        None
    }
}

pub fn parse_color(raw: &str) -> Option<SkColor> {
    let s = raw.trim().to_ascii_lowercase();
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
        let parts: Vec<&str> = inner.split(|c| c == ',' || c == '/').map(|p| p.trim()).collect();
        if parts.len() >= 3 {
            let r = parts[0].parse::<f32>().ok()?.clamp(0.0, 255.0) as u8;
            let g = parts[1].parse::<f32>().ok()?.clamp(0.0, 255.0) as u8;
            let b = parts[2].parse::<f32>().ok()?.clamp(0.0, 255.0) as u8;
            let a = if parts.len() >= 4 {
                let af = parts[3].parse::<f32>().ok().unwrap_or(1.0);
                if af <= 1.0 { (af * 255.0).round() as u8 } else { af.clamp(0.0, 255.0) as u8 }
            } else {
                255
            };
            return Some(SkColor::rgba(r, g, b, a));
        }
    }
    match s.as_str() {
        "transparent" => Some(SkColor::TRANSPARENT),
        "black" => Some(SkColor::rgb(0, 0, 0)),
        "white" => Some(SkColor::rgb(255, 255, 255)),
        "red" => Some(SkColor::rgb(220, 38, 38)),
        "green" => Some(SkColor::rgb(22, 163, 74)),
        "blue" => Some(SkColor::rgb(37, 99, 235)),
        "yellow" => Some(SkColor::rgb(234, 179, 8)),
        "orange" => Some(SkColor::rgb(249, 115, 22)),
        "amber" | "gold" => Some(SkColor::rgb(245, 158, 11)),
        "purple" => Some(SkColor::rgb(147, 51, 234)),
        "pink" => Some(SkColor::rgb(236, 72, 153)),
        "cyan" => Some(SkColor::rgb(6, 182, 212)),
        "gray" | "grey" => Some(SkColor::rgb(107, 114, 128)),
        "lightgray" | "lightgrey" => Some(SkColor::rgb(229, 231, 235)),
        "darkgray" | "darkgrey" => Some(SkColor::rgb(55, 65, 81)),
        "navy" => Some(SkColor::rgb(30, 58, 138)),
        "teal" => Some(SkColor::rgb(13, 148, 136)),
        _ => None,
    }
}
