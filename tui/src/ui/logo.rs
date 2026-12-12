//! Le logo « sidetty » dessiné dans les espaces vides : « side » en violet, « tty » en
//! orange, une ombre blanche en relief (style ANSI Shadow).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use unicode_width::UnicodeWidthStr;

/// Grande version : 6 lignes × 54 colonnes (« side » = 27 colonnes, « tty » = 27).
const BIG: [&str; 6] = [
    "███████╗██╗██████╗ ███████╗████████╗████████╗██╗   ██╗",
    "██╔════╝██║██╔══██╗██╔════╝╚══██╔══╝╚══██╔══╝╚██╗ ██╔╝",
    "███████╗██║██║  ██║█████╗     ██║      ██║    ╚████╔╝ ",
    "╚════██║██║██║  ██║██╔══╝     ██║      ██║     ╚██╔╝  ",
    "███████║██║██████╔╝███████╗   ██║      ██║      ██║   ",
    "╚══════╝╚═╝╚═════╝ ╚══════╝   ╚═╝      ╚═╝      ╚═╝   ",
];
const BIG_SPLIT: usize = 27;

/// Petite version : 3 lignes × 19 colonnes (« side » = 12 colonnes).
const SMALL: [&str; 3] = [
    "╔═╗╦╔╦╗╔═╗╔╦╗╔╦╗╦ ╦",
    "╚═╗║ ║║║╣  ║  ║ ╚╦╝",
    "╚═╝╩═╩╝╚═╝ ╩  ╩  ╩ ",
];
const SMALL_SPLIT: usize = 12;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Couleurs vives (accueil, zones vides).
    Vivid,
    /// Couleurs atténuées (fond d'un terminal vide).
    Faded,
}

fn colors(tone: Tone) -> (Color, Color, Color) {
    match tone {
        Tone::Vivid => (Color::Rgb(0x8b, 0x5c, 0xf6), Color::Rgb(0xf9, 0x73, 0x16), Color::Rgb(0xf2, 0xf2, 0xf2)),
        Tone::Faded => (Color::Rgb(0x52, 0x3d, 0x8f), Color::Rgb(0x8f, 0x4c, 0x1d), Color::Rgb(0x6a, 0x6a, 0x70)),
    }
}

pub fn big_size() -> (u16, u16) {
    (BIG[0].width() as u16, BIG.len() as u16)
}

pub fn small_size() -> (u16, u16) {
    (SMALL[0].width() as u16, SMALL.len() as u16)
}

/// Dessine le plus grand logo qui tient dans `area`, centré. `only_blank` : ne
/// recouvre que les cellules vides (logo « en fond » d'un terminal).
/// Renvoie la zone occupée, ou None si rien ne tient.
pub fn draw(buf: &mut Buffer, area: Rect, tone: Tone, only_blank: bool) -> Option<Rect> {
    draw_revealed(buf, area, tone, only_blank, None)
}

/// Comme `draw`, en limitant éventuellement le dessin aux `reveal_fraction` (0.0..=1.0)
/// premières colonnes du logo (apparition progressive de gauche à droite).
pub fn draw_revealed(buf: &mut Buffer, area: Rect, tone: Tone, only_blank: bool, reveal_fraction: Option<f32>) -> Option<Rect> {
    let (rows, split, shadow_is_box): (&[&str], usize, bool) = {
        let (bw, bh) = big_size();
        let (sw, sh) = small_size();
        if area.width >= bw && area.height >= bh {
            (&BIG, BIG_SPLIT, true)
        } else if area.width >= sw && area.height >= sh {
            (&SMALL, SMALL_SPLIT, false)
        } else {
            return None;
        }
    };
    let width = rows[0].width() as u16;
    let height = rows.len() as u16;
    let max_cols = match reveal_fraction {
        Some(f) => ((width as f32) * f.clamp(0.0, 1.0)).ceil() as usize,
        None => width as usize,
    };
    let x0 = area.x + (area.width - width) / 2;
    let y0 = area.y + (area.height - height) / 2;
    let (side, tty, shadow) = colors(tone);
    for (dy, row) in rows.iter().enumerate() {
        for (dx, ch) in row.chars().enumerate() {
            if dx >= max_cols || ch == ' ' {
                continue;
            }
            let x = x0 + dx as u16;
            let y = y0 + dy as u16;
            let cell = &mut buf[(x, y)];
            if only_blank && !cell.symbol().trim().is_empty() {
                continue;
            }
            let face = if dx < split { side } else { tty };
            // Grande version : les blocs pleins sont la face, les traits l'ombre en relief.
            let color = if shadow_is_box && ch != '█' { shadow } else { face };
            cell.set_char(ch);
            cell.set_style(Style::new().fg(color));
        }
    }
    Some(Rect::new(x0, y0, width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_have_equal_width() {
        assert!(BIG.iter().all(|r| r.width() == BIG[0].width()));
        assert!(SMALL.iter().all(|r| r.width() == SMALL[0].width()));
        assert_eq!(BIG[0].width(), 54);
    }
}
