//! Analyse Markdown (CommonMark + extensions GFM) vers un modèle commun
//! et rendu en lignes ratatui à une largeur donnée.

use pulldown_cmark::{Alignment as CmAlign, CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use serde::{Deserialize, Serialize};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::ui::ACCENT;
const DIM: Color = Color::DarkGray;
const CODE_BG: Color = Color::Indexed(235);
const INLINE_CODE_BG: Color = Color::Indexed(236);

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Inline {
    pub text: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub italic: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub strike: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub code: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

impl Inline {
    fn same_attrs(&self, other: &Inline) -> bool {
        self.image.is_none()
            && other.image.is_none()
            && self.bold == other.bold
            && self.italic == other.italic
            && self.strike == other.strike
            && self.code == other.code
            && self.link == other.link
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Block {
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    Paragraph {
        inlines: Vec<Inline>,
    },
    Code {
        lang: String,
        text: String,
    },
    Quote {
        blocks: Vec<Block>,
    },
    List {
        ordered: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start: Option<u64>,
        tight: bool,
        items: Vec<ListItem>,
    },
    Rule,
    Table {
        align: Vec<Align>,
        head: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
    Html {
        text: String,
    },
    Frontmatter {
        text: String,
    },
}

// --------------------------------------------------------------------------- //
// Analyse Markdown → modèle commun
// --------------------------------------------------------------------------- //

enum Frame {
    Root(Vec<Block>),
    Heading { level: u8, inlines: Vec<Inline> },
    Paragraph { inlines: Vec<Inline>, implicit: bool },
    Code { lang: String, text: String },
    Quote(Vec<Block>),
    List { ordered: bool, start: Option<u64>, tight: bool, items: Vec<ListItem> },
    Item { checked: Option<bool>, blocks: Vec<Block> },
    Table { align: Vec<Align>, head: Vec<Vec<Inline>>, rows: Vec<Vec<Vec<Inline>>>, in_head: bool, current_row: Vec<Vec<Inline>> },
    Cell(Vec<Inline>),
    Html(String),
}

#[derive(Default)]
struct InlineState {
    bold: usize,
    italic: usize,
    strike: usize,
    link: Option<String>,
    image: Option<(String, String)>, // (url, alt accumulé)
}

fn push_inline(list: &mut Vec<Inline>, inline: Inline) {
    if inline.image.is_none() && inline.text.is_empty() {
        return;
    }
    if let Some(last) = list.last_mut() {
        if last.same_attrs(&inline) {
            last.text.push_str(&inline.text);
            return;
        }
    }
    list.push(inline);
}

fn close_implicit_paragraph(stack: &mut Vec<Frame>) {
    if matches!(stack.last(), Some(Frame::Paragraph { implicit: true, .. })) {
        if let Some(Frame::Paragraph { inlines, .. }) = stack.pop() {
            if !inlines.is_empty() {
                push_block(stack, Block::Paragraph { inlines });
            }
        }
    }
}

fn push_block(stack: &mut [Frame], block: Block) {
    if let Some(top) = stack.last_mut() {
        match top {
            Frame::Root(blocks) | Frame::Quote(blocks) | Frame::Item { blocks, .. } => blocks.push(block),
            _ => {}
        }
    }
}

fn current_inlines<'a>(stack: &'a mut Vec<Frame>) -> Option<&'a mut Vec<Inline>> {
    // Dans une liste serrée, pulldown-cmark émet directement des inlines dans Item.
    if matches!(stack.last(), Some(Frame::Item { .. })) {
        stack.push(Frame::Paragraph { inlines: Vec::new(), implicit: true });
    }
    match stack.last_mut()? {
        Frame::Heading { inlines, .. } | Frame::Paragraph { inlines, .. } | Frame::Cell(inlines) => Some(inlines),
        _ => None,
    }
}

fn strip_trailing_newline(mut s: String) -> String {
    if s.ends_with('\n') {
        s.pop();
        if s.ends_with('\r') {
            s.pop();
        }
    }
    s
}

/// Métadonnées YAML en toute première ligne : `---`, puis tout jusqu'à la première ligne `---` ou `...`.
/// Renvoie leur texte et le reste du document. (L'option de pulldown-cmark n'est pas utilisée : elle
/// reconnaît aussi un bloc `---` … `---` au milieu du document, fréquent comme simple séparateur.)
fn split_frontmatter(src: &str) -> Option<(String, &str)> {
    let mut lines = src.split_inclusive('\n');
    let first = lines.next()?;
    let content = |line: &str| line.trim_end_matches(['\n', '\r']).trim_end_matches([' ', '\t']).to_string();
    if content(first) != "---" || !first.ends_with('\n') {
        return None;
    }
    let mut offset = first.len();
    let mut body: Vec<&str> = Vec::new();
    for line in lines {
        if matches!(content(line).as_str(), "---" | "...") {
            return Some((body.join("\n"), &src[offset + line.len()..]));
        }
        body.push(line.trim_end_matches(['\n', '\r']));
        offset += line.len();
    }
    None
}

/// Analyse un texte Markdown (CommonMark + GFM tables, barré, cases à cocher, métadonnées YAML en tête).
pub fn parse(src: &str) -> Vec<Block> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut root = Vec::new();
    let body = match split_frontmatter(src) {
        Some((text, rest)) => {
            root.push(Block::Frontmatter { text });
            rest
        }
        None => src,
    };
    let parser = Parser::new_ext(body, options);

    let mut stack: Vec<Frame> = vec![Frame::Root(root)];
    let mut inline = InlineState::default();

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    close_implicit_paragraph(&mut stack);
                    let lvl = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        HeadingLevel::H5 => 5,
                        HeadingLevel::H6 => 6,
                    };
                    stack.push(Frame::Heading { level: lvl, inlines: Vec::new() });
                }
                Tag::Paragraph => {
                    // Un paragraphe explicite directement dans un Item signifie une liste aérée.
                    if matches!(stack.last(), Some(Frame::Item { .. })) {
                        let parent_idx = stack.len().saturating_sub(2);
                        if let Some(Frame::List { tight, .. }) = stack.get_mut(parent_idx) {
                            *tight = false;
                        }
                    }
                    stack.push(Frame::Paragraph { inlines: Vec::new(), implicit: false });
                }
                Tag::CodeBlock(kind) => {
                    close_implicit_paragraph(&mut stack);
                    let lang = match kind {
                        CodeBlockKind::Indented => String::new(),
                        CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or("").to_string(),
                    };
                    stack.push(Frame::Code { lang, text: String::new() });
                }
                Tag::BlockQuote(_) => {
                    close_implicit_paragraph(&mut stack);
                    stack.push(Frame::Quote(Vec::new()));
                }
                Tag::List(start) => {
                    close_implicit_paragraph(&mut stack);
                    stack.push(Frame::List {
                        ordered: start.is_some(),
                        start,
                        tight: true,
                        items: Vec::new(),
                    });
                }
                Tag::Item => {
                    stack.push(Frame::Item { checked: None, blocks: Vec::new() });
                }
                Tag::Table(aligns) => {
                    close_implicit_paragraph(&mut stack);
                    let align = aligns
                        .into_iter()
                        .map(|a| match a {
                            CmAlign::None => Align::None,
                            CmAlign::Left => Align::Left,
                            CmAlign::Center => Align::Center,
                            CmAlign::Right => Align::Right,
                        })
                        .collect();
                    stack.push(Frame::Table {
                        align,
                        head: Vec::new(),
                        rows: Vec::new(),
                        in_head: false,
                        current_row: Vec::new(),
                    });
                }
                Tag::TableHead => {
                    if let Some(Frame::Table { in_head, current_row, .. }) = stack.last_mut() {
                        *in_head = true;
                        current_row.clear();
                    }
                }
                Tag::TableRow => {
                    if let Some(Frame::Table { current_row, .. }) = stack.last_mut() {
                        current_row.clear();
                    }
                }
                Tag::TableCell => {
                    stack.push(Frame::Cell(Vec::new()));
                }
                Tag::HtmlBlock => {
                    close_implicit_paragraph(&mut stack);
                    stack.push(Frame::Html(String::new()));
                }
                Tag::Emphasis => inline.italic += 1,
                Tag::Strong => inline.bold += 1,
                Tag::Strikethrough => inline.strike += 1,
                Tag::Link { link_type, dest_url, .. } => {
                    let url = if link_type == LinkType::Email && !dest_url.starts_with("mailto:") {
                        format!("mailto:{dest_url}")
                    } else {
                        dest_url.into_string()
                    };
                    inline.link = Some(url);
                }
                Tag::Image { dest_url, .. } => {
                    inline.image = Some((dest_url.into_string(), String::new()));
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_) => {
                    if let Some(Frame::Heading { level, inlines }) = stack.pop() {
                        push_block(&mut stack, Block::Heading { level, inlines });
                    }
                }
                TagEnd::Paragraph => {
                    if let Some(Frame::Paragraph { inlines, .. }) = stack.pop() {
                        push_block(&mut stack, Block::Paragraph { inlines });
                    }
                }
                TagEnd::CodeBlock => {
                    if let Some(Frame::Code { lang, text }) = stack.pop() {
                        push_block(&mut stack, Block::Code { lang, text: strip_trailing_newline(text) });
                    }
                }
                TagEnd::BlockQuote(_) => {
                    if let Some(Frame::Quote(blocks)) = stack.pop() {
                        push_block(&mut stack, Block::Quote { blocks });
                    }
                }
                TagEnd::List(_) => {
                    if let Some(Frame::List { ordered, start, tight, items }) = stack.pop() {
                        push_block(&mut stack, Block::List { ordered, start: if ordered { start } else { None }, tight, items });
                    }
                }
                TagEnd::Item => {
                    close_implicit_paragraph(&mut stack);
                    if let Some(Frame::Item { checked, blocks }) = stack.pop() {
                        if let Some(Frame::List { items, .. }) = stack.last_mut() {
                            items.push(ListItem { checked, blocks });
                        }
                    }
                }
                TagEnd::TableCell => {
                    if let Some(Frame::Cell(inlines)) = stack.pop() {
                        if let Some(Frame::Table { current_row, .. }) = stack.last_mut() {
                            current_row.push(inlines);
                        }
                    }
                }
                TagEnd::TableHead => {
                    if let Some(Frame::Table { in_head, head, current_row, .. }) = stack.last_mut() {
                        *in_head = false;
                        *head = std::mem::take(current_row);
                    }
                }
                TagEnd::TableRow => {
                    if let Some(Frame::Table { rows, current_row, .. }) = stack.last_mut() {
                        rows.push(std::mem::take(current_row));
                    }
                }
                TagEnd::Table => {
                    if let Some(Frame::Table { align, mut head, mut rows, .. }) = stack.pop() {
                        let cols = align.len();
                        head.resize_with(cols, Vec::new);
                        for row in &mut rows {
                            row.resize_with(cols, Vec::new);
                        }
                        push_block(&mut stack, Block::Table { align, head, rows });
                    }
                }
                TagEnd::HtmlBlock => {
                    if let Some(Frame::Html(text)) = stack.pop() {
                        push_block(&mut stack, Block::Html { text: strip_trailing_newline(text) });
                    }
                }
                TagEnd::Emphasis => inline.italic = inline.italic.saturating_sub(1),
                TagEnd::Strong => inline.bold = inline.bold.saturating_sub(1),
                TagEnd::Strikethrough => inline.strike = inline.strike.saturating_sub(1),
                TagEnd::Link => inline.link = None,
                TagEnd::Image => {
                    if let Some((url, alt)) = inline.image.take() {
                        if let Some(list) = current_inlines(&mut stack) {
                            push_inline(
                                list,
                                Inline {
                                    text: alt,
                                    bold: false,
                                    italic: false,
                                    strike: false,
                                    code: false,
                                    link: inline.link.clone(),
                                    image: Some(url),
                                },
                            );
                        }
                    }
                }
                _ => {}
            },
            Event::Text(s) => {
                if let Some((_, alt)) = inline.image.as_mut() {
                    alt.push_str(&s);
                    continue;
                }
                match stack.last_mut() {
                    Some(Frame::Code { text, .. }) => {
                        text.push_str(&s);
                    }
                    _ => {
                        if let Some(list) = current_inlines(&mut stack) {
                            push_inline(
                                list,
                                Inline {
                                    text: s.into_string(),
                                    bold: inline.bold > 0,
                                    italic: inline.italic > 0,
                                    strike: inline.strike > 0,
                                    code: false,
                                    link: inline.link.clone(),
                                    image: None,
                                },
                            );
                        }
                    }
                }
            }
            Event::Code(s) => {
                if let Some((_, alt)) = inline.image.as_mut() {
                    alt.push_str(&s);
                    continue;
                }
                if let Some(list) = current_inlines(&mut stack) {
                    push_inline(
                        list,
                        Inline {
                            text: s.into_string(),
                            bold: inline.bold > 0,
                            italic: inline.italic > 0,
                            strike: inline.strike > 0,
                            code: true,
                            link: inline.link.clone(),
                            image: None,
                        },
                    );
                }
            }
            Event::Html(s) => {
                if let Some(Frame::Html(text)) = stack.last_mut() {
                    text.push_str(&s);
                } else if let Some((_, alt)) = inline.image.as_mut() {
                    alt.push_str(&s);
                } else if let Some(list) = current_inlines(&mut stack) {
                    push_inline(list, Inline { text: s.into_string(), ..Inline::default() });
                }
            }
            Event::InlineHtml(s) => {
                if let Some((_, alt)) = inline.image.as_mut() {
                    alt.push_str(&s);
                } else if let Some(list) = current_inlines(&mut stack) {
                    push_inline(list, Inline { text: s.into_string(), ..Inline::default() });
                }
            }
            Event::SoftBreak => {
                if let Some((_, alt)) = inline.image.as_mut() {
                    alt.push(' ');
                } else if let Some(list) = current_inlines(&mut stack) {
                    push_inline(
                        list,
                        Inline {
                            text: " ".to_string(),
                            bold: inline.bold > 0,
                            italic: inline.italic > 0,
                            strike: inline.strike > 0,
                            code: false,
                            link: inline.link.clone(),
                            image: None,
                        },
                    );
                }
            }
            Event::HardBreak => {
                if let Some((_, alt)) = inline.image.as_mut() {
                    alt.push('\n');
                } else if let Some(list) = current_inlines(&mut stack) {
                    push_inline(
                        list,
                        Inline {
                            text: "\n".to_string(),
                            bold: inline.bold > 0,
                            italic: inline.italic > 0,
                            strike: inline.strike > 0,
                            code: false,
                            link: inline.link.clone(),
                            image: None,
                        },
                    );
                }
            }
            Event::Rule => {
                close_implicit_paragraph(&mut stack);
                push_block(&mut stack, Block::Rule);
            }
            Event::TaskListMarker(checked) => {
                for frame in stack.iter_mut().rev() {
                    if let Frame::Item { checked: slot, .. } = frame {
                        *slot = Some(checked);
                        break;
                    }
                }
            }
            _ => {}
        }
    }

    match stack.into_iter().next() {
        Some(Frame::Root(blocks)) => blocks,
        _ => Vec::new(),
    }
}

// --------------------------------------------------------------------------- //
// Dessin en TUI (largeur utile W)
// --------------------------------------------------------------------------- //

fn char_width(c: char) -> usize {
    c.width().unwrap_or(0)
}

/// Largeur ajoutée par `ch` quand il suit `prev`, mesurée comme ratatui mesure les chaînes :
/// « ⚠ » suivi du sélecteur de variante U+FE0F occupe 2 colonnes, pas 1.
fn advance(prev: Option<char>, ch: char) -> usize {
    let Some(p) = prev else { return char_width(ch) };
    let mut buf = [0u8; 8];
    let n1 = p.encode_utf8(&mut buf).len();
    let n2 = ch.encode_utf8(&mut buf[n1..]).len();
    let pair = std::str::from_utf8(&buf[..n1 + n2]).unwrap_or("");
    pair.width().saturating_sub(pair[..n1].width())
}

/// Coupe une chaîne de caractères brut (sans styles) à `width` colonnes.
fn hard_wrap_str(s: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let expanded = s.replace('\t', "    ");
    if expanded.is_empty() {
        return vec![String::new()];
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0;
    let mut prev = None;
    for ch in expanded.chars() {
        let cw = advance(prev, ch);
        prev = Some(ch);
        if cw > width {
            // Caractère large (2 colonnes) dans une fenêtre de 1 colonne : repli discret.
            if cur_w > 0 {
                out.push(std::mem::take(&mut cur));
                cur_w = 0;
            }
            out.push("·".to_string());
            continue;
        }
        let mut cw = cw;
        if cur_w + cw > width && cur_w > 0 {
            out.push(std::mem::take(&mut cur));
            cur_w = 0;
            // En début de ligne, le caractère se mesure seul.
            cw = char_width(ch);
        }
        cur.push(ch);
        cur_w += cw;
    }
    out.push(cur);
    out
}

/// Rend un fichier texte brut (tabulations → 4 espaces, lignes coupées à `width`) et renvoie
/// aussi l'indice de la première ligne affichée pour chaque ligne source (base 0).
pub fn render_plain_indexed(text: &str, width: usize) -> (Vec<Line<'static>>, Vec<usize>) {
    if width == 0 {
        return (Vec::new(), Vec::new());
    }
    let mut out = Vec::new();
    let mut line_starts = Vec::new();
    for raw_line in text.split('\n') {
        line_starts.push(out.len());
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        for part in hard_wrap_str(line, width) {
            out.push(Line::from(part));
        }
    }
    (out, line_starts)
}

/// Rend un fichier texte brut (tabulations → 4 espaces, lignes coupées à `width`).
pub fn render_plain(text: &str, width: usize) -> Vec<Line<'static>> {
    render_plain_indexed(text, width).0
}

fn style_for_inline(inline: &Inline, base: Style) -> Style {
    let mut st = base;
    if inline.bold {
        st = st.add_modifier(Modifier::BOLD);
    }
    if inline.italic {
        st = st.add_modifier(Modifier::ITALIC);
    }
    if inline.strike {
        st = st.add_modifier(Modifier::CROSSED_OUT);
    }
    if inline.code {
        st = st.bg(INLINE_CODE_BG).fg(Color::Yellow);
    } else if inline.link.is_some() {
        st = st.fg(ACCENT).add_modifier(Modifier::UNDERLINED);
    }
    st
}

/// Transforme une liste d'inlines en morceaux `(texte, style)` prêts pour le retour à la ligne.
/// Ajoute ` (url)` en grisé à la fin d'un lien (sauf si le texte est déjà l'URL) et met en forme les images.
fn expand_inlines(inlines: &[Inline], base: Style) -> Vec<(String, Style)> {
    let mut runs: Vec<(String, Style)> = Vec::new();
    let dim_style = Style::new().fg(DIM);
    let mut i = 0;
    while i < inlines.len() {
        let cur = &inlines[i];
        if let Some(url) = &cur.image {
            if cur.text.is_empty() {
                runs.push(("▣".to_string(), base.fg(ACCENT)));
            } else {
                runs.push(("▣ ".to_string(), base.fg(ACCENT)));
                runs.push((cur.text.clone(), base.add_modifier(Modifier::ITALIC)));
            }
            if !url.is_empty() {
                runs.push((format!(" ({url})"), dim_style));
            }
            i += 1;
            continue;
        }
        if let Some(url) = &cur.link {
            let mut j = i;
            let mut link_text = String::new();
            while j < inlines.len() && inlines[j].link.as_deref() == Some(url.as_str()) && inlines[j].image.is_none() {
                let item = &inlines[j];
                link_text.push_str(&item.text);
                runs.push((item.text.clone(), style_for_inline(item, base)));
                j += 1;
            }
            let trimmed = link_text.trim();
            let same_url = trimmed == url.as_str() || format!("mailto:{trimmed}") == url.as_str();
            if !url.is_empty() && !same_url {
                runs.push((format!(" ({url})"), dim_style));
            }
            i = j;
            continue;
        }
        runs.push((cur.text.clone(), style_for_inline(cur, base)));
        i += 1;
    }
    runs
}

/// Coupe une suite de morceaux stylés aux espaces à la largeur `width` (un mot trop long est coupé).
pub(crate) fn wrap_runs(runs: &[(String, Style)], width: usize) -> Vec<Line<'static>> {
    if width == 0 {
        return Vec::new();
    }
    // Découpe en unités indivisibles (mots, espaces, sauts de ligne forcés) avec styles.
    enum Token {
        Newline,
        Space(Vec<(String, Style)>),
        Word(Vec<(String, Style)>),
    }
    let mut tokens: Vec<Token> = Vec::new();
    for (text, style) in runs {
        let expanded = text.replace('\t', "    ");
        let mut chars = expanded.chars().peekable();
        while let Some(&ch) = chars.peek() {
            if ch == '\n' {
                chars.next();
                tokens.push(Token::Newline);
            } else if ch == ' ' {
                let mut s = String::new();
                while let Some(&c) = chars.peek() {
                    if c == ' ' {
                        s.push(c);
                        chars.next();
                    } else {
                        break;
                    }
                }
                if let Some(Token::Space(parts)) = tokens.last_mut() {
                    parts.push((s, *style));
                } else {
                    tokens.push(Token::Space(vec![(s, *style)]));
                }
            } else {
                let mut s = String::new();
                while let Some(&c) = chars.peek() {
                    if c != ' ' && c != '\n' {
                        s.push(c);
                        chars.next();
                    } else {
                        break;
                    }
                }
                if let Some(Token::Word(parts)) = tokens.last_mut() {
                    parts.push((s, *style));
                } else {
                    tokens.push(Token::Word(vec![(s, *style)]));
                }
            }
        }
    }

    let parts_width = |parts: &[(String, Style)]| -> usize { parts.iter().map(|(s, _)| s.width()).sum() };
    let push_part = |spans: &mut Vec<Span<'static>>, text: String, style: Style| {
        if text.is_empty() {
            return;
        }
        if let Some(last) = spans.last_mut() {
            if last.style == style {
                last.content.to_mut().push_str(&text);
                return;
            }
        }
        spans.push(Span::styled(text, style));
    };

    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut cur_spans: Vec<Span<'static>> = Vec::new();
    let mut cur_w: usize = 0;
    let mut pending_space: Option<Vec<(String, Style)>> = None;

    for token in tokens {
        match token {
            Token::Newline => {
                pending_space = None;
                lines.push(Line::from(std::mem::take(&mut cur_spans)));
                cur_w = 0;
            }
            Token::Space(parts) => {
                if cur_w > 0 {
                    if let Some(existing) = pending_space.as_mut() {
                        existing.extend(parts);
                    } else {
                        pending_space = Some(parts);
                    }
                }
            }
            Token::Word(parts) => {
                let word_w = parts_width(&parts);
                let space_w = pending_space.as_ref().map(|p| parts_width(p)).unwrap_or(0);
                if cur_w > 0 && cur_w + space_w + word_w <= width {
                    if let Some(sp) = pending_space.take() {
                        for (s, st) in sp {
                            cur_w += s.width();
                            push_part(&mut cur_spans, s, st);
                        }
                    }
                    for (s, st) in parts {
                        cur_w += s.width();
                        push_part(&mut cur_spans, s, st);
                    }
                } else if word_w <= width {
                    if cur_w > 0 {
                        lines.push(Line::from(std::mem::take(&mut cur_spans)));
                        cur_w = 0;
                    }
                    pending_space = None;
                    for (s, st) in parts {
                        cur_w += s.width();
                        push_part(&mut cur_spans, s, st);
                    }
                } else {
                    // Mot plus long que la largeur utile : on passe à la ligne si besoin, puis on coupe caractère par caractère.
                    if cur_w > 0 {
                        lines.push(Line::from(std::mem::take(&mut cur_spans)));
                        cur_w = 0;
                    }
                    pending_space = None;
                    let mut prev = None;
                    for (s, st) in parts {
                        let mut buf = String::new();
                        for ch in s.chars() {
                            let cw = advance(prev, ch);
                            prev = Some(ch);
                            if cw > width {
                                if !buf.is_empty() {
                                    push_part(&mut cur_spans, std::mem::take(&mut buf), st);
                                }
                                if cur_w > 0 {
                                    lines.push(Line::from(std::mem::take(&mut cur_spans)));
                                }
                                push_part(&mut cur_spans, "·".to_string(), st);
                                cur_w = 1;
                                continue;
                            }
                            let mut cw = cw;
                            if cur_w + cw > width && cur_w > 0 {
                                if !buf.is_empty() {
                                    push_part(&mut cur_spans, std::mem::take(&mut buf), st);
                                }
                                lines.push(Line::from(std::mem::take(&mut cur_spans)));
                                cur_w = 0;
                                cw = char_width(ch);
                            }
                            buf.push(ch);
                            cur_w += cw;
                        }
                        if !buf.is_empty() {
                            push_part(&mut cur_spans, buf, st);
                        }
                    }
                }
            }
        }
    }
    if !cur_spans.is_empty() || lines.is_empty() {
        lines.push(Line::from(cur_spans));
    }
    lines
}

/// Tronque une suite de morceaux stylés à `max_w` colonnes (avec « … »).
fn truncate_runs(runs: &[(String, Style)], max_w: usize) -> (Vec<Span<'static>>, usize) {
    if max_w == 0 {
        return (Vec::new(), 0);
    }
    let total_w: usize = runs.iter().map(|(s, _)| s.width()).sum();
    if total_w <= max_w {
        let spans = runs.iter().map(|(s, st)| Span::styled(s.clone(), *st)).collect();
        return (spans, total_w);
    }
    let mut out = Vec::new();
    let mut used = 0;
    let budget = max_w.saturating_sub(1);
    let mut prev = None;
    for (s, st) in runs {
        let mut buf = String::new();
        for ch in s.chars() {
            let cw = advance(prev, ch);
            prev = Some(ch);
            if used + cw > budget {
                if !buf.is_empty() {
                    out.push(Span::styled(buf, *st));
                }
                out.push(Span::styled("…", *st));
                return (out, used + 1);
            }
            buf.push(ch);
            used += cw;
        }
        if !buf.is_empty() {
            out.push(Span::styled(buf, *st));
        }
    }
    out.push(Span::raw("…"));
    (out, used + 1)
}

/// Coupe une ligne ratatui à `max_w` colonnes au plus (garantie d'invariant sur les largeurs minuscules).
pub(crate) fn clamp_line(line: Line<'static>, max_w: usize) -> Line<'static> {
    if max_w == 0 {
        return Line::from("");
    }
    if line.width() <= max_w {
        return line;
    }
    let mut out = Vec::new();
    let mut used = 0;
    let mut prev = None;
    for span in line.spans {
        let mut buf = String::new();
        for ch in span.content.chars() {
            let cw = advance(prev, ch);
            prev = Some(ch);
            if used + cw > max_w {
                if !buf.is_empty() {
                    out.push(Span::styled(buf, span.style));
                }
                return Line::from(out);
            }
            buf.push(ch);
            used += cw;
        }
        if !buf.is_empty() {
            out.push(Span::styled(buf, span.style));
        }
    }
    Line::from(out)
}

fn render_code_block(lang: &str, text: &str, width: usize, text_style: Style) -> Vec<Line<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let bg = Style::new().bg(CODE_BG);
    let indent = if width > 2 { "  " } else { "" };
    let inner_w = width.saturating_sub(indent.len()).max(1);
    let mut out = Vec::new();

    if !lang.is_empty() {
        let header_runs = vec![(lang.to_string(), bg.fg(DIM))];
        let (mut spans, used) = truncate_runs(&header_runs, inner_w);
        let mut line_spans = Vec::new();
        if !indent.is_empty() {
            line_spans.push(Span::styled(indent, bg));
        }
        line_spans.append(&mut spans);
        let pad = width.saturating_sub(indent.len() + used);
        if pad > 0 {
            line_spans.push(Span::styled(" ".repeat(pad), bg));
        }
        out.push(Line::from(line_spans));
    }

    let styled = text_style.bg(CODE_BG);
    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        for part in hard_wrap_str(line, inner_w) {
            let mut spans = Vec::new();
            if !indent.is_empty() {
                spans.push(Span::styled(indent, bg));
            }
            let part_w = part.width();
            spans.push(Span::styled(part, styled));
            let pad = width.saturating_sub(indent.len() + part_w);
            if pad > 0 {
                spans.push(Span::styled(" ".repeat(pad), bg));
            }
            out.push(Line::from(spans));
        }
    }
    out
}

fn render_table(align: &[Align], head: &[Vec<Inline>], rows: &[Vec<Vec<Inline>>], width: usize, base: Style) -> Vec<Line<'static>> {
    let ncols = align.len().max(head.len());
    if ncols == 0 || width == 0 {
        return Vec::new();
    }
    let sep_w = 3; // " │ "

    // Prépare les morceaux de chaque cellule (sauts de ligne remplacés par une espace).
    let cell_runs = |inlines: &[Inline], st: Style| -> Vec<(String, Style)> {
        expand_inlines(inlines, st)
            .into_iter()
            .map(|(t, s)| (t.replace('\n', " ").replace('\t', "    "), s))
            .collect()
    };

    let head_style = base.add_modifier(Modifier::BOLD);
    let head_cells: Vec<Vec<(String, Style)>> = (0..ncols)
        .map(|c| head.get(c).map(|cell| cell_runs(cell, head_style)).unwrap_or_default())
        .collect();
    let body_cells: Vec<Vec<Vec<(String, Style)>>> = rows
        .iter()
        .map(|row| (0..ncols).map(|c| row.get(c).map(|cell| cell_runs(cell, base)).unwrap_or_default()).collect())
        .collect();

    let runs_width = |r: &[(String, Style)]| -> usize { r.iter().map(|(s, _)| s.width()).sum() };
    let mut col_w: Vec<usize> = (0..ncols)
        .map(|c| {
            let mut w = runs_width(&head_cells[c]).max(1);
            for row in &body_cells {
                w = w.max(runs_width(&row[c]));
            }
            w
        })
        .collect();

    let total_width = |ws: &[usize]| -> usize { ws.iter().sum::<usize>() + sep_w * ws.len().saturating_sub(1) };
    while total_width(&col_w) > width {
        if let Some((idx, &max_val)) = col_w.iter().enumerate().max_by_key(|&(_, w)| *w) {
            if max_val <= 3 {
                break;
            }
            col_w[idx] -= 1;
        } else {
            break;
        }
    }

    let dim_style = Style::new().fg(DIM);
    // Une rangée du tableau : le texte trop long d'une cellule passe à la ligne dans sa colonne,
    // et la rangée prend la hauteur de sa cellule la plus haute.
    let render_row = |cells: &[Vec<(String, Style)>]| -> Vec<Line<'static>> {
        let wrapped: Vec<Vec<(Vec<Span<'static>>, usize)>> = (0..ncols)
            .map(|c| {
                wrap_runs(&cells[c], col_w[c])
                    .into_iter()
                    .map(|line| {
                        let w = line.width();
                        (line.spans, w)
                    })
                    .collect()
            })
            .collect();
        let height = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
        (0..height)
            .map(|i| {
                let mut spans: Vec<Span<'static>> = Vec::new();
                for c in 0..ncols {
                    if c > 0 {
                        spans.push(Span::styled(" │ ", dim_style));
                    }
                    let target = col_w[c];
                    let (mut cell_spans, used) = wrapped[c].get(i).cloned().unwrap_or_default();
                    let pad = target.saturating_sub(used);
                    let (left, right) = match align.get(c).copied().unwrap_or(Align::None) {
                        Align::Right => (pad, 0),
                        Align::Center => (pad / 2, pad - pad / 2),
                        Align::None | Align::Left => (0, pad),
                    };
                    if left > 0 {
                        spans.push(Span::raw(" ".repeat(left)));
                    }
                    spans.append(&mut cell_spans);
                    if right > 0 {
                        spans.push(Span::raw(" ".repeat(right)));
                    }
                }
                clamp_line(Line::from(spans), width)
            })
            .collect()
    };

    let mut out = Vec::with_capacity(body_cells.len() + 2);
    out.extend(render_row(&head_cells));
    let mut sep_str = String::new();
    for (c, &w) in col_w.iter().enumerate() {
        if c > 0 {
            sep_str.push_str("─┼─");
        }
        sep_str.push_str(&"─".repeat(w));
    }
    out.push(clamp_line(Line::from(Span::styled(sep_str, dim_style)), width));
    for row in &body_cells {
        out.extend(render_row(row));
    }
    out
}

fn render_blocks(blocks: &[Block], width: usize, list_depth: usize, base: Style, tight_parent: bool) -> Vec<Line<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let mut out: Vec<Line<'static>> = Vec::new();
    for (idx, block) in blocks.iter().enumerate() {
        let block_lines = match block {
            Block::Heading { level, inlines } => {
                let h_style = match level {
                    1 | 2 | 3 => base.fg(ACCENT).add_modifier(Modifier::BOLD),
                    _ => base.add_modifier(Modifier::BOLD),
                };
                let runs = expand_inlines(inlines, h_style);
                let mut lines = wrap_runs(&runs, width);
                if *level == 1 {
                    lines.push(Line::from(Span::styled("━".repeat(width), Style::new().fg(ACCENT))));
                } else if *level == 2 {
                    lines.push(Line::from(Span::styled("─".repeat(width), Style::new().fg(DIM))));
                }
                lines
            }
            Block::Paragraph { inlines } => {
                let runs = expand_inlines(inlines, base);
                wrap_runs(&runs, width)
            }
            Block::Code { lang, text } => render_code_block(lang, text, width, base),
            Block::Frontmatter { text } => render_code_block("yaml", text, width, Style::new().fg(DIM)),
            Block::Quote { blocks: inner } => {
                let prefix_style = Style::new().fg(ACCENT).add_modifier(Modifier::DIM);
                let quote_base = Style::new().fg(Color::Gray);
                let inner_w = width.saturating_sub(2);
                if inner_w == 0 {
                    vec![clamp_line(Line::from(Span::styled("▎", prefix_style)), width)]
                } else {
                    let rendered = render_blocks(inner, inner_w, list_depth, quote_base, false);
                    rendered
                        .into_iter()
                        .map(|mut line| {
                            let mut spans = Vec::with_capacity(line.spans.len() + 1);
                            spans.push(Span::styled("▎ ", prefix_style));
                            spans.append(&mut line.spans);
                            Line::from(spans)
                        })
                        .collect()
                }
            }
            Block::List { ordered, start, tight, items } => {
                const BULLETS: [char; 3] = ['•', '◦', '▪'];
                let start_num = start.unwrap_or(1);
                let max_num = start_num.saturating_add(items.len().saturating_sub(1) as u64);
                let num_w = max_num.to_string().len();
                let mut list_lines = Vec::new();
                for (item_idx, item) in items.iter().enumerate() {
                    if item_idx > 0 && !tight {
                        list_lines.push(Line::from(""));
                    }
                    let mut prefix_spans: Vec<Span<'static>> = Vec::new();
                    let marker = if *ordered {
                        let n = start_num + item_idx as u64;
                        format!("{n:>num_w$}. ")
                    } else {
                        format!("{} ", BULLETS[list_depth % BULLETS.len()])
                    };
                    let marker_w = marker.width();
                    prefix_spans.push(Span::styled(marker, Style::new().fg(ACCENT)));
                    let mut check_w = 0;
                    if let Some(checked) = item.checked {
                        check_w = 4;
                        if checked {
                            prefix_spans.push(Span::styled("[✓] ", Style::new().fg(Color::Green)));
                        } else {
                            prefix_spans.push(Span::styled("[ ] ", Style::new().fg(DIM)));
                        }
                    }
                    let pw = marker_w + check_w;
                    let item_base = if item.checked == Some(true) { Style::new().fg(DIM) } else { base };
                    if pw >= width {
                        list_lines.push(clamp_line(Line::from(prefix_spans), width));
                        continue;
                    }
                    let inner_w = width - pw;
                    let mut item_lines = render_blocks(&item.blocks, inner_w, list_depth + 1, item_base, *tight);
                    if item_lines.is_empty() {
                        item_lines.push(Line::from(""));
                    }
                    let pad = " ".repeat(pw);
                    for (li, mut line) in item_lines.into_iter().enumerate() {
                        let mut spans = Vec::new();
                        if li == 0 {
                            spans.extend(prefix_spans.clone());
                        } else {
                            spans.push(Span::raw(pad.clone()));
                        }
                        spans.append(&mut line.spans);
                        list_lines.push(clamp_line(Line::from(spans), width));
                    }
                }
                list_lines
            }
            Block::Rule => vec![Line::from(Span::styled("─".repeat(width), Style::new().fg(DIM)))],
            Block::Table { align, head, rows } => render_table(align, head, rows, width, base),
            Block::Html { text } => {
                let dim = Style::new().fg(DIM);
                let mut html_lines = Vec::new();
                for raw_line in text.split('\n') {
                    let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
                    for part in hard_wrap_str(line, width) {
                        html_lines.push(Line::from(Span::styled(part, dim)));
                    }
                }
                html_lines
            }
        };
        if block_lines.is_empty() {
            continue;
        }
        if idx > 0 && !out.is_empty() && !tight_parent {
            out.push(Line::from(""));
        }
        out.extend(block_lines);
    }
    out
}

/// Dessine un document Markdown à la largeur utile `width`.
pub fn render(blocks: &[Block], width: usize) -> Vec<Line<'static>> {
    render_blocks(blocks, width, 0, Style::new(), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixtures_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/markdown")
    }

    #[test]
    fn email_autolink_has_mailto() {
        let blocks = parse("<user@example.com>");
        assert_eq!(
            blocks,
            vec![Block::Paragraph {
                inlines: vec![Inline {
                    text: "user@example.com".into(),
                    link: Some("mailto:user@example.com".into()),
                    ..Inline::default()
                }],
            }]
        );
    }

    #[test]
    fn shared_fixtures_match_expected_and_width_invariant() {
        let dir = fixtures_dir();
        if !dir.is_dir() {
            return;
        }
        let mut cases: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("md"))
            .collect();
        cases.sort();
        assert!(cases.len() >= 14, "au moins 14 fixtures attendues, trouvé {}", cases.len());

        for md_path in cases {
            let json_path = md_path.with_extension("json");
            let src = std::fs::read_to_string(&md_path).unwrap();
            let blocks = parse(&src);
            let expected_str = std::fs::read_to_string(&json_path)
                .unwrap_or_else(|e| panic!("JSON attendu manquant pour {}: {e}", md_path.display()));
            let actual_val: serde_json::Value = serde_json::to_value(&blocks).unwrap();
            let expected_val: serde_json::Value = serde_json::from_str(&expected_str).unwrap();
            assert_eq!(actual_val, expected_val, "divergence sur {}", md_path.display());

            for w in [12, 20, 40, 80, 120] {
                let lines = render(&blocks, w);
                for (i, line) in lines.iter().enumerate() {
                    let lw = line.width();
                    assert!(
                        lw <= w,
                        "{} (W={w}) ligne {i} dépasse la largeur ({lw} > {w}) : {line:?}",
                        md_path.display()
                    );
                }
            }
        }
    }

    #[test]
    fn wrap_preserves_styles_and_splits_long_words() {
        let blocks = parse("Bonjour **monde** *italique* et unmotextremementlongquidepasse");
        let lines = render(&blocks, 16);
        assert!(lines.len() >= 3);
        for line in &lines {
            assert!(line.width() <= 16, "ligne trop large : {line:?}");
        }
        let has_bold = lines.iter().any(|l| l.spans.iter().any(|s| s.style.add_modifier.contains(Modifier::BOLD)));
        let has_italic = lines.iter().any(|l| l.spans.iter().any(|s| s.style.add_modifier.contains(Modifier::ITALIC)));
        assert!(has_bold);
        assert!(has_italic);
    }

    #[test]
    fn list_hanging_indent_and_checkboxes() {
        let blocks = parse("- [x] Première tâche assez longue pour passer sur deux lignes\n- [ ] Deuxième tâche");
        let lines = render(&blocks, 24);
        assert!(lines.len() >= 3);
        let first: String = lines[0].spans.iter().map(|s| s.content.as_ref()).collect();
        let second: String = lines[1].spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(first.starts_with("• [✓] "));
        assert!(second.starts_with("      "), "retrait suspendu attendu : {second:?}");
        for line in &lines {
            assert!(line.width() <= 24);
        }
    }

    #[test]
    fn nested_quote_prefixes() {
        let blocks = parse("> niveau un\n>\n> > niveau deux");
        let lines = render(&blocks, 30);
        let texts: Vec<String> = lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect();
        assert!(texts[0].starts_with("▎ niveau un"));
        assert!(texts.last().unwrap().starts_with("▎ ▎ niveau deux"));
    }

    #[test]
    fn table_cells_wrap_instead_of_truncating() {
        let blocks = parse("| Colonne très longue | Deuxième colonne | Troisième |\n|---|---:|:---:|\n| valeur très longue ici | 42 | centre |");
        for w in [6, 12, 20, 40] {
            let lines = render(&blocks, w);
            assert!(lines.len() >= 3);
            for line in &lines {
                assert!(line.width() <= w, "table W={w} dépasse : {line:?}");
            }
        }
        // Assez large : une ligne par rangée, comme avant.
        assert_eq!(render(&blocks, 80).len(), 3);

        // Étroit : le texte passe à la ligne dans sa colonne, sans « … » et sans rien perdre.
        let narrow = render(&blocks, 32);
        let texts: Vec<String> = narrow.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect();
        assert!(narrow.len() > 3, "retour à la ligne attendu : {texts:?}");
        assert!(texts.iter().all(|t| !t.contains('…')), "pas de troncature : {texts:?}");
        let first_col: Vec<String> = texts.iter().map(|t| t.split('│').next().unwrap_or("").trim().to_string()).collect();
        let sep = texts.iter().position(|t| t.contains('┼')).unwrap();
        assert_eq!(first_col[..sep].join(" "), "Colonne très longue");
        assert_eq!(first_col[sep + 1..].join(" "), "valeur très longue ici");
        for t in &texts {
            assert!(t.width() <= 32);
        }
        // Les séparateurs de colonnes restent alignés sur toutes les lignes.
        let bar = |t: &String| t.find(['│', '┼']).map(|i| t[..i].width());
        let first_bar = bar(&texts[0]);
        assert!(texts.iter().all(|t| bar(t) == first_bar), "colonnes désalignées : {texts:?}");
    }

    #[test]
    fn code_block_wrapping_and_tiny_widths() {
        let blocks = parse("```rust\nfn main() {\n\tprintln!(\"bonjour le monde\");\n}\n```");
        for w in [1, 2, 5, 14, 40] {
            let lines = render(&blocks, w);
            assert!(!lines.is_empty());
            for line in &lines {
                assert!(line.width() <= w, "code W={w} dépasse : {line:?}");
            }
        }
        let normal = render(&blocks, 40);
        assert!(normal[0].spans.iter().any(|s| s.content.contains("rust")));
        assert!(normal.iter().all(|l| l.width() == 40));
    }

    #[test]
    fn plain_text_tabs_and_wrapping() {
        let (lines, starts) = render_plain_indexed("\tabcdefghij\n\nfin", 8);
        let texts: Vec<String> = lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect();
        assert_eq!(texts, vec!["    abcd", "efghij", "", "fin"]);
        assert_eq!(starts, vec![0, 2, 3]);
    }
}
