//! Coloration syntaxique de l'aperçu (texte brut), avec le moteur de bat (`syntect`) et ses
//! définitions de langages (`two-face`).
//!
//! Le thème est « ansi » de bat : les couleurs sont des indices de la palette du terminal, donc
//! l'aperçu suit le thème choisi. Seule retouche : les commentaires sont en texte atténué au lieu
//! du vert, pour qu'on ne les confonde pas avec les chaînes (le gris de la palette, indice 8, se
//! confond avec le fond dans certains thèmes). La version de bureau reprend les mêmes couleurs
//! (`gtk/sidetty/text/highlight.py`), et le thème Helix de sidetty aussi (`themes/helix.toml`).

use std::sync::OnceLock;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use syntect::easy::HighlightLines;
use syntect::highlighting::{Color as SynColor, FontStyle, Theme};
use syntect::parsing::{SyntaxReference, SyntaxSet};
use unicode_width::UnicodeWidthChar;

/// Au-delà, l'aperçu reste en texte brut (la coloration se calcule pendant l'affichage).
pub const MAX_BYTES: usize = 200_000;

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(two_face::syntax::extra_newlines)
}

fn theme() -> &'static Theme {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME.get_or_init(|| {
        let mut theme = two_face::theme::extra().get(two_face::theme::EmbeddedThemeName::Ansi).clone();
        for item in &mut theme.scopes {
            let is_comment = item.scope.selectors.iter().any(|s| {
                s.path.scopes.iter().any(|scope| scope.build_string().starts_with("comment"))
            });
            if is_comment {
                item.style.foreground = Some(DIM);
            }
        }
        theme
    })
}

/// Langage reconnu d'après le nom du fichier (extension, puis nom complet comme `Makefile`),
/// sinon d'après la première ligne (`#!/bin/sh`…). `None` pour du texte brut.
fn syntax_for<'a>(set: &'a SyntaxSet, path: &str, text: &str) -> Option<&'a SyntaxReference> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    let found = (!ext.is_empty())
        .then(|| set.find_syntax_by_extension(ext))
        .flatten()
        .or_else(|| set.find_syntax_by_extension(name))
        .or_else(|| set.find_syntax_by_first_line(text.lines().next().unwrap_or("")));
    found.filter(|s| s.name != "Plain Text")
}

/// Marque des commentaires : couleur par défaut du texte, atténuée.
const DIM: SynColor = SynColor { r: 0, g: 0, b: 0, a: 2 };

/// Style d'une couleur du thème « ansi » : `a == 0` porte un indice de palette, `a == 1` la
/// couleur par défaut ; `DIM` la couleur par défaut atténuée.
fn color_style(c: SynColor) -> Style {
    match c.a {
        0 => Style::new().fg(Color::Indexed(c.r)),
        1 => Style::new(),
        2 => Style::new().add_modifier(Modifier::DIM),
        _ => Style::new().fg(Color::Rgb(c.r, c.g, c.b)),
    }
}

/// Style ratatui d'un morceau coloré par le moteur.
fn piece_style(style: syntect::highlighting::Style) -> Style {
    let mut st = color_style(style.foreground);
    if style.font_style.contains(FontStyle::BOLD) {
        st = st.add_modifier(Modifier::BOLD);
    }
    if style.font_style.contains(FontStyle::ITALIC) {
        st = st.add_modifier(Modifier::ITALIC);
    }
    st
}

/// Morceaux colorés de chaque ligne de `lines`, lues comme un texte suivi (les commentaires et
/// chaînes sur plusieurs lignes restent justes), sans couper les lignes. Sert aux diffs. `None`
/// si le langage de `path` n'est pas reconnu.
pub fn highlight_lines(lines: &[&str], path: &str) -> Option<Vec<Vec<(Style, String)>>> {
    let total_bytes: usize = lines.iter().map(|l| l.len() + 1).sum();
    if total_bytes > MAX_BYTES {
        return None;
    }
    let set = syntaxes();
    let syntax = syntax_for(set, path, lines.first().copied().unwrap_or(""))?;
    let mut highlighter = HighlightLines::new(syntax, theme());
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        let with_nl = format!("{line}\n");
        let ranges = highlighter.highlight_line(&with_nl, set).ok()?;
        out.push(
            ranges
                .into_iter()
                .map(|(style, piece)| (piece_style(style), piece.trim_end_matches('\n').to_string()))
                .filter(|(_, piece)| !piece.is_empty())
                .collect(),
        );
    }
    Some(out)
}

/// Lignes colorées, coupées à `width` colonnes (tabulations → 4 espaces), avec l'indice de la
/// première ligne affichée de chaque ligne du fichier. `None` si le langage n'est pas reconnu
/// ou si le fichier est trop gros : l'appelant affiche alors le texte brut.
pub fn render_indexed(text: &str, path: &str, width: usize) -> Option<(Vec<Line<'static>>, Vec<usize>)> {
    if width == 0 || text.len() > MAX_BYTES {
        return None;
    }
    let set = syntaxes();
    let syntax = syntax_for(set, path, text)?;
    let mut highlighter = HighlightLines::new(syntax, theme());
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut starts = Vec::new();
    for raw in text.split('\n') {
        starts.push(out.len());
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        // Le moteur attend la fin de ligne pour suivre les commentaires et chaînes multilignes.
        let with_nl = format!("{line}\n");
        let ranges = highlighter.highlight_line(&with_nl, set).ok()?;
        let mut current: Vec<Span<'static>> = Vec::new();
        let mut cur_w = 0;
        for (style, piece) in ranges {
            let st = piece_style(style);
            let mut chunk = String::new();
            for ch in piece.trim_end_matches('\n').replace('\t', "    ").chars() {
                let cw = ch.width().unwrap_or(0);
                if cw > width {
                    continue;
                }
                if cur_w + cw > width && cur_w > 0 {
                    if !chunk.is_empty() {
                        current.push(Span::styled(std::mem::take(&mut chunk), st));
                    }
                    out.push(Line::from(std::mem::take(&mut current)));
                    cur_w = 0;
                }
                chunk.push(ch);
                cur_w += cw;
            }
            if !chunk.is_empty() {
                current.push(Span::styled(chunk, st));
            }
        }
        out.push(Line::from(current));
    }
    Some((out, starts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fg_of(lines: &[Line], needle: &str) -> Option<Color> {
        lines.iter().flat_map(|l| l.spans.iter()).find(|s| s.content.contains(needle)).and_then(|s| s.style.fg)
    }

    #[test]
    fn rust_code_is_coloured_with_palette_indices() {
        let text = "// commentaire\nfn main() {\n    let s = \"texte\";\n}\n";
        let (lines, starts) = render_indexed(text, "src/main.rs", 80).expect("Rust reconnu");
        assert_eq!(starts.len(), text.split('\n').count());
        let comment = lines.iter().flat_map(|l| l.spans.iter()).find(|s| s.content.contains("commentaire")).unwrap();
        assert_eq!(comment.style.fg, None, "commentaire : couleur du texte");
        assert!(comment.style.add_modifier.contains(Modifier::DIM), "commentaire atténué");
        assert_eq!(fg_of(&lines, "fn"), Some(Color::Indexed(5)), "mot-clé en magenta");
        assert_eq!(fg_of(&lines, "texte"), Some(Color::Indexed(2)), "chaîne en vert");
    }

    #[test]
    fn languages_by_extension_name_or_first_line_and_plain_text_refused() {
        assert!(render_indexed("[package]\nname = \"x\"\n", "Cargo.toml", 80).is_some());
        assert!(render_indexed("all:\n\techo ok\n", "Makefile", 80).is_some());
        assert!(render_indexed("#!/bin/sh\necho ok\n", "outils/lancer", 80).is_some());
        assert!(render_indexed("juste du texte\n", "notes.txt", 80).is_none());
        assert!(render_indexed("sans extension\n", "LISEZMOI", 80).is_none());
        let big = "a".repeat(MAX_BYTES + 1);
        assert!(render_indexed(&big, "gros.rs", 80).is_none());
    }

    #[test]
    fn highlight_lines_keeps_lines_whole_and_follows_multiline_comments() {
        let lines = ["/* début", "fin */ let x = \"y\";", "fn f() {}"];
        let got = highlight_lines(&lines, "a.rs").expect("Rust reconnu");
        assert_eq!(got.len(), 3);
        for (pieces, line) in got.iter().zip(lines) {
            assert_eq!(pieces.iter().map(|(_, t)| t.as_str()).collect::<String>(), line);
        }
        let style_of = |row: usize, word: &str| got[row].iter().find(|(_, t)| t.contains(word)).map(|(s, _)| *s).unwrap();
        assert!(style_of(1, "fin").add_modifier.contains(Modifier::DIM), "suite du commentaire atténuée");
        assert_eq!(style_of(2, "fn").fg, Some(Color::Indexed(5)));
        assert!(highlight_lines(&["texte"], "notes.txt").is_none());
    }

    #[test]
    fn long_lines_wrap_at_width_and_tabs_expand() {
        let text = format!("let x = \"{}\";\n\tlet y = 1;", "a".repeat(30));
        let (lines, starts) = render_indexed(&text, "a.rs", 20).unwrap();
        assert!(lines.iter().all(|l| l.width() <= 20));
        assert_eq!(starts, vec![0, 3]);
        let second: String = lines[3].spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(second.starts_with("    let"));
    }
}
