//! Sélection à la souris dans les textes dessinés par sidetty (aperçu, diff, journal d'agent).
//! Les terminaux ont la leur (Alacritty) ; ici elle porte sur les lignes déjà mises en page.
//!
//! Les positions sont en lignes du document, pas de l'écran : elles restent justes au défilement.

use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use unicode_width::UnicodeWidthChar;

/// Ligne du document, puis colonne d'écran.
pub type Spot = (usize, usize);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Unit {
    Cell,
    Word,
    Line,
}

pub struct Selection {
    from: Spot,
    to: Spot,
    unit: Unit,
}

/// Compte les clics rapprochés au même endroit : un, deux (mot) ou trois (ligne).
#[derive(Default)]
pub struct Clicks(Option<(Spot, Instant, u8)>);

impl Clicks {
    pub fn press(&mut self, at: Spot, now: Instant, window: Duration) -> Selection {
        let count = match self.0 {
            Some((prev, t, n)) if prev.0 == at.0 && prev.1.abs_diff(at.1) <= 1 && now.saturating_duration_since(t) < window => n % 3 + 1,
            _ => 1,
        };
        self.0 = Some((at, now, count));
        let unit = match count {
            2 => Unit::Word,
            3 => Unit::Line,
            _ => Unit::Cell,
        };
        Selection { from: at, to: at, unit }
    }
}

fn plain(line: &Line) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

/// Bornes du mot sous cette colonne (fin non comprise) ; un chemin ou une adresse compte pour un mot.
fn word_at(text: &str, col: usize) -> (usize, usize) {
    let in_word = |c: char| c.is_alphanumeric() || "_-./~:@".contains(c);
    let (mut start, mut width, mut found) = (0, 0, false);
    for c in text.chars() {
        let next = width + c.width().unwrap_or(0);
        if !in_word(c) {
            if found {
                return (start, width);
            }
            start = next;
        }
        if (width..next).contains(&col) {
            if !in_word(c) {
                return (width, next);
            }
            found = true;
        }
        width = next;
    }
    if found {
        (start, width)
    } else {
        (col, col)
    }
}

impl Selection {
    pub fn extend(&mut self, to: Spot) {
        self.to = to;
    }

    /// Colonnes sélectionnées sur cette ligne (fin non comprise), ou None.
    fn columns(&self, row: usize, line: &Line) -> Option<(usize, usize)> {
        let (a, b) = if self.from <= self.to { (self.from, self.to) } else { (self.to, self.from) };
        if row < a.0 || row > b.0 || (self.unit == Unit::Cell && a == b) {
            return None;
        }
        let start = match self.unit {
            Unit::Cell if row == a.0 => a.1,
            Unit::Word if row == a.0 => word_at(&plain(line), a.1).0,
            _ => 0,
        };
        let end = match self.unit {
            Unit::Cell if row == b.0 => b.1 + 1,
            Unit::Word if row == b.0 => word_at(&plain(line), b.1).1,
            _ => usize::MAX,
        };
        (start < end).then_some((start, end))
    }

    /// Texte sélectionné, sans les espaces de remplissage en fin de ligne.
    pub fn text(&self, lines: &[Line]) -> String {
        let mut out = Vec::new();
        for (row, line) in lines.iter().enumerate() {
            let Some((start, end)) = self.columns(row, line) else { continue };
            let (mut width, mut picked) = (0, String::new());
            for c in plain(line).chars() {
                if width >= start && width < end {
                    picked.push(c);
                }
                width += c.width().unwrap_or(0);
            }
            out.push(picked.trim_end().to_string());
        }
        out.join("\n").trim_matches('\n').to_string()
    }

    /// Inverse les cellules sélectionnées ; `visible` commence à la ligne `top` du document.
    pub fn paint(&self, buf: &mut Buffer, area: Rect, top: usize, visible: &[Line]) {
        for (y, line) in visible.iter().enumerate().take(area.height as usize) {
            let Some((start, end)) = self.columns(top + y, line) else { continue };
            let end = end.min(line.width()).min(area.width as usize);
            if start < end {
                let cells = Rect::new(area.x + start as u16, area.y + y as u16, (end - start) as u16, 1);
                buf.set_style(cells, Style::new().add_modifier(Modifier::REVERSED));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Duration = Duration::from_millis(400);

    #[test]
    fn word_bounds_follow_display_columns() {
        let text = "voir src/été.rs, 日本 x";
        assert_eq!(word_at(text, 0), (0, 4));
        assert_eq!(word_at(text, 7), (5, 15));
        assert_eq!(word_at(text, 15), (15, 16));
        assert_eq!(word_at(text, 18), (17, 21));
        assert_eq!(word_at(text, 99), (99, 99));
    }

    #[test]
    fn selection_reads_the_same_in_both_directions() {
        let lines: Vec<Line> = ["un deux   ", "日本 trois", "fin"].into_iter().map(Line::from).collect();
        let now = Instant::now();
        for (from, to) in [((0, 3), (1, 5)), ((1, 5), (0, 3))] {
            let mut sel = Clicks::default().press(from, now, WINDOW);
            assert_eq!(sel.text(&lines), "", "un simple clic ne sélectionne rien");
            sel.extend(to);
            assert_eq!(sel.text(&lines), "deux\n日本 t");
        }
    }

    #[test]
    fn double_click_takes_the_word_and_triple_click_the_line() {
        let lines = [Line::from("日本 trois")];
        let (mut clicks, now) = (Clicks::default(), Instant::now());
        clicks.press((0, 6), now, WINDOW);
        assert_eq!(clicks.press((0, 6), now, WINDOW).text(&lines), "trois");
        assert_eq!(clicks.press((0, 6), now, WINDOW).text(&lines), "日本 trois");
        assert_eq!(clicks.press((0, 6), now + WINDOW, WINDOW).text(&lines), "");
    }
}
