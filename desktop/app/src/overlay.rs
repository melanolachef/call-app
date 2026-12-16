//! Native Win32 in-game voice overlay (zero WebView2, pure Rust rendering).
//!
//! Matches `desktop/src/overlay.rs` + `static/overlay.html` pixel-for-pixel in
//! behavior: transparent, always on top (`WS_EX_TOPMOST`), click-through to the
//! game (`WS_EX_TRANSPARENT`), never steals focus (`WS_EX_NOACTIVATE`), hidden
//! from taskbar/Alt-Tab (`WS_EX_TOOLWINDOW`), and supports all 5 positions:
//! `tl`, `tr`, `bl`, `br`, and `mid` ("No meio da tela (zoeira)").
//!
//! Layout and premultiplied-BGRA rendering run on every OS so unit tests cover
//! the full drawing pipeline on Linux CI as well as Windows.

#![cfg_attr(not(windows), allow(dead_code))]

use std::sync::Arc;

use crate::media::DecodedImage;

/// Corner/position choices matching `static/configuracoes.js` & `desktop/src/overlay.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayCorner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Middle,
}

impl OverlayCorner {
    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "tr" => Self::TopRight,
            "bl" => Self::BottomLeft,
            "br" => Self::BottomRight,
            "mid" => Self::Middle,
            _ => Self::TopLeft,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::TopLeft => "tl",
            Self::TopRight => "tr",
            Self::BottomLeft => "bl",
            Self::BottomRight => "br",
            Self::Middle => "mid",
        }
    }

    pub fn is_right(self) -> bool {
        matches!(self, Self::TopRight | Self::BottomRight)
    }

    pub fn is_bottom(self) -> bool {
        matches!(self, Self::BottomLeft | Self::BottomRight)
    }
}

/// One voice participant shown in the overlay.
#[derive(Clone, Debug)]
pub struct OverlayPerson {
    pub name: String,
    pub speaking: bool,
    pub muted: bool,
    pub photo: Option<Arc<DecodedImage>>,
}

/// Complete snapshot pushed from `engine.rs` whenever voice state or settings change.
#[derive(Clone, Debug)]
pub struct OverlayState {
    pub enabled: bool,
    pub corner: OverlayCorner,
    pub people: Vec<OverlayPerson>,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            enabled: false,
            corner: OverlayCorner::TopLeft,
            people: Vec::new(),
        }
    }
}

/// Work-area rectangle in screen pixels (matches Win32 `RECT`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkArea {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl WorkArea {
    pub fn width(self) -> i32 {
        (self.right - self.left).max(1)
    }

    pub fn height(self) -> i32 {
        (self.bottom - self.top).max(1)
    }
}

/// Computes `(x, y)` for a window of size `(w, h)` inside `area` for `corner`.
pub fn position_for(area: WorkArea, corner: OverlayCorner, w: i32, h: i32) -> (i32, i32) {
    const MARGIN: i32 = 16;
    if corner == OverlayCorner::Middle {
        let x = area.left + (area.width() - w) / 2;
        let y = area.top + (area.height() - h) / 2;
        return (x.max(area.left), y.max(area.top));
    }
    let x = if corner.is_right() {
        area.right - w - MARGIN
    } else {
        area.left + MARGIN
    };
    let y = if corner.is_bottom() {
        area.bottom - h - MARGIN
    } else {
        area.top + MARGIN
    };
    (x, y)
}

/// Premultiplied BGRA bitmap (32 bpp) ready for Win32 `UpdateLayeredWindow`.
pub struct OverlayBitmap {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, premultiplied `[B, G, R, A]` top-down.
    pub bgra: Vec<u8>,
}

impl OverlayBitmap {
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            bgra: vec![0u8; (width as usize) * (height as usize) * 4],
        }
    }

    #[inline]
    fn blend_pixel(&mut self, x: i32, y: i32, r: u8, g: u8, b: u8, a: f32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 || a <= 0.001 {
            return;
        }
        let sa = a.clamp(0.0, 1.0);
        let idx = ((y as u32 * self.width + x as u32) as usize) * 4;
        let db = self.bgra[idx] as f32 / 255.0;
        let dg = self.bgra[idx + 1] as f32 / 255.0;
        let dr = self.bgra[idx + 2] as f32 / 255.0;
        let da = self.bgra[idx + 3] as f32 / 255.0;

        let sr = (r as f32 / 255.0) * sa;
        let sg = (g as f32 / 255.0) * sa;
        let sb = (b as f32 / 255.0) * sa;
        let inv = 1.0 - sa;

        let out_a = sa + da * inv;
        let out_r = sr + dr * inv;
        let out_g = sg + dg * inv;
        let out_b = sb + db * inv;

        self.bgra[idx] = (out_b.clamp(0.0, 1.0) * 255.0).round() as u8;
        self.bgra[idx + 1] = (out_g.clamp(0.0, 1.0) * 255.0).round() as u8;
        self.bgra[idx + 2] = (out_r.clamp(0.0, 1.0) * 255.0).round() as u8;
        self.bgra[idx + 3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_rounded_rect(
        &mut self,
        x0: f32,
        y0: f32,
        w: f32,
        h: f32,
        radius: f32,
        color: (u8, u8, u8),
        alpha: f32,
    ) {
        let r = radius.min(w * 0.5).min(h * 0.5);
        let min_x = (x0.floor() as i32 - 1).max(0);
        let max_x = ((x0 + w).ceil() as i32 + 1).min(self.width as i32 - 1);
        let min_y = (y0.floor() as i32 - 1).max(0);
        let max_y = ((y0 + h).ceil() as i32 + 1).min(self.height as i32 - 1);

        let cx = x0 + w * 0.5;
        let cy = y0 + h * 0.5;
        let bx = w * 0.5 - r;
        let by = h * 0.5 - r;

        for py in min_y..=max_y {
            let dy = (py as f32 + 0.5 - cy).abs() - by;
            for px in min_x..=max_x {
                let dx = (px as f32 + 0.5 - cx).abs() - bx;
                let dist = (dx.max(0.0).hypot(dy.max(0.0))) + dx.max(dy).min(0.0) - r;
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.001 {
                    self.blend_pixel(px, py, color.0, color.1, color.2, alpha * cov);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_circle_avatar(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        ring_inner: f32,
        ring_outer: f32,
        speaking: bool,
        opacity: f32,
        photo: Option<&DecodedImage>,
        initial: char,
    ) {
        let total_r = radius + ring_outer;
        let min_x = ((cx - total_r - 1.0).floor() as i32).max(0);
        let max_x = ((cx + total_r + 1.0).ceil() as i32).min(self.width as i32 - 1);
        let min_y = ((cy - total_r - 1.0).floor() as i32).max(0);
        let max_y = ((cy + total_r + 1.0).ceil() as i32).min(self.height as i32 - 1);

        for py in min_y..=max_y {
            let dy = py as f32 + 0.5 - cy;
            for px in min_x..=max_x {
                let dx = px as f32 + 0.5 - cx;
                let d = dx.hypot(dy);
                if d > total_r + 0.75 {
                    continue;
                }

                // Outer speaking ring (#30D158) or dark shadow border
                if d > radius - 0.5 {
                    if speaking {
                        // Inner gap (#0b0c10) + outer green (#30D158)
                        let outer_cov = (total_r + 0.5 - d).clamp(0.0, 1.0);
                        let inner_edge = radius + ring_inner;
                        if d < inner_edge {
                            let cov = (d - (radius - 0.5)).clamp(0.0, 1.0);
                            self.blend_pixel(px, py, 11, 12, 16, opacity * cov);
                        } else {
                            let mix_green = (d - (inner_edge - 0.5)).clamp(0.0, 1.0);
                            if mix_green < 1.0 {
                                self.blend_pixel(
                                    px,
                                    py,
                                    11,
                                    12,
                                    16,
                                    opacity * (1.0 - mix_green) * outer_cov,
                                );
                            }
                            self.blend_pixel(px, py, 48, 209, 88, opacity * mix_green * outer_cov);
                        }
                    } else {
                        let shadow_r = radius + ring_inner;
                        if d <= shadow_r + 0.5 {
                            let cov = (shadow_r + 0.5 - d).clamp(0.0, 1.0)
                                * (d - (radius - 0.5)).clamp(0.0, 1.0);
                            self.blend_pixel(px, py, 0, 0, 0, opacity * 0.52 * cov);
                        }
                    }
                }

                // Avatar interior
                let face_cov = (radius + 0.5 - d).clamp(0.0, 1.0);
                if face_cov > 0.001 {
                    if let Some(img) = photo {
                        let u = ((dx / (radius * 2.0)) + 0.5).clamp(0.0, 0.999);
                        let v = ((dy / (radius * 2.0)) + 0.5).clamp(0.0, 0.999);
                        let (r, g, b, a) = sample_rgba(img, u, v);
                        self.blend_pixel(px, py, r, g, b, opacity * face_cov * (a as f32 / 255.0));
                    } else {
                        // Matches `.face` background `#5a5d66` with subtle vertical gradient
                        let t = ((dy / (radius * 2.0)) + 0.5).clamp(0.0, 1.0);
                        let r = (102.0 - t * 22.0) as u8;
                        let g = (106.0 - t * 22.0) as u8;
                        let b = (116.0 - t * 22.0) as u8;
                        self.blend_pixel(px, py, r, g, b, opacity * face_cov);
                    }
                }
            }
        }

        if photo.is_none() {
            let mut s = [0u8; 4];
            let label = initial.encode_utf8(&mut s);
            let font_px = (radius * 0.95).round().max(11.0) as i32;
            let mask = rasterize_text(label, font_px, true, (radius * 2.0) as u32);
            let tx = (cx - mask.width as f32 * 0.5).round() as i32;
            let ty = (cy - mask.height as f32 * 0.5).round() as i32;
            self.draw_text_mask(&mask, tx, ty, (255, 255, 255), opacity, false);
        }
    }

    fn draw_text_mask(
        &mut self,
        mask: &TextMask,
        x0: i32,
        y0: i32,
        color: (u8, u8, u8),
        opacity: f32,
        drop_shadow: bool,
    ) {
        if drop_shadow {
            for y in 0..mask.height {
                for x in 0..mask.width {
                    let a = mask.alpha[(y * mask.width + x) as usize] as f32 / 255.0;
                    if a > 0.02 {
                        self.blend_pixel(
                            x0 + x as i32,
                            y0 + y as i32 + 1,
                            0,
                            0,
                            0,
                            a * opacity * 0.65,
                        );
                    }
                }
            }
        }
        for y in 0..mask.height {
            for x in 0..mask.width {
                let a = mask.alpha[(y * mask.width + x) as usize] as f32 / 255.0;
                if a > 0.02 {
                    self.blend_pixel(
                        x0 + x as i32,
                        y0 + y as i32,
                        color.0,
                        color.1,
                        color.2,
                        a * opacity,
                    );
                }
            }
        }
    }

    /// Draws the red `#FF453A` muted microphone badge (circle + diagonal slash).
    fn draw_muted_icon(&mut self, cx: f32, cy: f32, size: f32, opacity: f32) {
        let r = size * 0.48;
        let stroke = (size * 0.14).max(1.8);
        let min_x = ((cx - r - 2.0).floor() as i32).max(0);
        let max_x = ((cx + r + 2.0).ceil() as i32).min(self.width as i32 - 1);
        let min_y = ((cy - r - 2.0).floor() as i32).max(0);
        let max_y = ((cy + r + 2.0).ceil() as i32).min(self.height as i32 - 1);

        for py in min_y..=max_y {
            let dy = py as f32 + 0.5 - cy;
            for px in min_x..=max_x {
                let dx = px as f32 + 0.5 - cx;
                let dist_ring = (dx.hypot(dy) - (r - stroke * 0.5)).abs() - stroke * 0.5;
                // Diagonal slash from top-left to bottom-right
                let slash_d = ((dx - dy).abs() / std::f32::consts::SQRT_2) - stroke * 0.55;
                let inside_slash = dx.hypot(dy) <= r;
                let d = if inside_slash {
                    dist_ring.min(slash_d)
                } else {
                    dist_ring
                };
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.01 {
                    self.blend_pixel(px, py, 255, 69, 58, opacity * cov);
                }
            }
        }
    }
}

fn sample_rgba(img: &DecodedImage, u: f32, v: f32) -> (u8, u8, u8, u8) {
    if img.width == 0 || img.height == 0 || img.rgba.len() < 4 {
        return (90, 93, 102, 255);
    }
    // Center-crop square (`background-size: cover`)
    let min_side = img.width.min(img.height) as f32;
    let ox = (img.width as f32 - min_side) * 0.5;
    let oy = (img.height as f32 - min_side) * 0.5;
    let sx = (ox + u * min_side).clamp(0.0, (img.width - 1) as f32) as u32;
    let sy = (oy + v * min_side).clamp(0.0, (img.height - 1) as f32) as u32;
    let idx = ((sy * img.width + sx) as usize) * 4;
    if idx + 3 < img.rgba.len() {
        (
            img.rgba[idx],
            img.rgba[idx + 1],
            img.rgba[idx + 2],
            img.rgba[idx + 3],
        )
    } else {
        (90, 93, 102, 255)
    }
}

/// Renders the entire overlay into a premultiplied BGRA bitmap sized for `corner`
/// and `people`. Returns `None` when the overlay is disabled or empty.
pub fn render_overlay(state: &OverlayState, area: WorkArea) -> Option<OverlayBitmap> {
    if !state.enabled || state.people.is_empty() {
        return None;
    }
    let people = &state.people[..state.people.len().min(12)];
    if state.corner == OverlayCorner::Middle {
        Some(render_middle_overlay(people, area))
    } else {
        Some(render_corner_overlay(people, state.corner))
    }
}

fn render_corner_overlay(people: &[OverlayPerson], corner: OverlayCorner) -> OverlayBitmap {
    const WIDTH: u32 = 256;
    const ROW_H: u32 = 38;
    const GAP: u32 = 6;
    const PAD: u32 = 6;

    let count = people.len() as u32;
    let height = PAD * 2 + count * ROW_H + count.saturating_sub(1) * GAP;
    let mut bmp = OverlayBitmap::new(WIDTH, height);
    let right = corner.is_right();

    for (i, person) in people.iter().enumerate() {
        let y0 = PAD as f32 + i as f32 * (ROW_H + GAP) as f32;
        let cy = y0 + ROW_H as f32 * 0.5;
        let opacity = if person.speaking { 1.0 } else { 0.62 };
        let initial = person
            .name
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .next()
            .unwrap_or('?');

        let face_r = 15.0;
        let face_cx = if right {
            WIDTH as f32 - PAD as f32 - face_r - 4.0
        } else {
            PAD as f32 + face_r + 4.0
        };
        bmp.draw_circle_avatar(
            face_cx,
            cy,
            face_r,
            2.0,
            4.0,
            person.speaking,
            opacity,
            person.photo.as_deref(),
            initial,
        );

        let max_label_w = if person.muted { 156 } else { 176 };
        let mask = rasterize_text(&person.name, 13, true, max_label_w);
        let pill_w = (mask.width as f32 + 18.0).min(max_label_w as f32 + 18.0);
        let pill_h = (mask.height as f32 + 8.0).max(24.0);
        let pill_y = cy - pill_h * 0.5;
        let pill_x = if right {
            face_cx - face_r - 4.0 - 8.0 - pill_w
        } else {
            face_cx + face_r + 4.0 + 8.0
        };

        bmp.fill_rounded_rect(
            pill_x,
            pill_y,
            pill_w,
            pill_h,
            6.0,
            (0, 0, 0),
            0.64 * opacity,
        );
        let text_x = (pill_x + 9.0).round() as i32;
        let text_y = (cy - mask.height as f32 * 0.5).round() as i32;
        bmp.draw_text_mask(&mask, text_x, text_y, (255, 255, 255), opacity, true);

        if person.muted {
            let icon_cx = if right {
                pill_x - 12.0
            } else {
                pill_x + pill_w + 12.0
            };
            bmp.draw_muted_icon(icon_cx, cy, 15.0, opacity);
        }
    }

    bmp
}

/// "No meio da tela (zoeira)" — huge avatars centered on screen, speakers grow!
fn render_middle_overlay(people: &[OverlayPerson], area: WorkArea) -> OverlayBitmap {
    const CELL_W: u32 = 228;
    const CELL_H: u32 = 256;
    const GAP: u32 = 24;
    const PAD: u32 = 16;

    let max_w = ((area.width() as f32 * 0.85) as u32).max(CELL_W + PAD * 2);
    let max_cols = ((max_w - PAD * 2 + GAP) / (CELL_W + GAP)).clamp(1, 5);
    let cols = (people.len() as u32).min(max_cols).max(1);
    let rows = (people.len() as u32).div_ceil(cols);

    let width = PAD * 2 + cols * CELL_W + cols.saturating_sub(1) * GAP;
    let height = PAD * 2 + rows * CELL_H + rows.saturating_sub(1) * GAP;
    let mut bmp = OverlayBitmap::new(width, height);

    for (idx, person) in people.iter().enumerate() {
        let row = idx as u32 / cols;
        let col = idx as u32 % cols;
        // Center the last row if it has fewer items than `cols`
        let row_items = if row == rows - 1 {
            let rem = people.len() as u32 % cols;
            if rem == 0 {
                cols
            } else {
                rem
            }
        } else {
            cols
        };
        let row_w = row_items * CELL_W + row_items.saturating_sub(1) * GAP;
        let row_x0 = (width - row_w) / 2;

        let cx = row_x0 as f32 + col as f32 * (CELL_W + GAP) as f32 + CELL_W as f32 * 0.5;
        let cy = PAD as f32 + row as f32 * (CELL_H + GAP) as f32 + 104.0;
        let opacity = if person.speaking { 1.0 } else { 0.88 };
        let radius = if person.speaking { 92.0 } else { 82.0 };
        let initial = person
            .name
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .next()
            .unwrap_or('?');

        bmp.draw_circle_avatar(
            cx,
            cy,
            radius,
            5.0,
            10.0,
            person.speaking,
            opacity,
            person.photo.as_deref(),
            initial,
        );

        let mask = rasterize_text(&person.name, 22, true, CELL_W - 24);
        let pill_w = (mask.width as f32 + 26.0).min(CELL_W as f32 - 8.0);
        let pill_h = (mask.height as f32 + 10.0).max(34.0);
        let pill_x = cx - pill_w * 0.5;
        let pill_y = cy + 96.0 + 12.0;

        bmp.fill_rounded_rect(
            pill_x,
            pill_y,
            pill_w,
            pill_h,
            8.0,
            (0, 0, 0),
            0.68 * opacity,
        );
        let text_x = (cx - mask.width as f32 * 0.5).round() as i32;
        let text_y = (pill_y + (pill_h - mask.height as f32) * 0.5).round() as i32;
        bmp.draw_text_mask(&mask, text_x, text_y, (255, 255, 255), opacity, true);

        if person.muted {
            bmp.draw_muted_icon(cx + radius * 0.72, cy + radius * 0.72, 28.0, opacity);
        }
    }

    bmp
}

struct TextMask {
    width: u32,
    height: u32,
    alpha: Vec<u8>,
}

/// Rasterizes crisp antialiased text. On Windows uses native GDI (`Segoe UI`)
/// for full Unicode / PT-BR accent coverage and automatic ellipsis; on other
/// platforms uses a tiny pure-Rust fallback bitmap font so unit tests work.
fn rasterize_text(text: &str, font_px: i32, bold: bool, max_width: u32) -> TextMask {
    #[cfg(windows)]
    {
        if let Some(mask) = win::rasterize_text_gdi(text, font_px, bold, max_width) {
            return mask;
        }
    }
    let _ = bold;
    rasterize_text_fallback(text, font_px, max_width)
}

fn rasterize_text_fallback(text: &str, font_px: i32, max_width: u32) -> TextMask {
    let scale = ((font_px.max(10) as u32) / 7).max(1);
    let char_w = 6 * scale;
    let char_h = 7 * scale;
    let max_chars = (max_width / char_w.max(1)).max(1) as usize;
    let chars: Vec<char> = text.chars().take(max_chars).collect();
    let width = ((chars.len() as u32) * char_w).max(1).min(max_width.max(1));
    let height = char_h.max(1);
    let mut alpha = vec![0u8; (width * height) as usize];

    for (ci, ch) in chars.iter().enumerate() {
        let glyph = fallback_glyph(*ch);
        let base_x = ci as u32 * char_w;
        for (row, &bits) in glyph.iter().enumerate() {
            for col in 0..5u32 {
                if (bits & (1 << (4 - col))) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = base_x + col * scale + sx;
                            let py = row as u32 * scale + sy;
                            if px < width && py < height {
                                alpha[(py * width + px) as usize] = 255;
                            }
                        }
                    }
                }
            }
        }
    }

    TextMask {
        width,
        height,
        alpha,
    }
}

fn fallback_glyph(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0'..='9' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        ' ' => [0; 7],
        _ => [0x0E, 0x11, 0x01, 0x06, 0x04, 0x00, 0x04],
    }
}

/// Running background native overlay service (active on Windows; clean no-op elsewhere).
pub struct OverlayService {
    #[cfg(windows)]
    inner: Option<win::WinOverlay>,
}

impl OverlayService {
    pub fn start() -> Self {
        #[cfg(windows)]
        {
            if std::env::var_os("CI").is_some() {
                return Self { inner: None };
            }
            Self {
                inner: win::WinOverlay::start(),
            }
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }

    pub fn update(&self, state: OverlayState) {
        #[cfg(windows)]
        if let Some(inner) = self.inner.as_ref() {
            inner.update(state);
        }
        #[cfg(not(windows))]
        let _ = state;
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        PostMessageW, PostQuitMessage, PostThreadMessageW, RegisterClassW, SetWindowPos,
        ShowWindow, TranslateMessage, HWND_TOPMOST, MSG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_SHOWWINDOW, SW_HIDE, WM_APP, WM_DESTROY, WM_QUIT, WNDCLASSW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    use super::{position_for, render_overlay, OverlayBitmap, OverlayState, TextMask, WorkArea};

    const OVERLAY_CLASS: &str = "CPXCallNativeOverlayWnd";
    const WM_OVERLAY_UPDATE: u32 = WM_APP + 21;
    const SPI_GETWORKAREA: u32 = 0x0030;
    const ULW_ALPHA: u32 = 0x0000_0002;
    const AC_SRC_OVER: u8 = 0x00;
    const AC_SRC_ALPHA: u8 = 0x01;
    const DIB_RGB_COLORS: u32 = 0;
    const BI_RGB: u32 = 0;
    const TRANSPARENT_BK: i32 = 1;
    const FW_SEMIBOLD: i32 = 600;
    const FW_NORMAL: i32 = 400;
    const DEFAULT_CHARSET: u32 = 1;
    const OUT_DEFAULT_PRECIS: u32 = 0;
    const CLIP_DEFAULT_PRECIS: u32 = 0;
    const ANTIALIASED_QUALITY: u32 = 4;
    const DEFAULT_PITCH: u32 = 0;
    const DT_SINGLELINE: u32 = 0x0020;
    const DT_NOPREFIX: u32 = 0x0800;
    const DT_END_ELLIPSIS: u32 = 0x8000;
    const DT_CALCRECT: u32 = 0x0400;

    type Hdc = *mut c_void;
    type Hgdiobj = *mut c_void;
    type Hbitmap = *mut c_void;
    type Hfont = *mut c_void;

    #[repr(C)]
    struct BlendFunction {
        blend_op: u8,
        blend_flags: u8,
        source_constant_alpha: u8,
        alpha_format: u8,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    struct BitmapInfo {
        bmi_header: BitmapInfoHeader,
        bmi_colors: [u32; 1],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetDC(hwnd: HWND) -> Hdc;
        fn ReleaseDC(hwnd: HWND, hdc: Hdc) -> i32;
        fn SystemParametersInfoW(
            ui_action: u32,
            ui_param: u32,
            pv_param: *mut c_void,
            f_win_ini: u32,
        ) -> i32;
        fn UpdateLayeredWindow(
            hwnd: HWND,
            hdc_dst: Hdc,
            ppt_dst: *const POINT,
            psize: *const SIZE,
            hdc_src: Hdc,
            ppt_src: *const POINT,
            cr_key: u32,
            pblend: *const BlendFunction,
            dw_flags: u32,
        ) -> i32;
        fn DrawTextW(
            hdc: Hdc,
            lpch_text: *const u16,
            cch_text: i32,
            lprc: *mut RECT,
            format: u32,
        ) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(hdc: Hdc) -> Hdc;
        fn DeleteDC(hdc: Hdc) -> i32;
        fn SelectObject(hdc: Hdc, obj: Hgdiobj) -> Hgdiobj;
        fn DeleteObject(obj: Hgdiobj) -> i32;
        fn CreateDIBSection(
            hdc: Hdc,
            pbmi: *const BitmapInfo,
            usage: u32,
            ppv_bits: *mut *mut c_void,
            h_section: *mut c_void,
            offset: u32,
        ) -> Hbitmap;
        fn CreateFontW(
            c_height: i32,
            c_width: i32,
            c_escapement: i32,
            c_orientation: i32,
            c_weight: i32,
            b_italic: u32,
            b_underline: u32,
            b_strike_out: u32,
            i_char_set: u32,
            i_out_precision: u32,
            i_clip_precision: u32,
            i_quality: u32,
            i_pitch_and_family: u32,
            psz_face_name: *const u16,
        ) -> Hfont;
        fn SetBkMode(hdc: Hdc, mode: i32) -> i32;
        fn SetTextColor(hdc: Hdc, color: u32) -> u32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn primary_work_area() -> WorkArea {
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                (&mut rect as *mut RECT).cast::<c_void>(),
                0,
            );
        }
        WorkArea {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        }
    }

    /// Renders crisp antialiased white text on black using Windows GDI (`Segoe UI`)
    /// and extracts pixel luminance as an alpha mask.
    pub fn rasterize_text_gdi(
        text: &str,
        font_px: i32,
        bold: bool,
        max_width: u32,
    ) -> Option<TextMask> {
        if text.is_empty() || max_width == 0 {
            return None;
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        let face = to_wide("Segoe UI");
        unsafe {
            let screen_dc = GetDC(null_mut());
            let mem_dc = CreateCompatibleDC(screen_dc);
            let _ = ReleaseDC(null_mut(), screen_dc);
            if mem_dc.is_null() {
                return None;
            }
            let font = CreateFontW(
                -font_px.max(10),
                0,
                0,
                0,
                if bold { FW_SEMIBOLD } else { FW_NORMAL },
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                DEFAULT_PITCH,
                face.as_ptr(),
            );
            let old_font = if !font.is_null() {
                SelectObject(mem_dc, font)
            } else {
                null_mut()
            };

            let mut calc = RECT {
                left: 0,
                top: 0,
                right: max_width as i32,
                bottom: 0,
            };
            let _ = DrawTextW(
                mem_dc,
                wide.as_ptr(),
                wide.len() as i32,
                &mut calc,
                DT_SINGLELINE | DT_NOPREFIX | DT_CALCRECT,
            );
            let w = ((calc.right - calc.left).max(1) as u32).min(max_width);
            let h = ((calc.bottom - calc.top).max(font_px)).max(1) as u32;

            let bmi = BitmapInfo {
                bmi_header: BitmapInfoHeader {
                    bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                    bi_width: w as i32,
                    bi_height: -(h as i32), // top-down
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: BI_RGB,
                    bi_size_image: 0,
                    bi_x_pels_per_meter: 0,
                    bi_y_pels_per_meter: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                },
                bmi_colors: [0],
            };
            let mut bits: *mut c_void = null_mut();
            let dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if dib.is_null() || bits.is_null() {
                if !old_font.is_null() {
                    let _ = SelectObject(mem_dc, old_font);
                }
                if !font.is_null() {
                    let _ = DeleteObject(font);
                }
                let _ = DeleteDC(mem_dc);
                return None;
            }
            let old_bmp = SelectObject(mem_dc, dib);
            let byte_len = (w as usize) * (h as usize) * 4;
            let raw = std::slice::from_raw_parts_mut(bits.cast::<u8>(), byte_len);
            raw.fill(0);

            let _ = SetBkMode(mem_dc, TRANSPARENT_BK);
            let _ = SetTextColor(mem_dc, 0x00FF_FFFF);
            let mut draw_rc = RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            };
            let _ = DrawTextW(
                mem_dc,
                wide.as_ptr(),
                wide.len() as i32,
                &mut draw_rc,
                DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );

            let mut alpha = vec![0u8; (w as usize) * (h as usize)];
            for (i, dst) in alpha.iter_mut().enumerate() {
                let p = i * 4;
                *dst = raw[p].max(raw[p + 1]).max(raw[p + 2]);
            }

            let _ = SelectObject(mem_dc, old_bmp);
            let _ = DeleteObject(dib);
            if !old_font.is_null() {
                let _ = SelectObject(mem_dc, old_font);
            }
            if !font.is_null() {
                let _ = DeleteObject(font);
            }
            let _ = DeleteDC(mem_dc);

            Some(TextMask {
                width: w,
                height: h,
                alpha,
            })
        }
    }

    fn apply_bitmap_to_window(hwnd: HWND, x: i32, y: i32, bmp: &OverlayBitmap) {
        unsafe {
            let screen_dc = GetDC(null_mut());
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_null() {
                let _ = ReleaseDC(null_mut(), screen_dc);
                return;
            }
            let bmi = BitmapInfo {
                bmi_header: BitmapInfoHeader {
                    bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                    bi_width: bmp.width as i32,
                    bi_height: -(bmp.height as i32), // top-down DIB
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: BI_RGB,
                    bi_size_image: 0,
                    bi_x_pels_per_meter: 0,
                    bi_y_pels_per_meter: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                },
                bmi_colors: [0],
            };
            let mut bits: *mut c_void = null_mut();
            let dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if !dib.is_null() && !bits.is_null() {
                let old_bmp = SelectObject(mem_dc, dib);
                std::ptr::copy_nonoverlapping(bmp.bgra.as_ptr(), bits.cast::<u8>(), bmp.bgra.len());
                let dst = POINT { x, y };
                let size = SIZE {
                    cx: bmp.width as i32,
                    cy: bmp.height as i32,
                };
                let src = POINT { x: 0, y: 0 };
                let blend = BlendFunction {
                    blend_op: AC_SRC_OVER,
                    blend_flags: 0,
                    source_constant_alpha: 255,
                    alpha_format: AC_SRC_ALPHA,
                };
                let _ = UpdateLayeredWindow(
                    hwnd, screen_dc, &dst, &size, mem_dc, &src, 0, &blend, ULW_ALPHA,
                );
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                let _ = SelectObject(mem_dc, old_bmp);
                let _ = DeleteObject(dib);
            }
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(null_mut(), screen_dc);
        }
    }

    thread_local! {
        static SHARED_STATE: std::cell::RefCell<Option<Arc<Mutex<OverlayState>>>> =
            const { std::cell::RefCell::new(None) };
    }

    pub struct WinOverlay {
        state: Arc<Mutex<OverlayState>>,
        hwnd: Arc<AtomicUsize>,
        tid: Arc<AtomicU32>,
        thread: Option<JoinHandle<()>>,
    }

    impl WinOverlay {
        pub fn start() -> Option<Self> {
            let state = Arc::new(Mutex::new(OverlayState::default()));
            let hwnd = Arc::new(AtomicUsize::new(0));
            let tid = Arc::new(AtomicU32::new(0));
            let s_c = state.clone();
            let h_c = hwnd.clone();
            let t_c = tid.clone();
            let thread = std::thread::Builder::new()
                .name("cpx-win-overlay".to_owned())
                .spawn(move || run_loop(s_c, h_c, t_c))
                .ok()?;
            Some(Self {
                state,
                hwnd,
                tid,
                thread: Some(thread),
            })
        }

        pub fn update(&self, next: OverlayState) {
            if let Ok(mut guard) = self.state.lock() {
                *guard = next;
            }
            let raw = self.hwnd.load(Ordering::Relaxed);
            if raw != 0 {
                unsafe {
                    let _ = PostMessageW(raw as HWND, WM_OVERLAY_UPDATE, 0, 0);
                }
            }
        }
    }

    impl Drop for WinOverlay {
        fn drop(&mut self) {
            let tid = self.tid.load(Ordering::Relaxed);
            if tid != 0 {
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
                }
            }
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    fn run_loop(
        state: Arc<Mutex<OverlayState>>,
        hwnd_out: Arc<AtomicUsize>,
        tid_out: Arc<AtomicU32>,
    ) {
        tid_out.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
        SHARED_STATE.with(|c| {
            *c.borrow_mut() = Some(state);
        });

        let class_w = to_wide(OVERLAY_CLASS);
        let hinst = unsafe { GetModuleHandleW(null()) };
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(overlay_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_w.as_ptr(),
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let ex_style =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                class_w.as_ptr(),
                class_w.as_ptr(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            )
        };
        if hwnd.is_null() {
            SHARED_STATE.with(|c| *c.borrow_mut() = None);
            return;
        }
        hwnd_out.store(hwnd as usize, Ordering::Relaxed);
        unsafe {
            let _ = PostMessageW(hwnd, WM_OVERLAY_UPDATE, 0, 0);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
            let _ = DestroyWindow(hwnd);
        }
        hwnd_out.store(0, Ordering::Relaxed);
        SHARED_STATE.with(|c| *c.borrow_mut() = None);
    }

    unsafe extern "system" fn overlay_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_OVERLAY_UPDATE => {
                let snap = SHARED_STATE.with(|c| {
                    c.borrow()
                        .as_ref()
                        .and_then(|s| s.lock().ok().map(|g| g.clone()))
                });
                if let Some(state) = snap {
                    let area = primary_work_area();
                    if let Some(bmp) = render_overlay(&state, area) {
                        let (x, y) =
                            position_for(area, state.corner, bmp.width as i32, bmp.height as i32);
                        apply_bitmap_to_window(hwnd, x, y, &bmp);
                    } else {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                }
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_people() -> Vec<OverlayPerson> {
        vec![
            OverlayPerson {
                name: "Lucas".to_owned(),
                speaking: true,
                muted: false,
                photo: None,
            },
            OverlayPerson {
                name: "Renan".to_owned(),
                speaking: false,
                muted: true,
                photo: None,
            },
        ]
    }

    #[test]
    fn parses_all_five_overlay_positions() {
        for (raw, expected) in [
            ("tl", OverlayCorner::TopLeft),
            ("tr", OverlayCorner::TopRight),
            ("bl", OverlayCorner::BottomLeft),
            ("br", OverlayCorner::BottomRight),
            ("mid", OverlayCorner::Middle),
            ("invalid", OverlayCorner::TopLeft),
        ] {
            assert_eq!(OverlayCorner::parse(raw), expected);
        }
    }

    #[test]
    fn positions_overlay_in_every_corner_and_middle() {
        let area = WorkArea {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert_eq!(
            position_for(area, OverlayCorner::TopLeft, 256, 120),
            (16, 16)
        );
        assert_eq!(
            position_for(area, OverlayCorner::TopRight, 256, 120),
            (1920 - 256 - 16, 16)
        );
        assert_eq!(
            position_for(area, OverlayCorner::BottomLeft, 256, 120),
            (16, 1040 - 120 - 16)
        );
        assert_eq!(
            position_for(area, OverlayCorner::BottomRight, 256, 120),
            (1920 - 256 - 16, 1040 - 120 - 16)
        );
        assert_eq!(
            position_for(area, OverlayCorner::Middle, 500, 300),
            (710, 370)
        );
    }

    #[test]
    fn renders_green_speaking_ring_and_middle_mode() {
        let area = WorkArea {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let off = OverlayState {
            enabled: false,
            corner: OverlayCorner::TopLeft,
            people: sample_people(),
        };
        assert!(render_overlay(&off, area).is_none());

        let on = OverlayState {
            enabled: true,
            corner: OverlayCorner::TopLeft,
            people: sample_people(),
        };
        let bmp = render_overlay(&on, area).expect("corner overlay");
        assert_eq!(bmp.width, 256);
        assert!(bmp.height >= 80);
        // Check that green speaking ring pixels (#30D158 -> G dominates R and B) exist.
        let mut has_green = false;
        let mut has_red = false;
        let mut idx = 0;
        while idx + 3 < bmp.bgra.len() {
            let (_b, g, r, a) = (
                bmp.bgra[idx],
                bmp.bgra[idx + 1],
                bmp.bgra[idx + 2],
                bmp.bgra[idx + 3],
            );
            if a > 200 && g > 180 && r < 80 {
                has_green = true;
            }
            if a > 100 && r > 120 && g < 60 {
                has_red = true;
            }
            idx += 4;
        }
        assert!(has_green, "speaking ring should paint green #30D158");
        assert!(has_red, "muted badge should paint red #FF453A");

        let mid = OverlayState {
            enabled: true,
            corner: OverlayCorner::Middle,
            people: sample_people(),
        };
        let mid_bmp = render_overlay(&mid, area).expect("mid overlay");
        assert!(mid_bmp.width >= 480);
        assert!(mid_bmp.height >= 260);
    }
}
