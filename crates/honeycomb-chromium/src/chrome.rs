//! Lightweight vector-rendered Chromium-style Browser Chrome drawn via `honeycomb-skia`.

use honeycomb_skia::{SkCanvas, SkColor, SkFont, SkPaint, SkRRect, SkRect};

pub const CHROME_HEIGHT: f32 = 76.0;
const TAB_BAR_H: f32 = 34.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChromeAction {
    None,
    Back,
    Forward,
    Reload,
    NewTab,
    SelectTab(usize),
    CloseTab(usize),
    FocusAddressBar,
}

pub struct ChromeState<'a> {
    pub tabs: &'a [(String, bool)], // (title, active)
    pub address_text: &'a str,
    pub address_focused: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub is_secure: bool,
    pub width: f32,
}

pub fn draw_chrome(canvas: &mut SkCanvas<'_>, state: &ChromeState<'_>) {
    // Tab strip background
    canvas.draw_rect(
        SkRect::from_xywh(0.0, 0.0, state.width, TAB_BAR_H),
        &SkPaint::fill(SkColor::rgb(28, 32, 42)),
    );

    // Draw tabs
    let mut tx = 10.0f32;
    let tab_w = 180.0f32.min(((state.width - 60.0) / state.tabs.len().max(1) as f32).max(90.0));
    for (title, active) in state.tabs {
        let bg = if *active {
            SkColor::rgb(44, 50, 64)
        } else {
            SkColor::rgb(33, 38, 49)
        };
        let r = SkRect::from_xywh(tx, 5.0, tab_w - 6.0, TAB_BAR_H - 5.0);
        canvas.draw_rrect(SkRRect::from_rect_xy(r, 8.0, 8.0), &SkPaint::fill(bg));
        let label = if title.is_empty() { "New Tab" } else { title.as_str() };
        let clipped: String = label.chars().take(18).collect();
        canvas.draw_text(
            &clipped,
            tx + 10.0,
            13.0,
            SkFont::new(12.0).with_bold(*active),
            if *active { SkColor::rgb(248, 250, 252) } else { SkColor::rgb(160, 174, 192) },
        );
        // Close x
        canvas.draw_text(
            "×",
            tx + tab_w - 22.0,
            13.0,
            SkFont::new(12.0),
            SkColor::rgb(148, 163, 184),
        );
        tx += tab_w;
    }

    // New tab `+` button
    canvas.draw_rrect(
        SkRRect::from_rect_xy(SkRect::from_xywh(tx + 4.0, 7.0, 24.0, 22.0), 6.0, 6.0),
        &SkPaint::fill(SkColor::rgb(51, 58, 74)),
    );
    canvas.draw_text("+", tx + 12.0, 12.0, SkFont::new(14.0), SkColor::rgb(226, 232, 240));

    // Toolbar background
    canvas.draw_rect(
        SkRect::from_xywh(0.0, TAB_BAR_H, state.width, CHROME_HEIGHT - TAB_BAR_H),
        &SkPaint::fill(SkColor::rgb(44, 50, 64)),
    );
    // Bottom divider
    canvas.draw_rect(
        SkRect::from_xywh(0.0, CHROME_HEIGHT - 1.0, state.width, 1.0),
        &SkPaint::fill(SkColor::rgb(64, 72, 90)),
    );

    // Nav buttons: Back, Forward, Reload
    draw_nav_btn(canvas, 10.0, TAB_BAR_H + 7.0, "←", state.can_go_back);
    draw_nav_btn(canvas, 42.0, TAB_BAR_H + 7.0, "→", state.can_go_forward);
    draw_nav_btn(canvas, 74.0, TAB_BAR_H + 7.0, "↻", true);

    // Address bar pill
    let addr_x = 112.0;
    let addr_w = (state.width - addr_x - 14.0).max(120.0);
    let addr_r = SkRect::from_xywh(addr_x, TAB_BAR_H + 6.0, addr_w, 30.0);
    canvas.draw_rrect(
        SkRRect::from_rect_xy(addr_r, 15.0, 15.0),
        &SkPaint::fill(SkColor::rgb(26, 30, 40)),
    );
    let border_col = if state.address_focused {
        SkColor::rgb(245, 158, 11) // Honeycomb amber focus ring
    } else {
        SkColor::rgb(71, 85, 105)
    };
    canvas.draw_rrect(
        SkRRect::from_rect_xy(addr_r, 15.0, 15.0),
        &SkPaint::stroke(border_col, if state.address_focused { 1.8 } else { 1.0 }),
    );

    // Security indicator dot
    let dot_col = if state.is_secure {
        SkColor::rgb(34, 197, 94)
    } else {
        SkColor::rgb(148, 163, 184)
    };
    canvas.draw_circle(addr_x + 15.0, TAB_BAR_H + 21.0, 4.0, &SkPaint::fill(dot_col));

    let display_url = if state.address_focused {
        format!("{}|", state.address_text)
    } else {
        state.address_text.to_string()
    };
    canvas.draw_text(
        &display_url,
        addr_x + 28.0,
        TAB_BAR_H + 15.0,
        SkFont::new(13.0),
        SkColor::rgb(241, 245, 249),
    );
}

fn draw_nav_btn(canvas: &mut SkCanvas<'_>, x: f32, y: f32, glyph: &str, enabled: bool) {
    let r = SkRect::from_xywh(x, y, 26.0, 26.0);
    canvas.draw_rrect(
        SkRRect::from_rect_xy(r, 6.0, 6.0),
        &SkPaint::fill(SkColor::rgb(55, 63, 81)),
    );
    let col = if enabled {
        SkColor::rgb(241, 245, 249)
    } else {
        SkColor::rgb(100, 116, 139)
    };
    canvas.draw_text(glyph, x + 8.0, y + 7.0, SkFont::new(14.0), col);
}

pub fn hit_test_chrome(x: f32, y: f32, tab_count: usize, width: f32) -> ChromeAction {
    if y >= CHROME_HEIGHT {
        return ChromeAction::None;
    }
    if y < TAB_BAR_H {
        let tab_w = 180.0f32.min(((width - 60.0) / tab_count.max(1) as f32).max(90.0));
        let mut tx = 10.0;
        for i in 0..tab_count {
            if x >= tx && x < tx + tab_w - 6.0 {
                if x >= tx + tab_w - 28.0 {
                    return ChromeAction::CloseTab(i);
                }
                return ChromeAction::SelectTab(i);
            }
            tx += tab_w;
        }
        if x >= tx && x <= tx + 32.0 {
            return ChromeAction::NewTab;
        }
        return ChromeAction::None;
    }
    if x >= 10.0 && x <= 36.0 {
        return ChromeAction::Back;
    }
    if x >= 42.0 && x <= 68.0 {
        return ChromeAction::Forward;
    }
    if x >= 74.0 && x <= 100.0 {
        return ChromeAction::Reload;
    }
    if x >= 112.0 {
        return ChromeAction::FocusAddressBar;
    }
    ChromeAction::None
}
