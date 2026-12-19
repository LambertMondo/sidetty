//! Moteur de rendu CPU pour la grille `ratatui` vers `softbuffer` (`0x00RRGGBB`).
//!
//! Combine :
//! - le dessin procédural au pixel près (`glyphs.rs`) pour Box Drawing, Block Elements et Braille ;
//! - `cosmic-text` + `swash` avec cache de glyphes pour tout le texte, le gras, l'italique,
//!   le fallback système (symboles, accents, CJK, emojis en couleur) et le HiDPI Wayland ;
//! - le redessin incrémental par cellule sale pour rester rapide et léger.

use std::collections::HashMap;
use std::process::Command;

use cosmic_text::{
    Attrs, Buffer as CtBuffer, Family, FontSystem, Metrics, Shaping, Style as CtStyle, SwashCache, SwashContent, Weight,
};
use ratatui::buffer::{Cell, CellDiffOption};
use ratatui::crossterm::cursor::SetCursorStyle;
use ratatui::layout::Position;
use ratatui::style::{Color, Modifier};
use unicode_width::UnicodeWidthStr;

use crate::config::themes::Theme;

use super::backend::WindowBackend;
use super::glyphs::{draw_procedural, Canvas};

const DEFAULT_FONT_PT: f32 = 11.0;
const BASE_PADDING_LOGICAL: f32 = 6.0;
const LINE_HEIGHT_RATIO: f32 = 1.26;

/// Palette Adwaita Dark par défaut (identique à `app::default_color`).
const DEFAULT_FG: (u8, u8, u8) = (0xe8, 0xe6, 0xe3);
const DEFAULT_BG: (u8, u8, u8) = (0x1d, 0x1d, 0x20);
const DEFAULT_ANSI: [(u8, u8, u8); 16] = [
    (0x24, 0x1f, 0x31),
    (0xe0, 0x1b, 0x24),
    (0x2e, 0xc2, 0x7e),
    (0xf5, 0xc2, 0x11),
    (0x35, 0x84, 0xe4),
    (0xc0, 0x61, 0xcb),
    (0x33, 0xc7, 0xde),
    (0xc0, 0xbf, 0xbc),
    (0x5e, 0x5c, 0x64),
    (0xf6, 0x61, 0x51),
    (0x57, 0xe3, 0x89),
    (0xf8, 0xe4, 0x5c),
    (0x62, 0xa0, 0xea),
    (0xdc, 0x8a, 0xdd),
    (0x5b, 0xc8, 0xdd),
    (0xf6, 0xf5, 0xf4),
];

#[derive(Hash, PartialEq, Eq)]
struct GlyphKey {
    symbol: Box<str>,
    bold: bool,
    italic: bool,
    wide: bool,
}

enum GlyphPixels {
    Mask(Vec<u8>),
    Color(Vec<u8>),
}

struct RasterPiece {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    pixels: GlyphPixels,
}

pub struct GridMetrics {
    pub cell_w: usize,
    pub cell_h: usize,
    pub cols: u16,
    pub rows: u16,
    pub surface_w: usize,
    pub surface_h: usize,
}

pub struct Renderer {
    font_system: FontSystem,
    swash_cache: SwashCache,
    family_name: Option<String>,
    has_bold_face: bool,
    has_italic_face: bool,
    base_pt: f32,
    font_scale: f32,
    scale_factor: f32,
    font_px: f32,
    line_h_px: f32,
    cell_w: usize,
    cell_h: usize,
    surface_w: usize,
    surface_h: usize,
    origin_x: usize,
    origin_y: usize,
    cols: u16,
    rows: u16,
    pixels: Vec<u32>,
    glyph_cache: HashMap<GlyphKey, Vec<RasterPiece>>,
    last_cursor: Option<Position>,
    last_bg: (u8, u8, u8),
    last_focused: bool,
}

impl Renderer {
    pub fn new(configured_font: Option<&str>, font_scale: f32, scale_factor: f32) -> Self {
        let mut font_system = FontSystem::new();
        let (family_name, base_pt) = resolve_font(&font_system, configured_font);
        if let Some(ref fam) = family_name {
            font_system.db_mut().set_monospace_family(fam);
        }
        let (has_bold_face, has_italic_face) = check_family_styles(&font_system, family_name.as_deref());
        let swash_cache = SwashCache::new();

        let mut renderer = Self {
            font_system,
            swash_cache,
            family_name,
            has_bold_face,
            has_italic_face,
            base_pt,
            font_scale: font_scale.clamp(0.6, 2.5),
            scale_factor: scale_factor.max(0.5),
            font_px: 14.0,
            line_h_px: 18.0,
            cell_w: 8,
            cell_h: 18,
            surface_w: 1,
            surface_h: 1,
            origin_x: 0,
            origin_y: 0,
            cols: 80,
            rows: 24,
            pixels: vec![Canvas::pack(DEFAULT_BG.0, DEFAULT_BG.1, DEFAULT_BG.2)],
            glyph_cache: HashMap::new(),
            last_cursor: None,
            last_bg: DEFAULT_BG,
            last_focused: true,
        };
        renderer.recompute_font_metrics();
        renderer
    }

    pub fn font_scale(&self) -> f32 {
        self.font_scale
    }

    pub fn set_font_scale(&mut self, font_scale: f32) -> bool {
        let clamped = font_scale.clamp(0.6, 2.5);
        if (clamped - self.font_scale).abs() < 0.005 {
            return false;
        }
        self.font_scale = clamped;
        self.recompute_font_metrics();
        self.recompute_grid_layout();
        true
    }

    pub fn set_scale_factor(&mut self, scale_factor: f32) -> bool {
        let clamped = scale_factor.max(0.5);
        if (clamped - self.scale_factor).abs() < 0.005 {
            return false;
        }
        self.scale_factor = clamped;
        self.recompute_font_metrics();
        self.recompute_grid_layout();
        true
    }

    pub fn resize_surface(&mut self, width: usize, height: usize) -> GridMetrics {
        let w = width.max(1);
        let h = height.max(1);
        if self.surface_w != w || self.surface_h != h {
            self.surface_w = w;
            self.surface_h = h;
            self.pixels.resize(w * h, Canvas::pack(self.last_bg.0, self.last_bg.1, self.last_bg.2));
        }
        self.recompute_grid_layout();
        self.metrics()
    }

    pub fn metrics(&self) -> GridMetrics {
        GridMetrics {
            cell_w: self.cell_w,
            cell_h: self.cell_h,
            cols: self.cols,
            rows: self.rows,
            surface_w: self.surface_w,
            surface_h: self.surface_h,
        }
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    /// Convertit une coordonnée physique de la fenêtre en cellule `(col, row)`.
    pub fn pixel_to_cell(&self, px_x: f64, px_y: f64) -> (u16, u16) {
        let rx = (px_x - self.origin_x as f64).max(0.0);
        let ry = (px_y - self.origin_y as f64).max(0.0);
        let col = (rx / self.cell_w.max(1) as f64).floor() as u16;
        let row = (ry / self.cell_h.max(1) as f64).floor() as u16;
        (col.min(self.cols.saturating_sub(1)), row.min(self.rows.saturating_sub(1)))
    }

    fn recompute_font_metrics(&mut self) {
        self.font_px = (self.base_pt * (96.0 / 72.0) * self.scale_factor * self.font_scale).clamp(8.0, 96.0);
        self.line_h_px = (self.font_px * LINE_HEIGHT_RATIO).round().max(self.font_px + 2.0);
        self.cell_h = self.line_h_px as usize;

        // Mesure l'avance monospace réelle de la police choisie sur une chaîne représentative.
        let mut buf = CtBuffer::new(&mut self.font_system, Metrics::new(self.font_px, self.line_h_px));
        buf.set_size(&mut self.font_system, Some(self.font_px * 32.0), Some(self.line_h_px * 2.0));
        let attrs = make_attrs(self.family_name.as_deref(), false, false);
        buf.set_text(&mut self.font_system, "MMMMMMMMMM", &attrs, Shaping::Advanced, None);
        buf.shape_until_scroll(&mut self.font_system, false);

        let mut advance = self.font_px * 0.6;
        if let Some(run) = buf.layout_runs().next() {
            if !run.glyphs.is_empty() {
                let total: f32 = run.glyphs.iter().map(|g| g.w).sum();
                let avg = total / run.glyphs.len() as f32;
                if avg.is_finite() && avg >= 4.0 {
                    advance = avg;
                }
            }
        }
        self.cell_w = advance.round().max(5.0) as usize;
        self.glyph_cache.clear();
    }

    fn recompute_grid_layout(&mut self) {
        let pad = (BASE_PADDING_LOGICAL * self.scale_factor).round() as usize;
        let avail_w = self.surface_w.saturating_sub(pad * 2).max(self.cell_w);
        let avail_h = self.surface_h.saturating_sub(pad * 2).max(self.cell_h);
        let cols = (avail_w / self.cell_w.max(1)).clamp(20, u16::MAX as usize) as u16;
        let rows = (avail_h / self.cell_h.max(1)).clamp(6, u16::MAX as usize) as u16;
        let grid_w = cols as usize * self.cell_w;
        let grid_h = rows as usize * self.cell_h;
        self.cols = cols;
        self.rows = rows;
        self.origin_x = self.surface_w.saturating_sub(grid_w) / 2;
        self.origin_y = self.surface_h.saturating_sub(grid_h) / 2;
    }

    /// Peint les cellules sales du `WindowBackend` dans le tampon de pixels interne.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        backend: &mut WindowBackend,
        theme: Option<&Theme>,
        cursor_style: SetCursorStyle,
        cursor_blink_on: bool,
        focused: bool,
        border_frame: bool,
    ) {
        let default_bg = theme.map(|t| t.background).unwrap_or(DEFAULT_BG);
        let default_fg = theme.map(|t| t.foreground).unwrap_or(DEFAULT_FG);

        // Si le thème de fond ou le focus a changé, on repeint le fond et la bordure.
        let full = backend.is_full_redraw() || default_bg != self.last_bg;
        if full {
            self.pixels.fill(Canvas::pack(default_bg.0, default_bg.1, default_bg.2));
            self.last_bg = default_bg;
        }

        // L'ancienne et la nouvelle cellule du curseur doivent toujours être repeintes.
        if let Some(prev) = self.last_cursor {
            backend.mark_cell_dirty(prev.x, prev.y);
        }
        let cur_pos = backend.cursor_position();
        let cur_visible = backend.cursor_visible();
        if cur_visible {
            backend.mark_cell_dirty(cur_pos.x, cur_pos.y);
        }

        let cols = backend.cols().min(self.cols);
        let rows = backend.rows().min(self.rows);
        let stride_cells = backend.cols() as usize;

        for y in 0..rows {
            let row_offset = y as usize * stride_cells;
            let mut x: u16 = 0;
            while x < cols {
                let idx = row_offset + x as usize;
                let cell = &backend.cells()[idx];
                if is_skip_cell(cell) {
                    // Cellule de continuation d'un caractère double largeur : si elle est sale
                    // mais la cellule de gauche ne l'était pas, on redessine la paire.
                    if !full && backend.dirty_flags()[idx] && x > 0 {
                        let left_cell = backend.cells()[idx - 1].clone();
                        self.draw_cell(x - 1, y, &left_cell, true, theme, default_fg, default_bg);
                    }
                    x += 1;
                    continue;
                }
                let next_is_skip = x + 1 < cols && is_skip_cell(&backend.cells()[idx + 1]);
                let wide = next_is_skip || cell.symbol().width() >= 2 && x + 1 < cols;
                let dirty = full || backend.dirty_flags()[idx] || (wide && backend.dirty_flags()[idx + 1]);
                if dirty {
                    let cell_clone = cell.clone();
                    self.draw_cell(x, y, &cell_clone, wide, theme, default_fg, default_bg);
                }
                x += if wide { 2 } else { 1 };
            }
        }

        // Dessine le curseur par-dessus sa cellule.
        if cur_visible && cur_pos.x < cols && cur_pos.y < rows {
            let show_now = !focused || cursor_blink_on || !is_blinking_cursor(cursor_style);
            if show_now {
                if let Some(cell) = backend.cell(cur_pos.x, cur_pos.y).cloned() {
                    self.draw_cursor(cur_pos.x, cur_pos.y, &cell, cursor_style, focused, theme, default_fg, default_bg);
                }
            }
            self.last_cursor = Some(cur_pos);
        } else {
            self.last_cursor = None;
        }

        if border_frame && (full || focused != self.last_focused) {
            self.draw_window_border(default_bg, default_fg, focused);
        }
        self.last_focused = focused;
        backend.clear_dirty();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_cell(
        &mut self,
        col: u16,
        row: u16,
        cell: &Cell,
        wide: bool,
        theme: Option<&Theme>,
        default_fg: (u8, u8, u8),
        default_bg: (u8, u8, u8),
    ) {
        let x0 = self.origin_x + col as usize * self.cell_w;
        let y0 = self.origin_y + row as usize * self.cell_h;
        let w = if wide { self.cell_w * 2 } else { self.cell_w };
        let h = self.cell_h;
        if x0 + w > self.surface_w || y0 + h > self.surface_h {
            return;
        }

        let mods = cell.modifier;
        let mut fg = resolve_color(cell.fg, true, theme, default_fg, default_bg);
        let mut bg = resolve_color(cell.bg, false, theme, default_fg, default_bg);
        if mods.contains(Modifier::REVERSED) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if mods.contains(Modifier::DIM) {
            fg = blend_rgb(fg, bg, 150);
        }

        // Remplissage du fond de la cellule.
        let bg_packed = Canvas::pack(bg.0, bg.1, bg.2);
        for py in 0..h {
            let start = (y0 + py) * self.surface_w + x0;
            self.pixels[start..start + w].fill(bg_packed);
        }

        let symbol = cell.symbol();
        if !mods.contains(Modifier::HIDDEN) && !symbol.is_empty() && symbol != " " {
            let mut drawn = false;
            if !wide {
                let mut chars = symbol.chars();
                if let (Some(ch), None) = (chars.next(), chars.next()) {
                    let mut canvas = Canvas {
                        pixels: &mut self.pixels,
                        stride: self.surface_w,
                        x0,
                        y0,
                        w,
                        h,
                        fg,
                    };
                    drawn = draw_procedural(&mut canvas, ch, self.scale_factor * self.font_scale);
                }
            }
            if !drawn {
                let bold = mods.contains(Modifier::BOLD);
                let italic = mods.contains(Modifier::ITALIC);
                self.draw_raster_symbol(symbol, bold, italic, wide, x0, y0, w, h, fg);
            }
        }

        // Soulignement et barré.
        let stroke = (self.scale_factor * self.font_scale).round().max(1.0) as usize;
        if mods.contains(Modifier::UNDERLINED) {
            let uy = (y0 + h).saturating_sub(stroke + 1);
            let color = Canvas::pack(fg.0, fg.1, fg.2);
            for py in uy..(uy + stroke).min(y0 + h) {
                let start = py * self.surface_w + x0;
                self.pixels[start..start + w].fill(color);
            }
        }
        if mods.contains(Modifier::CROSSED_OUT) {
            let cy = y0 + h / 2;
            let color = Canvas::pack(fg.0, fg.1, fg.2);
            for py in cy..(cy + stroke).min(y0 + h) {
                let start = py * self.surface_w + x0;
                self.pixels[start..start + w].fill(color);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_raster_symbol(
        &mut self,
        symbol: &str,
        bold: bool,
        italic: bool,
        wide: bool,
        x0: usize,
        y0: usize,
        w: usize,
        h: usize,
        fg: (u8, u8, u8),
    ) {
        let key = GlyphKey {
            symbol: symbol.into(),
            bold,
            italic,
            wide,
        };
        if !self.glyph_cache.contains_key(&key) {
            let pieces = self.rasterize_symbol(symbol, bold, italic, w);
            // Garde le cache borné même si un terminal affiche des milliers d'emojis/CJK.
            if self.glyph_cache.len() > 8192 {
                self.glyph_cache.clear();
            }
            self.glyph_cache.insert(
                GlyphKey {
                    symbol: symbol.into(),
                    bold,
                    italic,
                    wide,
                },
                pieces,
            );
        }
        let Some(pieces) = self.glyph_cache.get(&key) else { return };
        for piece in pieces {
            let pw = piece.width as usize;
            let ph = piece.height as usize;
            match &piece.pixels {
                GlyphPixels::Mask(data) => {
                    for gy in 0..ph {
                        let ly = piece.y + gy as i32;
                        if ly < 0 || ly >= h as i32 {
                            continue;
                        }
                        let dst_row = (y0 + ly as usize) * self.surface_w;
                        let src_row = gy * pw;
                        for gx in 0..pw {
                            let lx = piece.x + gx as i32;
                            if lx < 0 || lx >= w as i32 {
                                continue;
                            }
                            let alpha = data[src_row + gx];
                            if alpha == 0 {
                                continue;
                            }
                            let idx = dst_row + x0 + lx as usize;
                            if alpha == 255 {
                                self.pixels[idx] = Canvas::pack(fg.0, fg.1, fg.2);
                            } else {
                                self.pixels[idx] = blend_packed(self.pixels[idx], fg, alpha);
                            }
                        }
                    }
                }
                GlyphPixels::Color(data) => {
                    for gy in 0..ph {
                        let ly = piece.y + gy as i32;
                        if ly < 0 || ly >= h as i32 {
                            continue;
                        }
                        let dst_row = (y0 + ly as usize) * self.surface_w;
                        let src_row = gy * pw * 4;
                        for gx in 0..pw {
                            let lx = piece.x + gx as i32;
                            if lx < 0 || lx >= w as i32 {
                                continue;
                            }
                            let off = src_row + gx * 4;
                            let a = data[off + 3];
                            if a == 0 {
                                continue;
                            }
                            let rgb = (data[off], data[off + 1], data[off + 2]);
                            let idx = dst_row + x0 + lx as usize;
                            if a == 255 {
                                self.pixels[idx] = Canvas::pack(rgb.0, rgb.1, rgb.2);
                            } else {
                                self.pixels[idx] = blend_packed(self.pixels[idx], rgb, a);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Rasterise `symbol` pour une case de `cell_w` px de large. Un glyphe plus grand que la case
    /// (souvent un symbole pris dans une police de secours, comme `●` ou `❯`) est réduit puis
    /// centré, au lieu d'être coupé au bord de la case.
    fn rasterize_symbol(&mut self, symbol: &str, bold: bool, italic: bool, cell_w: usize) -> Vec<RasterPiece> {
        let w = cell_w as i32;
        let h = self.cell_h as i32;
        let mut pieces = self.rasterize_symbol_scaled(symbol, bold, italic, cell_w, 1.0);
        let Some((x0, y0, x1, y1)) = pieces_bbox(&pieces) else { return pieces };
        if x0 >= 0 && x1 <= w && y0 >= 0 && y1 <= h {
            return pieces;
        }
        // Un débord d'un pixel ou deux (italique, gras synthétique) est seulement décalé.
        let tol = (w / 8).max(1);
        let center_y = (y0 + y1) as f32 / 2.0;
        let mut bbox = (x0, y0, x1, y1);
        if x1 - x0 > w + tol || y1 - y0 > h {
            let mut scale = (w as f32 / (x1 - x0) as f32).min(h as f32 / (y1 - y0) as f32);
            for _ in 0..3 {
                let scaled = self.rasterize_symbol_scaled(symbol, bold, italic, cell_w, scale);
                let Some(b) = pieces_bbox(&scaled) else { break };
                pieces = scaled;
                bbox = b;
                if b.2 - b.0 <= w && b.3 - b.1 <= h {
                    break;
                }
                scale *= 0.92;
            }
        }
        let (x0, y0, x1, y1) = bbox;
        let dx = if x0 >= 0 && x1 <= w { 0 } else { (w - (x1 - x0)) / 2 - x0 };
        let mut dy = (center_y - (y0 + y1) as f32 / 2.0).round() as i32;
        if y0 + dy < 0 {
            dy = -y0;
        } else if y1 + dy > h {
            dy = (h - y1).max(-y0);
        }
        for piece in &mut pieces {
            piece.x += dx;
            piece.y += dy;
        }
        pieces
    }

    fn rasterize_symbol_scaled(&mut self, symbol: &str, bold: bool, italic: bool, cell_w: usize, scale: f32) -> Vec<RasterPiece> {
        let use_bold_face = bold && self.has_bold_face;
        let synthetic_bold = bold && !self.has_bold_face;
        let use_italic_face = italic && self.has_italic_face;

        let mut buf = CtBuffer::new(&mut self.font_system, Metrics::new(self.font_px, self.line_h_px));
        buf.set_size(&mut self.font_system, Some((cell_w * 3) as f32), Some(self.line_h_px * 2.0));
        let attrs = make_attrs(self.family_name.as_deref(), use_bold_face, use_italic_face);
        buf.set_text(&mut self.font_system, symbol, &attrs, Shaping::Advanced, None);
        buf.shape_until_scroll(&mut self.font_system, false);

        let mut pieces = Vec::new();
        for run in buf.layout_runs() {
            let baseline = run.line_y.round() as i32;
            for glyph in run.glyphs {
                let physical = glyph.physical((0.0, 0.0), scale);
                let Some(img) = self.swash_cache.get_image(&mut self.font_system, physical.cache_key).as_ref() else {
                    continue;
                };
                if img.placement.width == 0 || img.placement.height == 0 {
                    continue;
                }
                let x = physical.x + img.placement.left;
                let y = baseline + physical.y - img.placement.top;
                let mut width = img.placement.width;
                let height = img.placement.height;
                let pixels = match img.content {
                    SwashContent::Mask => {
                        if synthetic_bold {
                            let (bw, data) = embolden_mask(&img.data, width as usize, height as usize);
                            width = bw as u32;
                            GlyphPixels::Mask(data)
                        } else {
                            GlyphPixels::Mask(img.data.clone())
                        }
                    }
                    SwashContent::Color => GlyphPixels::Color(img.data.clone()),
                    SwashContent::SubpixelMask => {
                        let mask: Vec<u8> = img
                            .data
                            .chunks_exact(4)
                            .map(|px| ((px[0] as u16 + px[1] as u16 + px[2] as u16) / 3) as u8)
                            .collect();
                        if synthetic_bold {
                            let (bw, data) = embolden_mask(&mask, width as usize, height as usize);
                            width = bw as u32;
                            GlyphPixels::Mask(data)
                        } else {
                            GlyphPixels::Mask(mask)
                        }
                    }
                };
                pieces.push(RasterPiece {
                    x,
                    y,
                    width,
                    height,
                    pixels,
                });
            }
            break;
        }
        pieces
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_cursor(
        &mut self,
        col: u16,
        row: u16,
        cell: &Cell,
        style: SetCursorStyle,
        focused: bool,
        theme: Option<&Theme>,
        default_fg: (u8, u8, u8),
        default_bg: (u8, u8, u8),
    ) {
        let x0 = self.origin_x + col as usize * self.cell_w;
        let y0 = self.origin_y + row as usize * self.cell_h;
        let w = self.cell_w;
        let h = self.cell_h;
        if x0 + w > self.surface_w || y0 + h > self.surface_h {
            return;
        }
        let cursor_rgb = default_fg;
        let cursor_packed = Canvas::pack(cursor_rgb.0, cursor_rgb.1, cursor_rgb.2);
        let thick = (self.scale_factor * self.font_scale * 2.0).round().max(2.0) as usize;

        if !focused {
            // Hors focus : contour fin d'un bloc creux (style Ghostty/Alacritty).
            let t = (self.scale_factor.round() as usize).max(1);
            for py in 0..t.min(h) {
                let row_s = (y0 + py) * self.surface_w + x0;
                self.pixels[row_s..row_s + w].fill(cursor_packed);
                let row_b = (y0 + h - 1 - py) * self.surface_w + x0;
                self.pixels[row_b..row_b + w].fill(cursor_packed);
            }
            for py in 0..h {
                let row_s = (y0 + py) * self.surface_w + x0;
                for px in 0..t.min(w) {
                    self.pixels[row_s + px] = cursor_packed;
                    self.pixels[row_s + w - 1 - px] = cursor_packed;
                }
            }
            return;
        }

        match style {
            SetCursorStyle::BlinkingBar | SetCursorStyle::SteadyBar => {
                let bw = thick.min(w);
                for py in 0..h {
                    let row_s = (y0 + py) * self.surface_w + x0;
                    self.pixels[row_s..row_s + bw].fill(cursor_packed);
                }
            }
            SetCursorStyle::BlinkingUnderScore | SetCursorStyle::SteadyUnderScore => {
                let bh = thick.min(h);
                for py in (h - bh)..h {
                    let row_s = (y0 + py) * self.surface_w + x0;
                    self.pixels[row_s..row_s + w].fill(cursor_packed);
                }
            }
            SetCursorStyle::DefaultUserShape | SetCursorStyle::BlinkingBlock | SetCursorStyle::SteadyBlock => {
                // Bloc plein inversé : fond = couleur curseur, glyphe redessiné en couleur de fond.
                for py in 0..h {
                    let row_s = (y0 + py) * self.surface_w + x0;
                    self.pixels[row_s..row_s + w].fill(cursor_packed);
                }
                let text_rgb = resolve_color(cell.bg, false, theme, default_fg, default_bg);
                let symbol = cell.symbol();
                if !symbol.is_empty() && symbol != " " && !cell.modifier.contains(Modifier::HIDDEN) {
                    let mut drawn = false;
                    let mut chars = symbol.chars();
                    if let (Some(ch), None) = (chars.next(), chars.next()) {
                        let mut canvas = Canvas {
                            pixels: &mut self.pixels,
                            stride: self.surface_w,
                            x0,
                            y0,
                            w,
                            h,
                            fg: text_rgb,
                        };
                        drawn = draw_procedural(&mut canvas, ch, self.scale_factor * self.font_scale);
                    }
                    if !drawn {
                        self.draw_raster_symbol(
                            symbol,
                            cell.modifier.contains(Modifier::BOLD),
                            cell.modifier.contains(Modifier::ITALIC),
                            false,
                            x0,
                            y0,
                            w,
                            h,
                            text_rgb,
                        );
                    }
                }
            }
        }
    }

    /// Bordure discrète de 1 px autour de la fenêtre borderless pour la détacher des fenêtres sombres derrière.
    fn draw_window_border(&mut self, bg: (u8, u8, u8), fg: (u8, u8, u8), focused: bool) {
        if self.surface_w < 2 || self.surface_h < 2 {
            return;
        }
        let alpha = if focused { 42 } else { 20 };
        let border_rgb = blend_rgb(fg, bg, alpha);
        let packed = Canvas::pack(border_rgb.0, border_rgb.1, border_rgb.2);
        let w = self.surface_w;
        let h = self.surface_h;
        self.pixels[0..w].fill(packed);
        self.pixels[(h - 1) * w..h * w].fill(packed);
        for y in 0..h {
            self.pixels[y * w] = packed;
            self.pixels[y * w + (w - 1)] = packed;
        }
    }
}

/// Rectangle `(x0, y0, x1, y1)` couvert par les morceaux d'un glyphe, relatif à la case.
fn pieces_bbox(pieces: &[RasterPiece]) -> Option<(i32, i32, i32, i32)> {
    pieces.iter().fold(None, |acc, p| {
        let b = (p.x, p.y, p.x + p.width as i32, p.y + p.height as i32);
        Some(match acc {
            None => b,
            Some((x0, y0, x1, y1)) => (x0.min(b.0), y0.min(b.1), x1.max(b.2), y1.max(b.3)),
        })
    })
}

fn is_skip_cell(cell: &Cell) -> bool {
    #[allow(deprecated)]
    let legacy = cell.skip;
    legacy || matches!(cell.diff_option, CellDiffOption::Skip)
}

fn make_attrs<'a>(family_name: Option<&'a str>, bold: bool, italic: bool) -> Attrs<'a> {
    let family = match family_name {
        Some(name) => Family::Name(name),
        None => Family::Monospace,
    };
    Attrs::new()
        .family(family)
        .weight(if bold { Weight::BOLD } else { Weight::NORMAL })
        .style(if italic { CtStyle::Italic } else { CtStyle::Normal })
}

pub fn is_blinking_cursor(style: SetCursorStyle) -> bool {
    matches!(
        style,
        SetCursorStyle::BlinkingBlock | SetCursorStyle::BlinkingUnderScore | SetCursorStyle::BlinkingBar
    )
}

#[inline]
fn blend_rgb(fg: (u8, u8, u8), bg: (u8, u8, u8), alpha: u8) -> (u8, u8, u8) {
    let a = alpha as u32;
    let inv = 255 - a;
    (
        ((fg.0 as u32 * a + bg.0 as u32 * inv + 127) / 255) as u8,
        ((fg.1 as u32 * a + bg.1 as u32 * inv + 127) / 255) as u8,
        ((fg.2 as u32 * a + bg.2 as u32 * inv + 127) / 255) as u8,
    )
}

#[inline]
fn blend_packed(dst: u32, fg: (u8, u8, u8), alpha: u8) -> u32 {
    let dr = ((dst >> 16) & 0xff) as u32;
    let dg = ((dst >> 8) & 0xff) as u32;
    let db = (dst & 0xff) as u32;
    let a = alpha as u32;
    let inv = 255 - a;
    let r = ((fg.0 as u32 * a + dr * inv + 127) / 255) as u8;
    let g = ((fg.1 as u32 * a + dg * inv + 127) / 255) as u8;
    let b = ((fg.2 as u32 * a + db * inv + 127) / 255) as u8;
    Canvas::pack(r, g, b)
}

fn resolve_color(
    color: Color,
    foreground: bool,
    theme: Option<&Theme>,
    default_fg: (u8, u8, u8),
    default_bg: (u8, u8, u8),
) -> (u8, u8, u8) {
    let ansi = |idx: usize| -> (u8, u8, u8) {
        theme
            .and_then(|t| t.palette.get(idx).copied())
            .unwrap_or(DEFAULT_ANSI[idx])
    };
    match color {
        Color::Reset => if foreground { default_fg } else { default_bg },
        Color::Black => ansi(0),
        Color::Red => ansi(1),
        Color::Green => ansi(2),
        Color::Yellow => ansi(3),
        Color::Blue => ansi(4),
        Color::Magenta => ansi(5),
        Color::Cyan => ansi(6),
        Color::Gray => ansi(7),
        Color::DarkGray if foreground => crate::config::themes::secondary_text(default_fg, default_bg),
        Color::DarkGray => ansi(8),
        Color::LightRed => ansi(9),
        Color::LightGreen => ansi(10),
        Color::LightYellow => ansi(11),
        Color::LightBlue => ansi(12),
        Color::LightMagenta => ansi(13),
        Color::LightCyan => ansi(14),
        Color::White => ansi(15),
        Color::Indexed(i @ 0..=15) => ansi(i as usize),
        Color::Indexed(i @ 16..=231) => {
            let n = (i - 16) as usize;
            let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
            (level(n / 36), level((n / 6) % 6), level(n % 6))
        }
        Color::Indexed(i @ 232..=255) => {
            let v = (8 + (i as usize - 232) * 10) as u8;
            (v, v, v)
        }
        Color::Rgb(r, g, b) => (r, g, b),
    }
}

/// Parse une spécification Pango-like (`"Ubuntu Sans Mono 11"`, `"JetBrains Mono 10.5"`).
pub(crate) fn parse_font_spec(spec: &str) -> (Option<String>, Option<f32>) {
    let trimmed = spec.trim().trim_matches('\'').trim_matches('"').trim();
    if trimmed.is_empty() {
        return (None, None);
    }
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    if let Some((last, rest)) = parts.split_last() {
        if let Ok(pt) = last.parse::<f32>() {
            if (5.0..=72.0).contains(&pt) {
                let family = rest.join(" ");
                let family = if family.is_empty() { None } else { Some(family) };
                return (family, Some(pt));
            }
        }
    }
    (Some(trimmed.to_string()), None)
}

fn system_gnome_monospace() -> Option<String> {
    let out = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "monospace-font-name"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let trimmed = text.trim().trim_matches('\'').trim();
    if trimmed.is_empty() { None } else { Some(trimmed.to_string()) }
}

fn find_family_in_db(font_system: &FontSystem, name: &str) -> Option<String> {
    let target = name.trim().to_ascii_lowercase();
    if target.is_empty() || target == "monospace" {
        return None;
    }
    // Recherche exacte insensible à la casse, puis en retirant un éventuel suffixe de graisse (Regular/Medium…).
    let mut candidates = vec![target.clone()];
    for suffix in [" regular", " medium", " light", " book", " normal", " semibold", " bold"] {
        if let Some(stripped) = target.strip_suffix(suffix) {
            candidates.push(stripped.trim().to_string());
        }
    }
    for cand in candidates {
        for face in font_system.db().faces() {
            for (fam, _) in &face.families {
                if fam.to_ascii_lowercase() == cand {
                    return Some(fam.clone());
                }
            }
        }
    }
    None
}

fn resolve_font(font_system: &FontSystem, configured: Option<&str>) -> (Option<String>, f32) {
    let spec = configured
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .or_else(system_gnome_monospace);

    let (wanted_family, pt) = spec.as_deref().map(parse_font_spec).unwrap_or((None, None));
    let resolved_family = wanted_family.as_deref().and_then(|name| find_family_in_db(font_system, name));
    (resolved_family, pt.unwrap_or(DEFAULT_FONT_PT))
}

/// Vérifie si la famille monospace choisie possède réellement une fonte grasse et/ou italique
/// dans `fontdb`. Les polices variables (ex. `UbuntuSansMono[wght].ttf`) n'exposent parfois
/// que la graisse normale dans `fontdb` : sans ce contrôle, demander `Weight::BOLD` ferait
/// basculer `cosmic-text` sur une police proportionnelle.
fn check_family_styles(font_system: &FontSystem, family: Option<&str>) -> (bool, bool) {
    let Some(name) = family else {
        return (true, true);
    };
    let target = name.to_ascii_lowercase();
    let mut has_bold = false;
    let mut has_italic = false;
    for face in font_system.db().faces() {
        let same_family = face.families.iter().any(|(f, _)| f.to_ascii_lowercase() == target);
        if !same_family {
            continue;
        }
        if face.weight.0 >= 600 {
            has_bold = true;
        }
        if matches!(face.style, cosmic_text::fontdb::Style::Italic | cosmic_text::fontdb::Style::Oblique) {
            has_italic = true;
        }
    }
    (has_bold, has_italic)
}

/// Gras synthétique léger (épaississement horizontal d'1 px) quand la police monospace choisie
/// n'expose pas de fonte Bold distincte dans `fontdb`.
fn embolden_mask(src: &[u8], w: usize, h: usize) -> (usize, Vec<u8>) {
    let new_w = w + 1;
    let mut dst = vec![0u8; new_w * h];
    for y in 0..h {
        let srow = y * w;
        let drow = y * new_w;
        for x in 0..new_w {
            let a = if x < w { src[srow + x] } else { 0 };
            let b = if x > 0 { src[srow + x - 1] } else { 0 };
            // Atténue légèrement le pixel décalé pour un gras net sans baver.
            let shifted = ((b as u16 * 190) / 255) as u8;
            dst[drow + x] = a.max(shifted);
        }
    }
    (new_w, dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Les symboles souvent absents de la police monospace (pris dans une police de secours plus
    /// large) doivent tenir entiers dans leur case au lieu d'être coupés.
    #[test]
    fn fallback_symbols_fit_in_their_cell() {
        let mut r = Renderer::new(None, 1.0, 1.0);
        let (w, h) = (r.cell_w as i32, r.cell_h as i32);
        let tol = (w / 8).max(1);
        for symbol in ["●", "◐", "✳", "❯", "⏺", "M", "g"] {
            let pieces = r.rasterize_symbol(symbol, false, false, r.cell_w);
            let Some((x0, y0, x1, y1)) = pieces_bbox(&pieces) else { continue };
            assert!(x0 >= 0 && x1 <= w + tol, "{symbol} déborde en largeur : {x0}..{x1} pour {w} px");
            assert!(y0 >= 0 && y1 <= h, "{symbol} déborde en hauteur : {y0}..{y1} pour {h} px");
        }
    }
}
