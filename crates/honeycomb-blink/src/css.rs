//! CSS3 Parser, Cascade, Specificity, Custom Properties (`var(--x)`), `@layer`/`@supports`/`@media`,
//! `calc()`/`min()`/`max()`/`clamp()`, modern color syntax, and ComputedStyle.

use crate::dom::{Document, NodeId, NodeKind};
use honeycomb_skia::{GradientStop, SkColor};
use std::collections::HashMap;
use std::rc::Rc;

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
pub enum FloatMode {
    #[default]
    None,
    Left,
    Right,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextTransform {
    #[default]
    None,
    Uppercase,
    Lowercase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ObjectFit {
    #[default]
    Fill,
    Contain,
    Cover,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Length {
    #[default]
    Auto,
    Px(f32),
    Percent(f32),
    /// Dynamic CSS math expression (`calc()`, `min()`, `max()`, `clamp()`) resolved against exact containing size.
    Calc {
        expr: String,
        font_size: f32,
        vw: f32,
        vh: f32,
    },
}

impl Length {
    pub fn resolve(&self, reference: f32) -> Option<f32> {
        match self {
            Length::Auto => None,
            Length::Px(v) => Some(*v),
            Length::Percent(p) => Some(reference * (*p / 100.0)),
            Length::Calc {
                expr,
                font_size,
                vw,
                vh,
            } => Some(eval_math_expr_with_ref(expr, *font_size, *vw, *vh, reference)),
        }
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

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GridTrack {
    Px(f32),
    Fr(f32),
    Percent(f32),
    Auto,
}

#[derive(Debug, Clone)]
pub struct ComputedStyle {
    pub display: Display,
    pub position: Position,
    pub float_mode: FloatMode,
    pub clear_float: bool,
    pub box_sizing_border_box: bool,
    pub width: Length,
    pub height: Length,
    pub min_width: Length,
    pub max_width: Length,
    pub min_height: Length,
    pub max_height: Length,
    pub margin: [f32; 4], // top, right, bottom, left
    pub margin_left_auto: bool,
    pub margin_right_auto: bool,
    pub padding: [f32; 4],
    pub padding_pct: [Option<f32>; 4],
    pub aspect_ratio: Option<f32>,
    pub border_width: [f32; 4],
    pub border_color: SkColor,
    pub border_radius: f32,
    pub background_color: SkColor,
    pub background_gradient: Option<LinearGradientSpec>,
    pub box_shadow: Option<BoxShadow>,
    pub color: SkColor,
    pub opacity: f32,
    pub visibility_hidden: bool,
    pub font_size: f32,
    pub font_bold: bool,
    pub font_monospace: bool,
    pub white_space_pre: bool,
    pub line_height: f32,
    pub text_align: TextAlign,
    pub text_transform: TextTransform,
    pub underline: bool,
    pub flex_direction: FlexDirection,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    pub flex_grow: f32,
    pub flex_wrap: bool,
    pub flex_order: i32,
    pub gap: f32,
    pub row_gap: f32,
    pub col_gap: f32,
    pub grid_cols: Vec<GridTrack>,
    pub grid_col_span: usize,
    pub grid_template_areas: Vec<Vec<String>>,
    pub grid_area: Option<String>,
    pub top: Length,
    pub left: Length,
    pub right: Length,
    pub bottom: Length,
    pub overflow_hidden: bool,
    pub object_fit: ObjectFit,
    pub mask_image: Option<String>,
    pub rotate_deg: f32,
    pub translate_y_offscreen: bool,
    pub clip_hidden: bool,
    pub cursor_pointer: bool,
    pub z_index: i32,
    pub custom_vars: Rc<HashMap<String, String>>,
}

impl Default for ComputedStyle {
    fn default() -> Self {
        Self {
            display: Display::Inline,
            position: Position::Static,
            float_mode: FloatMode::None,
            clear_float: false,
            box_sizing_border_box: false,
            width: Length::Auto,
            height: Length::Auto,
            min_width: Length::Auto,
            max_width: Length::Auto,
            min_height: Length::Auto,
            max_height: Length::Auto,
            margin: [0.0; 4],
            margin_left_auto: false,
            margin_right_auto: false,
            padding: [0.0; 4],
            padding_pct: [None; 4],
            aspect_ratio: None,
            border_width: [0.0; 4],
            border_color: SkColor::rgb(227, 231, 237),
            border_radius: 0.0,
            background_color: SkColor::TRANSPARENT,
            background_gradient: None,
            box_shadow: None,
            color: SkColor::rgb(29, 29, 31),
            opacity: 1.0,
            visibility_hidden: false,
            font_size: 16.0,
            font_bold: false,
            font_monospace: false,
            white_space_pre: false,
            line_height: 23.0,
            text_align: TextAlign::Left,
            text_transform: TextTransform::None,
            underline: false,
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::FlexStart,
            align_items: AlignItems::Stretch,
            flex_grow: 0.0,
            flex_wrap: false,
            flex_order: 0,
            gap: 0.0,
            row_gap: 0.0,
            col_gap: 0.0,
            grid_cols: Vec::new(),
            grid_col_span: 1,
            grid_template_areas: Vec::new(),
            grid_area: None,
            top: Length::Auto,
            left: Length::Auto,
            right: Length::Auto,
            bottom: Length::Auto,
            overflow_hidden: false,
            object_fit: ObjectFit::Fill,
            mask_image: None,
            rotate_deg: 0.0,
            translate_y_offscreen: false,
            clip_hidden: false,
            cursor_pointer: false,
            z_index: 0,
            custom_vars: Rc::new(HashMap::new()),
        }
    }
}

/// Chromium-aligned default User-Agent stylesheet.
pub const UA_STYLESHEET: &str = r#"
html, body, div, section, article, main, header, footer, nav, aside, p, h1, h2, h3, h4, h5, h6, ul, ol, li, pre, blockquote, form, hr, table, thead, tbody, tfoot, caption, colgroup, picture, figure, center, dl, dt, dd { display: block; }
head, style, script, title, meta, link, noscript, source, template, dialog, [hidden], path, circle, rect, line, polyline, polygon, ellipse, g, defs, use, lineargradient, radialgradient, stop, clippath, mask, symbol { display: none; }
dialog[open] { display: block; }
tr { display: flex; flex-direction: row; align-items: flex-start; }
td, th { display: block; }
th { font-weight: bold; }
center { text-align: center; }
svg { display: inline-block; }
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
pre { margin: 10px 0; white-space: pre; }
hr { border-top: 1px solid #d2d2d7; margin: 14px 0; height: 1px; }
img { display: inline-block; }
button { display: inline-block; padding: 8px 16px; background-color: #0071e3; color: #ffffff; border-radius: 8px; cursor: pointer; font-size: 14px; }
input { display: inline-block; padding: 8px 12px; background-color: #ffffff; color: #1d1d1f; border: 1px solid #c7c7cc; border-radius: 6px; font-size: 14px; min-width: 180px; }
.skip-link, .sr-only { display: none; }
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
        } else if header.starts_with("@layer") || header.starts_with("@supports") {
            // Unwrap CSS Cascade Layers & feature queries (used heavily by Tailwind v4!)
            parse_css_block(body, vw, vh, out, order);
        } else if header.starts_with('@') {
            // Skip @keyframes, @property, @font-face, etc.
        } else if !header.is_empty() {
            let decls = parse_declarations(body);
            if !decls.is_empty() {
                for sel in split_top_level(header, ',') {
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
}

fn split_top_level(s: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut prev_bs = false;
    for (i, ch) in s.char_indices() {
        if prev_bs {
            prev_bs = false;
            continue;
        }
        if ch == '\\' {
            prev_bs = true;
            continue;
        }
        match ch {
            '(' => paren += 1,
            ')' => paren = paren.saturating_sub(1),
            '[' => bracket += 1,
            ']' => bracket = bracket.saturating_sub(1),
            c if c == sep && paren == 0 && bracket == 0 => {
                parts.push(&s[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

pub fn eval_media_query(query: &str, vw: f32, vh: f32) -> bool {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() || q == "all" || q == "screen" {
        return true;
    }
    // Comma-separated media query list: true if ANY alternative matches
    if q.contains(',') {
        return q.split(',').any(|sub| eval_media_query(sub, vw, vh));
    }
    let negated = q.starts_with("not ");
    let q_body = q
        .strip_prefix("not ")
        .or_else(|| q.strip_prefix("only "))
        .unwrap_or(&q);
    let mut matched = true;
    for cond in q_body.split(" and ") {
        let c = cond.trim().trim_start_matches('(').trim_end_matches(')').trim();
        if c == "print" || c == "speech" {
            matched = false;
            break;
        }
        if let Some((raw_feat, raw_val)) = c.split_once(':') {
            let feat = raw_feat.trim();
            let val = raw_val.trim();
            match feat {
                "min-width" => {
                    let px = parse_px_simple(val, 16.0, vw, vh);
                    if vw < px {
                        matched = false;
                        break;
                    }
                }
                "max-width" => {
                    let px = parse_px_simple(val, 16.0, vw, vh);
                    if vw > px {
                        matched = false;
                        break;
                    }
                }
                "min-height" => {
                    let px = parse_px_simple(val, 16.0, vw, vh);
                    if vh < px {
                        matched = false;
                        break;
                    }
                }
                "max-height" => {
                    let px = parse_px_simple(val, 16.0, vw, vh);
                    if vh > px {
                        matched = false;
                        break;
                    }
                }
                "prefers-color-scheme" if val == "dark" => {
                    matched = false;
                    break;
                }
                "prefers-reduced-motion" if val == "reduce" => {
                    matched = false;
                    break;
                }
                "forced-colors" if val == "active" => {
                    matched = false;
                    break;
                }
                "hover" if val == "none" => {
                    matched = false;
                    break;
                }
                "pointer" if val == "coarse" => {
                    matched = false;
                    break;
                }
                _ => {}
            }
        } else if let Some(rest) = c.strip_prefix("width >=") {
            let px = parse_px_simple(rest.trim(), 16.0, vw, vh);
            if vw < px {
                matched = false;
                break;
            }
        } else if let Some(rest) = c.strip_prefix("width <=") {
            let px = parse_px_simple(rest.trim(), 16.0, vw, vh);
            if vw > px {
                matched = false;
                break;
            }
        }
    }
    if negated { !matched } else { matched }
}

pub fn parse_declarations(input: &str) -> Vec<Declaration> {
    let mut out = Vec::new();
    for part in split_top_level(input, ';') {
        let p = part.trim();
        if p.is_empty() || p.contains('{') {
            continue;
        }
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
            b'\\' => i += 2,
            b'#' => {
                ids += 1;
                i += 1;
                while i < b.len() && !matches!(b[i], b'.' | b'#' | b'[' | b':' | b' ' | b'>') {
                    if b[i] == b'\\' { i += 2; } else { i += 1; }
                }
            }
            b'.' | b':' => {
                classes += 1;
                i += 1;
                while i < b.len() && !matches!(b[i], b'.' | b'#' | b'[' | b':' | b' ' | b'>') {
                    if b[i] == b'\\' { i += 2; } else { i += 1; }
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

struct IndexedRule<'a> {
    rule: &'a CssRule,
    spec: (u32, u32, u32),
}

enum RuleBucketKey {
    Skip,
    Id(String),
    Class(String),
    Tag(String),
    Universal,
}

struct RuleSet<'a> {
    by_id: HashMap<String, Vec<IndexedRule<'a>>>,
    by_class: HashMap<String, Vec<IndexedRule<'a>>>,
    by_tag: HashMap<String, Vec<IndexedRule<'a>>>,
    universal: Vec<IndexedRule<'a>>,
}

impl<'a> RuleSet<'a> {
    fn build(rules: &'a [CssRule]) -> Self {
        let mut rs = Self {
            by_id: HashMap::new(),
            by_class: HashMap::new(),
            by_tag: HashMap::new(),
            universal: Vec::new(),
        };
        for rule in rules {
            let key = extract_rightmost_bucket(&rule.selector);
            if matches!(key, RuleBucketKey::Skip) {
                continue;
            }
            let item = IndexedRule {
                rule,
                spec: selector_specificity(&rule.selector),
            };
            match key {
                RuleBucketKey::Skip => {}
                RuleBucketKey::Id(id) => rs.by_id.entry(id).or_default().push(item),
                RuleBucketKey::Class(cls) => rs.by_class.entry(cls).or_default().push(item),
                RuleBucketKey::Tag(tag) => rs.by_tag.entry(tag).or_default().push(item),
                RuleBucketKey::Universal => rs.universal.push(item),
            }
        }
        rs
    }
}

/// Extracts the rightmost compound selector's primary bucket key (`#id`, `.class`, `tag`, or `*`),
/// skipping pseudo-element (`::before`, `::after`) rules that never match DOM elements.
fn extract_rightmost_bucket(sel: &str) -> RuleBucketKey {
    // Find start of rightmost compound selector after the last top-level combinator
    let mut last_split = 0usize;
    let mut in_bracket = 0usize;
    let mut in_paren = 0usize;
    let mut prev_bs = false;
    for (i, ch) in sel.char_indices() {
        if prev_bs {
            prev_bs = false;
            continue;
        }
        if ch == '\\' {
            prev_bs = true;
            continue;
        }
        match ch {
            '[' => in_bracket += 1,
            ']' => in_bracket = in_bracket.saturating_sub(1),
            '(' => in_paren += 1,
            ')' => in_paren = in_paren.saturating_sub(1),
            '>' | '+' | '~' if in_bracket == 0 && in_paren == 0 => {
                last_split = i + 1;
            }
            c if c.is_whitespace() && in_bracket == 0 && in_paren == 0 => {
                last_split = i + c.len_utf8();
            }
            _ => {}
        }
    }
    let compound = sel[last_split..].trim();
    if compound.is_empty() {
        return RuleBucketKey::Skip;
    }
    let cb = compound.as_bytes();
    let mut i = 0usize;
    let mut found_id: Option<String> = None;
    let mut found_class: Option<String> = None;
    let mut found_tag: Option<String> = None;
    while i < cb.len() {
        match cb[i] {
            b'*' => i += 1,
            b'#' => {
                i += 1;
                let id = crate::dom::read_css_ident(compound, &mut i);
                if !id.is_empty() && found_id.is_none() {
                    found_id = Some(id);
                }
            }
            b'.' => {
                i += 1;
                let cls = crate::dom::read_css_ident(compound, &mut i);
                if !cls.is_empty() && found_class.is_none() {
                    found_class = Some(cls);
                }
            }
            b'[' => {
                i += 1;
                while i < cb.len() && cb[i] != b']' {
                    i += 1;
                }
                if i < cb.len() {
                    i += 1;
                }
            }
            b':' => {
                i += 1;
                if i < cb.len() && cb[i] == b':' {
                    // Pseudo-element (::before, ::after, etc.) never matches an element node.
                    return RuleBucketKey::Skip;
                }
                let mut depth = 0usize;
                while i < cb.len() {
                    if cb[i] == b'(' {
                        depth += 1;
                    } else if cb[i] == b')' {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    } else if depth == 0 && matches!(cb[i], b'.' | b'#' | b'[' | b':') {
                        break;
                    }
                    i += 1;
                }
            }
            _ => {
                let tag = crate::dom::read_css_ident(compound, &mut i);
                if !tag.is_empty() && found_tag.is_none() {
                    found_tag = Some(tag.to_ascii_lowercase());
                }
            }
        }
    }
    if let Some(id) = found_id {
        RuleBucketKey::Id(id)
    } else if let Some(cls) = found_class {
        RuleBucketKey::Class(cls)
    } else if let Some(tag) = found_tag {
        RuleBucketKey::Tag(tag)
    } else {
        RuleBucketKey::Universal
    }
}

/// Computes styles for every node in `doc` using UA + external `<link rel="stylesheet">` + `<style>` + inline styles.
pub fn compute_styles(
    doc: &Document,
    external_sheets: &[String],
    vw: f32,
    vh: f32,
) -> Vec<ComputedStyle> {
    let mut rules = parse_stylesheet(UA_STYLESHEET, vw, vh, 0).rules;
    let mut order = rules.len() + 1;
    for css in external_sheets {
        let sheet = parse_stylesheet(css, vw, vh, order);
        order += sheet.rules.len() + 1;
        rules.extend(sheet.rules);
    }
    for node in &doc.nodes {
        if node.tag() == Some("style") {
            let css = doc.text_content(node.id);
            let sheet = parse_stylesheet(&css, vw, vh, order);
            order += sheet.rules.len() + 1;
            rules.extend(sheet.rules);
        }
    }

    let rule_set = RuleSet::build(&rules);
    let mut styles = vec![ComputedStyle::default(); doc.nodes.len()];
    compute_node_style(doc, 0, None, &rule_set, vw, vh, &mut styles);
    styles
}

fn compute_node_style<'r>(
    doc: &Document,
    node_id: NodeId,
    parent_style: Option<&ComputedStyle>,
    rule_set: &RuleSet<'r>,
    vw: f32,
    vh: f32,
    styles: &mut [ComputedStyle],
) {
    let mut st = ComputedStyle::default();
    if let Some(p) = parent_style {
        st.color = p.color;
        st.font_size = p.font_size;
        st.font_bold = p.font_bold;
        st.font_monospace = p.font_monospace;
        st.white_space_pre = p.white_space_pre;
        st.line_height = p.line_height;
        st.text_align = p.text_align;
        st.text_transform = p.text_transform;
        st.underline = p.underline;
        st.cursor_pointer = p.cursor_pointer;
        st.visibility_hidden = p.visibility_hidden;
        st.custom_vars = Rc::clone(&p.custom_vars);
    }

    if let NodeKind::Element { ref tag, .. } = doc.nodes[node_id].kind {
        let node = &doc.nodes[node_id];
        let mut matched: Vec<((u8, u32, u32, u32, usize), &'r Declaration)> = Vec::new();
        let mut check_bucket = |bucket: &[IndexedRule<'r>]| {
            for item in bucket {
                if doc.matches_complex(node_id, &item.rule.selector) {
                    let (a, b, c) = item.spec;
                    for decl in &item.rule.declarations {
                        let imp = if decl.important { 1 } else { 0 };
                        matched.push(((imp, a, b, c, item.rule.order), decl));
                    }
                }
            }
        };
        check_bucket(&rule_set.universal);
        if let Some(b) = rule_set.by_tag.get(tag) {
            check_bucket(b);
        }
        if let Some(id) = node.id_attr() {
            if let Some(b) = rule_set.by_id.get(id) {
                check_bucket(b);
            }
        }
        if let Some(cls_attr) = node.attr("class") {
            for cls in cls_attr.split_whitespace() {
                if let Some(b) = rule_set.by_class.get(cls) {
                    check_bucket(b);
                }
            }
        }
        let inline_decls = node
            .attr("style")
            .map(parse_declarations)
            .unwrap_or_default();
        let mut all_decls: Vec<((u8, u32, u32, u32, usize), &Declaration)> =
            Vec::with_capacity(matched.len() + inline_decls.len());
        all_decls.extend(matched);
        for (idx, decl) in inline_decls.iter().enumerate() {
            let imp = if decl.important { 1 } else { 0 };
            all_decls.push(((imp, 1000, 0, 0, 1_000_000 + idx), decl));
        }
        all_decls.sort_by_key(|(k, _)| *k);

        // HTML5 §15.3 presentational hints (lowest specificity, overridden by CSS rules)
        apply_presentational_hints(&mut st, tag, node, vw, vh);

        // Pass 1: custom properties `--*` (copy-on-write only when element defines `--*`)
        for (_, d) in &all_decls {
            if d.property.starts_with("--") {
                let raw = d.value.trim();
                if raw.eq_ignore_ascii_case("initial") {
                    Rc::make_mut(&mut st.custom_vars).remove(&d.property);
                } else {
                    let resolved = resolve_css_vars(raw, &st.custom_vars);
                    if resolved.trim().is_empty() {
                        Rc::make_mut(&mut st.custom_vars).remove(&d.property);
                    } else {
                        Rc::make_mut(&mut st.custom_vars).insert(d.property.clone(), resolved);
                    }
                }
            }
        }
        // Pass 2: standard properties
        for (_, d) in &all_decls {
            if !d.property.starts_with("--") {
                let resolved = resolve_css_vars(&d.value, &st.custom_vars);
                apply_declaration(&mut st, parent_style, &d.property, &resolved, vw, vh);
            }
        }
    }

    styles[node_id] = st.clone();
    for &child in &doc.nodes[node_id].children {
        compute_node_style(doc, child, Some(&st), rule_set, vw, vh, styles);
    }
}

fn apply_presentational_hints(
    st: &mut ComputedStyle,
    tag: &str,
    node: &crate::dom::DomNode,
    vw: f32,
    vh: f32,
) {
    if matches!(tag, "body" | "table" | "tr" | "td" | "th") {
        if let Some(bg) = node.attr("bgcolor") {
            let bg_trim = bg.trim();
            let normalized = if !bg_trim.starts_with('#')
                && (bg_trim.len() == 6 || bg_trim.len() == 3)
                && bg_trim.chars().all(|c| c.is_ascii_hexdigit())
            {
                format!("#{bg_trim}")
            } else {
                bg_trim.to_string()
            };
            if let Some(c) = parse_color(&normalized, st.color) {
                st.background_color = c;
            }
        }
    }
    if matches!(tag, "table" | "td" | "th" | "hr") {
        if let Some(w) = node.attr("width") {
            let w_trim = w.trim();
            if !w_trim.is_empty() {
                st.width = parse_length(w_trim, st.font_size, vw, vh);
            }
        }
    }
    if matches!(tag, "tr" | "td" | "th") {
        if let Some(h) = node.attr("height") {
            let h_trim = h.trim();
            if !h_trim.is_empty() {
                st.height = parse_length(h_trim, st.font_size, vw, vh);
            }
        }
    }
    if let Some(align) = node.attr("align") {
        match align.trim().to_ascii_lowercase().as_str() {
            "center" => {
                if tag == "table" {
                    st.margin_left_auto = true;
                    st.margin_right_auto = true;
                } else {
                    st.text_align = TextAlign::Center;
                }
            }
            "right" => st.text_align = TextAlign::Right,
            "left" => st.text_align = TextAlign::Left,
            _ => {}
        }
    }
    if tag == "font" {
        if let Some(c_str) = node.attr("color") {
            if let Some(c) = parse_color(c_str, st.color) {
                st.color = c;
            }
        }
    }
}

fn resolve_css_vars(val: &str, vars: &HashMap<String, String>) -> String {
    if !val.contains("var(") && !val.contains("env(") {
        return val.to_string();
    }
    let mut out = val.to_string();
    for _ in 0..8 {
        if let Some(pos) = out.find("env(") {
            if let Some(end) = find_matching_paren(&out, pos + 3) {
                let inner = &out[pos + 4..end];
                let fallback = inner.split_once(',').map(|(_, f)| f.trim()).unwrap_or("0px").to_string();
                out.replace_range(pos..=end, &fallback);
                continue;
            }
        }
        let Some(pos) = out.find("var(") else { break };
        let Some(end) = find_matching_paren(&out, pos + 3) else { break };
        let inner = &out[pos + 4..end];
        let (vname, fallback) = match split_top_level(inner, ',').as_slice() {
            [a] => (a.trim(), None),
            [a, rest @ ..] => (a.trim(), Some(rest.join(","))),
            _ => ("", None),
        };
        let replacement = vars
            .get(vname)
            .filter(|v| !v.trim().is_empty() && !v.eq_ignore_ascii_case("initial"))
            .cloned()
            .or_else(|| fallback.map(|f| f.trim().to_string()))
            .unwrap_or_default();
        out.replace_range(pos..=end, &replacement);
    }
    out
}

fn find_matching_paren(s: &str, open_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, ch) in s[open_idx..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open_idx + i);
                }
            }
            _ => {}
        }
    }
    None
}

fn apply_declaration(
    st: &mut ComputedStyle,
    parent: Option<&ComputedStyle>,
    prop: &str,
    val: &str,
    vw: f32,
    vh: f32,
) {
    let v = val.trim();
    if v.is_empty() {
        return;
    }
    if v == "initial" || v == "unset" {
        match prop {
            "width" => st.width = Length::Auto,
            "height" => st.height = Length::Auto,
            "min-width" => st.min_width = Length::Auto,
            "max-width" => st.max_width = Length::Auto,
            "min-height" => st.min_height = Length::Auto,
            "max-height" => st.max_height = Length::Auto,
            "top" => st.top = Length::Auto,
            "left" => st.left = Length::Auto,
            "right" => st.right = Length::Auto,
            "bottom" => st.bottom = Length::Auto,
            "margin" => {
                st.margin = [0.0; 4];
                st.margin_left_auto = false;
                st.margin_right_auto = false;
            }
            "margin-top" | "margin-block-start" => st.margin[0] = 0.0,
            "margin-right" | "margin-inline-end" => { st.margin[1] = 0.0; st.margin_right_auto = false; }
            "margin-bottom" | "margin-block-end" => st.margin[2] = 0.0,
            "margin-left" | "margin-inline-start" => { st.margin[3] = 0.0; st.margin_left_auto = false; }
            "padding" => { st.padding = [0.0; 4]; st.padding_pct = [None; 4]; }
            "border" | "border-width" => st.border_width = [0.0; 4],
            "background" | "background-color" => { st.background_color = SkColor::TRANSPARENT; st.background_gradient = None; }
            "position" => st.position = Position::Static,
            "float" => st.float_mode = FloatMode::None,
            "opacity" => st.opacity = 1.0,
            "grid-column" => st.grid_col_span = 1,
            "grid-area" => st.grid_area = None,
            "order" | "-webkit-order" => st.flex_order = 0,
            "aspect-ratio" => st.aspect_ratio = None,
            _ => {}
        }
        return;
    }
    match prop {
        "display" => {
            st.display = match v {
                "block" | "flow-root" | "list-item" | "table" => Display::Block,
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
                "relative" | "sticky" => Position::Relative,
                "absolute" => Position::Absolute,
                "fixed" => Position::Fixed,
                _ => Position::Static,
            };
        }
        "float" => {
            st.float_mode = match v {
                "left" | "inline-start" => FloatMode::Left,
                "right" | "inline-end" => FloatMode::Right,
                _ => FloatMode::None,
            };
        }
        "clear" => {
            st.clear_float = matches!(v, "both" | "left" | "right");
        }
        "box-sizing" => st.box_sizing_border_box = v == "border-box",
        "width" => st.width = parse_length(v, st.font_size, vw, vh),
        "height" => st.height = parse_length(v, st.font_size, vw, vh),
        "min-width" => st.min_width = parse_length(v, st.font_size, vw, vh),
        "max-width" => st.max_width = parse_length(v, st.font_size, vw, vh),
        "min-height" => st.min_height = parse_length(v, st.font_size, vw, vh),
        "max-height" => st.max_height = parse_length(v, st.font_size, vw, vh),
        "top" => st.top = parse_length(v, st.font_size, vw, vh),
        "left" => st.left = parse_length(v, st.font_size, vw, vh),
        "right" => st.right = parse_length(v, st.font_size, vw, vh),
        "bottom" => st.bottom = parse_length(v, st.font_size, vw, vh),
        "inset" => {
            let l = parse_length(v, st.font_size, vw, vh);
            st.top = l.clone();
            st.right = l.clone();
            st.bottom = l.clone();
            st.left = l;
        }
        "margin" => {
            let parts = split_css_values(v);
            st.margin = parse_box_edges(&parts, st.font_size, vw, vh);
            st.margin_right_auto = match parts.len() {
                1 => parts[0] == "auto",
                2 | 3 => parts[1] == "auto",
                4 => parts[1] == "auto",
                _ => false,
            };
            st.margin_left_auto = match parts.len() {
                1 => parts[0] == "auto",
                2 | 3 => parts[1] == "auto",
                4 => parts[3] == "auto",
                _ => false,
            };
        }
        "margin-inline" => {
            let parts = split_css_values(v);
            let l_tok = parts.first().copied().unwrap_or("0");
            let r_tok = parts.get(1).copied().unwrap_or(l_tok);
            if l_tok == "auto" { st.margin_left_auto = true; } else { st.margin[3] = parse_px(l_tok, st.font_size, vw, vh); }
            if r_tok == "auto" { st.margin_right_auto = true; } else { st.margin[1] = parse_px(r_tok, st.font_size, vw, vh); }
        }
        "margin-block" => {
            let parts = split_css_values(v);
            let t = parse_px(parts.first().copied().unwrap_or("0"), st.font_size, vw, vh);
            let b = parse_px(parts.get(1).copied().unwrap_or(parts.first().copied().unwrap_or("0")), st.font_size, vw, vh);
            st.margin[0] = t;
            st.margin[2] = b;
        }
        "margin-top" | "margin-block-start" => st.margin[0] = parse_px(v, st.font_size, vw, vh),
        "margin-right" | "margin-inline-end" => {
            if v == "auto" { st.margin_right_auto = true; } else { st.margin[1] = parse_px(v, st.font_size, vw, vh); }
        }
        "margin-bottom" | "margin-block-end" => st.margin[2] = parse_px(v, st.font_size, vw, vh),
        "margin-left" | "margin-inline-start" => {
            if v == "auto" { st.margin_left_auto = true; } else { st.margin[3] = parse_px(v, st.font_size, vw, vh); }
        }
        "padding" => {
            let parts = split_css_values(v);
            st.padding = parse_box_edges(&parts, st.font_size, vw, vh);
            st.padding_pct = parse_box_edges_pct(&parts);
        }
        "padding-inline" => {
            let parts = split_css_values(v);
            let l_tok = parts.first().copied().unwrap_or("0");
            let r_tok = parts.get(1).copied().unwrap_or(l_tok);
            set_padding_edge(st, 3, l_tok, vw, vh);
            set_padding_edge(st, 1, r_tok, vw, vh);
        }
        "padding-block" => {
            let parts = split_css_values(v);
            let t_tok = parts.first().copied().unwrap_or("0");
            let b_tok = parts.get(1).copied().unwrap_or(t_tok);
            set_padding_edge(st, 0, t_tok, vw, vh);
            set_padding_edge(st, 2, b_tok, vw, vh);
        }
        "padding-top" | "padding-block-start" => set_padding_edge(st, 0, v, vw, vh),
        "padding-right" | "padding-inline-end" => set_padding_edge(st, 1, v, vw, vh),
        "padding-bottom" | "padding-block-end" => set_padding_edge(st, 2, v, vw, vh),
        "padding-left" | "padding-inline-start" => set_padding_edge(st, 3, v, vw, vh),
        "aspect-ratio" => {
            if v == "auto" {
                st.aspect_ratio = None;
            } else if let Some((a, b)) = v.split_once('/') {
                if let (Ok(na), Ok(nb)) = (a.trim().parse::<f32>(), b.trim().parse::<f32>()) {
                    if na > 0.0 && nb > 0.0 {
                        st.aspect_ratio = Some(na / nb);
                    }
                }
            } else if let Ok(r) = v.parse::<f32>() {
                if r > 0.0 {
                    st.aspect_ratio = Some(r);
                }
            }
        }
        "border" => apply_border_shorthand(st, v, None, vw, vh),
        "border-top" => apply_border_shorthand(st, v, Some(0), vw, vh),
        "border-right" => apply_border_shorthand(st, v, Some(1), vw, vh),
        "border-bottom" => apply_border_shorthand(st, v, Some(2), vw, vh),
        "border-left" => apply_border_shorthand(st, v, Some(3), vw, vh),
        "border-width" => {
            let w = parse_px(v, st.font_size, vw, vh);
            st.border_width = [w; 4];
        }
        "border-top-width" => st.border_width[0] = parse_px(v, st.font_size, vw, vh),
        "border-right-width" => st.border_width[1] = parse_px(v, st.font_size, vw, vh),
        "border-bottom-width" => st.border_width[2] = parse_px(v, st.font_size, vw, vh),
        "border-left-width" => st.border_width[3] = parse_px(v, st.font_size, vw, vh),
        "border-color" => {
            if let Some(c) = parse_color(v, st.color) {
                st.border_color = c;
            }
        }
        "border-radius" => {
            let first = split_css_values(v).first().copied().unwrap_or("0");
            st.border_radius = parse_px(first, st.font_size, vw, vh);
        }
        "background" | "background-color" | "background-image" => {
            if v.starts_with("linear-gradient(") {
                if let Some(g) = parse_linear_gradient(v, st.color) {
                    st.background_gradient = Some(g);
                }
            } else if let Some(c) = parse_color(v, st.color) {
                st.background_color = c;
                st.background_gradient = None;
            }
        }
        "box-shadow" => {
            if v == "none" {
                st.box_shadow = None;
            } else {
                st.box_shadow = parse_box_shadow(v, st.font_size, vw, vh, st.color);
            }
        }
        "mask" | "-webkit-mask" | "mask-image" | "-webkit-mask-image" => {
            if let Some(u) = extract_css_url(v) {
                st.mask_image = Some(u);
            }
        }
        "rotate" => {
            if let Some(d) = v.strip_suffix("deg").and_then(|n| n.trim().parse::<f32>().ok()) {
                st.rotate_deg = d;
            }
        }
        "transform" => {
            if v == "none" {
                st.rotate_deg = 0.0;
                st.translate_y_offscreen = false;
            } else {
                if let Some(idx) = v.find("rotate(") {
                    if let Some(end) = v[idx + 7..].find(')') {
                        let inner = v[idx + 7..idx + 7 + end].trim();
                        if let Some(d) = inner.strip_suffix("deg").and_then(|n| n.parse::<f32>().ok()) {
                            st.rotate_deg = d;
                        }
                    }
                }
                if v.contains("translateY(-") || v.contains("translateY(calc(-") {
                    st.translate_y_offscreen = true;
                }
            }
        }
        "clip-path" | "-webkit-clip-path" => {
            if v.contains("inset(50%)") || v.contains("inset(100%)") {
                st.clip_hidden = true;
            }
        }
        "clip" => {
            let compact: String = v.chars().filter(|c| !c.is_whitespace()).collect();
            if compact == "rect(1px,1px,1px,1px)" || compact == "rect(0,0,0,0)" || compact == "rect(0px,0px,0px,0px)" {
                st.clip_hidden = true;
            }
        }
        "color" => {
            if v == "inherit" {
                if let Some(p) = parent {
                    st.color = p.color;
                }
            } else if let Some(c) = parse_color(v, st.color) {
                st.color = c;
            }
        }
        "opacity" => {
            if let Ok(o) = v.parse::<f32>() {
                st.opacity = o.clamp(0.0, 1.0);
            }
        }
        "visibility" => st.visibility_hidden = v == "hidden" || v == "collapse",
        "font-size" => {
            if v != "inherit" {
                let parent_fs = parent.map(|p| p.font_size).unwrap_or(16.0);
                let sz = match v {
                    "xx-small" => 9.0,
                    "x-small" => 10.0,
                    "small" => 13.0,
                    "medium" => 16.0,
                    "large" => 18.0,
                    "x-large" => 24.0,
                    "xx-large" => 32.0,
                    "smaller" => parent_fs * 0.833,
                    "larger" => parent_fs * 1.2,
                    _ if v.ends_with('%') => v
                        .trim_end_matches('%')
                        .trim()
                        .parse::<f32>()
                        .ok()
                        .map(|p| parent_fs * (p / 100.0))
                        .unwrap_or(0.0),
                    _ if v.starts_with("calc(")
                        || v.starts_with("min(")
                        || v.starts_with("max(")
                        || v.starts_with("clamp(") =>
                    {
                        eval_math_expr_with_ref(v, parent_fs, vw, vh, parent_fs)
                    }
                    _ => parse_px_simple(v, parent_fs, vw, vh),
                };
                if sz > 0.0 {
                    st.font_size = sz;
                    st.line_height = sz * 1.4;
                }
            }
        }
        "font-weight" => {
            if v != "inherit" {
                st.font_bold = v == "bold"
                    || v == "bolder"
                    || v.parse::<f32>().map(|w| w >= 550.0).unwrap_or(false);
            }
        }
        "font-family" => {
            let l = v.to_ascii_lowercase();
            st.font_monospace = l.contains("mono") || l.contains("courier") || l.contains("menlo");
        }
        "line-height" => {
            if let Ok(mult) = v.parse::<f32>() {
                st.line_height = st.font_size * mult;
            } else if let Some(pct) = v.strip_suffix('%') {
                if let Ok(p) = pct.trim().parse::<f32>() {
                    st.line_height = st.font_size * (p / 100.0);
                }
            } else if v.starts_with("calc(") {
                let val = eval_math_expr(v, st.font_size, vw, vh);
                if val > 0.0 && val < 5.0 {
                    st.line_height = st.font_size * val;
                } else if val > 0.0 {
                    st.line_height = val;
                }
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
                "right" | "end" => TextAlign::Right,
                _ => TextAlign::Left,
            };
        }
        "text-transform" => {
            st.text_transform = match v {
                "uppercase" => TextTransform::Uppercase,
                "lowercase" => TextTransform::Lowercase,
                _ => TextTransform::None,
            };
        }
        "white-space" => {
            st.white_space_pre = matches!(v, "pre" | "pre-wrap" | "break-spaces");
        }
        "text-decoration" | "text-decoration-line" => {
            if v == "inherit" {
                st.underline = parent.map(|p| p.underline).unwrap_or(false);
            } else if v == "none" {
                st.underline = false;
            } else if v.contains("underline") {
                st.underline = true;
            }
        }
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
        "align-items" | "place-items" => {
            st.align_items = match v {
                "center" => AlignItems::Center,
                "flex-start" | "start" | "baseline" => AlignItems::FlexStart,
                "flex-end" | "end" => AlignItems::FlexEnd,
                _ => AlignItems::Stretch,
            };
        }
        "flex-grow" | "flex" => {
            if v == "none" {
                st.flex_grow = 0.0;
            } else if let Some(first) = v.split_whitespace().next() {
                if let Ok(g) = first.parse::<f32>() {
                    st.flex_grow = g.max(0.0);
                }
            }
        }
        "flex-wrap" => st.flex_wrap = v == "wrap",
        "order" | "-webkit-order" | "-ms-flex-order" => {
            if let Ok(o) = v.parse::<i32>() {
                st.flex_order = o;
            }
        }
        "gap" | "grid-gap" => {
            let parts = split_css_values(v);
            let r = parse_px(parts.first().copied().unwrap_or("0"), st.font_size, vw, vh);
            let c = parse_px(parts.get(1).copied().unwrap_or(parts.first().copied().unwrap_or("0")), st.font_size, vw, vh);
            st.gap = r;
            st.row_gap = r;
            st.col_gap = c;
        }
        "row-gap" => st.row_gap = parse_px(v, st.font_size, vw, vh),
        "column-gap" => st.col_gap = parse_px(v, st.font_size, vw, vh),
        "grid-template-columns" => st.grid_cols = parse_grid_cols(v, st.font_size, vw, vh),
        "grid-template" => {
            if let Some((_, cols_part)) = v.split_once('/') {
                st.grid_cols = parse_grid_cols(cols_part.trim(), st.font_size, vw, vh);
            }
        }
        "grid-template-areas" => {
            if v == "none" {
                st.grid_template_areas.clear();
            } else {
                st.grid_template_areas = parse_grid_template_areas(v);
            }
        }
        "grid-area" => {
            let trimmed = v.trim();
            if trimmed == "auto" {
                st.grid_area = None;
            } else if !trimmed.contains('/') {
                st.grid_area = Some(trimmed.to_string());
            }
        }
        "grid-column" => {
            let trimmed = v.trim();
            if let Some(rest) = trimmed.strip_prefix("span") {
                if let Ok(n) = rest.trim().parse::<usize>() {
                    st.grid_col_span = n.clamp(1, 24);
                }
            } else if let Some((left, right)) = trimmed.split_once('/') {
                let r = right.trim();
                if let Some(rest) = r.strip_prefix("span") {
                    if let Ok(n) = rest.trim().parse::<usize>() {
                        st.grid_col_span = n.clamp(1, 24);
                    }
                } else if let Ok(end) = r.parse::<i32>() {
                    if end < 0 {
                        st.grid_col_span = 24;
                    } else if let Ok(start) = left.trim().parse::<i32>() {
                        if end > start && start > 0 {
                            st.grid_col_span = ((end - start) as usize).clamp(1, 24);
                        }
                    }
                }
            }
        }
        "overflow" | "overflow-x" | "overflow-y" => {
            st.overflow_hidden = v == "hidden" || v == "clip";
        }
        "object-fit" => {
            st.object_fit = match v {
                "contain" => ObjectFit::Contain,
                "cover" => ObjectFit::Cover,
                _ => ObjectFit::Fill,
            };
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

fn apply_border_shorthand(st: &mut ComputedStyle, v: &str, side: Option<usize>, vw: f32, vh: f32) {
    if v == "none" || v == "0" {
        match side {
            Some(i) => st.border_width[i] = 0.0,
            None => st.border_width = [0.0; 4],
        }
        return;
    }
    for tok in split_css_values(v) {
        if let Some(c) = parse_color(tok, st.color) {
            st.border_color = c;
        } else if tok == "0" || tok.ends_with("px") || tok.ends_with("rem") {
            let w = parse_px(tok, st.font_size, vw, vh);
            match side {
                Some(i) => st.border_width[i] = w,
                None => st.border_width = [w; 4],
            }
        }
    }
}

fn split_css_values(v: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = None;
    let mut depth = 0usize;
    for (i, ch) in v.char_indices() {
        if ch == '(' {
            if start.is_none() { start = Some(i); }
            depth += 1;
        } else if ch == ')' {
            depth = depth.saturating_sub(1);
        } else if ch.is_whitespace() && depth == 0 {
            if let Some(s) = start.take() {
                out.push(&v[s..i]);
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        out.push(&v[s..]);
    }
    out
}

fn set_padding_edge(st: &mut ComputedStyle, idx: usize, tok: &str, vw: f32, vh: f32) {
    let t = tok.trim();
    if let Some(pct) = t.strip_suffix('%').and_then(|n| n.trim().parse::<f32>().ok()) {
        st.padding_pct[idx] = Some(pct);
        st.padding[idx] = 0.0;
    } else if t.contains('%')
        && (t.starts_with("calc(") || t.starts_with("min(") || t.starts_with("max(") || t.starts_with("clamp("))
    {
        // Resolve percentage-scaled calc (e.g. `padding-top: calc(100% * 0.5625)`) as percentage of containing width
        let pct = eval_math_expr_with_ref(t, st.font_size, vw, vh, 100.0);
        st.padding_pct[idx] = Some(pct);
        st.padding[idx] = 0.0;
    } else {
        st.padding_pct[idx] = None;
        st.padding[idx] = parse_px(t, st.font_size, vw, vh);
    }
}

fn parse_box_edges_pct(parts: &[&str]) -> [Option<f32>; 4] {
    let p: Vec<Option<f32>> = parts
        .iter()
        .map(|s| s.trim().strip_suffix('%').and_then(|n| n.trim().parse::<f32>().ok()))
        .collect();
    match p.len() {
        1 => [p[0], p[0], p[0], p[0]],
        2 => [p[0], p[1], p[0], p[1]],
        3 => [p[0], p[1], p[2], p[1]],
        n if n >= 4 => [p[0], p[1], p[2], p[3]],
        _ => [None; 4],
    }
}

fn parse_grid_template_areas(v: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let bytes = v.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let q = bytes[i];
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != q {
                i += 1;
            }
            let row_str = &v[start..i];
            let cells: Vec<String> = row_str.split_whitespace().map(|s| s.to_string()).collect();
            if !cells.is_empty() {
                rows.push(cells);
            }
            if i < bytes.len() {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    rows
}

fn parse_box_edges(parts: &[&str], font_size: f32, vw: f32, vh: f32) -> [f32; 4] {
    let p: Vec<f32> = parts.iter().map(|s| parse_px(s, font_size, vw, vh)).collect();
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
    if t.is_empty()
        || matches!(
            t,
            "auto"
                | "none"
                | "inherit"
                | "unset"
                | "initial"
                | "revert"
                | "normal"
                | "fit-content"
                | "max-content"
                | "min-content"
                | "stretch"
                | "-webkit-fill-available"
        )
    {
        return Length::Auto;
    }
    if t.starts_with("calc(") || t.starts_with("min(") || t.starts_with("max(") || t.starts_with("clamp(") {
        if t.contains('%') {
            return Length::Calc {
                expr: t.to_string(),
                font_size,
                vw,
                vh,
            };
        }
        return Length::Px(eval_math_expr_with_ref(t, font_size, vw, vh, vw));
    }
    if let Some(pct) = t.strip_suffix('%') {
        if let Ok(v) = pct.trim().parse::<f32>() {
            return Length::Percent(v);
        }
    }
    // Reject non-numeric keywords rather than silently returning 0px
    let first = t.as_bytes()[0];
    if !(first.is_ascii_digit() || first == b'.' || first == b'-' || first == b'+') {
        return Length::Auto;
    }
    Length::Px(parse_px(t, font_size, vw, vh))
}

fn parse_px(s: &str, font_size: f32, vw: f32, vh: f32) -> f32 {
    let t = s.trim();
    if t.starts_with("calc(") || t.starts_with("min(") || t.starts_with("max(") || t.starts_with("clamp(") {
        return eval_math_expr_with_ref(t, font_size, vw, vh, vw);
    }
    parse_px_simple(t, font_size, vw, vh)
}

fn parse_px_simple(t: &str, font_size: f32, vw: f32, vh: f32) -> f32 {
    if let Some(n) = t.strip_suffix("px") {
        n.parse::<f32>().unwrap_or(0.0)
    } else if let Some(n) = t.strip_suffix("rem") {
        n.parse::<f32>().unwrap_or(0.0) * 16.0
    } else if let Some(n) = t.strip_suffix("em") {
        n.parse::<f32>().unwrap_or(0.0) * font_size
    } else if let Some(n) = t.strip_suffix("pt") {
        n.parse::<f32>().unwrap_or(0.0) * (4.0 / 3.0)
    } else if let Some(n) = t.strip_suffix("pc") {
        n.parse::<f32>().unwrap_or(0.0) * 16.0
    } else if let Some(n) = t.strip_suffix("ch").or_else(|| t.strip_suffix("ex")) {
        n.parse::<f32>().unwrap_or(0.0) * font_size * 0.5
    } else if let Some(n) = t.strip_suffix("vmin") {
        n.parse::<f32>().unwrap_or(0.0) * vw.min(vh) / 100.0
    } else if let Some(n) = t.strip_suffix("vmax") {
        n.parse::<f32>().unwrap_or(0.0) * vw.max(vh) / 100.0
    } else if let Some(n) = t.strip_suffix("lvh").or_else(|| t.strip_suffix("dvh")).or_else(|| t.strip_suffix("svh")).or_else(|| t.strip_suffix("vh")) {
        n.parse::<f32>().unwrap_or(0.0) * vh / 100.0
    } else if let Some(n) = t.strip_suffix("lvw").or_else(|| t.strip_suffix("dvw")).or_else(|| t.strip_suffix("svw")).or_else(|| t.strip_suffix("vw")) {
        n.parse::<f32>().unwrap_or(0.0) * vw / 100.0
    } else if let Some(n) = t.strip_suffix("cm") {
        n.parse::<f32>().unwrap_or(0.0) * 37.795_276
    } else if let Some(n) = t.strip_suffix("mm") {
        n.parse::<f32>().unwrap_or(0.0) * 3.779_527_6
    } else if let Some(n) = t.strip_suffix("in") {
        n.parse::<f32>().unwrap_or(0.0) * 96.0
    } else {
        t.parse::<f32>().unwrap_or(0.0)
    }
}

fn eval_math_expr(expr: &str, font_size: f32, vw: f32, vh: f32) -> f32 {
    eval_math_expr_with_ref(expr, font_size, vw, vh, vw)
}

/// Evaluates nested CSS `calc(...)`, `min(...)`, `max(...)`, and `clamp(a, b, c)` expressions
/// with exact `%` resolution against `ref_size`.
pub fn eval_math_expr_with_ref(expr: &str, font_size: f32, vw: f32, vh: f32, ref_size: f32) -> f32 {
    let t = expr.trim();
    if let Some(inner) = t.strip_prefix("min(").and_then(|s| s.strip_suffix(')')) {
        return split_top_level(inner, ',')
            .into_iter()
            .map(|p| eval_math_expr_with_ref(p, font_size, vw, vh, ref_size))
            .fold(f32::INFINITY, f32::min);
    }
    if let Some(inner) = t.strip_prefix("max(").and_then(|s| s.strip_suffix(')')) {
        return split_top_level(inner, ',')
            .into_iter()
            .map(|p| eval_math_expr_with_ref(p, font_size, vw, vh, ref_size))
            .fold(f32::NEG_INFINITY, f32::max);
    }
    if let Some(inner) = t.strip_prefix("clamp(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<f32> = split_top_level(inner, ',')
            .into_iter()
            .map(|p| eval_math_expr_with_ref(p, font_size, vw, vh, ref_size))
            .collect();
        if parts.len() == 3 {
            return parts[1].clamp(parts[0], parts[2]);
        }
    }
    let body = t
        .strip_prefix("calc(")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(t)
        .trim();

    for (op_str, op) in [(" + ", '+'), (" - ", '-')] {
        if let Some(pos) = find_top_level_substr(body, op_str) {
            let l = eval_math_expr_with_ref(&body[..pos], font_size, vw, vh, ref_size);
            let r = eval_math_expr_with_ref(&body[pos + op_str.len()..], font_size, vw, vh, ref_size);
            return if op == '+' { l + r } else { l - r };
        }
    }
    for (op_str, op) in [(" * ", '*'), (" / ", '/')] {
        if let Some(pos) = find_top_level_substr(body, op_str) {
            let l = eval_math_expr_with_ref(&body[..pos], font_size, vw, vh, ref_size);
            let r = eval_math_expr_with_ref(&body[pos + op_str.len()..], font_size, vw, vh, ref_size);
            return if op == '*' { l * r } else if r.abs() > 1e-6 { l / r } else { 0.0 };
        }
    }
    if let Some(pct) = body.strip_suffix('%') {
        return pct.parse::<f32>().unwrap_or(0.0) * (ref_size / 100.0);
    }
    parse_px_simple(body, font_size, vw, vh)
}

fn find_top_level_substr(s: &str, needle: &str) -> Option<usize> {
    let mut depth = 0usize;
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ if depth == 0 && s[i..].starts_with(needle) => return Some(i),
            _ => {}
        }
    }
    None
}

fn parse_grid_track_single(tok: &str, font_size: f32, vw: f32, vh: f32) -> Option<GridTrack> {
    let mut t = tok.trim();
    if t.is_empty() || t.starts_with('[') {
        return None;
    }
    if let Some(mm) = t.strip_prefix("minmax(").and_then(|s| s.strip_suffix(')')) {
        let parts = split_top_level(mm, ',');
        t = parts.get(1).copied().unwrap_or("1fr").trim();
    }
    if let Some(fr) = t.strip_suffix("fr") {
        Some(GridTrack::Fr(fr.trim().parse::<f32>().unwrap_or(1.0).max(0.01)))
    } else if let Some(pct) = t.strip_suffix('%') {
        Some(GridTrack::Percent(pct.trim().parse::<f32>().unwrap_or(0.0)))
    } else if matches!(t, "auto" | "min-content" | "max-content") {
        Some(GridTrack::Auto)
    } else if t.ends_with("px")
        || t.ends_with("rem")
        || t.ends_with("em")
        || t.ends_with("vw")
        || t.ends_with("vh")
        || t.starts_with("calc(")
        || t.starts_with("min(")
        || t.starts_with("max(")
        || t.starts_with("clamp(")
    {
        Some(GridTrack::Px(parse_px(t, font_size, vw, vh)))
    } else if t == "0" {
        Some(GridTrack::Px(0.0))
    } else {
        Some(GridTrack::Fr(1.0))
    }
}

fn parse_grid_cols(v: &str, font_size: f32, vw: f32, vh: f32) -> Vec<GridTrack> {
    let mut tracks = Vec::new();
    let t = v.trim();
    if t == "none" || t == "auto" {
        return tracks;
    }
    for tok in split_css_values(t) {
        if tok.starts_with('[') {
            continue;
        }
        if let Some(inner) = tok.strip_prefix("repeat(").and_then(|s| s.strip_suffix(')')) {
            let parts = split_top_level(inner, ',');
            if parts.len() >= 2 {
                let count_str = parts[0].trim();
                let pattern_str = parts[1..].join(",");
                let count = if count_str == "auto-fill" || count_str == "auto-fit" {
                    let min_px = if let Some(mm) = pattern_str
                        .trim()
                        .strip_prefix("minmax(")
                        .and_then(|s| s.strip_suffix(')'))
                    {
                        let p = split_top_level(mm, ',');
                        parse_px(p.first().copied().unwrap_or("240px"), font_size, vw, vh).max(80.0)
                    } else {
                        240.0
                    };
                    ((vw / min_px).floor() as usize).clamp(1, 12)
                } else {
                    count_str.parse::<usize>().unwrap_or(1).clamp(1, 24)
                };
                let sub: Vec<GridTrack> = split_css_values(&pattern_str)
                    .into_iter()
                    .filter_map(|st_tok| parse_grid_track_single(st_tok, font_size, vw, vh))
                    .collect();
                for _ in 0..count {
                    tracks.extend_from_slice(&sub);
                    if tracks.len() >= 24 {
                        tracks.truncate(24);
                        break;
                    }
                }
                continue;
            }
        }
        if let Some(tr) = parse_grid_track_single(tok, font_size, vw, vh) {
            tracks.push(tr);
        }
    }
    tracks
}

fn parse_box_shadow(v: &str, font_size: f32, vw: f32, vh: f32, cur: SkColor) -> Option<BoxShadow> {
    let mut nums = Vec::new();
    let mut color = SkColor::rgba(0, 0, 0, 40);
    for tok in split_css_values(v) {
        if let Some(c) = parse_color(tok, cur) {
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

fn parse_linear_gradient(v: &str, cur_color: SkColor) -> Option<LinearGradientSpec> {
    let inner = v.strip_prefix("linear-gradient(")?.strip_suffix(')')?;
    let parts = split_top_level(inner, ',');
    let mut angle_deg = 180.0f32;
    let mut start_idx = 0;
    if let Some(first) = parts.first().map(|s| s.trim()) {
        if let Some(deg) = first.strip_suffix("deg") {
            angle_deg = deg.parse::<f32>().unwrap_or(180.0);
            start_idx = 1;
        } else if first.starts_with("to ") {
            angle_deg = match first {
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
    for (i, raw) in color_parts.iter().enumerate() {
        let toks = split_css_values(raw.trim());
        let Some(c_tok) = toks.first() else { continue };
        if let Some(c) = parse_color(c_tok, cur_color) {
            let explicit_off = toks
                .get(1)
                .and_then(|p| p.strip_suffix('%'))
                .and_then(|n| n.parse::<f32>().ok())
                .map(|p| (p / 100.0).clamp(0.0, 1.0));
            let off = explicit_off.unwrap_or(i as f32 / (color_parts.len() - 1) as f32);
            stops.push(GradientStop { offset: off, color: c });
            // Support CSS Images Level 4 double-position color stops (e.g. `#0000 24% 71%`)
            if let Some(second_off) = toks
                .get(2)
                .and_then(|p| p.strip_suffix('%'))
                .and_then(|n| n.parse::<f32>().ok())
                .map(|p| (p / 100.0).clamp(0.0, 1.0))
            {
                stops.push(GradientStop { offset: second_off, color: c });
            }
        }
    }
    if stops.len() >= 2 {
        Some(LinearGradientSpec { angle_deg, stops })
    } else {
        None
    }
}

pub fn extract_css_url(v: &str) -> Option<String> {
    let idx = v.find("url(")?;
    let rest = &v[idx + 4..];
    let end = rest.find(')')?;
    let inner = rest[..end].trim().trim_matches(|c| c == '"' || c == '\'');
    if inner.is_empty() {
        None
    } else {
        Some(inner.to_string())
    }
}

pub fn parse_color(raw: &str, current_color: SkColor) -> Option<SkColor> {
    let s = raw.trim().to_ascii_lowercase();
    if s == "currentcolor" {
        return Some(current_color);
    }
    if let Some(inner) = s.strip_prefix("color-mix(").and_then(|x| x.strip_suffix(')')) {
        let parts = split_top_level(inner, ',');
        if parts.len() >= 3 {
            let c1_toks = split_css_values(parts[1].trim());
            let c2_toks = split_css_values(parts[2].trim());
            if let (Some(c1), Some(c2)) = (
                c1_toks.first().and_then(|t| parse_color(t, current_color)),
                c2_toks.first().and_then(|t| parse_color(t, current_color)),
            ) {
                let p1 = c1_toks
                    .get(1)
                    .and_then(|p| p.strip_suffix('%'))
                    .and_then(|n| n.parse::<f32>().ok())
                    .map(|p| (p / 100.0).clamp(0.0, 1.0))
                    .unwrap_or(0.5);
                let p2 = 1.0 - p1;
                let a = ((c1.a as f32 * p1 + c2.a as f32 * p2).round() as u8).clamp(0, 255);
                let r = if c2.a == 0 {
                    c1.r
                } else {
                    (c1.r as f32 * p1 + c2.r as f32 * p2).round() as u8
                };
                let g = if c2.a == 0 {
                    c1.g
                } else {
                    (c1.g as f32 * p1 + c2.g as f32 * p2).round() as u8
                };
                let b = if c2.a == 0 {
                    c1.b
                } else {
                    (c1.b as f32 * p1 + c2.b as f32 * p2).round() as u8
                };
                return Some(SkColor::rgba(r, g, b, a));
            }
        }
    }
    if let Some(hex) = s.strip_prefix('#') {
        return match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some(SkColor::rgb(r, g, b))
            }
            4 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                let a = u8::from_str_radix(&hex[3..4], 16).ok()? * 17;
                Some(SkColor::rgba(r, g, b, a))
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
        let parts: Vec<&str> = inner
            .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() >= 3 {
            let r = parts[0].parse::<f32>().ok()?.clamp(0.0, 255.0) as u8;
            let g = parts[1].parse::<f32>().ok()?.clamp(0.0, 255.0) as u8;
            let b = parts[2].parse::<f32>().ok()?.clamp(0.0, 255.0) as u8;
            let a = if parts.len() >= 4 {
                if let Some(pct) = parts[3].strip_suffix('%') {
                    ((pct.parse::<f32>().unwrap_or(100.0) / 100.0).clamp(0.0, 1.0) * 255.0).round() as u8
                } else {
                    let af = parts[3].parse::<f32>().unwrap_or(1.0);
                    if af <= 1.0 { (af * 255.0).round() as u8 } else { af.clamp(0.0, 255.0) as u8 }
                }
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
