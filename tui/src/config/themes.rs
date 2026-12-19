//! Thèmes de couleurs, lus dans le fichier partagé avec la version GTK
//! (themes/themes.toml, intégré au binaire à la compilation).

use ratatui::buffer::Buffer;
use ratatui::style::Color;

const SOURCE: &str = include_str!("../../assets/themes.toml");

#[derive(Clone, Debug)]
pub struct Theme {
    pub id: String,
    pub name: String,
    pub foreground: (u8, u8, u8),
    pub background: (u8, u8, u8),
    pub palette: Vec<(u8, u8, u8)>,
}

fn parse_hex(s: &str) -> Option<(u8, u8, u8)> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some(((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// Tous les thèmes, dans l'ordre du fichier.
pub fn all() -> Vec<Theme> {
    let Ok(table) = SOURCE.parse::<toml::Table>() else { return Vec::new() };
    table
        .iter()
        .filter_map(|(id, value)| {
            let t = value.as_table()?;
            let palette: Vec<(u8, u8, u8)> =
                t.get("palette")?.as_array()?.iter().filter_map(|c| c.as_str().and_then(parse_hex)).collect();
            if palette.len() != 16 {
                return None;
            }
            Some(Theme {
                id: id.clone(),
                name: t.get("name").and_then(|v| v.as_str()).unwrap_or(id).to_string(),
                foreground: parse_hex(t.get("foreground")?.as_str()?)?,
                background: parse_hex(t.get("background")?.as_str()?)?,
                palette,
            })
        })
        .collect()
}

pub fn find(id: &str) -> Option<Theme> {
    all().into_iter().find(|t| t.id == id)
}

/// Le gris des légendes doit rester lisible sur les fonds clairs et sombres.
/// Les programmes du terminal utilisent Indexed(8) et gardent leur gris ANSI.
pub fn secondary_text(fg: (u8, u8, u8), bg: (u8, u8, u8)) -> (u8, u8, u8) {
    let mix = |f: u8, b: u8| ((7 * f as u16 + 3 * b as u16) / 10) as u8;
    (mix(fg.0, bg.0), mix(fg.1, bg.1), mix(fg.2, bg.2))
}

impl Theme {
    fn rgb(c: (u8, u8, u8)) -> Color {
        Color::Rgb(c.0, c.1, c.2)
    }

    fn ansi(&self, index: usize) -> Color {
        Self::rgb(self.palette[index])
    }

    /// Vrai pour un thème sombre (luminance du fond sous 0,5, comme `themes.is_dark` côté bureau).
    pub fn is_dark(&self) -> bool {
        let (r, g, b) = self.background;
        0.2126 * r as f64 / 255.0 + 0.7152 * g as f64 / 255.0 + 0.0722 * b as f64 / 255.0 < 0.5
    }

    /// Couleur RGB d'un index de palette (pour répondre aux requêtes OSC des programmes).
    pub fn color_for_index(&self, index: usize) -> Option<(u8, u8, u8)> {
        match index {
            0..=15 => Some(self.palette[index]),
            256 | 258 => Some(self.foreground),
            257 => Some(self.background),
            _ => None,
        }
    }

    fn map(&self, color: Color, foreground: bool) -> Color {
        match color {
            Color::Reset => Self::rgb(if foreground { self.foreground } else { self.background }),
            Color::Black => self.ansi(0),
            Color::Red => self.ansi(1),
            Color::Green => self.ansi(2),
            Color::Yellow => self.ansi(3),
            Color::Blue => self.ansi(4),
            Color::Magenta => self.ansi(5),
            Color::Cyan => self.ansi(6),
            Color::Gray => self.ansi(7),
            Color::DarkGray if foreground => Self::rgb(secondary_text(self.foreground, self.background)),
            Color::DarkGray => self.ansi(8),
            Color::LightRed => self.ansi(9),
            Color::LightGreen => self.ansi(10),
            Color::LightYellow => self.ansi(11),
            Color::LightBlue => self.ansi(12),
            Color::LightMagenta => self.ansi(13),
            Color::LightCyan => self.ansi(14),
            Color::White => self.ansi(15),
            Color::Indexed(i) if (i as usize) < 16 => self.ansi(i as usize),
            other => other,
        }
    }

    /// Applique le thème à tout l'écran : couleurs par défaut et 16 couleurs ANSI
    /// (interface comme terminaux). Les couleurs 256 et RGB restent telles quelles.
    pub fn apply(&self, buf: &mut Buffer) {
        for cell in buf.content.iter_mut() {
            cell.fg = self.map(cell.fg, true);
            cell.bg = self.map(cell.bg, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secondary_text_keeps_terminal_palette_unchanged() {
        for theme in all() {
            assert_eq!(theme.map(Color::Indexed(8), true), theme.ansi(8));
            let secondary = secondary_text(theme.foreground, theme.background);
            assert_eq!(theme.map(Color::DarkGray, true), Theme::rgb(secondary));
            let distance = |(r, g, b): (u8, u8, u8)| {
                let (x, y, z) = theme.background;
                u16::from(r.abs_diff(x)) + u16::from(g.abs_diff(y)) + u16::from(b.abs_diff(z))
            };
            assert!(distance(secondary) * 3 >= distance(theme.foreground) * 2);
            assert!(distance(secondary) < distance(theme.foreground));
        }
    }
}
