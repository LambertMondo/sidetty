//! Dessin procédural au pixel près des caractères géométriques du terminal :
//! - Box Drawing (`U+2500..=U+257F`) : cadres nets et raccords sans couture (`─│╭╮╯╰├┤┬┴┼═║…`)
//! - Block Elements (`U+2580..=U+259F`) : blocs, logo SIDETTY, barres et trames (`█▀▄▌▐░▒▓…`)
//! - Braille Patterns (`U+2800..=U+28FF`) : indicateurs animés (`⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏…`)
//!
//! Dessiner ces glyphes directement dans le rectangle exact de la cellule évite
//! tout décalage ou interstice entre cellules voisines, quelle que soit la police
//! ou le facteur d'échelle Wayland.

pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub stride: usize,
    pub x0: usize,
    pub y0: usize,
    pub w: usize,
    pub h: usize,
    pub fg: (u8, u8, u8),
}

impl<'a> Canvas<'a> {
    #[inline]
    pub fn pack(r: u8, g: u8, b: u8) -> u32 {
        ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
    }

    #[inline]
    pub fn blend_pixel(&mut self, lx: usize, ly: usize, alpha: u8) {
        if lx >= self.w || ly >= self.h || alpha == 0 {
            return;
        }
        let idx = (self.y0 + ly) * self.stride + (self.x0 + lx);
        if idx >= self.pixels.len() {
            return;
        }
        if alpha == 255 {
            self.pixels[idx] = Self::pack(self.fg.0, self.fg.1, self.fg.2);
            return;
        }
        let dst = self.pixels[idx];
        let dr = ((dst >> 16) & 0xff) as u32;
        let dg = ((dst >> 8) & 0xff) as u32;
        let db = (dst & 0xff) as u32;
        let a = alpha as u32;
        let inv = 255 - a;
        let r = ((self.fg.0 as u32 * a + dr * inv + 127) / 255) as u8;
        let g = ((self.fg.1 as u32 * a + dg * inv + 127) / 255) as u8;
        let b = ((self.fg.2 as u32 * a + db * inv + 127) / 255) as u8;
        self.pixels[idx] = Self::pack(r, g, b);
    }

    #[inline]
    pub fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, alpha: u8) {
        if w == 0 || h == 0 || alpha == 0 {
            return;
        }
        let x1 = (x + w).min(self.w);
        let y1 = (y + h).min(self.h);
        if alpha == 255 {
            let color = Self::pack(self.fg.0, self.fg.1, self.fg.2);
            for py in y..y1 {
                let row = (self.y0 + py) * self.stride + self.x0;
                for px in x..x1 {
                    let idx = row + px;
                    if idx < self.pixels.len() {
                        self.pixels[idx] = color;
                    }
                }
            }
        } else {
            for py in y..y1 {
                for px in x..x1 {
                    self.blend_pixel(px, py, alpha);
                }
            }
        }
    }
}

/// Tente de dessiner `ch` de façon procédurale. Renvoie `true` si dessiné.
pub fn draw_procedural(canvas: &mut Canvas<'_>, ch: char, scale: f32) -> bool {
    let cp = ch as u32;
    match cp {
        0x2500..=0x257F => draw_box_drawing(canvas, ch, scale),
        0x2580..=0x259F => draw_block_element(canvas, ch),
        0x2800..=0x28FF => draw_braille(canvas, cp - 0x2800),
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stroke {
    None,
    Light,
    Heavy,
    Double,
}

fn draw_box_drawing(c: &mut Canvas<'_>, ch: char, scale: f32) -> bool {
    let light = (scale.round() as usize).clamp(1, (c.w / 3).max(1));
    let heavy = (light * 2).min((c.w / 2).max(1));
    let cx = c.w / 2;
    let cy = c.h / 2;

    // Coins arrondis (╭ ╮ ╯ ╰) — très utilisés par les cartes de sidetty-tui.
    if matches!(ch, '╭' | '╮' | '╯' | '╰') {
        draw_rounded_corner(c, ch, light);
        return true;
    }

    // Lignes en pointillés / tirets.
    match ch {
        '┄' | '┅' | '┈' | '┉' => {
            let t = if matches!(ch, '┅' | '┉') { heavy } else { light };
            let dashes = if matches!(ch, '┄' | '┅') { 3 } else { 4 };
            let y = cy.saturating_sub(t / 2);
            let step = (c.w as f32) / (dashes as f32);
            for i in 0..dashes {
                let x0 = (i as f32 * step).round() as usize;
                let dw = (step * 0.6).round().max(1.0) as usize;
                c.fill_rect(x0, y, dw, t, 255);
            }
            return true;
        }
        '┆' | '┇' | '┊' | '┋' => {
            let t = if matches!(ch, '┇' | '┋') { heavy } else { light };
            let dashes = if matches!(ch, '┆' | '┇') { 3 } else { 4 };
            let x = cx.saturating_sub(t / 2);
            let step = (c.h as f32) / (dashes as f32);
            for i in 0..dashes {
                let y0 = (i as f32 * step).round() as usize;
                let dh = (step * 0.6).round().max(1.0) as usize;
                c.fill_rect(x, y0, t, dh, 255);
            }
            return true;
        }
        '╌' | '╍' => {
            let t = if ch == '╍' { heavy } else { light };
            let y = cy.saturating_sub(t / 2);
            let half = c.w / 2;
            let dw = (half * 2 / 3).max(1);
            c.fill_rect(0, y, dw, t, 255);
            c.fill_rect(half, y, dw, t, 255);
            return true;
        }
        '╎' | '╏' => {
            let t = if ch == '╏' { heavy } else { light };
            let x = cx.saturating_sub(t / 2);
            let half = c.h / 2;
            let dh = (half * 2 / 3).max(1);
            c.fill_rect(x, 0, t, dh, 255);
            c.fill_rect(x, half, t, dh, 255);
            return true;
        }
        '╱' | '╲' | '╳' => {
            draw_diagonal(c, ch, light);
            return true;
        }
        _ => {}
    }

    let Some((left, right, up, down)) = box_strokes(ch) else {
        return false;
    };

    let h_gap = (light * 2).min((c.h / 3).max(2));
    let v_gap = (light * 2).min((c.w / 3).max(2));
    let y_mid = cy.saturating_sub(light / 2);
    let x_mid = cx.saturating_sub(light / 2);
    let y_top = cy.saturating_sub(h_gap / 2 + light / 2);
    let y_bot = (cy + h_gap / 2).min(c.h.saturating_sub(light));
    let x_left = cx.saturating_sub(v_gap / 2 + light / 2);
    let x_right = (cx + v_gap / 2).min(c.w.saturating_sub(light));

    let v_thick = match (up, down) {
        (Stroke::Heavy, _) | (_, Stroke::Heavy) => heavy,
        (Stroke::Double, _) | (_, Stroke::Double) => (x_right + light).saturating_sub(x_left),
        (Stroke::Light, _) | (_, Stroke::Light) => light,
        _ => 0,
    };
    let h_thick = match (left, right) {
        (Stroke::Heavy, _) | (_, Stroke::Heavy) => heavy,
        (Stroke::Double, _) | (_, Stroke::Double) => (y_bot + light).saturating_sub(y_top),
        (Stroke::Light, _) | (_, Stroke::Light) => light,
        _ => 0,
    };

    let center_x_start = if matches!(up, Stroke::Double) || matches!(down, Stroke::Double) {
        x_left
    } else if v_thick > 0 {
        cx.saturating_sub(v_thick / 2)
    } else {
        x_mid
    };
    let center_x_end = if matches!(up, Stroke::Double) || matches!(down, Stroke::Double) {
        x_right + light
    } else if v_thick > 0 {
        center_x_start + v_thick
    } else {
        x_mid + light
    };
    let center_y_start = if matches!(left, Stroke::Double) || matches!(right, Stroke::Double) {
        y_top
    } else if h_thick > 0 {
        cy.saturating_sub(h_thick / 2)
    } else {
        y_mid
    };
    let center_y_end = if matches!(left, Stroke::Double) || matches!(right, Stroke::Double) {
        y_bot + light
    } else if h_thick > 0 {
        center_y_start + h_thick
    } else {
        y_mid + light
    };

    // Bras gauche
    match left {
        Stroke::None => {}
        Stroke::Light => {
            let end = if right != Stroke::None { cx } else { center_x_end };
            c.fill_rect(0, cy.saturating_sub(light / 2), end, light, 255);
        }
        Stroke::Heavy => {
            let end = if right != Stroke::None { cx } else { center_x_end };
            c.fill_rect(0, cy.saturating_sub(heavy / 2), end, heavy, 255);
        }
        Stroke::Double => {
            let end_top = if up == Stroke::Double && right == Stroke::None { x_left + light } else if right == Stroke::None { center_x_end } else { cx };
            let end_bot = if down == Stroke::Double && right == Stroke::None { x_left + light } else if right == Stroke::None { center_x_end } else { cx };
            c.fill_rect(0, y_top, end_top, light, 255);
            c.fill_rect(0, y_bot, end_bot, light, 255);
        }
    }

    // Bras droit
    match right {
        Stroke::None => {}
        Stroke::Light => {
            let start = if left != Stroke::None { cx } else { center_x_start };
            c.fill_rect(start, cy.saturating_sub(light / 2), c.w.saturating_sub(start), light, 255);
        }
        Stroke::Heavy => {
            let start = if left != Stroke::None { cx } else { center_x_start };
            c.fill_rect(start, cy.saturating_sub(heavy / 2), c.w.saturating_sub(start), heavy, 255);
        }
        Stroke::Double => {
            let start_top = if up == Stroke::Double && left == Stroke::None { x_right } else if left == Stroke::None { center_x_start } else { cx };
            let start_bot = if down == Stroke::Double && left == Stroke::None { x_right } else if left == Stroke::None { center_x_start } else { cx };
            c.fill_rect(start_top, y_top, c.w.saturating_sub(start_top), light, 255);
            c.fill_rect(start_bot, y_bot, c.w.saturating_sub(start_bot), light, 255);
        }
    }

    // Bras haut
    match up {
        Stroke::None => {}
        Stroke::Light => {
            let end = if down != Stroke::None { cy } else { center_y_end };
            c.fill_rect(cx.saturating_sub(light / 2), 0, light, end, 255);
        }
        Stroke::Heavy => {
            let end = if down != Stroke::None { cy } else { center_y_end };
            c.fill_rect(cx.saturating_sub(heavy / 2), 0, heavy, end, 255);
        }
        Stroke::Double => {
            let end_l = if left == Stroke::Double && down == Stroke::None { y_top + light } else if down == Stroke::None { center_y_end } else { cy };
            let end_r = if right == Stroke::Double && down == Stroke::None { y_top + light } else if down == Stroke::None { center_y_end } else { cy };
            c.fill_rect(x_left, 0, light, end_l, 255);
            c.fill_rect(x_right, 0, light, end_r, 255);
        }
    }

    // Bras bas
    match down {
        Stroke::None => {}
        Stroke::Light => {
            let start = if up != Stroke::None { cy } else { center_y_start };
            c.fill_rect(cx.saturating_sub(light / 2), start, light, c.h.saturating_sub(start), 255);
        }
        Stroke::Heavy => {
            let start = if up != Stroke::None { cy } else { center_y_start };
            c.fill_rect(cx.saturating_sub(heavy / 2), start, heavy, c.h.saturating_sub(start), 255);
        }
        Stroke::Double => {
            let start_l = if left == Stroke::Double && up == Stroke::None { y_bot } else if up == Stroke::None { center_y_start } else { cy };
            let start_r = if right == Stroke::Double && up == Stroke::None { y_bot } else if up == Stroke::None { center_y_start } else { cy };
            c.fill_rect(x_left, start_l, light, c.h.saturating_sub(start_l), 255);
            c.fill_rect(x_right, start_r, light, c.h.saturating_sub(start_r), 255);
        }
    }

    true
}

fn draw_rounded_corner(c: &mut Canvas<'_>, ch: char, thickness: usize) {
    let cx_i = c.w / 2;
    let cy_i = c.h / 2;
    let cx = cx_i as f32 + (thickness as f32 - 1.0) * 0.5 - (thickness / 2) as f32;
    let cy = cy_i as f32 + (thickness as f32 - 1.0) * 0.5 - (thickness / 2) as f32;
    let max_r = cx_i.min(c.w.saturating_sub(cx_i + 1)).min(cy_i).min(c.h.saturating_sub(cy_i + 1)) as f32;
    let r = ((c.w.min(c.h) as f32) * 0.45).min(max_r).max(1.5);
    let half_t = (thickness as f32) * 0.5;

    // Centre du quart de cercle + prolongements droits vers les bords de la cellule.
    let (arc_cx, arc_cy, sx, sy) = match ch {
        '╭' => (cx + r, cy + r, 1.0_f32, 1.0_f32),
        '╮' => (cx - r, cy + r, -1.0_f32, 1.0_f32),
        '╯' => (cx - r, cy - r, -1.0_f32, -1.0_f32),
        '╰' => (cx + r, cy - r, 1.0_f32, -1.0_f32),
        _ => return,
    };

    for py in 0..c.h {
        let fy = py as f32;
        for px in 0..c.w {
            let fx = px as f32;
            let in_arc_x = if sx > 0.0 { fx <= arc_cx } else { fx >= arc_cx };
            let in_arc_y = if sy > 0.0 { fy <= arc_cy } else { fy >= arc_cy };

            let dist = if in_arc_x && in_arc_y {
                let dx = fx - arc_cx;
                let dy = fy - arc_cy;
                ((dx * dx + dy * dy).sqrt() - r).abs()
            } else if !in_arc_x && ((sy > 0.0 && fy <= arc_cy) || (sy < 0.0 && fy >= arc_cy)) {
                (fy - cy).abs()
            } else if !in_arc_y && ((sx > 0.0 && fx <= arc_cx) || (sx < 0.0 && fx >= arc_cx)) {
                (fx - cx).abs()
            } else {
                continue;
            };

            let cov = (half_t + 0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                c.blend_pixel(px, py, (cov * 255.0).round() as u8);
            }
        }
    }
}

fn draw_diagonal(c: &mut Canvas<'_>, ch: char, thickness: usize) {
    let w = c.w as f32;
    let h = c.h as f32;
    let half_t = (thickness as f32) * 0.55;
    let len = (w * w + h * h).sqrt().max(1.0);
    for py in 0..c.h {
        let fy = py as f32 + 0.5;
        for px in 0..c.w {
            let fx = px as f32 + 0.5;
            let mut cov = 0.0_f32;
            if matches!(ch, '╱' | '╳') {
                let d = ((h * fx + w * fy - w * h).abs()) / len;
                cov = cov.max((half_t + 0.5 - d).clamp(0.0, 1.0));
            }
            if matches!(ch, '╲' | '╳') {
                let d = ((h * fx - w * fy).abs()) / len;
                cov = cov.max((half_t + 0.5 - d).clamp(0.0, 1.0));
            }
            if cov > 0.0 {
                c.blend_pixel(px, py, (cov * 255.0).round() as u8);
            }
        }
    }
}

/// Décomposition `(gauche, droite, haut, bas)` pour les caractères Box Drawing.
fn box_strokes(ch: char) -> Option<(Stroke, Stroke, Stroke, Stroke)> {
    use Stroke::{Double as D, Heavy as H, Light as L, None as N};
    Some(match ch {
        '─' => (L, L, N, N),
        '━' => (H, H, N, N),
        '│' => (N, N, L, L),
        '┃' => (N, N, H, H),
        '┌' => (N, L, N, L),
        '┍' => (N, H, N, L),
        '┎' => (N, L, N, H),
        '┏' => (N, H, N, H),
        '┐' => (L, N, N, L),
        '┑' => (H, N, N, L),
        '┒' => (L, N, N, H),
        '┓' => (H, N, N, H),
        '└' => (N, L, L, N),
        '┕' => (N, H, L, N),
        '┖' => (N, L, H, N),
        '┗' => (N, H, H, N),
        '┘' => (L, N, L, N),
        '┙' => (H, N, L, N),
        '┚' => (L, N, H, N),
        '┛' => (H, N, H, N),
        '├' => (N, L, L, L),
        '┝' => (N, H, L, L),
        '┞' => (N, L, H, L),
        '┟' => (N, L, L, H),
        '┠' => (N, L, H, H),
        '┡' => (N, H, H, L),
        '┢' => (N, H, L, H),
        '┣' => (N, H, H, H),
        '┤' => (L, N, L, L),
        '┥' => (H, N, L, L),
        '┦' => (L, N, H, L),
        '┧' => (L, N, L, H),
        '┨' => (L, N, H, H),
        '┩' => (H, N, H, L),
        '┪' => (H, N, L, H),
        '┫' => (H, N, H, H),
        '┬' => (L, L, N, L),
        '┭' => (H, L, N, L),
        '┮' => (L, H, N, L),
        '┯' => (H, H, N, L),
        '┰' => (L, L, N, H),
        '┱' => (H, L, N, H),
        '┲' => (L, H, N, H),
        '┳' => (H, H, N, H),
        '┴' => (L, L, L, N),
        '┵' => (H, L, L, N),
        '┶' => (L, H, L, N),
        '┷' => (H, H, L, N),
        '┸' => (L, L, H, N),
        '┹' => (H, L, H, N),
        '┺' => (L, H, H, N),
        '┻' => (H, H, H, N),
        '┼' => (L, L, L, L),
        '┽' => (H, L, L, L),
        '┾' => (L, H, L, L),
        '┿' => (H, H, L, L),
        '╀' => (L, L, H, L),
        '╁' => (L, L, L, H),
        '╂' => (L, L, H, H),
        '╃' => (H, L, H, L),
        '╄' => (L, H, H, L),
        '╅' => (H, L, L, H),
        '╆' => (L, H, L, H),
        '╇' => (H, H, H, L),
        '╈' => (H, H, L, H),
        '╉' => (H, L, H, H),
        '╊' => (L, H, H, H),
        '╋' => (H, H, H, H),
        '═' => (D, D, N, N),
        '║' => (N, N, D, D),
        '╒' => (N, D, N, L),
        '╓' => (N, L, N, D),
        '╔' => (N, D, N, D),
        '╕' => (D, N, N, L),
        '╖' => (L, N, N, D),
        '╗' => (D, N, N, D),
        '╘' => (N, D, L, N),
        '╙' => (N, L, D, N),
        '╚' => (N, D, D, N),
        '╛' => (D, N, L, N),
        '╜' => (L, N, D, N),
        '╝' => (D, N, D, N),
        '╞' => (N, D, L, L),
        '╟' => (N, L, D, D),
        '╠' => (N, D, D, D),
        '╡' => (D, N, L, L),
        '╢' => (L, N, D, D),
        '╣' => (D, N, D, D),
        '╤' => (D, D, N, L),
        '╥' => (L, L, N, D),
        '╦' => (D, D, N, D),
        '╧' => (D, D, L, N),
        '╨' => (L, L, D, N),
        '╩' => (D, D, D, N),
        '╪' => (D, D, L, L),
        '╫' => (L, L, D, D),
        '╬' => (D, D, D, D),
        '╴' => (L, N, N, N),
        '╵' => (N, N, L, N),
        '╶' => (N, L, N, N),
        '╷' => (N, N, N, L),
        '╸' => (H, N, N, N),
        '╹' => (N, N, H, N),
        '╺' => (N, H, N, N),
        '╻' => (N, N, N, H),
        '╼' => (L, H, N, N),
        '╽' => (N, N, L, H),
        '╾' => (H, L, N, N),
        '╿' => (N, N, H, L),
        _ => return None,
    })
}

fn draw_block_element(c: &mut Canvas<'_>, ch: char) -> bool {
    let w = c.w;
    let h = c.h;
    let hw = w / 2;
    let hh = h / 2;
    match ch {
        '▀' => c.fill_rect(0, 0, w, hh, 255),
        '▁' => {
            let bh = (h / 8).max(1);
            c.fill_rect(0, h - bh, w, bh, 255);
        }
        '▂' => {
            let bh = (h * 2 / 8).max(1);
            c.fill_rect(0, h - bh, w, bh, 255);
        }
        '▃' => {
            let bh = (h * 3 / 8).max(1);
            c.fill_rect(0, h - bh, w, bh, 255);
        }
        '▄' => c.fill_rect(0, hh, w, h - hh, 255),
        '▅' => {
            let bh = (h * 5 / 8).max(1);
            c.fill_rect(0, h - bh, w, bh, 255);
        }
        '▆' => {
            let bh = (h * 6 / 8).max(1);
            c.fill_rect(0, h - bh, w, bh, 255);
        }
        '▇' => {
            let bh = (h * 7 / 8).max(1);
            c.fill_rect(0, h - bh, w, bh, 255);
        }
        '█' => c.fill_rect(0, 0, w, h, 255),
        '▉' => c.fill_rect(0, 0, (w * 7 / 8).max(1), h, 255),
        '▊' => c.fill_rect(0, 0, (w * 6 / 8).max(1), h, 255),
        '▋' => c.fill_rect(0, 0, (w * 5 / 8).max(1), h, 255),
        '▌' => c.fill_rect(0, 0, hw, h, 255),
        '▍' => c.fill_rect(0, 0, (w * 3 / 8).max(1), h, 255),
        '▎' => c.fill_rect(0, 0, (w * 2 / 8).max(1), h, 255),
        '▏' => c.fill_rect(0, 0, (w / 8).max(1), h, 255),
        '▐' => c.fill_rect(hw, 0, w - hw, h, 255),
        '░' => c.fill_rect(0, 0, w, h, 64),
        '▒' => c.fill_rect(0, 0, w, h, 128),
        '▓' => c.fill_rect(0, 0, w, h, 192),
        '▔' => c.fill_rect(0, 0, w, (h / 8).max(1), 255),
        '▕' => {
            let bw = (w / 8).max(1);
            c.fill_rect(w - bw, 0, bw, h, 255);
        }
        '▖' => c.fill_rect(0, hh, hw, h - hh, 255),
        '▗' => c.fill_rect(hw, hh, w - hw, h - hh, 255),
        '▘' => c.fill_rect(0, 0, hw, hh, 255),
        '▙' => {
            c.fill_rect(0, 0, hw, h, 255);
            c.fill_rect(hw, hh, w - hw, h - hh, 255);
        }
        '▚' => {
            c.fill_rect(0, 0, hw, hh, 255);
            c.fill_rect(hw, hh, w - hw, h - hh, 255);
        }
        '▛' => {
            c.fill_rect(0, 0, w, hh, 255);
            c.fill_rect(0, hh, hw, h - hh, 255);
        }
        '▜' => {
            c.fill_rect(0, 0, w, hh, 255);
            c.fill_rect(hw, hh, w - hw, h - hh, 255);
        }
        '▝' => c.fill_rect(hw, 0, w - hw, hh, 255),
        '▞' => {
            c.fill_rect(hw, 0, w - hw, hh, 255);
            c.fill_rect(0, hh, hw, h - hh, 255);
        }
        '▟' => {
            c.fill_rect(hw, 0, w - hw, h, 255);
            c.fill_rect(0, hh, hw, h - hh, 255);
        }
        _ => return false,
    }
    true
}

fn draw_braille(c: &mut Canvas<'_>, bits: u32) -> bool {
    // 2 colonnes × 4 rangées de points centrées dans la cellule.
    // Bits Unicode Braille :
    //   col 0 : bit 0 (row 0), bit 1 (row 1), bit 2 (row 2), bit 6 (row 3)
    //   col 1 : bit 3 (row 0), bit 4 (row 1), bit 5 (row 2), bit 7 (row 3)
    const MAP: [(u32, usize, usize); 8] = [
        (0, 0, 0),
        (1, 0, 1),
        (2, 0, 2),
        (6, 0, 3),
        (3, 1, 0),
        (4, 1, 1),
        (5, 1, 2),
        (7, 1, 3),
    ];
    let pad_x = (c.w / 6).max(1);
    let pad_y = (c.h / 10).max(1);
    let inner_w = c.w.saturating_sub(pad_x * 2).max(2);
    let inner_h = c.h.saturating_sub(pad_y * 2).max(4);
    let dot_w = (inner_w / 3).max(1);
    let dot_h = (inner_h / 5).max(1);
    let col_x = [pad_x, c.w.saturating_sub(pad_x + dot_w)];

    for (bit, col, row) in MAP {
        if (bits & (1 << bit)) != 0 {
            let y = pad_y + (row * inner_h.saturating_sub(dot_h)) / 3;
            c.fill_rect(col_x[col], y, dot_w, dot_h, 255);
        }
    }
    true
}
