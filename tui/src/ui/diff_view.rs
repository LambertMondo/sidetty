//! Affichage d'un diff dans un onglet de la version terminal : en une colonne, ou côte à côte
//! (avant | après) quand la place le permet, avec le code coloré (moteur de bat) et les parties
//! modifiées surlignées dans les lignes. Le modèle vient de `diff.rs` ; même rendu dans
//! `gtk/sidetty/ui/tabs/diff_view.py`.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthChar;

use crate::git::diff::{self, Kind, Model, SplitRow};
use crate::i18n;
use crate::text::highlight;

/// Largeur minimale du code de chaque côté pour passer côte à côte.
const MIN_SIDE_CODE: usize = 40;
/// Gouttière d'un côté de l'affichage côte à côte : numéro et espace.
const SIDE_GUTTER: usize = 6;
/// Largeur minimale pour l'affichage côte à côte (deux côtés et le séparateur).
pub const MIN_SPLIT_WIDTH: u16 = (2 * (SIDE_GUTTER + 1 + MIN_SIDE_CODE) + 1) as u16;
/// Lignes laissées au-dessus d'un bloc modifié quand on saute dessus.
pub const CONTEXT_ABOVE: usize = 3;

pub struct DiffDoc {
    model: Model,
    split: Vec<SplitRow>,
    /// Morceaux colorés du contenu de chaque ligne de code (`None` : pas de coloration).
    syntax: Vec<Option<Vec<(Style, String)>>>,
    key: Option<(u16, bool, bool)>,
    /// Débuts des blocs modifiés, en indices des lignes affichées.
    pub starts: Vec<usize>,
    /// Vrai si l'affichage courant est côte à côte.
    pub side_by_side: bool,
}

/// Fonds des lignes retirées et ajoutées, et de leurs parties modifiées.
struct Tints {
    del: Color,
    del_emph: Color,
    add: Color,
    add_emph: Color,
}

fn tints(dark: bool) -> Tints {
    if dark {
        Tints { del: Color::Rgb(58, 24, 28), del_emph: Color::Rgb(122, 40, 48), add: Color::Rgb(22, 50, 30), add_emph: Color::Rgb(36, 102, 54) }
    } else {
        Tints { del: Color::Rgb(255, 235, 235), del_emph: Color::Rgb(255, 188, 188), add: Color::Rgb(230, 250, 232), add_emph: Color::Rgb(168, 234, 178) }
    }
}

fn dim() -> Style {
    Style::new().fg(Color::DarkGray)
}

/// Coloration syntaxique de chaque bloc : le côté « avant » (contexte et lignes retirées) et le
/// côté « après » (contexte et lignes ajoutées) sont lus chacun comme un texte suivi.
fn syntax_pieces(model: &Model) -> Vec<Option<Vec<(Style, String)>>> {
    let mut out = vec![None; model.rows.len()];
    let mut i = 0;
    while i < model.rows.len() {
        if !model.rows[i].kind.is_code() {
            i += 1;
            continue;
        }
        let start = i;
        while i < model.rows.len() && model.rows[i].kind.is_code() {
            i += 1;
        }
        let Some(path) = model.rows[start].file.and_then(|f| model.files.get(f)) else { continue };
        for side in [Kind::Del, Kind::Add] {
            let rows: Vec<usize> = (start..i).filter(|&r| model.rows[r].kind == side || model.rows[r].kind == Kind::Context).collect();
            if rows.is_empty() {
                continue;
            }
            let texts: Vec<&str> = rows.iter().map(|&r| model.rows[r].text.as_str()).collect();
            let Some(pieces) = highlight::highlight_lines(&texts, path) else { continue };
            for (r, p) in rows.into_iter().zip(pieces) {
                // Le contexte garde la coloration du côté « après ».
                if model.rows[r].kind == side || side == Kind::Add {
                    out[r] = Some(p);
                }
            }
        }
    }
    out
}

/// Ajoute à `spans` le texte `pieces` coupé à `budget` colonnes, avec le fond `bg`, et `emph`
/// sur les parties modifiées ; complète jusqu'à `budget` colonnes si `fill`.
fn push_code(
    spans: &mut Vec<Span<'static>>,
    pieces: &[(Style, String)],
    emphasis: &[(usize, usize)],
    bg: Option<Color>,
    emph: Option<Color>,
    budget: usize,
    fill: bool,
) {
    let (mut used, mut idx) = (0usize, 0usize);
    let mut chunk = String::new();
    let mut chunk_style: Option<Style> = None;
    'pieces: for (style, text) in pieces {
        for ch in text.chars() {
            let w = ch.width().unwrap_or(0);
            if used + w > budget {
                break 'pieces;
            }
            let in_emph = emphasis.iter().any(|&(s, e)| idx >= s && idx < e);
            let back = if in_emph { emph.or(bg) } else { bg };
            let st = match back {
                Some(c) => style.bg(c),
                None => *style,
            };
            if chunk_style != Some(st) {
                if let Some(prev) = chunk_style {
                    spans.push(Span::styled(std::mem::take(&mut chunk), prev));
                }
                chunk_style = Some(st);
            }
            chunk.push(ch);
            used += w;
            idx += 1;
        }
    }
    if let Some(prev) = chunk_style {
        if !chunk.is_empty() {
            spans.push(Span::styled(chunk, prev));
        }
    }
    if fill && used < budget {
        let pad = " ".repeat(budget - used);
        spans.push(match bg {
            Some(c) => Span::styled(pad, Style::new().bg(c)),
            None => Span::raw(pad),
        });
    }
}

fn number(n: Option<usize>, width: usize) -> String {
    n.map(|v| format!("{v:>width$}")).unwrap_or_else(|| " ".repeat(width))
}

impl DiffDoc {
    /// Prépare l'affichage d'un diff (à appeler hors du fil de l'interface : la coloration peut
    /// prendre un moment sur un gros diff).
    pub fn new(text: &str, highlight: bool) -> DiffDoc {
        let model = diff::parse(text);
        let split = diff::split_rows(&model.rows);
        let syntax = if highlight { syntax_pieces(&model) } else { vec![None; model.rows.len()] };
        DiffDoc { model, split, syntax, key: None, starts: Vec::new(), side_by_side: false }
    }

    /// Lignes pour `width` colonnes, côte à côte si `want_split` et s'il y a la place. `None` si
    /// rien n'a changé depuis le dernier appel.
    pub fn layout(&mut self, width: u16, want_split: bool, dark: bool) -> Option<Vec<Line<'static>>> {
        let split = want_split && width >= MIN_SPLIT_WIDTH;
        let key = (width, split, dark);
        if self.key == Some(key) {
            return None;
        }
        self.key = Some(key);
        self.side_by_side = split;
        let t = tints(dark);
        let w = width as usize;
        let max_line = self.model.rows.iter().filter_map(|r| r.old.max(r.new)).max().unwrap_or(0);
        let num_w = max_line.to_string().len().max(5);
        let mut lines = Vec::new();
        let mut starts = Vec::new();
        if split {
            let block_starts = diff::split_change_starts(&self.model.rows, &self.split);
            let mut next = block_starts.iter().peekable();
            for (s, row) in self.split.iter().enumerate() {
                if next.peek() == Some(&&s) {
                    next.next();
                    starts.push(lines.len());
                }
                match *row {
                    SplitRow::Full(i) => self.full_row(i, &mut lines),
                    SplitRow::Pair(l, r) => lines.push(self.pair_line(l, r, w, num_w, &t)),
                }
            }
        } else {
            let block_starts = diff::change_starts(&self.model.rows);
            let mut next = block_starts.iter().peekable();
            for i in 0..self.model.rows.len() {
                if next.peek() == Some(&&i) {
                    next.next();
                    starts.push(lines.len());
                }
                if self.model.rows[i].kind.is_code() {
                    lines.push(self.unified_line(i, w, num_w, &t));
                } else {
                    self.full_row(i, &mut lines);
                }
            }
        }
        if self.model.truncated > 0 {
            let n = self.model.truncated.to_string();
            lines.push(Line::from(Span::styled(i18n::trf("… {n} lignes supplémentaires non affichées", &[("n", &n)]), dim())));
        }
        self.starts = starts;
        Some(lines)
    }

    /// Ligne pleine largeur : fichier, en-tête de bloc, informations, en-tête de commit.
    fn full_row(&self, i: usize, lines: &mut Vec<Line<'static>>) {
        let row = &self.model.rows[i];
        let text = row.text.clone();
        match row.kind {
            Kind::File => {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(text, Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD))));
            }
            Kind::Hunk => lines.push(Line::from(Span::styled(text, Style::new().fg(Color::Cyan)))),
            Kind::Meta | Kind::NoNewline => lines.push(Line::from(Span::styled(text, dim()))),
            _ => {
                let style = if text.starts_with("commit ") { Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD) } else { Style::new() };
                lines.push(Line::from(Span::styled(text, style)));
            }
        }
    }

    /// Contenu d'une ligne de code : coloration syntaxique, sinon rouge / vert.
    fn pieces(&self, i: usize) -> Vec<(Style, String)> {
        if let Some(p) = &self.syntax[i] {
            return p.clone();
        }
        let row = &self.model.rows[i];
        let style = match row.kind {
            Kind::Del => Style::new().fg(Color::Red),
            Kind::Add => Style::new().fg(Color::Green),
            _ => Style::new(),
        };
        vec![(style, row.text.clone())]
    }

    /// Signe, style de la gouttière et fonds d'une ligne de code.
    fn decor(&self, i: usize, t: &Tints) -> (&'static str, Style, Option<Color>, Option<Color>) {
        match self.model.rows[i].kind {
            Kind::Del => ("-", Style::new().fg(Color::Red), Some(t.del), Some(t.del_emph)),
            Kind::Add => ("+", Style::new().fg(Color::Green), Some(t.add), Some(t.add_emph)),
            _ => (" ", dim(), None, None),
        }
    }

    fn unified_line(&self, i: usize, w: usize, num_w: usize, t: &Tints) -> Line<'static> {
        let row = &self.model.rows[i];
        let (sign, gutter_style, bg, emph) = self.decor(i, t);
        let mut spans = vec![Span::styled(format!("{} {} ", number(row.old, num_w), number(row.new, num_w)), gutter_style)];
        let sign_style = match bg {
            Some(c) => gutter_style.bg(c).add_modifier(Modifier::BOLD),
            None => gutter_style,
        };
        spans.push(Span::styled(sign, sign_style));
        let budget = w.saturating_sub(2 * num_w + 3);
        push_code(&mut spans, &self.pieces(i), &self.model.emphasis[i], bg, emph, budget, bg.is_some());
        Line::from(spans)
    }

    /// Un côté de l'affichage côte à côte (`old` : côté « avant »), sur `width` colonnes.
    fn side(&self, row: Option<usize>, old: bool, width: usize, num_w: usize, t: &Tints, spans: &mut Vec<Span<'static>>) {
        let Some(i) = row else {
            spans.push(Span::raw(" ".repeat(width)));
            return;
        };
        let r = &self.model.rows[i];
        let (sign, gutter_style, bg, emph) = self.decor(i, t);
        let n = if old { r.old } else { r.new };
        spans.push(Span::styled(format!("{} ", number(n, num_w)), gutter_style));
        let sign_style = match bg {
            Some(c) => gutter_style.bg(c).add_modifier(Modifier::BOLD),
            None => gutter_style,
        };
        spans.push(Span::styled(sign, sign_style));
        push_code(spans, &self.pieces(i), &self.model.emphasis[i], bg, emph, width.saturating_sub(num_w + 2), true);
    }

    fn pair_line(&self, left: Option<usize>, right: Option<usize>, w: usize, num_w: usize, t: &Tints) -> Line<'static> {
        let half = (w - 1) / 2;
        let mut spans = Vec::new();
        self.side(left, true, half, num_w, t, &mut spans);
        spans.push(Span::styled("│", dim()));
        self.side(right, false, w - 1 - half, num_w, t, &mut spans);
        Line::from(spans)
    }
}

/// Ligne de défilement du bloc modifié suivant après `scroll` (quelques lignes au-dessus).
pub fn next_start(starts: &[usize], scroll: usize) -> Option<usize> {
    starts.iter().map(|s| s.saturating_sub(CONTEXT_ABOVE)).find(|&target| target > scroll)
}

/// Ligne de défilement du bloc modifié précédent avant `scroll`.
pub fn prev_start(starts: &[usize], scroll: usize) -> Option<usize> {
    starts.iter().rev().map(|s| s.saturating_sub(CONTEXT_ABOVE)).find(|&target| target < scroll)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,3 +1,3 @@\n fn main() {\n-    let x = 1;\n+    let x = 2;\n }\n";

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn unified_lines_have_numbers_signs_colours_and_emphasis() {
        let mut doc = DiffDoc::new(DIFF, true);
        let lines = doc.layout(80, false, true).expect("premier rendu");
        assert!(!doc.side_by_side);
        assert_eq!(text(&lines[1]), "diff --git a/src/a.rs b/src/a.rs");
        let del = lines.iter().find(|l| text(l).contains("let x = 1")).unwrap();
        assert!(text(del).starts_with("    2       -"), "{:?}", text(del));
        // Coloration syntaxique : « let » en magenta, sur le fond des lignes retirées.
        let kw = del.spans.iter().find(|s| s.content.contains("let")).unwrap();
        assert_eq!(kw.style.fg, Some(Color::Indexed(5)));
        assert_eq!(kw.style.bg, Some(tints(true).del));
        // Partie modifiée : « 1 » sur le fond renforcé.
        let one = del.spans.iter().find(|s| s.content == "1").unwrap();
        assert_eq!(one.style.bg, Some(tints(true).del_emph));
        assert_eq!(lines.iter().map(|l| l.width()).max(), Some(80), "fond complété jusqu'au bord");
        assert_eq!(doc.starts, vec![lines.iter().position(|l| text(l).contains("let x = 1")).unwrap()]);
        assert!(doc.layout(80, false, true).is_none(), "rien n'a changé");
    }

    #[test]
    fn side_by_side_when_wide_enough_and_one_column_otherwise() {
        let mut doc = DiffDoc::new(DIFF, false);
        let lines = doc.layout(MIN_SPLIT_WIDTH, true, false).unwrap();
        assert!(doc.side_by_side);
        let pair = lines.iter().find(|l| text(l).contains("let x = 1")).unwrap();
        let t = text(pair);
        assert!(t.contains("│") && t.contains("let x = 2"), "{t:?}");
        assert_eq!(pair.width(), MIN_SPLIT_WIDTH as usize);
        // Sans coloration : rouge et vert, fonds clairs.
        let left = pair.spans.iter().find(|s| s.content.contains("let x")).unwrap();
        assert_eq!(left.style.fg, Some(Color::Red));
        assert_eq!(left.style.bg, Some(tints(false).del));
        let narrow = doc.layout(MIN_SPLIT_WIDTH - 1, true, false).unwrap();
        assert!(!doc.side_by_side, "trop étroit : une colonne");
        assert!(narrow.iter().all(|l| !text(l).contains('│')));
    }

    #[test]
    fn jumping_between_blocks_keeps_context_above() {
        let starts = [10, 40, 41];
        assert_eq!(next_start(&starts, 0), Some(7));
        assert_eq!(next_start(&starts, 7), Some(37));
        assert_eq!(next_start(&starts, 38), None);
        assert_eq!(prev_start(&starts, 37), Some(7));
        assert_eq!(prev_start(&starts, 7), None);
        assert_eq!(next_start(&[1], 0), None, "bloc déjà visible en haut");
    }

    #[test]
    fn empty_diff_and_commit_header() {
        let mut doc = DiffDoc::new("", true);
        assert!(doc.layout(80, true, true).unwrap().is_empty());
        let mut doc = DiffDoc::new("commit abc\nAuthor: A\n", true);
        let lines = doc.layout(80, true, true).unwrap();
        assert_eq!(lines[0].spans[0].style.fg, Some(Color::Yellow));
        assert_eq!(lines[1].spans[0].style, Style::new());
    }

    #[test]
    fn new_script_shebang_highlighted_and_large_line_numbers_fit_width() {
        let script_diff = "diff --git a/bin/run b/bin/run\nnew file mode 100755\n--- /dev/null\n+++ b/bin/run\n@@ -0,0 +1,2 @@\n+#!/bin/sh\n+echo ok\n";
        let mut doc = DiffDoc::new(script_diff, true);
        let lines = doc.layout(80, false, true).unwrap();
        let echo_line = lines.iter().find(|l| text(l).contains("echo")).unwrap();
        assert!(echo_line.spans.iter().any(|s| s.content.contains("echo") && s.style.fg != Some(Color::Green)));

        let big_diff = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -123456,2 +123456,2 @@\n-let x = 1;\n+let x = 2;\n";
        let mut big = DiffDoc::new(big_diff, false);
        let split_lines = big.layout(MIN_SPLIT_WIDTH, true, true).unwrap();
        let pair = split_lines.iter().find(|l| text(l).contains("let x = 1")).unwrap();
        assert_eq!(pair.width(), MIN_SPLIT_WIDTH as usize);
    }
}
