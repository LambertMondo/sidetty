//! Dessin de l'interface : barre latérale (projets, git, graphe), onglets, terminaux, fenêtres.

pub mod branch_menu;
pub mod diff_view;
pub mod logo;
pub mod project_menu;

use std::collections::HashSet;
use std::ops::Range;
use std::time::Instant;

use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::agents::{self, AgentState, EntryKind, LogEntry};
use crate::app::{
    filter_branches, filter_entries, host_cursor_style, Action, Activity, App, Card, ContextEntry, Focus, GitTab, HelixButton,
    HelixDownload, HitMap, Modal,
    PaletteKind, PaneModeKind, RailHit, Section, Surface, SwitchChoice, Tab, TextInput, TextSelection, TextView, TreeRowKind,
    UpdateButton, WorktreeField,
};
use crate::config::PathLinks;
use crate::config::setup::{self, EditorChoiceKind, SetupAction, SetupState, Step};
use crate::files::{self, PreviewData};
use crate::files::editor;
use crate::files::search;
use crate::git::{self, Group, RefKind};
use crate::git::graph;
use crate::git::worktree::{self, ProjectRow};
use crate::i18n;
use crate::launch::nested::Choice as NestedChoice;
use crate::terminal::layout::Dir;
use crate::terminal::pane::PaneState;
use crate::text::highlight;
use crate::text::markdown;
use crate::ui::logo::Tone;
use crate::util;

pub(crate) const ACCENT: Color = Color::Cyan;
const DIM: Color = Color::DarkGray;
const LANE_COLORS: [Color; 7] = [Color::Blue, Color::Yellow, Color::Green, Color::Magenta, Color::Cyan, Color::Red, Color::LightBlue];

const PALETTE_SIZE: (u16, u16) = (78, 24);
const QUICK_OPEN_SIZE: (u16, u16) = (86, 26);
const PROJECT_SEARCH_SIZE: (u16, u16) = (96, 28);
const MESSAGE_SIZE: (u16, u16) = (76, 14);
const ADD_PROJECT_SIZE: (u16, u16) = (80, 6);
const NEW_WORKTREE_SIZE: (u16, u16) = (80, 19);
const OPEN_WORKTREE_SIZE: (u16, u16) = (80, 18);
const RENAME_TAB_SIZE: (u16, u16) = (80, 6);
const BRANCHES_SIZE: (u16, u16) = (74, 22);
const HELP_SIZE: (u16, u16) = (96, 49);
const INSTRUCTIONS_SIZE: (u16, u16) = (98, 34);

/// Symbole d'état d'un agent (indicateur animé quand actif, comme les onglets).
pub fn agent_state_symbol(state: AgentState) -> &'static str {
    const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    match state {
        AgentState::Running => {
            let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            SPINNER[(ms / 120) as usize % SPINNER.len()]
        }
        AgentState::Succeeded => "✓",
        AgentState::Failed => "✗",
        AgentState::Cancelled => "■",
        AgentState::Interrupted | AgentState::Stale => "?",
    }
}

fn agent_state_style(state: AgentState) -> Style {
    match state {
        AgentState::Running => Style::new().fg(ACCENT),
        AgentState::Succeeded => Style::new().fg(Color::Green),
        AgentState::Failed => Style::new().fg(Color::Red),
        AgentState::Cancelled => Style::new().fg(Color::Yellow),
        AgentState::Interrupted | AgentState::Stale => Style::new().fg(Color::Yellow),
    }
}

/// Cache de lignes rendues pour un onglet d'agent : ajout incrémental à largeur constante,
/// reconstruction complète seulement au changement de largeur, bascule `e`/`c`, `reset` ou élagage.
#[derive(Clone, Debug, Default)]
pub struct AgentRenderCache {
    pub lines: Vec<Line<'static>>,
    /// Indice de la première ligne rendue pour chaque entrée (même longueur que `entries`).
    pub entry_offsets: Vec<usize>,
    /// Indice de la première ligne de contenu pour chaque repère (`prompt`, `text`, `error`).
    pub landmark_offsets: Vec<usize>,
    pub width: usize,
    pub expanded: bool,
    pub compact: bool,
    pub state: Option<AgentState>,
    /// Nombre d'entrées rendues (permet de vérifier le rendu incrémental).
    pub rendered_entries: usize,
}

/// Renvoie le décalage du repère suivant (`forward == true`) ou précédent (`false`)
/// par rapport au défilement `current`, ou `None` s'il n'y en a pas dans cette direction.
pub fn jump_landmark(landmarks: &[usize], current: usize, forward: bool) -> Option<usize> {
    if forward {
        landmarks.iter().copied().find(|&pos| pos > current)
    } else {
        landmarks.iter().rev().copied().find(|&pos| pos < current)
    }
}

impl AgentRenderCache {
    pub fn clear(&mut self) {
        self.lines.clear();
        self.entry_offsets.clear();
        self.landmark_offsets.clear();
        self.width = 0;
        self.state = None;
    }

    /// Indice de l'entrée actuellement en haut de la zone pour un défilement donné.
    pub fn top_entry_at(&self, scroll: usize) -> usize {
        if self.entry_offsets.is_empty() {
            0
        } else {
            self.entry_offsets.partition_point(|&off| off <= scroll).saturating_sub(1)
        }
    }

    /// Ajoute une seule entrée au cache sans re-rendre les précédentes.
    pub fn append_entry(&mut self, entry: &LogEntry, state: AgentState) {
        if self.width == 0 {
            return;
        }
        let start = self.lines.len();
        self.entry_offsets.push(start);
        let has_prior = !self.lines.is_empty();
        render_agent_entry(entry, state, self.width, self.expanded, self.compact, has_prior, &mut self.lines);
        if entry.kind.is_landmark() && self.lines.len() > start {
            let blank = has_prior && matches!(entry.kind, EntryKind::Prompt | EntryKind::Thinking | EntryKind::Text | EntryKind::End);
            let content_start = if blank && start + 1 < self.lines.len() { start + 1 } else { start };
            self.landmark_offsets.push(content_start);
        }
        self.rendered_entries += 1;
    }

    /// Reconstruit l'ensemble du cache à la largeur, au repli et au mode compact demandés.
    pub fn rebuild(&mut self, entries: &[LogEntry], state: AgentState, width: usize, expanded: bool, compact: bool) {
        self.lines.clear();
        self.entry_offsets.clear();
        self.landmark_offsets.clear();
        self.width = width;
        self.expanded = expanded;
        self.compact = compact;
        self.state = Some(state);
        if width == 0 {
            return;
        }
        for entry in entries {
            self.append_entry(entry, state);
        }
    }

    /// Synchronise le cache avec la largeur, le repli, le mode compact et l'état courants ;
    /// conserve l'entrée en haut d'écran quand on n'est pas en mode suivi du bas.
    #[allow(clippy::too_many_arguments)]
    pub fn sync(
        &mut self,
        entries: &[LogEntry],
        state: AgentState,
        width: usize,
        expanded: bool,
        compact: bool,
        scroll: &mut usize,
        follow: bool,
        height: usize,
    ) {
        let has_end = entries.iter().any(|e| e.kind == EntryKind::End);
        let state_changed = has_end && self.state != Some(state);
        let need_rebuild = self.width != width
            || self.expanded != expanded
            || self.compact != compact
            || state_changed
            || self.entry_offsets.len() != entries.len();
        if !need_rebuild {
            self.state = Some(state);
            if follow {
                *scroll = self.lines.len().saturating_sub(height);
            }
            return;
        }
        let anchor = if !follow && !self.entry_offsets.is_empty() {
            Some(self.top_entry_at(*scroll))
        } else {
            None
        };
        self.rebuild(entries, state, width, expanded, compact);
        let max_scroll = self.lines.len().saturating_sub(height);
        if follow {
            *scroll = max_scroll;
        } else if let Some(entry_idx) = anchor {
            let target = self.entry_offsets.get(entry_idx).copied().unwrap_or(0);
            *scroll = target.min(max_scroll);
        } else {
            *scroll = (*scroll).min(max_scroll);
        }
    }
}

fn push_with_indent(
    first_prefix: Vec<Span<'static>>,
    first_w: usize,
    cont_prefix: &str,
    body_lines: Vec<Line<'static>>,
    width: usize,
    out: &mut Vec<Line<'static>>,
) {
    if width == 0 {
        return;
    }
    if body_lines.is_empty() {
        out.push(markdown::clamp_line(Line::from(first_prefix), width));
        return;
    }
    for (idx, mut line) in body_lines.into_iter().enumerate() {
        let mut spans = Vec::with_capacity(line.spans.len() + first_prefix.len());
        if idx == 0 {
            spans.extend(first_prefix.clone());
        } else if !cont_prefix.is_empty() && first_w < width {
            spans.push(Span::raw(cont_prefix.to_string()));
        }
        spans.append(&mut line.spans);
        out.push(markdown::clamp_line(Line::from(spans), width));
    }
}

/// Rend une seule entrée de journal d'agent à la largeur `width` (§3.1).
pub fn render_agent_entry(
    entry: &LogEntry,
    state: AgentState,
    width: usize,
    expanded: bool,
    compact: bool,
    has_prior: bool,
    out: &mut Vec<Line<'static>>,
) {
    if width == 0 {
        return;
    }
    if compact && entry.kind == EntryKind::Result {
        return;
    }
    if has_prior && matches!(entry.kind, EntryKind::Prompt | EntryKind::Thinking | EntryKind::Text | EntryKind::End) {
        out.push(Line::from(""));
    }
    match entry.kind {
        EntryKind::Prompt => {
            let header_style = Style::new().fg(ACCENT).add_modifier(Modifier::BOLD);
            let header = format!("▶ {}", i18n::tr("Consigne"));
            for line in markdown::wrap_runs(&[(header, header_style)], width) {
                out.push(markdown::clamp_line(line, width));
            }
            let src_lines: Vec<&str> = entry.text.split('\n').collect();
            let long = src_lines.len() > agents::PROMPT_COLLAPSE_LINES;
            let md_src = if long && !expanded {
                src_lines[..agents::PROMPT_COLLAPSE_LINES].join("\n")
            } else {
                entry.text.clone()
            };
            for line in markdown::render(&markdown::parse(&md_src), width) {
                out.push(markdown::clamp_line(line, width));
            }
            if long {
                let hint = if expanded {
                    i18n::tr("e : replier").to_string()
                } else {
                    let extra = (src_lines.len() - agents::PROMPT_COLLAPSE_LINES) as u64;
                    i18n::tr_n(
                        "… ({n} ligne de plus · e : tout afficher)",
                        "… ({n} lignes de plus · e : tout afficher)",
                        extra,
                        &[],
                    )
                };
                for line in markdown::wrap_runs(&[(hint, dim())], width) {
                    out.push(markdown::clamp_line(line, width));
                }
            }
        }
        EntryKind::Thinking => {
            let st = dim().add_modifier(Modifier::ITALIC);
            if entry.text.is_empty() {
                let label = format!("· {}", i18n::tr("réflexion"));
                for line in markdown::wrap_runs(&[(label, st)], width) {
                    out.push(markdown::clamp_line(line, width));
                }
            } else {
                let inner_w = width.saturating_sub(2).max(1);
                for (li, raw_line) in entry.text.split('\n').enumerate() {
                    if raw_line.is_empty() {
                        if li == 0 {
                            out.push(markdown::clamp_line(Line::from(Span::styled("·", st)), width));
                        } else {
                            out.push(Line::from(""));
                        }
                        continue;
                    }
                    let wrapped = markdown::wrap_runs(&[(raw_line.to_string(), st)], inner_w);
                    let first_pref = if li == 0 {
                        vec![Span::styled("· ", st)]
                    } else {
                        vec![Span::raw("  ")]
                    };
                    push_with_indent(first_pref, 2, "  ", wrapped, width, out);
                }
            }
        }
        EntryKind::Text => {
            for line in markdown::render(&markdown::parse(&entry.text), width) {
                out.push(markdown::clamp_line(line, width));
            }
        }
        EntryKind::Tool => {
            let tool_st = Style::new().fg(Color::Yellow);
            let tool_bold = tool_st.add_modifier(Modifier::BOLD);
            let inner_w = width.saturating_sub(2).max(1);
            let mut lines_iter = entry.text.split('\n');
            if let Some(first) = lines_iter.next() {
                let (name, summary) = match first.split_once(' ') {
                    Some((n, s)) => (n, Some(s)),
                    None => (first, None),
                };
                let mut runs = vec![(name.to_string(), tool_bold)];
                if let Some(s) = summary {
                    if !s.is_empty() {
                        runs.push((format!(" {s}"), tool_st));
                    }
                }
                let wrapped = markdown::wrap_runs(&runs, inner_w);
                push_with_indent(vec![Span::styled("⚙ ", tool_st)], 2, "  ", wrapped, width, out);
            }
            for task_line in lines_iter {
                let (icon_prefix, rest) = if let Some(r) = task_line.strip_prefix("✓ ") {
                    (Some(("✓ ", Style::new().fg(Color::Green))), r)
                } else if let Some(r) = task_line.strip_prefix("▸ ") {
                    (Some(("▸ ", Style::new().fg(ACCENT))), r)
                } else if let Some(r) = task_line.strip_prefix("○ ") {
                    (Some(("○ ", dim())), r)
                } else {
                    (None, task_line)
                };
                if let Some((sym, sym_st)) = icon_prefix {
                    let task_inner = width.saturating_sub(4).max(1);
                    let wrapped = markdown::wrap_runs(&[(rest.to_string(), Style::new())], task_inner);
                    push_with_indent(vec![Span::raw("  "), Span::styled(sym, sym_st)], 4, "    ", wrapped, width, out);
                } else {
                    let wrapped = markdown::wrap_runs(&[(rest.to_string(), dim())], inner_w);
                    push_with_indent(vec![Span::raw("  ")], 2, "  ", wrapped, width, out);
                }
            }
        }
        EntryKind::Result | EntryKind::Error => {
            let st = if entry.kind == EntryKind::Error {
                Style::new().fg(Color::Red)
            } else {
                Style::new().fg(Color::Gray)
            };
            let inner_w = width.saturating_sub(2).max(1);
            for (li, raw_line) in entry.text.split('\n').enumerate() {
                let plain_lines: Vec<Line<'static>> = markdown::render_plain(raw_line, inner_w)
                    .into_iter()
                    .map(|l| {
                        let s: String = l.spans.into_iter().map(|sp| sp.content.into_owned()).collect();
                        Line::from(Span::styled(s, st))
                    })
                    .collect();
                let first_pref = if li == 0 {
                    vec![Span::styled("↳ ", st)]
                } else {
                    vec![Span::raw("  ")]
                };
                push_with_indent(first_pref, 2, "  ", plain_lines, width, out);
            }
        }
        EntryKind::Plain => {
            for line in markdown::render_plain(&entry.text, width) {
                out.push(markdown::clamp_line(line, width));
            }
        }
        EntryKind::End => {
            let st = match state {
                AgentState::Succeeded => Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
                AgentState::Failed => Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
                _ => Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            };
            for line in markdown::wrap_runs(&[(entry.text.clone(), st)], width) {
                out.push(markdown::clamp_line(line, width));
            }
        }
    }
}

/// Fonction pure : rend une liste d'entrées de discussion d'agent à la largeur `width` (§3.2).
#[cfg(test)]
pub fn render_agent_entries(entries: &[LogEntry], state: AgentState, width: usize, expanded: bool, compact: bool) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for entry in entries {
        render_agent_entry(entry, state, width, expanded, compact, !out.is_empty(), &mut out);
    }
    out
}

/// Empreinte de ce dont dépendent les lignes d'un texte : si elle change, la sélection ne vaut plus.
fn stamp(parts: &impl std::hash::Hash) -> u64 {
    use std::hash::{DefaultHasher, Hasher};
    let mut hasher = DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

/// Dessine les lignes visibles d'un texte, puis la sélection par-dessus.
fn draw_text(f: &mut Frame, view: TextView, visible: Vec<Line>, selection: &mut Option<TextSelection>) {
    f.render_widget(Paragraph::new(visible.clone()), view.area);
    if let Some(range) = App::text_selection_for(selection, &view) {
        range.paint(f.buffer_mut(), view.area, view.top, &visible);
    }
}

fn dim() -> Style {
    Style::new().fg(DIM)
}

/// Tronque à `width` colonnes d'affichage (avec « … »).
fn fit(s: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if s.width() <= width {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if w + cw + 1 > width {
            break;
        }
        out.push(c);
        w += cw;
    }
    out.push('…');
    out
}

/// Tronque par le début à `width` colonnes d'affichage (avec « … »), utile pour les chemins.
fn fit_start(s: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if s.width() <= width {
        return s.to_string();
    }
    if width == 1 {
        return "…".to_string();
    }
    let mut rev: Vec<char> = Vec::new();
    let mut w = 0;
    for c in s.chars().rev() {
        let cw = c.width().unwrap_or(0);
        if w + cw + 1 > width {
            break;
        }
        rev.push(c);
        w += cw;
    }
    rev.reverse();
    let mut out = String::from("…");
    for c in rev {
        out.push(c);
    }
    out
}

/// Largeur totale du rail fin : 3 colonnes de contenu + 1 bordure droite │.
pub const RAIL_WIDTH: u16 = 4;

/// Mode d'affichage effectif de la barre latérale selon l'état et la largeur disponible (partie A).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SidebarMode {
    Expanded(u16),
    Rail,
    Hidden,
}

/// Calcule le mode et la largeur de la barre latérale sans modifier l'état mémorisé.
/// Au-delà de 60 colonnes : dépliée (sauf si repliée en rail) ; entre 30 et 60 : rail ; sous 30 : masquée.
pub fn sidebar_layout(total_width: u16, collapsed: bool, preferred_width: u16) -> SidebarMode {
    if total_width < 30 {
        SidebarMode::Hidden
    } else if collapsed || total_width <= 60 {
        SidebarMode::Rail
    } else {
        let width = preferred_width.clamp(24, 120).min(total_width.saturating_sub(30));
        SidebarMode::Expanded(width)
    }
}

/// Initiale en majuscule sur 1 colonne exactement ; tout caractère large (CJK, émoji) ou vide devient « · ».
pub fn project_initial(name: &str) -> char {
    let Some(ch) = name.trim().chars().next() else { return '·' };
    let upper = ch.to_uppercase().next().unwrap_or(ch);
    if !upper.is_whitespace() && !upper.is_control() && upper.width() == Some(1) { upper } else { '·' }
}

/// Nombre de modifications git sur 3 colonnes au plus (« ✓ », « ±7 », « ±42 », « 99+ »).
pub fn git_changes_badge(count: usize) -> String {
    if count == 0 {
        "✓".to_string()
    } else if count <= 99 {
        format!("±{count}")
    } else {
        "99+".to_string()
    }
}

/// Compteur d'agents du rail sur 2 colonnes (« ⚙3 », « ⚙+ » au-delà de 9).
pub fn rail_agents_badge(count: usize) -> String {
    if count <= 9 {
        format!("⚙{count}")
    } else {
        "⚙+".to_string()
    }
}

/// Plage contiguë de projets affichables dans le rail en gardant toujours le projet actif visible.
pub fn visible_project_range(total: usize, active: Option<usize>, max_rows: usize) -> Range<usize> {
    if total == 0 || max_rows == 0 {
        return 0..0;
    }
    if total <= max_rows {
        return 0..total;
    }
    if let Some(a) = active {
        if a < total && a >= max_rows {
            let start = a + 1 - max_rows;
            return start..(a + 1);
        }
    }
    0..max_rows
}

/// Données d'un projet pour la construction pure du contenu du rail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RailProject {
    pub index: usize,
    pub name: String,
    pub active: bool,
    pub activity: Activity,
    pub active_agents: usize,
}

/// Une ligne du rail (au plus 3 colonnes de large) et sa zone cliquable éventuelle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RailRow {
    pub line: Line<'static>,
    pub hit: Option<RailHit>,
}

/// Construit les lignes du rail fin (partie A) dans la hauteur donnée, chaque ligne tenant dans 3 colonnes.
#[allow(clippy::too_many_arguments)]
pub fn build_rail_rows(
    height: usize,
    projects: &[RailProject],
    active_agents_visible: usize,
    active_agents_running: usize,
    active_is_repo: bool,
    active_changes: usize,
    blink: bool,
    agent_pulse: bool,
) -> Vec<RailRow> {
    let mut rows = Vec::new();
    if height == 0 {
        return rows;
    }
    // 1. Bouton déplier.
    rows.push(RailRow {
        line: Line::from(Span::styled(" » ", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD))),
        hit: Some(RailHit::Expand),
    });

    let has_agents = active_agents_visible > 0;
    let has_git = active_is_repo;
    let has_bottom = has_agents || has_git;
    let bottom_rows = if has_bottom { 1 + has_agents as usize + has_git as usize } else { 0 };
    let max_projects = height.saturating_sub(1 + bottom_rows);

    // 2. Projets (coupés sans défilement, projet actif toujours visible).
    let active_pos = projects.iter().position(|p| p.active);
    let range = visible_project_range(projects.len(), active_pos, max_projects);
    for p in &projects[range] {
        let marker = if p.active {
            Span::styled("▸", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD))
        } else {
            Span::raw(" ")
        };
        let initial = project_initial(&p.name).to_string();
        let init_style = if p.active || p.active_agents > 0 {
            Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
        } else {
            Style::new()
        };
        let dot = match p.activity {
            Activity::Running => Span::styled(if blink { "●" } else { "○" }, Style::new().fg(Color::Blue)),
            Activity::Done => Span::styled("●", Style::new().fg(Color::Green)),
            Activity::Bell => Span::styled("●", Style::new().fg(Color::Yellow)),
            Activity::None => Span::raw(" "),
        };
        rows.push(RailRow {
            line: Line::from(vec![marker, Span::styled(initial, init_style), dot]),
            hit: Some(RailHit::Project(p.index)),
        });
    }

    // 3. Séparateur.
    if has_bottom && rows.len() < height {
        rows.push(RailRow {
            line: Line::from(Span::styled("───", dim())),
            hit: None,
        });
    }

    // 4. Agents du projet actif (si visibles).
    if has_agents && rows.len() < height {
        let count = if active_agents_running > 0 { active_agents_running } else { active_agents_visible };
        let badge = rail_agents_badge(count);
        let mut chars = badge.chars();
        let gear = chars.next().unwrap_or('⚙').to_string();
        let num: String = chars.collect();
        let gear_style = if active_agents_running > 0 {
            if agent_pulse {
                Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(ACCENT)
            }
        } else {
            dim()
        };
        let num_style = if active_agents_running > 0 {
            Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
        } else {
            dim()
        };
        rows.push(RailRow {
            line: Line::from(vec![Span::raw(" "), Span::styled(gear, gear_style), Span::styled(num, num_style)]),
            hit: Some(RailHit::Agents),
        });
    }

    // 5. Git du projet actif (si c'est un dépôt).
    if has_git && rows.len() < height {
        let badge = git_changes_badge(active_changes);
        let (text, style) = if active_changes == 0 {
            (format!(" {badge} "), dim())
        } else if badge.width() == 2 {
            (format!(" {badge}"), Style::new().fg(Color::Yellow))
        } else {
            (badge, Style::new().fg(Color::Yellow))
        };
        rows.push(RailRow {
            line: Line::from(Span::styled(text, style)),
            hit: Some(RailHit::Git),
        });
    }

    rows
}

/// Rectangles des cartes de la barre latérale dépliée selon l'ensemble des cartes repliées (partie B).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SidebarRects {
    pub projects: Rect,
    pub agents: Option<Rect>,
    pub git: Rect,
    pub graph: Option<Rect>,
}

pub fn auto_projects_height(count: usize) -> u16 {
    count.clamp(1, 8) as u16 + 2
}

pub fn max_projects_height(height: u16, agents_height: u16, collapsed: &HashSet<Card>) -> u16 {
    // Garder accessibles les en-têtes, les commandes Git et au moins un fichier.
    let git = if collapsed.contains(&Card::Git) { 1 } else { 8 };
    let graph = if collapsed.contains(&Card::Graph) { 1 } else { 3 };
    height.saturating_sub(agents_height).saturating_sub(git + graph).max(3)
}

/// Répartit la hauteur de la barre latérale entre Projets, Agents, Git et Graphe.
/// Une carte repliée n'occupe qu'une ligne ; la hauteur libérée va à Git s'il est déplié,
/// sinon au Graphe ; si les deux sont repliés, l'espace restant reste vide en bas.
pub fn sidebar_card_rects(
    area: Rect,
    projects_count: usize,
    visible_agents_count: usize,
    projects_height: Option<u16>,
    graph_height: Option<u16>,
    collapsed: &HashSet<Card>,
) -> SidebarRects {
    let mut y = area.y;
    let bottom = area.bottom();

    let agents_h = if visible_agents_count == 0 {
        0
    } else if collapsed.contains(&Card::Agents) {
        1
    } else {
        visible_agents_count.min(agents::MAX_PANEL_ROWS) as u16 + 2
    };
    let proj_wanted = if collapsed.contains(&Card::Projects) {
        1
    } else {
        let max = max_projects_height(area.height, agents_h, collapsed);
        projects_height.unwrap_or_else(|| auto_projects_height(projects_count)).clamp(3, max)
    };
    let projects_h = proj_wanted.min(bottom.saturating_sub(y));
    let projects = Rect::new(area.x, y, area.width, projects_h);
    y += projects_h;

    let agents_h = agents_h.min(bottom.saturating_sub(y));
    let agents = (agents_h > 0).then(|| Rect::new(area.x, y, area.width, agents_h));
    y += agents_h;

    let rest = bottom.saturating_sub(y);
    let git_col = collapsed.contains(&Card::Git);
    let graph_col = collapsed.contains(&Card::Graph);

    let (git_h, graph_h) = match (git_col, graph_col) {
        (false, false) => {
            if rest >= 7 {
                let default_graph = ((rest as u32 * 2 / 5) as u16).max(5);
                let max_graph = rest.saturating_sub(8).max(3);
                let gh = graph_height.unwrap_or(default_graph).clamp(3, max_graph);
                let gh = gh.min(rest.saturating_sub(4));
                (rest - gh, gh)
            } else {
                (rest, 0)
            }
        }
        (false, true) => {
            if rest >= 2 {
                (rest - 1, 1)
            } else {
                (rest, 0)
            }
        }
        (true, false) => {
            let gh_start = 1u16.min(rest);
            let rem = rest.saturating_sub(gh_start);
            (gh_start, rem)
        }
        (true, true) => {
            let gh_start = 1u16.min(rest);
            let graph_1 = 1u16.min(rest.saturating_sub(gh_start));
            (gh_start, graph_1)
        }
    };

    let git = Rect::new(area.x, y, area.width, git_h);
    y += git_h;
    let graph = if graph_h > 0 {
        Some(Rect::new(area.x, y, area.width, graph_h))
    } else {
        None
    };

    SidebarRects { projects, agents, git, graph }
}

/// Dessine une carte repliée sur une seule ligne de bordure haute avec titre à gauche et actions à droite.
fn render_collapsed_card(f: &mut Frame, area: Rect, left: Vec<Span<'static>>, right: Vec<Span<'static>>) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let buf = f.buffer_mut();
    buf.set_string(area.x, area.y, "─".repeat(area.width as usize), dim());
    let right_w: u16 = right.iter().map(|s| s.content.width() as u16).sum();
    let mut right_start = area.right().saturating_sub(1);
    if right_w > 0 && area.width > right_w + 1 {
        right_start = area.right().saturating_sub(1 + right_w);
        let mut rx = right_start;
        for span in &right {
            let w = span.content.width() as u16;
            buf.set_string(rx, area.y, span.content.as_ref(), span.style);
            rx += w;
        }
    }
    let left_start = area.x.saturating_add(1);
    let budget = right_start.saturating_sub(left_start) as usize;
    if budget == 0 {
        return;
    }
    let mut x = left_start;
    let mut used = 0usize;
    for span in left {
        let rem = budget.saturating_sub(used);
        if rem == 0 {
            break;
        }
        let text = fit(&span.content, rem);
        let tw = text.width();
        buf.set_string(x, area.y, &text, span.style);
        x += tw as u16;
        used += tw;
    }
}

/// Découpe l'espace disponible (zone principale + aperçu) en `(zone_principale, bordure, aperçu)`.
/// En dessous de 61 colonnes, l'aperçu occupe toute la largeur disponible.
pub fn split_main_viewer(area: Rect, has_viewer: bool, preferred: Option<u16>) -> (Option<Rect>, Option<Rect>, Option<Rect>) {
    if !has_viewer {
        return (Some(area), None, None);
    }
    if area.width < 61 {
        return (None, None, Some(area));
    }
    let default_w = ((area.width as u32 * 45) / 100) as u16;
    let max_viewer = area.width.saturating_sub(31).max(30);
    let viewer_w = preferred.unwrap_or(default_w).clamp(30, max_viewer);
    let main_w = area.width.saturating_sub(viewer_w + 1);
    let main = Rect::new(area.x, area.y, main_w, area.height);
    let border = Rect::new(area.x + main_w, area.y, 1, area.height);
    let viewer = Rect::new(area.x + main_w + 1, area.y, viewer_w, area.height);
    (Some(main), Some(border), Some(viewer))
}

/// Construit la rangée d'onglets de la carte Git et les plages horizontales cliquables `(onglet, x_rel, largeur)`.
pub fn git_tab_row(active: GitTab, width: usize) -> (Line<'static>, Vec<(GitTab, u16, u16)>) {
    if width == 0 {
        return (Line::from(""), Vec::new());
    }
    let active_style = Style::new().fg(ACCENT).add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    let sep = " · ";
    let full = [
        (GitTab::Changes, i18n::tr("Modifications")),
        (GitTab::Files, i18n::tr("Fichiers")),
        (GitTab::Markdown, "Markdown"),
    ];
    let short = [
        (GitTab::Changes, i18n::tr("Modifs")),
        (GitTab::Files, i18n::tr("Fichiers")),
        (GitTab::Markdown, "MD"),
    ];
    let total_w = |items: &[(GitTab, &str); 3]| -> usize { items.iter().map(|(_, l)| l.width()).sum::<usize>() + sep.width() * 2 };
    let chosen = if total_w(&full) <= width {
        Some(full)
    } else if total_w(&short) <= width {
        Some(short)
    } else {
        None
    };
    if let Some(items) = chosen {
        let mut spans = Vec::new();
        let mut hits = Vec::new();
        let mut x = 0u16;
        for (i, (tab, label)) in items.iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled(sep, dim()));
                x += sep.width() as u16;
            }
            let w = label.width() as u16;
            let st = if *tab == active { active_style } else { dim() };
            spans.push(Span::styled((*label).to_string(), st));
            hits.push((*tab, x, w));
            x += w;
        }
        return (Line::from(spans), hits);
    }
    // Dernier repli sur les largeurs très étroites : seul l'onglet actif entre ‹ ›.
    let label = match active {
        GitTab::Changes => i18n::tr("Modifs"),
        GitTab::Files => i18n::tr("Fichiers"),
        GitTab::Markdown => "MD",
    };
    let text = fit(&format!("‹ {label} ›"), width);
    let w = text.width() as u16;
    (Line::from(Span::styled(text, active_style)), vec![(active, 0, w)])
}

fn change_code_style(group: Group, code: char) -> Style {
    match (group, code) {
        (Group::Conflict, _) | (_, 'D') => Style::new().fg(Color::Red),
        (_, 'A') | (_, 'U') => Style::new().fg(Color::Green),
        (_, 'R') | (_, 'C') => Style::new().fg(Color::Blue),
        _ => Style::new().fg(Color::Yellow),
    }
}

/// Mégaoctets arrondis, pour la progression d'un téléchargement.
fn megabytes(bytes: u64) -> String {
    ((bytes + 500_000) / 1_000_000).to_string()
}

/// Fenêtre de téléchargement de Helix : texte, barre de progression et étape, puis boutons
/// (masquer, annuler ; réessayer, fermer après une erreur).
fn render_helix_download(f: &mut Frame, area: Rect, dl: Option<&HelixDownload>, hit: &mut HitMap) {
    let Some(dl) = dl else { return };
    let rect = centered(area, 66, 10);
    hit.modal_rect = Some(rect);
    f.render_widget(Clear, rect);
    let b = block(i18n::tr("Installation de Helix"), true);
    let inner = b.inner(rect);
    f.render_widget(b, rect);
    if inner.height < 3 || inner.width < 20 {
        return;
    }
    let mut lines: Vec<Line> = Vec::new();
    let buttons: [(HelixButton, &str, &str); 2] = if let Some(error) = &dl.error {
        lines.push(Line::from(Span::styled(error.clone(), Style::new().fg(Color::Red))));
        [(HelixButton::Retry, i18n::tr("Entrée"), i18n::tr("réessayer")), (HelixButton::Close, i18n::tr("Échap"), i18n::tr("fermer"))]
    } else {
        let size = editor::HELIX_DOWNLOAD_MB.to_string();
        lines.push(Line::from(if dl.missing {
            i18n::trf("Aucun éditeur trouvé : sidetty télécharge Helix ({size} Mo)…", &[("size", &size)])
        } else {
            i18n::trf("sidetty télécharge Helix ({size} Mo)…", &[("size", &size)])
        }));
        lines.push(Line::from(Span::styled(
            if dl.opens_file {
                i18n::tr("Le fichier s'ouvrira dans Helix dès qu'il sera prêt.")
            } else {
                i18n::tr("Ensuite, les fichiers s'ouvriront dans Helix.")
            },
            dim(),
        )));
        lines.push(Line::from(""));
        let (ratio, amount, step) = match dl.progress {
            editor::HelixProgress::Download { done, total } => (
                if total == 0 { 0.0 } else { done as f64 / total as f64 },
                i18n::trf("{done} / {total} Mo", &[("done", &megabytes(done)), ("total", &megabytes(total))]),
                i18n::tr("Téléchargement depuis le site officiel de Helix…"),
            ),
            editor::HelixProgress::Verify => (1.0, String::new(), i18n::tr("Vérification de l'archive…")),
            editor::HelixProgress::Install => (1.0, String::new(), i18n::tr("Installation…")),
        };
        let bar_w = (inner.width as usize).saturating_sub(amount.chars().count() + 1).min(48);
        let filled = ((ratio.clamp(0.0, 1.0) * bar_w as f64).round() as usize).min(bar_w);
        lines.push(Line::from(vec![
            Span::styled("█".repeat(filled), Style::new().fg(ACCENT)),
            Span::styled("░".repeat(bar_w - filled), dim()),
            Span::raw(format!(" {amount}")),
        ]));
        lines.push(Line::from(Span::styled(step, dim())));
        [(HelixButton::Hide, i18n::tr("Échap"), i18n::tr("masquer")), (HelixButton::Cancel, i18n::tr("a"), i18n::tr("annuler"))]
    };
    let text_area = Rect::new(inner.x, inner.y, inner.width, inner.height.saturating_sub(2));
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), text_area);
    // Boutons sur la dernière ligne : touche en badge, puis libellé.
    let y = inner.y + inner.height - 1;
    let mut x = inner.x;
    for (i, (button, key, label)) in buttons.into_iter().enumerate() {
        let badge = format!(" {key} ");
        let text = format!(" {label}");
        let w = (badge.chars().count() + text.chars().count()) as u16;
        if x + w > inner.x + inner.width {
            break;
        }
        let badge_style = if i == 0 {
            Style::new().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(Color::Black).bg(Color::Gray).add_modifier(Modifier::BOLD)
        };
        f.buffer_mut().set_string(x, y, &badge, badge_style);
        f.buffer_mut().set_string(x + badge.chars().count() as u16, y, &text, Style::new());
        hit.helix_buttons.push((button, Rect::new(x, y, w, 1)));
        x += w + 4;
    }
}

impl App {
    /// Bulle « nouvelle version » en bas à droite : texte, puis boutons (installer quand la
    /// commande est connue, nouveautés, ignorer) et × pour la fermer jusqu'au prochain lancement.
    fn render_update_popup(&mut self, f: &mut Frame, area: Rect) {
        let Some(release) = self.update.release.clone() else { return };
        let text = i18n::trf(
            "sidetty {version} est disponible (version actuelle : {current}).",
            &[("version", &release.version), ("current", env!("CARGO_PKG_VERSION"))],
        );
        let mut buttons: Vec<(UpdateButton, &str)> = Vec::new();
        if self.update_install_command().is_some() {
            buttons.push((UpdateButton::Install, i18n::tr("Installer")));
        }
        buttons.push((UpdateButton::Notes, i18n::tr("Nouveautés")));
        buttons.push((UpdateButton::Skip, i18n::tr("Ignorer cette version")));
        let buttons_w: usize = buttons.iter().map(|(_, l)| l.width() + 2).sum::<usize>() + 2 * (buttons.len() - 1);
        let width = (text.width().max(buttons_w) + 4) as u16;
        if area.width < 30 || area.height < 8 {
            return;
        }
        let width = width.min(area.width - 2);
        let inner_w = width.saturating_sub(4) as usize;
        // Retour à la ligne par mots : une ligne de marge dès que le texte ne tient pas sur une.
        let text_lines = if text.width() <= inner_w { 1 } else { text.width().div_ceil(inner_w.max(1)) as u16 + 1 };
        let height = text_lines + 4;
        let rect = Rect::new(area.right() - width - 1, area.bottom().saturating_sub(height + 1), width, height);
        self.hit.update_rect = Some(rect);
        f.render_widget(Clear, rect);
        let b = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(ACCENT))
            .title(Span::styled(format!(" {} ", i18n::tr("Mise à jour")), Style::new().add_modifier(Modifier::BOLD)))
            .title(Line::from(Span::styled(" × ", Style::new().add_modifier(Modifier::BOLD))).right_aligned());
        let inner = b.inner(rect);
        f.render_widget(b, rect);
        self.hit.update_buttons.push((UpdateButton::Close, Rect::new(rect.right() - 4, rect.y, 3, 1)));
        let text_area = Rect::new(inner.x + 1, inner.y, inner.width.saturating_sub(2), text_lines);
        f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), text_area);
        let y = inner.y + text_lines + 1;
        let mut x = inner.x + 1;
        for (i, (button, label)) in buttons.into_iter().enumerate() {
            let label = format!(" {label} ");
            let w = label.width() as u16;
            if x + w > inner.right() {
                break;
            }
            let style = if i == 0 {
                Style::new().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(Color::Black).bg(Color::Gray)
            };
            f.buffer_mut().set_string(x, y, &label, style);
            self.hit.update_buttons.push((button, Rect::new(x, y, w, 1)));
            x += w + 2;
        }
    }
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width.saturating_sub(2));
    let h = height.min(area.height.saturating_sub(2));
    Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 3, w, h)
}

fn block(title: &str, focused: bool) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(if focused { ACCENT } else { Color::Indexed(8) }))
        .title(Span::styled(
            format!(" {title} "),
            Style::new().fg(if focused { ACCENT } else { Color::Reset }).add_modifier(Modifier::BOLD),
        ))
}

/// Une ligne de liste : texte à gauche, texte à droite, surlignage éventuel.
fn list_line(left: Vec<Span<'static>>, right: Vec<Span<'static>>, width: usize, selected: bool) -> Line<'static> {
    let right_w: usize = right.iter().map(|s| s.content.width()).sum();
    let mut spans = Vec::new();
    let mut used = 0;
    let budget = width.saturating_sub(right_w + 1);
    for span in left {
        let remaining = budget.saturating_sub(used);
        if remaining == 0 {
            break;
        }
        let text = fit(&span.content, remaining);
        used += text.width();
        spans.push(Span::styled(text, span.style));
    }
    if right_w > 0 && width > right_w {
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used + right_w))));
        spans.extend(right);
    }
    let line = Line::from(spans);
    if selected { line.style(Style::new().add_modifier(Modifier::REVERSED)) } else { line }
}

impl App {
    pub fn render(&mut self, f: &mut Frame) {
        let area = f.area();
        self.hit = HitMap::default();
        self.wanted_cursor_style = host_cursor_style(None);
        let [body, status] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
        let workspace = match sidebar_layout(body.width, self.sidebar_collapsed, self.sidebar_width) {
            SidebarMode::Expanded(width) => {
                let [side, rest] = Layout::horizontal([Constraint::Length(width), Constraint::Min(20)]).areas(body);
                self.hit.sidebar_area = side;
                // Bordure droite de la barre latérale : se déplace à la souris (uniquement en mode déplié).
                self.hit.sidebar_border = Some(Rect::new(side.right().saturating_sub(1), side.y, 1, side.height));
                self.render_sidebar(f, side);
                rest
            }
            SidebarMode::Rail => {
                if self.focus == Focus::Sidebar {
                    self.focus = Focus::Main;
                }
                let [side, rest] = Layout::horizontal([Constraint::Length(RAIL_WIDTH), Constraint::Min(20)]).areas(body);
                self.hit.sidebar_area = side;
                self.hit.sidebar_border = None;
                self.render_rail(f, side);
                rest
            }
            SidebarMode::Hidden => {
                if self.focus == Focus::Sidebar {
                    self.focus = Focus::Main;
                }
                body
            }
        };
        self.hit.workspace_area = workspace;
        let has_viewer = self.project().is_some_and(|p| p.viewer.is_some());
        let (main_rect, border_rect, viewer_rect) = split_main_viewer(workspace, has_viewer, self.viewer_width);
        if let Some(main) = main_rect {
            self.render_main(f, main);
        }
        if let Some(border) = border_rect {
            let border_style = if self.focus == Focus::Viewer { Style::new().fg(ACCENT) } else { dim() };
            let buf = f.buffer_mut();
            for y in border.y..border.bottom() {
                buf[(border.x, y)].set_symbol("│").set_style(border_style);
            }
            self.hit.viewer_border = Some(border);
        }
        if let Some(viewer) = viewer_rect {
            self.render_viewer(f, viewer);
        }
        self.render_status(f, status);
        if self.update.popup {
            self.render_update_popup(f, body);
        }
        self.render_modal(f, area);
        if let Some(theme) = &self.theme {
            theme.apply(f.buffer_mut());
        }
    }

    // ------------------------------------------------------------------ //
    // Zone principale : onglets et terminaux
    // ------------------------------------------------------------------ //

    fn render_main(&mut self, f: &mut Frame, area: Rect) {
        let [tabs_row, content] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(area);
        self.hit.main_area = content;

        // Boutons à droite de la barre d'onglets, puis réduire / maximiser en fenêtre borderless.
        // Diviser à droite / en bas : Alt+Maj+D / E, rappelés dans la barre d'état.
        let mut buttons: Vec<(&str, Action)> = vec![
            (i18n::tr("⌕ rechercher"), Action::SearchProject),
            (i18n::tr("☰ commandes"), Action::OpenPalette),
        ];
        if util::is_window_mode() {
            buttons.push(("─", Action::WindowMinimize));
            buttons.push((if self.window_maximized { "❐" } else { "□" }, Action::WindowMaximize));
        }
        // Barre étroite : les boutons ne gardent que leur icône.
        let full: u16 = buttons.iter().map(|(label, _)| label.width() as u16 + 3).sum();
        let compact = full + 16 > tabs_row.width;
        let mut right = tabs_row.right();
        for (label, action) in buttons.into_iter().rev() {
            let label = if compact { label.split_whitespace().next().unwrap_or(label) } else { label };
            let text = format!(" {label} ");
            let w = text.width() as u16;
            if right < tabs_row.x + w + 16 {
                break;
            }
            right -= w;
            f.buffer_mut().set_string(right, tabs_row.y, &text, Style::new().fg(ACCENT).bg(Color::Indexed(236)));
            self.hit.buttons.push((action, Rect::new(right, tabs_row.y, w, 1)));
            right = right.saturating_sub(1);
        }

        let Some(index) = self.active else {
            let logo_area = Rect::new(content.x, content.y, content.width, content.height.saturating_sub(4));
            let drawn = logo::draw(f.buffer_mut(), logo_area, Tone::Vivid, false);
            let y = drawn.map(|r| r.bottom() + 1).unwrap_or(content.y + 1);
            let text = vec![
                Line::from(Span::styled(i18n::tr("Le terminal au centre, git à côté."), Style::new().add_modifier(Modifier::BOLD))),
                Line::from(Span::styled(i18n::tr("Alt+Maj+O : ajouter un projet  ·  Ctrl+Espace ou Alt+Maj+X : commandes"), dim())),
            ];
            f.render_widget(Paragraph::new(text).centered(), Rect::new(content.x, y, content.width, 2.min(content.bottom().saturating_sub(y))));
            return;
        };

        // Barre d'onglets.
        let mut x = tabs_row.x;
        let project = &self.projects[index];
        let buf = f.buffer_mut();
        for (i, tab) in project.tabs.iter().enumerate() {
            // Contenu : numéro, état (○ repos ou ✓ terminé, ● programme lancé, ⠋ au travail), nom, croix.
            let (state, done, name) = match tab {
                Tab::Term { active, root, zoomed, done, name: custom_name } => {
                    let pane = self.panes.get(active);
                    let state = pane.map(|p| p.state()).unwrap_or(PaneState::Idle);
                    let raw = match custom_name.as_deref() {
                        Some(n) if !n.is_empty() => n.to_string(),
                        _ => pane.map(|p| p.display_title()).unwrap_or_default(),
                    };
                    let mut name = fit(&raw, 22);
                    let count = root.panes().len();
                    if count > 1 {
                        name = format!("{name} ⊞{count}{}", if *zoomed { " ⛶" } else { "" });
                    }
                    (Some(state), *done, name)
                }
                Tab::Doc { title, .. } => (None, false, fit(title, 28)),
                Tab::Agent { agent, .. } => (None, false, fit(&format!("◆ {}", agent.name), 28)),
            };
            let is_active = i == project.active_tab;
            let base = if is_active {
                Style::new().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(Color::Gray).bg(Color::Indexed(236))
            };
            let (symbol, state_style) = match state {
                Some(PaneState::Idle) if done => ("✓", if is_active { base } else { base.fg(Color::Green) }),
                Some(s) => (
                    s.symbol(),
                    match s {
                        _ if is_active => base,
                        PaneState::Idle => base.fg(Color::DarkGray),
                        _ => base.fg(Color::Green),
                    },
                ),
                None => ("", base),
            };
            let mut parts: Vec<(String, Style)> = vec![(format!(" {} ", i + 1), base)];
            if state.is_some() {
                parts.push((format!("{symbol} "), state_style));
            }
            parts.push((format!("{name} "), base));
            let close = (" × ".to_string(), if is_active { base } else { base.fg(Color::DarkGray) });
            let width: u16 = parts.iter().chain(std::iter::once(&close)).map(|(t, _)| t.width() as u16).sum();
            if x + width > right {
                break;
            }
            let start = x;
            for (text, style) in &parts {
                buf.set_string(x, tabs_row.y, text, *style);
                x += text.width() as u16;
            }
            buf.set_string(x, tabs_row.y, &close.0, close.1);
            self.hit.tab_close.push((i, Rect::new(x, tabs_row.y, 3, 1)));
            self.hit.tabs.push((i, Rect::new(start, tabs_row.y, x - start, 1)));
            x += 3 + 1;
        }
        if x + 3 <= right {
            buf.set_string(x, tabs_row.y, " + ", Style::new().fg(ACCENT));
            self.hit.new_tab = Some(Rect::new(x, tabs_row.y, 3, 1));
        }

        let active_tab = self.projects[index].active_tab;
        if matches!(self.projects[index].tabs.get(active_tab), Some(Tab::Agent { .. })) {
            let [head, text] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(content);
            if let Some(Tab::Agent { key, agent, entries, cache, prompts_expanded, compact, scroll, follow, tailer, .. }) =
                self.projects[index].tabs.get_mut(active_tab)
            {
                let now = util::now_secs();
                let mut meta_parts = Vec::new();
                if !agent.tool.is_empty() {
                    if let Some(ref kind) = agent.agent_type {
                        meta_parts.push(format!("{} ({kind})", agent.tool));
                    } else {
                        meta_parts.push(agent.tool.clone());
                    }
                }
                if let Some(model) = agent.model.as_deref().or(tailer.detected_model.as_deref()) {
                    meta_parts.push(model.to_string());
                }
                meta_parts.push(agents::state_label(agent, now));
                meta_parts.push(agents::format_duration(agent.duration_secs(now)));
                if *compact {
                    meta_parts.push(i18n::tr("compact").to_string());
                }
                let info = meta_parts.join(" · ");
                if head.width > 1 {
                    let max_w = (head.width as usize).saturating_sub(1);
                    f.buffer_mut().set_stringn(head.x + 1, head.y, fit(&info, max_w), max_w, dim());
                }
                let width = text.width as usize;
                let height = text.height as usize;
                cache.sync(entries, agent.state, width, *prompts_expanded, *compact, scroll, *follow, height);
                let effective_scroll = if *follow {
                    cache.lines.len().saturating_sub(height)
                } else {
                    (*scroll).min(cache.lines.len().saturating_sub(height))
                };
                let visible: Vec<Line> = cache.lines.iter().skip(effective_scroll).take(height).cloned().collect();
                let stamp = stamp(&(index, key.as_str(), width, *prompts_expanded, *compact));
                let view = TextView { surface: Surface::AgentLog, area: text, top: effective_scroll, stamp };
                draw_text(f, view, visible, &mut self.text_selection);
                self.hit.text_views.push(view);
            }
            self.hit.agent_log_area = Some(text);
            return;
        }

        // Diff : lignes recalculées selon la largeur (une colonne, ou côte à côte s'il y a la place).
        let dark = self.theme.as_ref().map_or(true, |t| t.is_dark());
        let want_split = self.diff_split;
        let active_tab = self.projects[index].active_tab;
        if let Some(Tab::Doc { lines, scroll, diff: Some(doc), .. }) = self.projects[index].tabs.get_mut(active_tab) {
            if let Some(fresh) = doc.layout(content.width, want_split, dark) {
                *lines = fresh;
                *scroll = (*scroll).min(lines.len().saturating_sub(1));
            }
        }

        let project = &self.projects[index];
        match project.tabs.get(project.active_tab) {
            None => {
                let logo_area = Rect::new(content.x, content.y, content.width, content.height.saturating_sub(4));
                let drawn = logo::draw(f.buffer_mut(), logo_area, Tone::Vivid, false);
                let y = drawn.map(|r| r.bottom() + 1).unwrap_or(content.y + 1);
                let text = vec![
                    Line::from(i18n::trf("Aucun terminal ouvert dans {name}", &[("name", &project.name)])),
                    Line::from(Span::styled(i18n::tr("Entrée ou Alt+Maj+T : nouveau terminal"), dim())),
                ];
                f.render_widget(Paragraph::new(text).centered(), Rect::new(content.x, y, content.width, 2.min(content.bottom().saturating_sub(y))));
                // Boutons : rouvrir un terminal, ou quitter sidetty (sa fenêtre peut être un onglet
                // parmi d'autres du terminal hôte, qu'on ne veut pas fermer pour autant).
                let by = y + 3;
                if by < content.bottom() {
                    let buttons = [
                        (Action::NewTab, format!(" {} ", i18n::tr("Nouveau terminal (Entrée)")), Style::new().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD)),
                        (Action::Quit, format!(" {} ", i18n::tr("Quitter sidetty (Alt+Maj+Q)")), Style::new().fg(Color::Black).bg(Color::Gray).add_modifier(Modifier::BOLD)),
                    ];
                    let gap = 3u16;
                    let total: u16 = buttons.iter().map(|(_, l, _)| l.width() as u16).sum::<u16>() + gap;
                    let mut x = content.x + content.width.saturating_sub(total) / 2;
                    for (action, label, style) in buttons {
                        let w = (label.width() as u16).min(content.right().saturating_sub(x));
                        if w == 0 {
                            break;
                        }
                        f.buffer_mut().set_stringn(x, by, &label, w as usize, style);
                        self.hit.buttons.push((action, Rect::new(x, by, w, 1)));
                        x += w + gap;
                    }
                }
            }
            Some(Tab::Doc { key, subtitle, lines, scroll, loading, diff, .. }) => {
                let [head, text] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(content);
                let mut info = if *loading { i18n::trf("{subtitle}  (chargement…)", &[("subtitle", subtitle)]) } else { subtitle.clone() };
                // Boutons à droite : bloc précédent, suivant, côte à côte ou une colonne.
                let mut buttons: Vec<(Action, String)> = Vec::new();
                if let Some(doc) = diff.as_ref().filter(|_| !*loading) {
                    if want_split && !doc.side_by_side {
                        info = format!("{info}  · {}", i18n::tr("trop étroit pour deux colonnes"));
                    }
                    if !doc.starts.is_empty() {
                        buttons.push((Action::DiffPrev, format!(" {} ", i18n::tr("◂ précédent (p)"))));
                        buttons.push((Action::DiffNext, format!(" {} ", i18n::tr("suivant (n) ▸"))));
                    }
                    let toggle = if want_split { i18n::tr("▤ une colonne (v)") } else { i18n::tr("◫ côte à côte (v)") };
                    buttons.push((Action::DiffToggleSplit, format!(" {toggle} ")));
                }
                let buttons_w: usize = buttons.iter().map(|(_, l)| l.width() + 1).sum();
                let buttons_w = if buttons_w + 20 <= head.width as usize { buttons_w } else { 0 };
                if head.width > 1 {
                    let max_w = (head.width as usize).saturating_sub(1 + buttons_w);
                    f.buffer_mut().set_stringn(head.x + 1, head.y, fit(&info, max_w), max_w, dim());
                }
                if buttons_w > 0 {
                    let mut x = head.right() - buttons_w as u16;
                    for (action, label) in buttons {
                        let w = label.width() as u16;
                        f.buffer_mut().set_string(x, head.y, &label, Style::new().fg(ACCENT));
                        self.hit.buttons.push((action, Rect::new(x, head.y, w, 1)));
                        x += w + 1;
                    }
                }
                let visible: Vec<Line> = lines.iter().skip(*scroll).take(text.height as usize).cloned().collect();
                let stamp = stamp(&(index, key.as_str(), text.width, lines.len(), want_split));
                let view = TextView { surface: Surface::Doc, area: text, top: *scroll, stamp };
                draw_text(f, view, visible, &mut self.text_selection);
                self.hit.text_views.push(view);
                self.hit.doc_area = Some(text);
            }
            Some(Tab::Agent { .. }) => unreachable!(),
            Some(Tab::Term { root, active, zoomed, .. }) => {
                let active = *active;
                let mut panes = Vec::new();
                let mut seps = Vec::new();
                if *zoomed {
                    panes.push((active, content));
                } else {
                    root.layout(content, &mut panes, &mut seps);
                }
                self.hit.split_area = content;
                let multiple = panes.len() > 1;
                let in_pane_mode = matches!(self.modal, Modal::PaneMode { .. });
                let focused_main = self.focus == Focus::Main && matches!(self.modal, Modal::None);
                let mut cursor = None;
                let mut cursor_style = None;
                let mut active_rect: Option<Rect> = None;
                for (id, rect) in panes {
                    let mut pane_area = rect;
                    let is_active = id == active;
                    if is_active {
                        active_rect = Some(rect);
                    }
                    if multiple && rect.height > 2 {
                        let (title, state) = self.panes.get(&id).map(|p| (p.display_title(), p.state())).unwrap_or_default();
                        let buf = f.buffer_mut();
                        if in_pane_mode && is_active {
                            let mode_style = Style::new().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD);
                            buf.set_string(rect.x, rect.y, " ".repeat(rect.width as usize), mode_style);
                            let label = fit(&format!(" {} {title} ", state.symbol()), rect.width as usize);
                            buf.set_stringn(rect.x, rect.y, label, rect.width as usize, mode_style);
                        } else if rect.width > 0 {
                            let style = if is_active { Style::new().fg(ACCENT).add_modifier(Modifier::BOLD) } else { dim() };
                            let state_style = if state == PaneState::Idle { dim() } else { Style::new().fg(Color::Green) };
                            buf.set_string(rect.x, rect.y, "─".repeat(rect.width as usize), dim());
                            buf.set_stringn(rect.x, rect.y, " ", 1, style);
                            if rect.width >= 2 {
                                buf.set_stringn(rect.x + 1, rect.y, state.symbol(), (rect.width - 1) as usize, state_style);
                            }
                            if rect.width >= 3 {
                                let max_w = (rect.width - 2) as usize;
                                let label = fit(&format!(" {title} "), max_w);
                                buf.set_stringn(rect.x + 2, rect.y, label, max_w, style);
                            }
                        }
                        pane_area = Rect::new(rect.x, rect.y + 1, rect.width, rect.height - 1);
                    }
                    if let Some(pane) = self.panes.get_mut(&id) {
                        pane.resize(pane_area.width, pane_area.height);
                        let hover = self.hover_link.and_then(|(pid, s, e)| (pid == id).then_some((s, e)));
                        let info = pane.render(pane_area, f.buffer_mut(), focused_main && is_active, hover);
                        if info.cursor.is_some() {
                            cursor = info.cursor;
                            cursor_style = info.cursor_style;
                        }
                        // Terminal fraîchement ouvert : le logo en fond, tant que le texte ne l'atteint pas.
                        if info.fresh {
                            let (bw, bh) = logo::big_size();
                            let (_, sh) = logo::small_size();
                            let lh = if pane_area.width >= bw && pane_area.height >= bh { bh } else { sh };
                            let top = pane_area.y + pane_area.height.saturating_sub(lh) / 2;
                            if top > pane_area.y + info.used_rows {
                                logo::draw(f.buffer_mut(), pane_area, Tone::Faded, true);
                            }
                        }
                        // Repère « remonté dans l'historique », aligné à droite sur la première ligne.
                        if info.display_offset > 0 && pane_area.height > 0 {
                            if let Some(badge) = scroll_badge_text(info.display_offset, pane_area.width) {
                                let w = badge.width() as u16;
                                let x = pane_area.right() - w;
                                f.buffer_mut().set_string(x, pane_area.y, &badge, Style::new().fg(Color::Black).bg(ACCENT));
                                self.hit.scroll_badges.push((id, Rect::new(x, pane_area.y, w, 1)));
                            }
                        }
                    }
                    self.hit.panes.push((id, pane_area));
                }
                let buf = f.buffer_mut();
                let accent_border = Style::new().fg(ACCENT).add_modifier(Modifier::BOLD);
                for sep in &seps {
                    let ch = if sep.dir == Dir::Horizontal { "│" } else { "─" };
                    for y in sep.rect.y..sep.rect.bottom() {
                        for x in sep.rect.x..sep.rect.right() {
                            let touches_active = in_pane_mode
                                && active_rect.is_some_and(|r| match sep.dir {
                                    Dir::Horizontal => (x + 1 == r.x || x == r.right()) && y >= r.y && y < r.bottom(),
                                    Dir::Vertical => (y + 1 == r.y || y == r.bottom()) && x >= r.x && x < r.right(),
                                });
                            if touches_active {
                                let bold_ch = if sep.dir == Dir::Horizontal { "┃" } else { "━" };
                                buf[(x, y)].set_symbol(bold_ch).set_style(accent_border);
                            } else {
                                buf[(x, y)].set_symbol(ch).set_style(dim());
                            }
                        }
                    }
                }
                self.hit.seps = seps;
                if let Some(pos) = cursor {
                    f.set_cursor_position(pos);
                }
                self.wanted_cursor_style = host_cursor_style(cursor_style);
            }
        }
    }

    // ------------------------------------------------------------------ //
    // Colonne d'aperçu (Markdown et texte brut)
    // ------------------------------------------------------------------ //

    fn render_viewer(&mut self, f: &mut Frame, area: Rect) {
        self.hit.viewer_area = Some(area);
        let Some(index) = self.active else { return };
        if area.height == 0 || area.width == 0 {
            return;
        }
        let focused = self.focus == Focus::Viewer;
        let [head, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
        self.hit.viewer_content = Some(body);

        let (rel_path, deleted) = match self.projects[index].viewer.as_ref() {
            Some(v) => (v.rel_path.clone(), v.deleted),
            None => return,
        };
        let header_bg = if focused {
            Style::new().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(Color::Gray).bg(Color::Indexed(236))
        };
        let buf = f.buffer_mut();
        buf.set_string(head.x, head.y, " ".repeat(head.width as usize), header_bg);
        let close_w: u16 = 3;
        // Bouton « ouvrir dans l'éditeur » : visible pour qu'on n'ait pas à deviner la touche `e`.
        let edit_label = format!(" {} ", i18n::tr("✎ éditeur (e)"));
        let edit_w = if deleted || (head.width as usize) < edit_label.width() + 24 { 0 } else { edit_label.width() as u16 };
        let suffix = if deleted { format!(" {}", i18n::tr("(supprimé)")) } else { String::new() };
        let path_budget = (head.width as usize).saturating_sub(close_w as usize + edit_w as usize + 2 + suffix.width());
        let shown_path = fit_start(&rel_path, path_budget);
        if head.width > close_w + 1 {
            let max_left = head.right().saturating_sub(close_w + edit_w);
            let avail_path = max_left.saturating_sub(head.x + 1) as usize;
            buf.set_stringn(head.x + 1, head.y, &shown_path, avail_path, header_bg);
            if deleted {
                let sx = head.x + 1 + shown_path.width() as u16;
                let avail_suffix = max_left.saturating_sub(sx) as usize;
                if avail_suffix > 0 {
                    let del_style = if focused { header_bg } else { header_bg.fg(Color::Yellow) };
                    buf.set_stringn(sx, head.y, fit(&suffix, avail_suffix), avail_suffix, del_style);
                }
            }
        }
        if head.width >= close_w {
            let cx = head.right() - close_w;
            buf.set_string(cx, head.y, " × ", header_bg);
            self.hit.viewer_close = Some(Rect::new(cx, head.y, close_w, 1));
            if edit_w > 0 {
                let ex = cx - edit_w;
                let edit_style = if focused { header_bg } else { header_bg.fg(ACCENT) };
                buf.set_string(ex, head.y, &edit_label, edit_style);
                self.hit.buttons.push((Action::EditorOpenViewed, Rect::new(ex, head.y, edit_w, 1)));
            }
        }

        if body.height == 0 || body.width == 0 {
            return;
        }
        let margin: u16 = if body.width > 2 { 1 } else { 0 };
        let inner = Rect::new(body.x + margin, body.y, body.width.saturating_sub(margin * 2), body.height);
        let useful_w = inner.width as usize;
        let height = inner.height as usize;

        let highlight_on = self.syntax_highlight();
        let Some(viewer) = self.projects[index].viewer.as_mut() else { return };
        if viewer.cache_width != useful_w || viewer.cache_version != viewer.content_version {
            viewer.line_starts.clear();
            viewer.cached_lines = match &viewer.data {
                None => vec![Line::from(Span::styled(i18n::tr("Chargement…"), dim()))],
                Some(PreviewData::Text { text, is_markdown: true, .. }) => {
                    if let Some(blocks) = &viewer.parsed {
                        markdown::render(blocks, useful_w)
                    } else {
                        markdown::render_plain(text, useful_w)
                    }
                }
                Some(PreviewData::Text { text, is_markdown: false, .. }) => {
                    // Coloration (moteur de bat) si le langage est reconnu, sinon texte brut.
                    let (mut lines, starts) = highlight_on
                        .then(|| highlight::render_indexed(text, &viewer.rel_path, useful_w))
                        .flatten()
                        .unwrap_or_else(|| markdown::render_plain_indexed(text, useful_w));
                    let source_count = text.lines().count();
                    if let Some(target) = viewer.target_line {
                        if target >= 1 && target <= source_count && target <= starts.len() {
                            let start_idx = starts[target - 1];
                            let end_idx = if target < starts.len() { starts[target] } else { lines.len() };
                            let hl = Style::new().bg(Color::Indexed(237));
                            for line in lines.iter_mut().take(end_idx).skip(start_idx) {
                                let w = line.width();
                                if w < useful_w {
                                    line.spans.push(Span::raw(" ".repeat(useful_w - w)));
                                }
                                *line = std::mem::take(line).style(hl);
                            }
                        }
                    }
                    viewer.line_starts = starts;
                    lines
                }
                Some(PreviewData::TooLarge { message, .. }) | Some(PreviewData::Binary { message }) => {
                    markdown::render_plain(message, useful_w)
                        .into_iter()
                        .map(|l| l.style(dim()))
                        .collect()
                }
                Some(PreviewData::Error { message }) => markdown::render_plain(message, useful_w)
                    .into_iter()
                    .map(|l| l.style(Style::new().fg(Color::Red)))
                    .collect(),
            };
            viewer.cache_width = useful_w;
            viewer.cache_version = viewer.content_version;
        }
        let max_scroll = viewer.cached_lines.len().saturating_sub(height);
        if viewer.scroll_to_target && viewer.data.is_some() {
            viewer.scroll_to_target = false;
            match &viewer.data {
                Some(PreviewData::Text { text, is_markdown: false, .. }) => {
                    if let Some(target) = viewer.target_line {
                        let source_count = text.lines().count();
                        if target >= 1 && target <= source_count && target <= viewer.line_starts.len() {
                            viewer.scroll = viewer.line_starts[target - 1].saturating_sub(3).min(max_scroll);
                        } else if target > source_count {
                            viewer.scroll = max_scroll;
                        }
                        viewer.at_bottom = false;
                    }
                }
                Some(PreviewData::Text { is_markdown: true, .. }) => {
                    viewer.scroll = 0;
                    viewer.at_bottom = false;
                }
                _ => {}
            }
        }
        if viewer.at_bottom {
            viewer.scroll = max_scroll;
        } else if viewer.scroll > max_scroll {
            viewer.scroll = max_scroll;
        }
        let visible: Vec<Line> = viewer.cached_lines.iter().skip(viewer.scroll).take(height).cloned().collect();
        let stamp = stamp(&(&viewer.full_path, viewer.cache_width, viewer.cache_version));
        let view = TextView { surface: Surface::Viewer, area: inner, top: viewer.scroll, stamp };
        draw_text(f, view, visible, &mut self.text_selection);
        self.hit.text_views.push(view);
    }

    // ------------------------------------------------------------------ //
    // Barre latérale (dépliée et rail fin)
    // ------------------------------------------------------------------ //

    fn render_rail(&mut self, f: &mut Frame, area: Rect) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let now = util::now_secs();
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let blink = (ms / 500) % 2 == 0;
        let agent_pulse = (ms / 250) % 2 == 0;

        // Une ligne par dépôt : ses worktrees y comptent (marque du projet actif, activité,
        // agents) ; un clic garde le worktree actif s'il en fait partie.
        let projects: Vec<RailProject> = worktree::rail_groups(&self.project_paths())
            .into_iter()
            .map(|group| {
                let active = self.active.filter(|a| group.contains(a));
                RailProject {
                    index: active.unwrap_or(group[0]),
                    name: self.projects[group[0]].name.clone(),
                    active: active.is_some(),
                    activity: group.iter().map(|&i| self.projects[i].activity).fold(Activity::None, Activity::most_urgent),
                    active_agents: group.iter().map(|&i| self.projects[i].active_agents_count()).sum(),
                }
            })
            .collect();

        let (visible_agents, running_agents, is_repo, changes_count) = match self.project() {
            Some(p) => {
                let vis = if self.agents_panel_visible() { p.visible_agents(now).len() } else { 0 };
                let run = if vis > 0 { p.active_agents_count() } else { 0 };
                let repo = p.repo.is_some();
                let ch = p.status.as_ref().map(|s| s.total()).unwrap_or(0);
                (vis, run, repo, ch)
            }
            None => (0, 0, false, 0),
        };

        let content_w = area.width.saturating_sub(1).min(3);
        let rows = build_rail_rows(area.height as usize, &projects, visible_agents, running_agents, is_repo, changes_count, blink, agent_pulse);
        for (i, row) in rows.into_iter().enumerate() {
            let rect = Rect::new(area.x, area.y + i as u16, content_w, 1);
            f.render_widget(Paragraph::new(row.line), rect);
            if let Some(hit) = row.hit {
                self.hit.rail_items.push((hit, rect));
            }
        }
        // Bordure droite │ du rail (non redimensionnable).
        let border_x = area.right().saturating_sub(1);
        let buf = f.buffer_mut();
        for y in area.y..area.bottom() {
            buf[(border_x, y)].set_symbol("│").set_style(dim());
        }
    }

    fn render_sidebar(&mut self, f: &mut Frame, area: Rect) {
        let now = util::now_secs();
        let visible_agents_len = if self.agents_panel_visible() {
            self.project().map(|p| p.visible_agents(now).len()).unwrap_or(0)
        } else {
            0
        };
        let rows = self.project_rows();
        let rects = sidebar_card_rects(area, rows.len(), visible_agents_len, self.projects_height, self.graph_height, &self.collapsed_cards);
        if rects.projects.height > 0 {
            self.render_projects(f, rects.projects, &rows);
        }
        if let Some(agents_area) = rects.agents {
            self.render_agents(f, agents_area);
        }
        if rects.git.height > 0 {
            self.render_git(f, rects.git);
        }
        if let Some(graph_area) = rects.graph {
            if graph_area.height >= 3 || self.collapsed_cards.contains(&Card::Graph) {
                self.render_graph(f, graph_area);
            }
        }
    }

    fn render_agents(&mut self, f: &mut Frame, area: Rect) {
        let focused = self.focus == Focus::Sidebar && self.section == Section::Agents;
        self.hit.agents_area = area;
        self.hit.card_titles.push((Card::Agents, Rect::new(area.x, area.y, area.width, 1)));
        let now = util::now_secs();
        let (active_n, items) = match self.project() {
            Some(p) => (
                p.active_agents_count(),
                p.visible_agents(now).into_iter().cloned().collect::<Vec<_>>(),
            ),
            None => (0, Vec::new()),
        };
        if self.collapsed_cards.contains(&Card::Agents) {
            let label = i18n::trf("Agents ({n})", &[("n", &items.len().to_string())]);
            render_collapsed_card(
                f,
                area,
                vec![Span::styled(format!(" ▸ {label} "), Style::new().add_modifier(Modifier::BOLD))],
                vec![],
            );
            return;
        }
        let title = if active_n > 0 {
            format!("▾ {}", i18n::trf("Agents ({n})", &[("n", &active_n.to_string())]))
        } else {
            format!("▾ {}", i18n::tr("Agents"))
        };
        let b = block(&title, focused);
        let inner = b.inner(area);
        f.render_widget(b, area);
        let height = inner.height as usize;
        if height == 0 || items.is_empty() {
            return;
        }
        let sel = self.sel_agent.min(items.len().saturating_sub(1));
        if sel < self.agent_offset {
            self.agent_offset = sel;
        } else if sel >= self.agent_offset + height {
            self.agent_offset = (sel + 1).saturating_sub(height);
        }
        self.agent_offset = self.agent_offset.min(items.len().saturating_sub(height));
        let width = inner.width as usize;
        let mut lines = Vec::new();
        for (i, agent) in items.iter().enumerate().skip(self.agent_offset).take(height) {
            let sym = agent_state_symbol(agent.state);
            let sym_style = agent_state_style(agent.state);
            let mut right = Vec::new();
            if !agent.tool.is_empty() {
                right.push(Span::styled(format!("{} ", fit(&agent.tool, 8)), dim()));
            }
            right.push(Span::styled(agents::format_duration(agent.duration_secs(now)), dim()));
            let selected = focused && i == sel;
            lines.push(list_line(
                vec![Span::styled(sym.to_string(), sym_style), Span::raw(" "), Span::raw(agent.name.clone())],
                right,
                width,
                selected,
            ));
            self.hit.agents.push((i, Rect::new(inner.x, inner.y + (i - self.agent_offset) as u16, inner.width, 1)));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn render_projects(&mut self, f: &mut Frame, area: Rect, rows: &[ProjectRow]) {
        let focused = self.focus == Focus::Sidebar && self.section == Section::Projects;
        self.hit.projects_area = area;
        if area.width >= 10 {
            self.hit.collapse_sidebar = Some(Rect::new(area.right().saturating_sub(7), area.y, 3, 1));
            self.hit.add_project = Some(Rect::new(area.right().saturating_sub(4), area.y, 3, 1));
            self.hit.card_titles.push((Card::Projects, Rect::new(area.x, area.y, area.width.saturating_sub(7), 1)));
        } else {
            self.hit.card_titles.push((Card::Projects, Rect::new(area.x, area.y, area.width, 1)));
        }
        let buttons = vec![
            Span::styled(" « ", Style::new().fg(ACCENT)),
            Span::styled(" + ", Style::new().fg(ACCENT)),
        ];
        if self.collapsed_cards.contains(&Card::Projects) {
            let label = i18n::trf("Projets ({n})", &[("n", &self.projects.len().to_string())]);
            render_collapsed_card(
                f,
                area,
                vec![Span::styled(format!(" ▸ {label} "), Style::new().add_modifier(Modifier::BOLD))],
                buttons,
            );
            return;
        }
        let title = format!("▾ {}", i18n::tr("Projets"));
        let mut b = block(&title, focused).title(Line::from(buttons).right_aligned());
        if area.height >= 3 {
            self.hit.projects_border = Some(Rect::new(area.x, area.bottom() - 1, area.width.saturating_sub(1), 1));
            b = b.title_bottom(Line::from(Span::styled(" ━━━ ", dim())).centered());
        }
        let inner = b.inner(area);
        f.render_widget(b, area);
        let height = inner.height as usize;
        // Garde-fou : la sélection reste dans la liste, sinon le cadre défilerait dans le vide.
        self.sel_project = self.sel_project.min(rows.len().saturating_sub(1));
        let offset = self.sel_project.saturating_sub(height.saturating_sub(1));
        let width = inner.width as usize;
        let blink = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0) / 500) % 2 == 0;
        let mut lines = Vec::new();
        for (row_idx, row) in rows.iter().enumerate().skip(offset).take(height) {
            let selected = focused && row_idx == self.sel_project;
            let rect = Rect::new(inner.x, inner.y + (row_idx - offset) as u16, inner.width, 1);
            let i = match row {
                ProjectRow::Project(i) => *i,
                ProjectRow::Worktrees { main, count, expanded } => {
                    // Pastille si un worktree replié travaille ou a fini.
                    let mut right = Vec::new();
                    let kids = self.projects.iter().filter(|p| p.worktree_of.as_deref() == Some(main.as_path()));
                    let activity = kids.map(|p| p.activity).fold(Activity::None, Activity::most_urgent);
                    if !expanded {
                        match activity {
                            Activity::Running => right.push(Span::styled(if blink { "●" } else { "○" }, Style::new().fg(Color::Blue))),
                            Activity::Done => right.push(Span::styled("●", Style::new().fg(Color::Green))),
                            Activity::Bell => right.push(Span::styled("●", Style::new().fg(Color::Yellow))),
                            Activity::None => {}
                        }
                    }
                    let chevron = if *expanded { "▾ " } else { "▸ " };
                    let label = i18n::trf("worktrees ({n})", &[("n", &count.to_string())]);
                    let left = vec![Span::raw("  "), Span::styled(chevron, Style::new().fg(ACCENT)), Span::styled(label, dim())];
                    lines.push(list_line(left, right, width, selected));
                    self.hit.worktree_groups.push((main.clone(), rect));
                    continue;
                }
                ProjectRow::Branches { main, count, expanded } => {
                    let chevron = if *expanded { "▾ " } else { "▸ " };
                    let label = i18n::trf("branches ({n})", &[("n", &count.to_string())]);
                    let left = vec![Span::raw("  "), Span::styled(chevron, Style::new().fg(ACCENT)), Span::styled(label, dim())];
                    lines.push(list_line(left, Vec::new(), width, selected));
                    self.hit.branch_groups.push((main.clone(), rect));
                    continue;
                }
                ProjectRow::Branch { main, name } => {
                    // ✓ branche du dossier du dépôt, ⎇ ouverte dans un worktree, sinon sa date.
                    let branch = self
                        .projects
                        .iter()
                        .find(|p| p.path == *main)
                        .and_then(|p| p.branches.as_ref())
                        .and_then(|bs| bs.iter().find(|b| b.name == *name));
                    let current = branch.is_some_and(|b| b.current);
                    let right = match branch {
                        Some(b) if !b.current && b.worktree_path.is_some() => {
                            let folder = b.worktree_path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
                            vec![Span::styled(fit(&format!("⎇ {}", git::display_ref(&folder.unwrap_or_default())), 18), dim())]
                        }
                        Some(b) if !b.current && b.date > 0 => vec![Span::styled(util::relative_short(b.date), dim())],
                        _ => Vec::new(),
                    };
                    let mark = if current { Span::styled("✓ ", Style::new().fg(ACCENT)) } else { Span::raw("  ") };
                    let style = if current { Style::new().add_modifier(Modifier::BOLD) } else { Style::new() };
                    let left = vec![Span::raw("    "), mark, Span::styled(git::display_ref(name), style)];
                    lines.push(list_line(left, right, width, selected));
                    self.hit.branches.push((main.clone(), name.clone(), rect));
                    continue;
                }
            };
            let p = &self.projects[i];
            let is_active = Some(i) == self.active;
            let dot = match p.activity {
                Activity::Running => Span::styled(if blink { "●" } else { "○" }, Style::new().fg(Color::Blue)),
                Activity::Done => Span::styled("●", Style::new().fg(Color::Green)),
                Activity::Bell => Span::styled("●", Style::new().fg(Color::Yellow)),
                Activity::None => Span::raw(if is_active { "▸" } else { " " }),
            };
            let name_style = if is_active { Style::new().add_modifier(Modifier::BOLD) } else { Style::new() };
            let mut right = Vec::new();
            if !is_active {
                let n = p.active_agents_count();
                if n > 0 {
                    right.push(Span::styled(format!("⚙ {n} "), Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)));
                }
            }
            match (p.discovered, &p.repo, &p.status) {
                (false, _, _) => right.push(Span::styled("…", dim())),
                (true, None, _) => right.push(Span::styled(i18n::tr("sans git"), dim())),
                (_, _, Some(st)) => {
                    let branch = st.branch.as_deref().map(git::display_ref).unwrap_or_else(|| i18n::tr("détachée").into());
                    right.push(Span::styled(fit(&branch, 14), dim()));
                    let total = st.total();
                    if total > 0 {
                        right.push(Span::styled(format!(" {total}"), Style::new().fg(Color::Yellow)));
                    }
                }
                _ => right.push(Span::styled("…", dim())),
            }
            let is_child_wt = p.worktree_of.as_ref().is_some_and(|main| self.projects.iter().any(|other| other.path == *main));
            let left = if is_child_wt {
                vec![Span::raw("  "), dot, Span::raw(" "), Span::styled("⎇ ", dim()), Span::styled(p.name.clone(), name_style)]
            } else {
                vec![dot, Span::raw(" "), Span::styled(p.name.clone(), name_style)]
            };
            lines.push(list_line(left, right, width, selected));
            self.hit.projects.push((i, rect));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn render_git(&mut self, f: &mut Frame, area: Rect) {
        let focused = self.focus == Focus::Sidebar && self.section == Section::Changes;
        self.hit.changes_area = area;
        self.hit.card_titles.push((Card::Git, Rect::new(area.x, area.y, area.width, 1)));
        if self.collapsed_cards.contains(&Card::Git) {
            let right = if self.busy > 0 || self.ai_busy {
                vec![Span::styled(" ⟳ ", Style::new().fg(Color::Yellow))]
            } else {
                vec![]
            };
            let right_w: usize = right.iter().map(|s| s.content.width()).sum();
            let left = match self.active.and_then(|i| self.projects[i].status.as_ref()) {
                Some(st) => {
                    let branch = st.branch.as_deref().map(git::display_ref).unwrap_or_else(|| i18n::tr("détachée").into());
                    let total = st.total();
                    let count_str = if total > 0 { format!(" {total}") } else { String::new() };
                    // Garde toujours « ▸ Git ·  » et le compteur visibles en tronquant la branche si besoin.
                    let fixed_w = " ▸ Git · ".width() + count_str.width() + 1;
                    let avail = (area.width as usize).saturating_sub(2 + right_w + fixed_w);
                    let mut spans = vec![
                        Span::styled(" ▸ Git ", Style::new().add_modifier(Modifier::BOLD)),
                        Span::styled("· ", dim()),
                        Span::styled(fit(&branch, avail.max(1)), Style::new().add_modifier(Modifier::BOLD)),
                    ];
                    if total > 0 {
                        spans.push(Span::styled(count_str, Style::new().fg(Color::Yellow)));
                    }
                    spans.push(Span::raw(" "));
                    spans
                }
                None => vec![Span::styled(" ▸ Git ", Style::new().add_modifier(Modifier::BOLD))],
            };
            render_collapsed_card(f, area, left, right);
            return;
        }
        let Some(index) = self.active else {
            f.render_widget(block("▾ Git", focused), area);
            return;
        };
        let mut b = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(if focused { Style::new().fg(ACCENT) } else { dim() });
        if self.busy > 0 || self.ai_busy {
            b = b.title(Line::from(Span::styled(" ⟳ ", Style::new().fg(Color::Yellow))).right_aligned());
        }
        // Titre du cadre (« ▾ Git · ⎇ branche… »), inchangé quel que soit l'onglet.
        if let Some(st) = &self.projects[index].status {
            let branch = st.branch.as_deref().map(git::display_ref).unwrap_or_else(|| {
                let sha: String = st.oid.as_deref().unwrap_or("").chars().take(7).collect();
                i18n::trf("détachée {sha}", &[("sha", &sha)])
            });
            let mut title = vec![
                Span::styled(" ▾ Git ", Style::new().add_modifier(Modifier::BOLD)),
                Span::styled("· ⎇ ", Style::new().fg(ACCENT)),
                Span::styled(branch, Style::new().add_modifier(Modifier::BOLD)),
            ];
            if st.upstream.is_some() {
                if st.ahead > 0 || st.behind > 0 {
                    title.push(Span::styled(format!(" ↓{} ↑{}", st.behind, st.ahead), Style::new().fg(Color::Yellow)));
                }
            } else if !st.remotes.is_empty() && st.branch.is_some() {
                title.push(Span::styled(format!(" {}", i18n::tr("non publiée")), dim()));
            }
            title.push(Span::raw(" "));
            b = b.title(Line::from(title));
        } else {
            b = b.title(Span::styled(" ▾ Git ", Style::new().add_modifier(Modifier::BOLD)));
        }
        let inner = b.inner(area);
        f.render_widget(b, area);
        if inner.height == 0 || inner.width == 0 {
            return;
        }

        // Rangée d'onglets : toujours visible dès qu'un projet est ouvert.
        let [tabs_area, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inner);
        let (tabs_line, tab_hits) = git_tab_row(self.git_tab, tabs_area.width as usize);
        f.render_widget(Paragraph::new(tabs_line), tabs_area);
        for (tab, rx, rw) in tab_hits {
            self.hit.git_tabs.push((tab, Rect::new(tabs_area.x + rx, tabs_area.y, rw, 1)));
        }
        if body.height == 0 {
            return;
        }

        match self.git_tab {
            GitTab::Files => self.render_files_tab(f, body, index, focused),
            GitTab::Markdown => self.render_markdown_tab(f, body, index, focused),
            GitTab::Changes => self.render_changes_tab(f, body, index, focused),
        }
    }

    fn render_changes_tab(&mut self, f: &mut Frame, inner: Rect, index: usize, focused: bool) {
        let project = &self.projects[index];
        if !project.discovered {
            f.render_widget(Paragraph::new(Span::styled(i18n::tr("Lecture du dépôt…"), dim())), inner);
            return;
        }
        if project.repo.is_none() {
            let text = vec![
                Line::from(Span::styled(i18n::tr("Pas de dépôt git"), Style::new().add_modifier(Modifier::BOLD))),
                Line::from(Span::styled(i18n::tr("i (dans cette zone) : initialiser"), dim())),
            ];
            f.render_widget(Paragraph::new(text), inner);
            return;
        }
        let Some(st) = &project.status else {
            f.render_widget(Paragraph::new(Span::styled(i18n::tr("Lecture du dépôt…"), dim())), inner);
            return;
        };

        let width = inner.width as usize;
        let mut lines: Vec<Line> = Vec::new();
        // Message de commit.
        let first = project.draft.lines().next().unwrap_or("");
        let msg_line = if first.is_empty() {
            Line::from(vec![Span::styled("✎ ", Style::new().fg(ACCENT)), Span::styled(i18n::tr("Message du commit…  (c)"), dim())])
        } else {
            Line::from(vec![Span::styled("✎ ", Style::new().fg(ACCENT)), Span::raw(fit(first, width.saturating_sub(2)))])
        };
        if inner.height >= 1 {
            self.hit.commit_box = Some(Rect::new(inner.x, inner.y, inner.width, 1));
        }
        lines.push(msg_line);
        let label = if !st.staged.is_empty() {
            i18n::tr("✓ Commit")
        } else if !st.unstaged.is_empty() || !st.untracked.is_empty() {
            i18n::tr("✓ Commit (tout)")
        } else {
            i18n::tr("✓ Commit")
        };
        let ready = !project.draft.trim().is_empty() && st.has_changes();
        let button_style = if ready { Style::new().fg(Color::Black).bg(Color::Green).add_modifier(Modifier::BOLD) } else { dim().add_modifier(Modifier::BOLD) };
        let button_text = format!(" {label} ");
        let button_w = (button_text.width() as u16).min(inner.width);
        if inner.height >= 2 && button_w > 0 {
            self.hit.commit_button = Some(Rect::new(inner.x, inner.y + 1, button_w, 1));
        }
        lines.push(Line::from(vec![
            Span::styled(button_text, button_style),
            Span::styled(if self.ai_available { format!("  {}", i18n::tr("g : message par Claude")) } else { String::new() }, dim()),
        ]));
        if let Some(op) = &st.operation {
            let text = match op.as_str() {
                "merge" => i18n::tr("⚠ Fusion en cours : résous, indexe, commit · O abandonner"),
                "rebase" => i18n::tr("⚠ Rebase en cours · C continuer · O abandonner"),
                "cherry-pick" => i18n::tr("⚠ Cherry-pick en cours · C continuer · O abandonner"),
                _ => i18n::tr("⚠ Revert en cours · C continuer · O abandonner"),
            };
            lines.push(Line::from(Span::styled(fit(text, width), Style::new().fg(Color::Yellow))));
        }
        let header_rows = lines.len();

        // Calculer la position des trois en-têtes sans construire les lignes hors écran.
        let groups = [
            (i18n::tr("Conflits"), st.conflicts.len()),
            (i18n::tr("Indexées"), st.staged.len()),
            (i18n::tr("Modifications"), st.unstaged.len() + st.untracked.len()),
        ];
        let list_height = (inner.height as usize).saturating_sub(header_rows);
        let mut total_rows = 0;
        let mut first = 0;
        let mut selected_row = 0;
        for (_, count) in groups {
            if count > 0 {
                if (first..first + count).contains(&self.sel_change) {
                    selected_row = total_rows + 1 + (self.sel_change - first);
                }
                first += count;
                total_rows += 1 + count;
            }
        }
        if selected_row < self.change_offset {
            self.change_offset = selected_row.saturating_sub(1);
        } else if selected_row >= self.change_offset + list_height {
            self.change_offset = (selected_row + 1).saturating_sub(list_height);
        }
        self.change_offset = self.change_offset.min(total_rows.saturating_sub(list_height));
        let visible = self.change_offset..self.change_offset + list_height;
        let mut row = 0;
        let mut first = 0;
        for (label, count) in groups {
            if count == 0 {
                continue;
            }
            if visible.contains(&row) {
                let style = Style::new().fg(Color::Gray).add_modifier(Modifier::BOLD);
                lines.push(Line::from(Span::styled(format!("{label} ({count})"), style)));
            }
            row += 1;
            for r in row.max(visible.start)..(row + count).min(visible.end) {
                let i = first + (r - row);
                let Some(c) = st.change(i) else { continue };
                let (dir, name) = c.path.rsplit_once('/').unwrap_or(("", c.path.as_str()));
                let code_style = change_code_style(c.group, c.code);
                let name_style = if c.code == 'D' { Style::new().add_modifier(Modifier::CROSSED_OUT) } else { Style::new() };
                lines.push(list_line(
                    vec![Span::raw("  "), Span::styled(name.to_string(), name_style), Span::raw(" "), Span::styled(dir.to_string(), dim())],
                    vec![Span::styled(c.code.to_string(), code_style.add_modifier(Modifier::BOLD))],
                    width,
                    focused && i == self.sel_change,
                ));
                let y = inner.y + (header_rows + r - visible.start) as u16;
                self.hit.changes.push((i, Rect::new(inner.x, y, inner.width, 1)));
            }
            row += count;
            first += count;
        }
        if total_rows == 0 {
            lines.push(Line::from(Span::styled(i18n::tr("Aucune modification"), dim())));
        }
        f.render_widget(Paragraph::new(lines), inner);
        if total_rows == 0 {
            let top = inner.y + header_rows as u16 + 1;
            if top < inner.bottom() {
                logo::draw(f.buffer_mut(), Rect::new(inner.x, top, inner.width, inner.bottom() - top), Tone::Faded, false);
            }
        }
    }

    fn render_files_tab(&mut self, f: &mut Frame, inner: Rect, index: usize, focused: bool) {
        let project = &self.projects[index];
        let rows = project.tree_rows();
        let height = inner.height as usize;
        let width = inner.width as usize;
        if rows.is_empty() || height == 0 {
            return;
        }
        let (file_status, dirty_dirs) = (&project.file_status, &project.dirty_dirs);
        let sel = self.sel_file.min(rows.len().saturating_sub(1));
        if sel < self.file_offset {
            self.file_offset = sel;
        } else if sel >= self.file_offset + height {
            self.file_offset = (sel + 1).saturating_sub(height);
        }
        self.file_offset = self.file_offset.min(rows.len().saturating_sub(height));

        let mut lines = Vec::new();
        for (i, row) in rows.iter().enumerate().skip(self.file_offset).take(height) {
            let indent = "  ".repeat(row.depth);
            let selected = focused && i == sel;
            let line = match &row.kind {
                TreeRowKind::Loading => list_line(vec![Span::raw(indent), Span::styled(i18n::tr("Chargement…"), dim())], vec![], width, selected),
                TreeRowKind::Unreadable => {
                    list_line(vec![Span::raw(indent), Span::styled(i18n::tr("Dossier illisible"), dim())], vec![], width, selected)
                }
                TreeRowKind::Truncated(n) => {
                    let msg = i18n::trf("… et {n} autres", &[("n", &n.to_string())]);
                    list_line(vec![Span::raw(indent), Span::styled(msg, dim())], vec![], width, selected)
                }
                TreeRowKind::Entry(entry) => {
                    let ignored = files::is_ignored(&entry.rel_path, &project.ignored);
                    let mut left = vec![Span::raw(indent)];
                    let mut right = Vec::new();
                    if entry.is_dir {
                        if entry.can_expand() {
                            let expanded = project.expanded_dirs.contains(&entry.rel_path);
                            let icon = if expanded { "▾ " } else { "▸ " };
                            left.push(Span::styled(icon, if ignored { dim() } else { Style::new().fg(ACCENT) }));
                            let name_style = if ignored { dim() } else { Style::new().add_modifier(Modifier::BOLD) };
                            left.push(Span::styled(entry.name.clone(), name_style));
                            if dirty_dirs.contains(&entry.rel_path) {
                                right.push(Span::styled("•", dim()));
                            }
                        } else {
                            // Lien symbolique vers un dossier : non dépliable, marqué ↗.
                            left.push(Span::raw("  "));
                            let name_style = if ignored { dim() } else { Style::new() };
                            left.push(Span::styled(format!("{} ↗", entry.name), name_style));
                        }
                    } else {
                        left.push(Span::raw("  "));
                        let name_style = if ignored { dim() } else { Style::new() };
                        left.push(Span::styled(entry.name.clone(), name_style));
                        if let Some((code, group)) = file_status.get(&entry.rel_path) {
                            right.push(Span::styled(
                                code.to_string(),
                                change_code_style(*group, *code).add_modifier(Modifier::BOLD),
                            ));
                        }
                    }
                    list_line(left, right, width, selected)
                }
            };
            lines.push(line);
            self.hit.files_rows.push((i, Rect::new(inner.x, inner.y + (i - self.file_offset) as u16, inner.width, 1)));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn render_markdown_tab(&mut self, f: &mut Frame, inner: Rect, index: usize, focused: bool) {
        let project = &self.projects[index];
        let height = inner.height as usize;
        let width = inner.width as usize;
        if height == 0 {
            return;
        }
        if !project.md_loaded {
            f.render_widget(Paragraph::new(Span::styled(i18n::tr("Chargement…"), dim())), inner);
            return;
        }
        if project.md_files.is_empty() {
            f.render_widget(Paragraph::new(Span::styled(i18n::tr("Aucun fichier Markdown"), dim())), inner);
            return;
        }
        let rows = project.md_rows();
        let items = &project.md_files;
        let sel = self.sel_md.min(rows.len().saturating_sub(1));
        if sel < self.md_offset {
            self.md_offset = sel;
        } else if sel >= self.md_offset + height {
            self.md_offset = (sel + 1).saturating_sub(height);
        }
        self.md_offset = self.md_offset.min(rows.len().saturating_sub(height));

        let now = util::now_secs();
        let is_fresh = |md: &files::MdFile| now.saturating_sub(md.mtime) < files::FRESH_SECS;
        let mut lines = Vec::new();
        for (i, row) in rows.iter().enumerate().skip(self.md_offset).take(height) {
            let (left, right) = match row {
                // Dossier : flèche, nom (le projet pour la racine), nombre de fichiers ; la pastille
                // verte d'un fichier récent reste visible quand le dossier est fermé.
                files::MdRow::Dir { dir, files: members, expanded } => {
                    let fresh = !*expanded && members.iter().any(|&m| is_fresh(&items[m]));
                    let name = if dir.is_empty() { project.name.clone() } else { dir.clone() };
                    let left = vec![
                        Span::styled(if *expanded { "▾ " } else { "▸ " }, Style::new().fg(ACCENT)),
                        Span::styled(name, Style::new().add_modifier(Modifier::BOLD)),
                    ];
                    let mut right = Vec::new();
                    if fresh {
                        right.push(Span::styled("● ", Style::new().fg(Color::Green)));
                    }
                    right.push(Span::styled(members.len().to_string(), dim()));
                    (left, right)
                }
                files::MdRow::File(m) => {
                    let md = &items[*m];
                    let left = vec![
                        Span::raw("  "),
                        if is_fresh(md) { Span::styled("● ", Style::new().fg(Color::Green)) } else { Span::raw("  ") },
                        Span::raw(md.name.clone()),
                    ];
                    (left, vec![Span::styled(util::relative_short(md.mtime), dim())])
                }
            };
            let selected = focused && i == sel;
            lines.push(list_line(left, right, width, selected));
            self.hit.md_rows.push((i, Rect::new(inner.x, inner.y + (i - self.md_offset) as u16, inner.width, 1)));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn render_graph(&mut self, f: &mut Frame, area: Rect) {
        let focused = self.focus == Focus::Sidebar && self.section == Section::Graph;
        self.hit.graph_area = area;
        if self.collapsed_cards.contains(&Card::Graph) {
            self.hit.card_titles.push((Card::Graph, Rect::new(area.x, area.y, area.width, 1)));
            render_collapsed_card(
                f,
                area,
                vec![Span::styled(format!(" ▸ {} ", i18n::tr("Graphe")), Style::new().add_modifier(Modifier::BOLD))],
                vec![],
            );
            return;
        }
        let scope = if self.all_branches { i18n::tr("toutes les branches") } else { i18n::tr("branche courante") };
        let scope_text = format!(" {scope} ");
        let scope_w = scope_text.width() as u16;
        let title = format!("▾ {}", i18n::tr("Graphe"));
        let b = block(&title, focused).title(Line::from(Span::styled(scope_text, dim())).right_aligned());
        let inner = b.inner(area);
        f.render_widget(b, area);
        // Zone cliquable « toutes les branches » exclue du titre repliable et du glisser.
        let title_w = if area.width > scope_w + 2 {
            let sx = area.right().saturating_sub(1 + scope_w);
            self.hit.buttons.push((Action::ToggleAllBranches, Rect::new(sx, area.y, scope_w, 1)));
            area.width.saturating_sub(1 + scope_w)
        } else {
            area.width.saturating_sub(1)
        };
        if title_w > 0 {
            let title_rect = Rect::new(area.x, area.y, title_w, 1);
            self.hit.card_titles.push((Card::Graph, title_rect));
            if !self.collapsed_cards.contains(&Card::Git) {
                self.hit.graph_border = Some(title_rect);
            }
        }
        let Some(project) = self.project() else { return };
        if project.graph.is_empty() {
            let text = if project.repo.is_some() { i18n::tr("Aucun commit pour l'instant") } else { "" };
            f.render_widget(Paragraph::new(Span::styled(text, dim())), inner);
            if inner.height > 2 {
                logo::draw(f.buffer_mut(), Rect::new(inner.x, inner.y + 1, inner.width, inner.height - 1), Tone::Faded, false);
            }
            return;
        }
        let height = inner.height as usize;
        let total = project.graph.len();
        let sel = self.sel_commit.min(total.saturating_sub(1));
        if sel < self.graph_offset {
            self.graph_offset = sel;
        } else if sel >= self.graph_offset + height {
            self.graph_offset = (sel + 1).saturating_sub(height);
        }
        self.graph_offset = self.graph_offset.min(total.saturating_sub(height));
        let Some(project) = self.project() else { return };
        let head = project.status.as_ref().and_then(|s| s.oid.clone());
        // Largeur des couloirs selon les seules lignes visibles (pas tout l'historique chargé).
        let end = (self.graph_offset + height).min(total);
        let lane_cells = graph::visible_lanes(&project.graph[self.graph_offset..end]) * 2;
        let width = inner.width as usize;
        let mut lines = Vec::new();
        let mut hits = Vec::new();
        for (i, row) in project.graph.iter().enumerate().skip(self.graph_offset).take(height) {
            let mut spans = Vec::new();
            for (k, cell) in row.cells.iter().take(lane_cells).enumerate() {
                let style = Style::new().fg(LANE_COLORS[cell.color % LANE_COLORS.len()]);
                if k == row.node_col * 2 && head.as_deref() == Some(row.commit.sha.as_str()) {
                    spans.push(Span::styled("◉", style.add_modifier(Modifier::BOLD)));
                    continue;
                }
                spans.push(Span::styled(cell.ch.to_string(), style));
            }
            let pad = lane_cells.saturating_sub(row.cells.len().min(lane_cells));
            spans.push(Span::raw(" ".repeat(pad + 1)));
            for (kind, name) in row.commit.refs.iter().take(2) {
                let style = match kind {
                    RefKind::Head => Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
                    RefKind::Branch => Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD),
                    RefKind::Remote => Style::new().fg(Color::Magenta),
                    RefKind::Tag => Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                };
                spans.push(Span::styled(format!("{} ", fit(&git::display_ref(name), 16)), style));
            }
            spans.push(Span::raw(row.commit.subject.clone()));
            let right = vec![Span::styled(format!(" {}", util::relative_short(row.commit.date)), dim())];
            let selected = focused && i == sel;
            lines.push(list_line(spans, right, width, selected));
            hits.push((i, Rect::new(inner.x, inner.y + (i - self.graph_offset) as u16, inner.width, 1)));
        }
        self.hit.graph.extend(hits);
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn render_status(&mut self, f: &mut Frame, area: Rect) {
        let active_tab = self.project().and_then(|p| p.tabs.get(p.active_tab));
        let in_doc = matches!(active_tab, Some(Tab::Doc { .. }));
        let in_agent = matches!(active_tab, Some(Tab::Agent { .. }));
        let editor_hint = if matches!(self.modal, Modal::PaneMode { .. }) || self.focus != Focus::Main || in_doc || in_agent {
            None
        } else {
            self.active_pane()
                .and_then(|id| self.panes.get(&id))
                .and_then(|p| p.foreground_cached())
                .and_then(|fg| editor::command_hint(&fg))
        };
        let (badge, color, hints) = if let Modal::PaneMode { kind, .. } = self.modal {
            pane_mode_badge_and_hints(kind)
        } else if let Some(hint) = editor_hint {
            (i18n::tr(" ÉDITEUR "), ACCENT, hint)
        } else {
            status_badge_and_hints(self.focus, self.section, self.git_tab, in_doc, in_agent)
        };
        let mut spans = vec![Span::styled(badge, Style::new().fg(Color::Black).bg(color).add_modifier(Modifier::BOLD)), Span::raw(" ")];
        let toast = self.toast.clone();
        let right = match &toast {
            Some((msg, error, _)) => Span::styled(format!(" {msg} "), Style::new().fg(if *error { Color::Red } else { Color::Green })),
            None => Span::raw(""),
        };
        let budget = (area.width as usize).saturating_sub(badge.width() + 1 + right.content.width());
        spans.push(Span::styled(fit(hints, budget), dim()));
        let used: usize = spans.iter().map(|s| s.content.width()).sum();
        spans.push(Span::raw(" ".repeat((area.width as usize).saturating_sub(used + right.content.width()))));
        spans.push(right);
        f.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    // ------------------------------------------------------------------ //
    // Fenêtres (palette, message de commit, branches, confirmation…)
    // ------------------------------------------------------------------ //

    fn render_modal(&mut self, f: &mut Frame, area: Rect) {
        if let Modal::Setup(setup) = &mut self.modal {
            render_setup(f, area, setup, &mut self.hit, Instant::now());
            return;
        }
        if matches!(self.modal, Modal::HelixDownload) {
            render_helix_download(f, area, self.helix_dl.as_ref(), &mut self.hit);
            return;
        }
        if let Modal::Help { scroll } = &mut self.modal {
            let rect = centered(area, HELP_SIZE.0, HELP_SIZE.1);
            self.hit.modal_rect = Some(rect);
            f.render_widget(Clear, rect);
            let b = block(i18n::tr("Aide — Sidetty"), true)
                .title_bottom(Line::from(Span::styled(format!(" {} ", i18n::tr("Échap : fermer")), dim())).right_aligned());
            let inner = b.inner(rect);
            f.render_widget(b, rect);
            let lines = help_lines();
            let max_scroll = lines.len().saturating_sub(inner.height as usize).min(u16::MAX as usize) as u16;
            *scroll = (*scroll).min(max_scroll);
            f.render_widget(Paragraph::new(lines).scroll((*scroll, 0)), inner);
            return;
        }
        match &self.modal {
            Modal::None | Modal::Setup(_) | Modal::PaneMode { .. } | Modal::HelixDownload | Modal::Help { .. } => {}
            Modal::Palette { filter, selected, kind } => {
                let entries = filter_entries(self.palette_entries(*kind), &filter.text);
                let rect = centered(area, PALETTE_SIZE.0, PALETTE_SIZE.1);
                self.hit.modal_rect = Some(rect);
                f.render_widget(Clear, rect);
                let title = match *kind {
                    PaletteKind::Themes => i18n::tr("Thème"),
                    PaletteKind::AgentHistory => i18n::tr("Agents — historique"),
                    PaletteKind::Commands => i18n::tr("Commandes"),
                };
                let b = block(title, true)
                    .title_bottom(Line::from(Span::styled(palette_footer(), dim())).right_aligned());
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                let [field, list_area] = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(inner);
                if field.width >= 2 {
                    f.buffer_mut().set_string(field.x, field.y, "› ", Style::new().fg(ACCENT));
                }
                let field_input = Rect::new(field.x + 2, field.y, field.width.saturating_sub(2), 1);
                if filter.text.is_empty() {
                    if field_input.width > 0 {
                        let hint = fit(palette_hint(*kind), field_input.width as usize);
                        f.buffer_mut().set_stringn(field_input.x, field_input.y, &hint, field_input.width as usize, dim());
                        f.set_cursor_position(Position::new(field_input.x, field_input.y));
                    }
                } else {
                    render_input(f, filter, field_input, true);
                }
                let height = list_area.height as usize;
                let width = list_area.width as usize;
                let selected = (*selected).min(entries.len().saturating_sub(1));
                let offset = selected.saturating_sub(height.saturating_sub(1));
                let mut lines = Vec::new();
                if entries.is_empty() {
                    let empty_msg = if *kind == PaletteKind::AgentHistory {
                        i18n::tr("Aucun agent récent pour ce projet")
                    } else {
                        i18n::tr("Aucune commande ne correspond")
                    };
                    lines.push(Line::from(Span::styled(empty_msg, dim())));
                }
                for (i, entry) in entries.iter().enumerate().skip(offset).take(height) {
                    lines.push(list_line(
                        vec![Span::raw(entry.label.clone())],
                        vec![Span::styled(entry.keys.to_string(), Style::new().fg(ACCENT))],
                        width,
                        i == selected,
                    ));
                    self.hit.palette_items.push((i, Rect::new(list_area.x, list_area.y + (i - offset) as u16, list_area.width, 1)));
                }
                f.render_widget(Paragraph::new(lines), list_area);
            }
            Modal::Message { input, amend } => {
                let rect = centered(area, MESSAGE_SIZE.0, MESSAGE_SIZE.1);
                f.render_widget(Clear, rect);
                let title = if *amend { i18n::tr("Modifier le dernier commit (amend)") } else { i18n::tr("Message de commit") };
                let b = block(title, true);
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                let [info, text_area, help] = Layout::vertical([Constraint::Length(1), Constraint::Min(1), Constraint::Length(2)]).areas(inner);
                let st = self.project().and_then(|p| p.status.as_ref());
                let branch = st.and_then(|s| s.branch.as_deref()).map(git::display_ref).unwrap_or_else(|| "HEAD".into());
                let info_text = match st {
                    Some(s) if !s.staged.is_empty() => {
                        i18n::tr_n(
                            "Sur « {branch} » · {n} fichier indexé",
                            "Sur « {branch} » · {n} fichiers indexés",
                            s.staged.len() as u64,
                            &[("branch", &branch)],
                        )
                    }
                    Some(s) if s.has_changes() => {
                        i18n::trf("Sur « {branch} » · rien d'indexé : toutes les modifications seront incluses", &[("branch", &branch)])
                    }
                    _ => i18n::trf("Sur « {branch} » · aucune modification", &[("branch", &branch)]),
                };
                f.render_widget(Paragraph::new(Span::styled(fit(&info_text, info.width as usize), dim())), info);
                render_input(f, input, text_area, true);
                f.render_widget(Paragraph::new(message_help_lines(self.ai_busy)), help);
            }
            Modal::AddProject { input } => {
                let rect = centered(area, ADD_PROJECT_SIZE.0, ADD_PROJECT_SIZE.1);
                f.render_widget(Clear, rect);
                let b = block(i18n::tr("Ajouter un projet"), true);
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                let [field, help] = Layout::vertical([Constraint::Length(2), Constraint::Length(1)]).areas(inner);
                render_input(f, input, field, true);
                f.render_widget(Paragraph::new(Span::styled(add_project_help(), dim())), help);
            }
            Modal::NewWorktree { branch, folder, focus, branches, selected, loading, .. } => {
                let rect = centered(area, NEW_WORKTREE_SIZE.0, NEW_WORKTREE_SIZE.1);
                f.render_widget(Clear, rect);
                let b = block(i18n::tr("Nouveau worktree"), true);
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                let [explain, _, branch_lbl, branch_area, folder_lbl, folder_area, list_area, help] = Layout::vertical([
                    Constraint::Length(2),
                    Constraint::Length(1),
                    Constraint::Length(1),
                    Constraint::Length(1),
                    Constraint::Length(1),
                    Constraint::Length(1),
                    Constraint::Min(1),
                    Constraint::Length(1),
                ])
                .areas(inner);
                // Ce qu'est un worktree, pour qui découvre Git.
                f.render_widget(Paragraph::new(Span::styled(new_worktree_explanation(), dim())).wrap(Wrap { trim: true }), explain);
                let branch_active = *focus == WorktreeField::Branch;
                let folder_active = *focus == WorktreeField::Folder;
                let lbl_style = |active: bool| {
                    if active { Style::new().fg(ACCENT).add_modifier(Modifier::BOLD) } else { dim() }
                };
                f.render_widget(Paragraph::new(Span::styled(i18n::tr("Branche"), lbl_style(branch_active))), branch_lbl);
                f.buffer_mut().set_string(branch_area.x, branch_area.y, "› ", lbl_style(branch_active));
                let branch_in = Rect::new(branch_area.x + 2, branch_area.y, branch_area.width.saturating_sub(2), 1);
                render_input(f, branch, branch_in, branch_active);

                f.render_widget(Paragraph::new(Span::styled(i18n::tr("Dossier"), lbl_style(folder_active))), folder_lbl);
                f.buffer_mut().set_string(folder_area.x, folder_area.y, "› ", lbl_style(folder_active));
                let folder_in = Rect::new(folder_area.x + 2, folder_area.y, folder_area.width.saturating_sub(2), 1);
                render_input(f, folder, folder_in, folder_active);

                let suggestions = filter_branches(branches, &branch.text);
                let width = list_area.width as usize;
                let height = list_area.height as usize;
                let selected = (*selected).min(suggestions.len().saturating_sub(1));
                let offset = selected.saturating_sub(height.saturating_sub(1));
                let mut lines = Vec::new();
                if *loading {
                    lines.push(Line::from(Span::styled(i18n::tr("Chargement…"), dim())));
                } else {
                    for (i, br) in suggestions.iter().enumerate().skip(offset).take(height) {
                        let name_style = if br.remote { Style::new().fg(Color::Magenta) } else { Style::new() };
                        let mut right = Vec::new();
                        if let Some(wt_path) = &br.worktree_path {
                            let fname = wt_path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| wt_path.display().to_string());
                            right.push(Span::styled(format!("⎇ {}", fit(&git::display_ref(&fname), 20)), dim()));
                        }
                        lines.push(list_line(
                            vec![Span::raw("  "), Span::styled(git::display_ref(&br.name), name_style)],
                            right,
                            width,
                            branch_active && i == selected,
                        ));
                    }
                }
                f.render_widget(Paragraph::new(lines), list_area);
                f.render_widget(Paragraph::new(Span::styled(new_worktree_help(), dim())), help);
            }
            Modal::OpenWorktree { list, selected, loading, .. } => {
                let rect = centered(area, OPEN_WORKTREE_SIZE.0, OPEN_WORKTREE_SIZE.1);
                f.render_widget(Clear, rect);
                let b = block(i18n::tr("Ouvrir un worktree"), true);
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                let [list_area, help] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
                let width = list_area.width as usize;
                let height = list_area.height as usize;
                let selected = (*selected).min(list.len().saturating_sub(1));
                let offset = selected.saturating_sub(height.saturating_sub(1));
                let mut lines = Vec::new();
                if *loading {
                    lines.push(Line::from(Span::styled(i18n::tr("Chargement…"), dim())));
                } else if list.is_empty() {
                    lines.push(Line::from(Span::styled(i18n::tr("Aucun autre worktree"), dim())));
                } else {
                    for (i, wt) in list.iter().enumerate().skip(offset).take(height) {
                        let label = if let Some(b) = &wt.branch {
                            git::display_ref(b)
                        } else if wt.detached {
                            let sha: String = wt.head.as_deref().unwrap_or("").chars().take(7).collect();
                            i18n::trf("HEAD détachée · {sha}", &[("sha", &sha)])
                        } else {
                            wt.path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| wt.path.display().to_string())
                        };
                        let name_style = if wt.prunable { dim() } else { Style::new().add_modifier(Modifier::BOLD) };
                        let path_text = util::shorten_home(&wt.path);
                        let mut right = vec![Span::styled(fit(&path_text, width / 2), dim())];
                        if wt.prunable {
                            right.insert(0, Span::styled(format!("{} ", i18n::tr("(supprimé)")), dim()));
                        }
                        lines.push(list_line(
                            vec![Span::styled("⎇ ", dim()), Span::styled(label, name_style)],
                            right,
                            width,
                            i == selected,
                        ));
                    }
                }
                f.render_widget(Paragraph::new(lines), list_area);
                f.render_widget(Paragraph::new(Span::styled(open_worktree_help(), dim())), help);
            }
            Modal::RenameTab { input, .. } => {
                let rect = centered(area, RENAME_TAB_SIZE.0, RENAME_TAB_SIZE.1);
                f.render_widget(Clear, rect);
                let b = block(i18n::tr("Renommer l'onglet"), true);
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                let [field, help] = Layout::vertical([Constraint::Length(2), Constraint::Length(1)]).areas(inner);
                render_input(f, input, field, true);
                f.render_widget(Paragraph::new(Span::styled(rename_tab_help(), dim())), help);
            }
            Modal::Branches { filter, list, selected, loading } => {
                let rect = centered(area, BRANCHES_SIZE.0, BRANCHES_SIZE.1);
                f.render_widget(Clear, rect);
                let b = block(i18n::tr("Branches"), true);
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                let [field, list_area, help] = Layout::vertical([Constraint::Length(1), Constraint::Min(1), Constraint::Length(2)]).areas(inner);
                if field.width >= 2 {
                    f.buffer_mut().set_string(field.x, field.y, "› ", Style::new().fg(ACCENT));
                }
                let field_input = Rect::new(field.x + 2, field.y, field.width.saturating_sub(2), 1);
                if filter.text.is_empty() {
                    if field_input.width > 0 {
                        let hint = fit(branches_hint(), field_input.width as usize);
                        f.buffer_mut().set_stringn(field_input.x, field_input.y, &hint, field_input.width as usize, dim());
                        f.set_cursor_position(Position::new(field_input.x, field_input.y));
                    }
                } else {
                    render_input(f, filter, field_input, true);
                }
                let visible = filter_branches(list, &filter.text);
                let width = list_area.width as usize;
                let height = list_area.height as usize;
                let selected = (*selected).min(visible.len().saturating_sub(1));
                let offset = selected.saturating_sub(height.saturating_sub(1));
                let mut lines = Vec::new();
                if *loading {
                    lines.push(Line::from(Span::styled(i18n::tr("Chargement…"), dim())));
                } else if visible.is_empty() {
                    let name = filter.text.trim();
                    lines.push(Line::from(Span::styled(
                        if name.is_empty() {
                            i18n::tr("Aucune branche").to_string()
                        } else {
                            i18n::trf("Entrée : créer la branche « {name} »", &[("name", name)])
                        },
                        Style::new().fg(Color::Green),
                    )));
                }
                for (i, branch) in visible.iter().enumerate().skip(offset).take(height) {
                    let mark = if branch.current { Span::styled("✓ ", Style::new().fg(Color::Green)) } else { Span::raw("  ") };
                    let name_style = if branch.remote { Style::new().fg(Color::Magenta) } else { Style::new().add_modifier(Modifier::BOLD) };
                    let mut right = Vec::new();
                    if !branch.current {
                        if let Some(wt_path) = &branch.worktree_path {
                            let fname = wt_path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| wt_path.display().to_string());
                            right.push(Span::styled(format!("⎇ {} ", fit(&fname, 18)), Style::new().fg(ACCENT)));
                        }
                    }
                    if branch.merged && !branch.current && !branch.remote {
                        right.push(Span::styled(format!("{} ", i18n::tr("fusionnée")), Style::new().fg(Color::Green)));
                    }
                    if let Some(up) = &branch.upstream {
                        right.push(Span::styled(format!("→ {} ", fit(up, 18)), dim()));
                    }
                    right.push(Span::styled(util::relative_short(branch.date), dim()));
                    lines.push(list_line(
                        vec![mark, Span::styled(git::display_ref(&branch.name), name_style), Span::raw("  "), Span::styled(branch.subject.clone(), dim())],
                        right,
                        width,
                        i == selected,
                    ));
                }
                f.render_widget(Paragraph::new(lines), list_area);
                f.render_widget(Paragraph::new(branches_help_lines()), help);
            }
            Modal::NestedLaunch { dirs, remember, selected, .. } => {
                let rect = centered(area, 74, 11);
                self.hit.modal_rect = Some(rect);
                f.render_widget(Clear, rect);
                let b = block(i18n::tr("sidetty lancé dans sidetty"), true).title_bottom(
                    Line::from(Span::styled(
                        format!(" {} ", i18n::tr("←/→ choisir · Espace mémoriser · Entrée valider · Échap annuler")),
                        dim(),
                    ))
                    .right_aligned(),
                );
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                if inner.width < 20 || inner.height < 7 {
                    return;
                }
                let names = dirs.iter().map(|d| util::shorten_home(d)).collect::<Vec<_>>().join(", ");
                let text = vec![
                    Line::from(i18n::tr("sidetty a été lancé dans un terminal de sidetty. Où l'ouvrir ?")),
                    Line::from(Span::styled(names, Style::new().fg(ACCENT).add_modifier(Modifier::BOLD))),
                ];
                let text_area = Rect::new(inner.x + 1, inner.y, inner.width - 2, 3);
                f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), text_area);
                let (y, mut x) = (inner.y + 4, inner.x + 1);
                for (choice, label) in [
                    (NestedChoice::Here, i18n::tr("Dans ce terminal")),
                    (NestedChoice::Window, i18n::tr("Dans une nouvelle fenêtre")),
                ] {
                    let label = format!(" {label} ");
                    let w = label.width() as u16;
                    if x + w > inner.right() {
                        break;
                    }
                    let style = if choice == *selected {
                        Style::new().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD)
                    } else {
                        Style::new().fg(Color::Black).bg(Color::Gray)
                    };
                    f.buffer_mut().set_string(x, y, &label, style);
                    self.hit.nested_buttons.push((choice, Rect::new(x, y, w, 1)));
                    x += w + 3;
                }
                let check = format!("{} {}", if *remember { "[x]" } else { "[ ]" }, i18n::tr("Mémoriser ce choix"));
                let check_w = (check.width() as u16).min(inner.width - 2);
                f.buffer_mut().set_stringn(inner.x + 1, inner.y + 6, &check, check_w as usize, Style::new());
                self.hit.nested_remember = Some(Rect::new(inner.x + 1, inner.y + 6, check_w, 1));
                if inner.height > 7 {
                    let hint = i18n::tr("Modifiable ensuite dans config.toml : nested_launch");
                    f.buffer_mut().set_stringn(inner.x + 1, inner.y + 7, hint, (inner.width - 2) as usize, dim());
                }
            }
            Modal::SwitchGuard { title, body, selected, .. } => {
                let rect = centered(area, 76, 12);
                self.hit.modal_rect = Some(rect);
                f.render_widget(Clear, rect);
                let b = block(title, true).title_bottom(
                    Line::from(Span::styled(format!(" {} ", i18n::tr("←/→ choisir · Entrée valider · Échap annuler")), dim())).right_aligned(),
                );
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                if inner.width < 20 || inner.height < 4 {
                    return;
                }
                let text_area = Rect::new(inner.x + 1, inner.y, inner.width - 2, inner.height.saturating_sub(2));
                f.render_widget(Paragraph::new(body.clone()).wrap(Wrap { trim: false }), text_area);
                let (y, mut x) = (inner.bottom() - 1, inner.x + 1);
                for (choice, key, label) in [
                    (SwitchChoice::Worktree, "w", i18n::tr("Ouvrir dans un worktree")),
                    (SwitchChoice::Switch, i18n::tr("b"), i18n::tr("Basculer quand même")),
                    (SwitchChoice::Cancel, i18n::tr("Échap"), i18n::tr("Annuler")),
                ] {
                    let label = format!(" {key} · {label} ");
                    let w = label.width() as u16;
                    if x + w > inner.right() {
                        break;
                    }
                    let style = match (choice == *selected, choice) {
                        (true, SwitchChoice::Switch) => Style::new().fg(Color::Black).bg(Color::Red).add_modifier(Modifier::BOLD),
                        (true, _) => Style::new().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD),
                        (false, _) => Style::new().fg(Color::Black).bg(Color::Gray),
                    };
                    f.buffer_mut().set_string(x, y, &label, style);
                    self.hit.switch_buttons.push((choice, Rect::new(x, y, w, 1)));
                    x += w + 2;
                }
            }
            Modal::Confirm { title, body, .. } => {
                let rect = centered(area, 70, 8);
                f.render_widget(Clear, rect);
                let b = block(title, true);
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                let text = vec![
                    Line::from(body.clone()),
                    Line::from(""),
                    Line::from(vec![
                        Span::styled(format!(" {} ", i18n::tr("o")), Style::new().fg(Color::Black).bg(Color::Red).add_modifier(Modifier::BOLD)),
                        Span::raw(format!(" {}    ", i18n::tr("oui"))),
                        Span::styled(format!(" {} ", i18n::tr("n")), Style::new().fg(Color::Black).bg(Color::Gray).add_modifier(Modifier::BOLD)),
                        Span::raw(format!(" {}", i18n::tr("non"))),
                    ]),
                ];
                f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), inner);
            }
            Modal::Error { title, body, scroll } => {
                let rect = centered(area, 90, 16);
                self.hit.modal_rect = Some(rect);
                f.render_widget(Clear, rect);
                let b = Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(Style::new().fg(Color::Red))
                    .title(Span::styled(format!(" {title} "), Style::new().fg(Color::Red).add_modifier(Modifier::BOLD)))
                    .title_bottom(Line::from(Span::styled(format!(" {} ", i18n::tr("Échap : fermer")), dim())).right_aligned());
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                f.render_widget(Paragraph::new(body.clone()).wrap(Wrap { trim: false }).scroll((*scroll, 0)), inner);
            }
            Modal::Instructions { targets, selected } => {
                let rect = centered(area, INSTRUCTIONS_SIZE.0, INSTRUCTIONS_SIZE.1);
                f.render_widget(Clear, rect);
                let b = block(i18n::tr("Instructions pour les IA"), true)
                    .title_bottom(Line::from(Span::styled(format!(" {} ", instructions_footer()), dim())).right_aligned());
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                let target_rows = (targets.len().max(1) as u16) + 2;
                let [body_area, targets_area] = Layout::vertical([Constraint::Min(4), Constraint::Length(target_rows)]).areas(inner);
                let mut text_lines: Vec<Line> = agents::INSTRUCTIONS_TEXT.lines().map(|l| Line::from(l.to_string())).collect();
                if text_lines.len() > body_area.height as usize {
                    // Petit terminal : la suite est signalée, et « copier » prend le texte entier.
                    text_lines.truncate(body_area.height.saturating_sub(1) as usize);
                    text_lines.push(Line::from(Span::styled("…", dim())));
                }
                f.render_widget(Paragraph::new(text_lines).wrap(Wrap { trim: false }), body_area);
                let mut tlines = vec![Line::from(""), Line::from(Span::styled(i18n::tr("Ajouter à…"), Style::new().add_modifier(Modifier::BOLD)))];
                if targets.is_empty() {
                    tlines.push(Line::from(Span::styled(i18n::tr("Aucun fichier d'instructions existant détecté"), dim())));
                } else {
                    let w = targets_area.width as usize;
                    for (i, target) in targets.iter().enumerate() {
                        let shown = util::shorten_home(&target.path);
                        tlines.push(list_line(
                            vec![Span::raw(format!("  {} — {shown}", target.label))],
                            vec![],
                            w,
                            i == *selected,
                        ));
                    }
                }
                f.render_widget(Paragraph::new(tlines), targets_area);
            }
            Modal::ContextMenu { x, y, items, selected, .. } => {
                // Libellé à gauche, raccourci à droite (séparés d'au moins 3 espaces).
                let max_label = items
                    .iter()
                    .filter_map(|it| match it {
                        ContextEntry::Item { label, shortcut, .. } if shortcut.is_empty() => Some(label.width()),
                        ContextEntry::Item { label, shortcut, .. } => Some(label.width() + 3 + shortcut.width()),
                        ContextEntry::Separator => None,
                    })
                    .max()
                    .unwrap_or(10);
                let w = ((max_label + 4) as u16).min(area.width);
                let h = ((items.len() + 2) as u16).min(area.height);
                if w < 3 || h < 3 {
                    return;
                }
                let rx = (*x).min(area.right().saturating_sub(w)).max(area.x);
                let ry = (*y).min(area.bottom().saturating_sub(h)).max(area.y);
                let rect = Rect::new(rx, ry, w, h);
                self.hit.context_menu_rect = Some(rect);
                f.render_widget(Clear, rect);
                let b = Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(Style::new().fg(ACCENT));
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                let inner_w = inner.width as usize;
                let buf = f.buffer_mut();
                for (i, item) in items.iter().enumerate().take(inner.height as usize) {
                    let row_y = inner.y + i as u16;
                    match item {
                        ContextEntry::Separator => {
                            buf.set_string(inner.x, row_y, "─".repeat(inner_w), dim());
                        }
                        ContextEntry::Item { label, shortcut, enabled, .. } => {
                            let row_rect = Rect::new(inner.x, row_y, inner.width, 1);
                            self.hit.context_menu_items.push((i, row_rect));
                            let left = format!(" {label}");
                            let right = if shortcut.is_empty() { String::new() } else { format!("{shortcut} ") };
                            let gap = inner_w.saturating_sub(left.width() + right.width());
                            let text = fit(&format!("{left}{}{right}", " ".repeat(gap)), inner_w);
                            let padded = format!("{text}{}", " ".repeat(inner_w.saturating_sub(text.width())));
                            let style = if !*enabled {
                                dim()
                            } else if i == *selected {
                                Style::new().add_modifier(Modifier::REVERSED)
                            } else {
                                Style::new()
                            };
                            buf.set_string(inner.x, row_y, padded, style);
                            // Raccourci atténué, sauf sur la ligne sélectionnée (déjà en vidéo inverse).
                            if !right.is_empty() && gap > 0 && *enabled && i != *selected {
                                let rx = inner.x + (inner_w - right.width()) as u16;
                                buf.set_string(rx, row_y, &right, dim());
                            }
                        }
                    }
                }
            }
            Modal::Search { pane, input, not_found } => {
                if let Some((_, pane_rect)) = self.hit.panes.iter().find(|(id, _)| *id == *pane).copied() {
                    if pane_rect.width > 0 && pane_rect.height > 0 {
                        let bar = Rect::new(pane_rect.x, pane_rect.bottom() - 1, pane_rect.width, 1);
                        self.hit.search_bar = Some(bar);
                        render_search_bar(f, bar, input, *not_found);
                    }
                }
            }
            Modal::Hints { pane, hints, typed } => {
                let Some(&(_, pane_area)) = self.hit.panes.iter().find(|(id, _)| id == pane) else { return };
                if pane_area.width == 0 || pane_area.height == 0 {
                    return;
                }
                let offset = self.panes.get(pane).map(|p| p.display_offset() as i32).unwrap_or(0);
                let prefix = typed.to_ascii_lowercase();
                let vis_min = -offset;
                let vis_max = pane_area.height as i32 - 1 - offset;
                let max_col = pane_area.width as usize - 1;
                let buf = f.buffer_mut();

                // 1. Soulignement de tous les liens dont l'étiquette correspond au préfixe tapé.
                for hint in hints {
                    if !hint.label.starts_with(&prefix) {
                        continue;
                    }
                    let line_from = hint.start.line.0.max(vis_min);
                    let line_to = hint.end.line.0.min(vis_max);
                    if line_from > line_to {
                        continue;
                    }
                    for grid_line in line_from..=line_to {
                        let c_start = if grid_line == hint.start.line.0 { hint.start.column.0 } else { 0 };
                        let c_end = if grid_line == hint.end.line.0 { hint.end.column.0 } else { max_col };
                        let y = pane_area.y + (grid_line + offset) as u16;
                        for c in c_start..=c_end.min(max_col) {
                            buf[(pane_area.x + c as u16, y)].modifier |= Modifier::UNDERLINED;
                        }
                    }
                }

                // 2. Étiquette noir gras sur jaune par-dessus les premières cellules de chaque lien.
                let badge = Style::new().fg(Color::Black).bg(Color::Yellow).add_modifier(Modifier::BOLD);
                let mut glyph = String::with_capacity(4);
                for hint in hints {
                    if !hint.label.starts_with(&prefix) {
                        continue;
                    }
                    let (mut row, mut col) = if hint.start.line.0 + offset >= 0 {
                        ((hint.start.line.0 + offset) as u16, hint.start.column.0 as u16)
                    } else if hint.end.line.0 + offset >= 0 {
                        (0, 0)
                    } else {
                        continue;
                    };
                    for ch in hint.label.chars() {
                        if col >= pane_area.width {
                            col = 0;
                            row += 1;
                        }
                        if row >= pane_area.height {
                            break;
                        }
                        let x = pane_area.x + col;
                        let y = pane_area.y + row;
                        if buf[(x, y)].symbol().width() > 1 && col + 1 < pane_area.width {
                            buf[(x + 1, y)].set_symbol(" ");
                        }
                        glyph.clear();
                        glyph.push(ch);
                        buf[(x, y)].set_symbol(&glyph).set_style(badge);
                        col += 1;
                    }
                }
            }
            Modal::QuickOpen { project, filter, results, selected, loading } => {
                let rect = centered(area, QUICK_OPEN_SIZE.0, QUICK_OPEN_SIZE.1);
                self.hit.modal_rect = Some(rect);
                f.render_widget(Clear, rect);
                let b = block(i18n::tr("Ouvrir un fichier"), true)
                    .title_bottom(Line::from(Span::styled(quick_open_footer(self.path_links()), dim())).right_aligned());
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                let [field, list_area] = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(inner);
                if field.width >= 2 {
                    f.buffer_mut().set_string(field.x, field.y, "› ", Style::new().fg(ACCENT));
                }
                let field_input = Rect::new(field.x + 2, field.y, field.width.saturating_sub(2), 1);
                if filter.text.is_empty() {
                    if field_input.width > 0 {
                        let hint = fit(quick_open_hint(), field_input.width as usize);
                        f.buffer_mut().set_stringn(field_input.x, field_input.y, &hint, field_input.width as usize, dim());
                        f.set_cursor_position(Position::new(field_input.x, field_input.y));
                    }
                } else {
                    render_input(f, filter, field_input, true);
                }
                let height = list_area.height as usize;
                let width = list_area.width as usize;
                let mut lines = Vec::new();
                if *loading {
                    lines.push(Line::from(Span::styled(i18n::tr("Chargement…"), dim())));
                } else if results.is_empty() {
                    lines.push(Line::from(Span::styled(i18n::tr("Aucun fichier ne correspond"), dim())));
                } else if let Some(proj) = self.projects.iter().find(|p| p.path == *project) {
                    let files = proj.project_files.as_deref().unwrap_or(&[]);
                    let selected = (*selected).min(results.len().saturating_sub(1));
                    let offset = selected.saturating_sub(height.saturating_sub(1));
                    for (i, &file_idx) in results.iter().enumerate().skip(offset).take(height) {
                        let Some(rel_path) = files.get(file_idx) else { continue };
                        let (dir, name) = match rel_path.rfind('/') {
                            Some(pos) => (&rel_path[..pos], &rel_path[pos + 1..]),
                            None => ("", rel_path.as_str()),
                        };
                        let mut left = vec![Span::styled(name.to_string(), Style::new().add_modifier(Modifier::BOLD))];
                        if !dir.is_empty() {
                            left.push(Span::raw("  "));
                            left.push(Span::styled(dir.to_string(), dim()));
                        }
                        let mut right = Vec::new();
                        if let Some((code, group)) = proj.file_status.get(rel_path) {
                            right.push(Span::styled(
                                code.to_string(),
                                change_code_style(*group, *code).add_modifier(Modifier::BOLD),
                            ));
                        }
                        lines.push(list_line(left, right, width, i == selected));
                        self.hit.palette_items.push((i, Rect::new(list_area.x, list_area.y + (i - offset) as u16, list_area.width, 1)));
                    }
                }
                f.render_widget(Paragraph::new(lines), list_area);
            }
            Modal::ProjectSearch {
                engine,
                input,
                regex,
                matches,
                matched_query,
                matched_regex,
                truncated,
                timed_out,
                error,
                selected,
                searching,
                ..
            } => {
                let rect = centered(area, PROJECT_SEARCH_SIZE.0, PROJECT_SEARCH_SIZE.1);
                self.hit.modal_rect = Some(rect);
                f.render_widget(Clear, rect);
                let mode = if *regex { i18n::tr("Expression régulière") } else { i18n::tr("Texte") };
                let title = format!("{} — {mode}", i18n::tr("Rechercher"));
                let b = block(&title, true)
                    .title_bottom(Line::from(Span::styled(project_search_footer(self.path_links()), dim())).right_aligned());
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                if engine.is_none() {
                    let msg = i18n::tr("Installe ripgrep (rg) pour chercher hors d'un dépôt Git");
                    f.render_widget(Paragraph::new(Span::styled(msg, Style::new().fg(Color::Yellow))).wrap(Wrap { trim: true }), inner);
                    return;
                }
                let [field, info_area, list_area] = Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(1)]).areas(inner);
                if field.width >= 2 {
                    f.buffer_mut().set_string(field.x, field.y, "› ", Style::new().fg(ACCENT));
                }
                let field_input = Rect::new(field.x + 2, field.y, field.width.saturating_sub(2), 1);
                if input.text.is_empty() {
                    if field_input.width > 0 {
                        let hint = fit(project_search_hint(), field_input.width as usize);
                        f.buffer_mut().set_stringn(field_input.x, field_input.y, &hint, field_input.width as usize, dim());
                        f.set_cursor_position(Position::new(field_input.x, field_input.y));
                    }
                } else {
                    render_input(f, input, field_input, true);
                }

                let info_w = info_area.width as usize;
                let info_line = if let Some(err) = error {
                    let first = err.lines().find(|l| !l.trim().is_empty()).unwrap_or(err.as_str()).trim();
                    Line::from(Span::styled(fit(first, info_w), Style::new().fg(Color::Red)))
                } else if *searching {
                    Line::from(Span::styled(i18n::tr("Chargement…"), dim()))
                } else if *timed_out {
                    let msg = i18n::trf("{label} : délai dépassé ({secs} s).", &[("label", i18n::tr("Rechercher")), ("secs", "10")]);
                    Line::from(Span::styled(fit(&msg, info_w), Style::new().fg(Color::Yellow)))
                } else if input.text.chars().count() >= 2 {
                    if matches.is_empty() {
                        Line::from(Span::styled(i18n::tr("Aucun résultat"), dim()))
                    } else {
                        let count = i18n::tr_n("{n} résultat", "{n} résultats", matches.len() as u64, &[]);
                        if *truncated {
                            let trunc = i18n::trf("Résultats tronqués à {n}", &[("n", &matches.len().to_string())]);
                            Line::from(vec![
                                Span::styled(count, dim()),
                                Span::styled(" · ", dim()),
                                Span::styled(trunc, Style::new().fg(Color::Yellow)),
                            ])
                        } else {
                            Line::from(Span::styled(count, dim()))
                        }
                    }
                } else {
                    // Rien de tapé : dire ce que fait cette fenêtre.
                    Line::from(Span::styled(fit(i18n::tr("Texte à chercher dans tous les fichiers du projet (2 caractères au moins)"), info_w), dim()))
                };
                f.render_widget(Paragraph::new(info_line), info_area);

                let height = list_area.height as usize;
                let width = list_area.width as usize;
                let selected = (*selected).min(matches.len().saturating_sub(1));
                let offset = selected.saturating_sub(height.saturating_sub(1));
                let mut lines = Vec::new();
                for (i, m) in matches.iter().enumerate().skip(offset).take(height) {
                    let show_path = i == offset || i == 0 || matches[i - 1].path != m.path;
                    let mut left = if show_path {
                        vec![
                            Span::styled(m.path.clone(), Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
                            Span::styled(format!(":{}", m.line), dim()),
                            Span::raw("  "),
                        ]
                    } else {
                        vec![Span::styled(format!("  :{}", m.line), dim()), Span::raw("  ")]
                    };
                    let (snippet, ranges) = search::display_snippet(m, matched_query, *matched_regex);
                    left.extend(highlighted_spans(&snippet, &ranges));
                    lines.push(list_line(left, vec![], width, i == selected));
                    self.hit.palette_items.push((i, Rect::new(list_area.x, list_area.y + (i - offset) as u16, list_area.width, 1)));
                }
                f.render_widget(Paragraph::new(lines), list_area);
            }
        }
    }
}

fn highlighted_spans(text: &str, ranges: &[(usize, usize)]) -> Vec<Span<'static>> {
    if ranges.is_empty() {
        return vec![Span::raw(text.to_string())];
    }
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut spans = Vec::new();
    let mut cur = 0usize;
    let hi = Style::new().fg(Color::Black).bg(Color::Yellow).add_modifier(Modifier::BOLD);
    for &(s, e) in ranges {
        let s = s.min(len);
        let e = e.min(len);
        if s >= e || e <= cur {
            continue;
        }
        let s = s.max(cur);
        if s > cur {
            spans.push(Span::raw(chars[cur..s].iter().collect::<String>()));
        }
        spans.push(Span::styled(chars[s..e].iter().collect::<String>(), hi));
        cur = e;
    }
    if cur < len {
        spans.push(Span::raw(chars[cur..].iter().collect::<String>()));
    }
    spans
}

/// Estime le nombre de lignes nécessaires après retour à la ligne par mots.
fn wrapped_lines(text: &str, width: usize) -> u16 {
    if width == 0 || text.is_empty() {
        return 0;
    }
    let mut lines = 1usize;
    let mut cur = 0usize;
    for word in text.split_whitespace() {
        let w = word.width();
        if cur == 0 {
            cur = w;
        } else if cur + 1 + w <= width {
            cur += 1 + w;
        } else {
            lines += 1;
            cur = w;
        }
    }
    lines as u16
}

/// Texte secondaire de l'assistant (descriptions, étape, « Passer »…) : couleur de texte normale.
/// Le gris de `dim()` (couleur 8 de la palette) est trop pâle sur fond sombre, et se confond
/// avec le fond de certains thèmes (solarized-dark) ou de certains terminaux.
fn setup_text() -> Style {
    Style::new()
}

/// Dessine l'assistant de premier lancement en plein écran (carte centrée d'au plus 72 colonnes).
/// Renvoie la zone de la carte, ou `None` si le terminal est trop petit (< 40 × 14).
pub fn render_setup(f: &mut Frame, area: Rect, setup: &mut SetupState, hit: &mut HitMap, now: Instant) -> Option<Rect> {
    f.render_widget(Clear, area);
    if area.width == 0 || area.height == 0 {
        return None;
    }
    if area.width < 40 || area.height < 14 {
        let msg = i18n::tr("Agrandis la fenêtre pour l'assistant · Échap : passer");
        let lines_needed = wrapped_lines(msg, area.width as usize).min(area.height);
        let y = area.y + area.height.saturating_sub(lines_needed) / 2;
        let msg_area = Rect::new(area.x, y, area.width, area.bottom().saturating_sub(y));
        f.render_widget(Paragraph::new(Span::styled(msg, setup_text())).centered().wrap(Wrap { trim: true }), msg_area);
        return None;
    }

    let card_w = area.width.min(72);
    let card_h = area.height.min(30);
    let card = Rect::new(area.x + (area.width - card_w) / 2, area.y + (area.height - card_h) / 2, card_w, card_h);
    let title = if setup.first_run {
        i18n::tr("Bienvenue dans Sidetty")
    } else {
        i18n::tr("Assistant de configuration")
    };
    let b = block(title, true);
    let inner = b.inner(card);
    f.render_widget(b, card);

    let pad: u16 = if inner.width >= 50 { 2 } else if inner.width >= 42 { 1 } else { 0 };
    let content = Rect::new(inner.x + pad, inner.y, inner.width.saturating_sub(pad * 2), inner.height);
    if content.width == 0 || content.height < 4 {
        return Some(card);
    }

    let (bw, bh) = logo::big_size();
    let (sw, sh) = logo::small_size();
    let logo_h: u16 = if content.width >= bw && content.height >= bh + 1 + 14 {
        bh + 1
    } else if content.width >= sw && content.height >= sh + 1 + 12 {
        sh + 1
    } else {
        0
    };
    let spacer_h: u16 = if content.height >= 16 { 1 } else { 0 };
    let [logo_area, progress_area, body_area, _spacer, footer_area] = Layout::vertical([
        Constraint::Length(logo_h),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(spacer_h),
        Constraint::Length(1),
    ])
    .areas(content);

    if logo_h > 0 {
        let draw_rect = Rect::new(logo_area.x, logo_area.y, logo_area.width, logo_h.saturating_sub(1));
        logo::draw_revealed(f.buffer_mut(), draw_rect, Tone::Vivid, false, Some(setup.logo_progress(now)));
    }

    let step_str = setup.step.number().to_string();
    let total_str = setup::STEP_COUNT.to_string();
    let step_label = i18n::trf("Étape {step} sur {total}", &[("step", &step_str), ("total", &total_str)]);
    let progress_line = Line::from(vec![
        Span::styled(setup.step.dots(), Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
        Span::raw("  "),
        Span::styled(step_label, setup_text()),
    ]);
    f.render_widget(Paragraph::new(progress_line), progress_area);

    match setup.step {
        Step::Language => render_setup_language(f, body_area, setup, hit),
        Step::Theme => render_setup_theme(f, body_area, setup, hit),
        Step::Agents => render_setup_agents(f, body_area, setup, hit),
        Step::Editor => render_setup_editor(f, body_area, setup, hit),
        Step::Opening => render_setup_opening(f, body_area, setup, hit),
        Step::Ready => render_setup_ready(f, body_area),
    }

    render_setup_footer(f, footer_area, setup.step, hit);
    Some(card)
}

/// Découpe un choix (case ou bouton radio) sur plusieurs lignes à la largeur `width`,
/// en alignant les lignes de continuation sous le texte (après `prefix`).
fn wrap_setup_choice(prefix: &str, label: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let prefix_w = prefix.width();
    if width <= prefix_w {
        let row = fit(&format!("{prefix}{label}"), width);
        let pad = " ".repeat(width.saturating_sub(row.width()));
        return vec![format!("{row}{pad}")];
    }
    let text_w = width - prefix_w;
    let wrapped = markdown::wrap_runs(&[(label.to_string(), Style::new())], text_w);
    if wrapped.is_empty() {
        return vec![format!("{prefix}{}", " ".repeat(width.saturating_sub(prefix_w)))];
    }
    let indent = " ".repeat(prefix_w);
    wrapped
        .into_iter()
        .enumerate()
        .map(|(i, line)| {
            let text: String = line.spans.into_iter().map(|s| s.content.into_owned()).collect();
            let head = if i == 0 { prefix } else { indent.as_str() };
            let raw = format!("{head}{text}");
            let pad = " ".repeat(width.saturating_sub(raw.width()));
            format!("{raw}{pad}")
        })
        .collect()
}

/// Dessine un choix potentiellement sur plusieurs lignes, inscrit toute sa hauteur dans
/// `hit.setup_items` et renvoie le nombre de lignes consommées.
#[allow(clippy::too_many_arguments)]
fn render_setup_choice(
    f: &mut Frame,
    x: u16,
    y: u16,
    width: u16,
    max_rows: u16,
    prefix: &str,
    label: &str,
    style: Style,
    idx: usize,
    hit: &mut HitMap,
) -> u16 {
    if max_rows == 0 || width == 0 {
        return 0;
    }
    let lines = wrap_setup_choice(prefix, label, width as usize);
    let drawn = (lines.len().min(max_rows as usize)) as u16;
    if drawn == 0 {
        return 0;
    }
    let styled: Vec<Line<'static>> = lines
        .into_iter()
        .take(drawn as usize)
        .map(|row| Line::from(Span::styled(row, style)))
        .collect();
    let rect = Rect::new(x, y, width, drawn);
    f.render_widget(Paragraph::new(styled), rect);
    hit.setup_items.push((idx, rect));
    drawn
}

fn render_setup_language(f: &mut Frame, area: Rect, setup: &SetupState, hit: &mut HitMap) {
    let w = area.width as usize;
    let mut y = area.y;
    let bottom = area.bottom();
    let buf_push = |f: &mut Frame, row_y: u16, line: Line<'static>| {
        if row_y < bottom {
            f.render_widget(Paragraph::new(line), Rect::new(area.x, row_y, area.width, 1));
        }
    };

    if area.height >= 10 {
        y += 1;
    }
    buf_push(f, y, Line::from(Span::styled(fit(i18n::tr("Langue"), w), Style::new().add_modifier(Modifier::BOLD))));
    y += 1;

    let desc = i18n::tr("Choisis la langue de l'interface. L'aperçu change en direct.");
    let desc_h = wrapped_lines(desc, w).min(2).min(bottom.saturating_sub(y + 3));
    if desc_h > 0 {
        f.render_widget(Paragraph::new(Span::styled(desc, setup_text())).wrap(Wrap { trim: true }), Rect::new(area.x, y, area.width, desc_h));
        y += desc_h;
    }
    if y + 4 <= bottom {
        y += 1;
    }

    let sys_name = setup::native_lang_name(setup.system_lang);
    let sys_label = i18n::trf("Langue du système (actuellement : {lang})", &[("lang", sys_name)]);
    let options: [&str; 3] = ["English", "Français", &sys_label];
    for (idx, label) in options.iter().enumerate() {
        let avail = bottom.saturating_sub(y);
        if avail == 0 {
            break;
        }
        let selected = idx == setup.language_idx;
        let prefix = if selected { " (●) " } else { " ( ) " };
        let style = if selected {
            Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else {
            Style::new()
        };
        y += render_setup_choice(f, area.x, y, area.width, avail, prefix, label, style, idx, hit);
    }
}

/// Étape « Clic sur un fichier » : aperçu à côté ou éditeur (réglage `path_links`).
fn render_setup_opening(f: &mut Frame, area: Rect, setup: &SetupState, hit: &mut HitMap) {
    let w = area.width as usize;
    let mut y = area.y;
    let bottom = area.bottom();
    if area.height >= 10 {
        y += 1;
    }
    if y < bottom {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(fit(i18n::tr("Clic sur un fichier"), w), Style::new().add_modifier(Modifier::BOLD)))),
            Rect::new(area.x, y, area.width, 1),
        );
        y += 1;
    }
    let desc = setup_opening_desc();
    let desc_h = wrapped_lines(desc, w).min(3).min(bottom.saturating_sub(y + 3));
    if desc_h > 0 {
        f.render_widget(Paragraph::new(Span::styled(desc, setup_text())).wrap(Wrap { trim: true }), Rect::new(area.x, y, area.width, desc_h));
        y += desc_h;
    }
    if y + 4 <= bottom {
        y += 1;
    }
    for (idx, label) in setup_opening_choices().iter().enumerate() {
        let avail = bottom.saturating_sub(y);
        if avail == 0 {
            break;
        }
        let selected = (idx == 1) == setup.open_in_editor;
        let prefix = if selected { " (●) " } else { " ( ) " };
        let style = if selected {
            Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else {
            Style::new()
        };
        y += render_setup_choice(f, area.x, y, area.width, avail, prefix, label, style, idx, hit);
    }
}

fn setup_opening_desc() -> &'static str {
    i18n::tr("Que faire quand tu cliques sur un fichier (chemin dans un terminal, fichiers du projet, ouverture rapide, recherche) ?")
}

fn setup_opening_choices() -> [&'static str; 2] {
    [
        i18n::tr("Aperçu à côté : lecture seule, avec coloration (bouton ✎ ou touche e pour l'éditeur)"),
        i18n::tr("Dans l'éditeur : le fichier s'ouvre directement pour être modifié"),
    ]
}

fn render_setup_theme(f: &mut Frame, area: Rect, setup: &mut SetupState, hit: &mut HitMap) {
    let w = area.width as usize;
    let mut y = area.y;
    let bottom = area.bottom();

    if area.height >= 12 {
        y += 1;
    }
    if y < bottom {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(fit(i18n::tr("Thème"), w), Style::new().add_modifier(Modifier::BOLD)))),
            Rect::new(area.x, y, area.width, 1),
        );
        y += 1;
    }

    let desc = i18n::tr("Choisis les couleurs de tes terminaux. Tu pourras changer plus tard : palette → Affichage : thème…");
    let sample_h: u16 = 3;
    let min_list_h: u16 = 3;
    let max_desc_h = bottom.saturating_sub(y + sample_h + min_list_h).min(2);
    let desc_h = wrapped_lines(desc, w).min(max_desc_h);
    if desc_h > 0 {
        f.render_widget(Paragraph::new(Span::styled(desc, setup_text())).wrap(Wrap { trim: true }), Rect::new(area.x, y, area.width, desc_h));
        y += desc_h;
    }

    let remaining = bottom.saturating_sub(y);
    let gap_h: u16 = if remaining >= sample_h + 6 { 1 } else { 0 };
    let list_h = remaining.saturating_sub(sample_h + gap_h) as usize;
    let total = setup.themes.len();
    if list_h > 0 && total > 0 {
        let theme_label = |idx: usize| -> &str {
            match &setup.themes[idx].name {
                Some(name) => name.as_str(),
                None => i18n::tr("Système (couleurs du terminal hôte)"),
            }
        };
        let heights: Vec<usize> = (0..total)
            .map(|i| wrap_setup_choice(" ( ) ", theme_label(i), w).len().max(1))
            .collect();

        if setup.theme_idx < setup.theme_scroll {
            setup.theme_scroll = setup.theme_idx;
        } else {
            while setup.theme_scroll < setup.theme_idx {
                let needed: usize = heights[setup.theme_scroll..=setup.theme_idx].iter().sum();
                if needed <= list_h {
                    break;
                }
                setup.theme_scroll += 1;
            }
        }
        if setup.theme_scroll >= total {
            setup.theme_scroll = total - 1;
        }

        let mut used_rows = 0usize;
        for idx in setup.theme_scroll..total {
            if used_rows >= list_h {
                break;
            }
            let avail = (list_h - used_rows) as u16;
            let selected = idx == setup.theme_idx;
            let prefix = if selected { " (●) " } else { " ( ) " };
            let style = if selected {
                Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else {
                Style::new()
            };
            let drawn = render_setup_choice(
                f,
                area.x,
                y + used_rows as u16,
                area.width,
                avail,
                prefix,
                theme_label(idx),
                style,
                idx,
                hit,
            );
            used_rows += drawn as usize;
        }
        y += list_h as u16;
    }

    y += gap_h;
    if y + sample_h <= bottom {
        let swatch_w = if w >= 28 { 3 } else { 2 };
        let block_str = " ".repeat(swatch_w);
        for row_idx in 0..2u16 {
            let mut spans = vec![Span::raw(" ")];
            for col in 0..8u8 {
                let ansi_idx = row_idx as u8 * 8 + col;
                spans.push(Span::styled(block_str.clone(), Style::new().bg(Color::Indexed(ansi_idx))));
            }
            f.render_widget(Paragraph::new(Line::from(spans)), Rect::new(area.x, y + row_idx, area.width, 1));
        }
        let sample_text = fit(&format!(" {}", i18n::tr("Texte d'exemple")), w);
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(sample_text, Style::new().fg(Color::Reset).bg(Color::Reset)))),
            Rect::new(area.x, y + 2, area.width, 1),
        );
    }
}

fn render_setup_agents(f: &mut Frame, area: Rect, setup: &SetupState, hit: &mut HitMap) {
    let w = area.width as usize;
    let mut y = area.y;
    let bottom = area.bottom();

    if area.height >= 12 {
        y += 1;
    }
    if y < bottom {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(fit(i18n::tr("Agents d'IA"), w), Style::new().add_modifier(Modifier::BOLD)))),
            Rect::new(area.x, y, area.width, 1),
        );
        y += 1;
    }

    if y < bottom {
        let prefix = if setup.agents_enabled { " [✓] " } else { " [ ] " };
        let label = i18n::tr("Afficher les agents qui travaillent pour tes projets (carré Agents)");
        let style = if setup.agents_sel == 0 {
            Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else {
            Style::new()
        };
        let avail = bottom.saturating_sub(y);
        y += render_setup_choice(f, area.x, y, area.width, avail, prefix, label, style, 0, hit);
    }

    let desc = i18n::tr("Un carré apparaît dans la barre latérale dès qu'un agent tourne en arrière-plan, pour suivre son journal en direct.");
    let reserve_after: u16 = if setup.agents_enabled {
        (setup.instruction_items.len().clamp(1, 3) as u16) + 1
    } else {
        0
    };
    let desc_budget = bottom.saturating_sub(y + reserve_after).min(2);
    let desc_h = wrapped_lines(desc, w).min(desc_budget);
    if desc_h > 0 {
        f.render_widget(Paragraph::new(Span::styled(desc, setup_text())).wrap(Wrap { trim: true }), Rect::new(area.x, y, area.width, desc_h));
        y += desc_h;
    }

    if !setup.agents_enabled || y >= bottom {
        return;
    }
    if y + reserve_after + 2 <= bottom {
        y += 1;
    }
    if y < bottom {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                fit(i18n::tr("Prévenir tes outils d'IA"), w),
                Style::new().add_modifier(Modifier::BOLD),
            ))),
            Rect::new(area.x, y, area.width, 1),
        );
        y += 1;
    }

    let sub = i18n::tr("Un court paragraphe est ajouté à leur fichier d'instructions pour qu'ils lancent leurs longues tâches là où tu peux les regarder.");
    let items_need = setup.instruction_items.len().max(1) as u16;
    let sub_budget = bottom.saturating_sub(y + items_need).min(2);
    let sub_h = wrapped_lines(sub, w).min(sub_budget);
    if sub_h > 0 {
        f.render_widget(Paragraph::new(Span::styled(sub, setup_text())).wrap(Wrap { trim: true }), Rect::new(area.x, y, area.width, sub_h));
        y += sub_h;
    }

    if setup.instruction_items.is_empty() {
        let empty = i18n::tr("Aucun fichier d'instructions trouvé. Tu pourras le faire plus tard : palette → Agents : instructions pour les IA.");
        let rem = bottom.saturating_sub(y);
        if rem > 0 {
            f.render_widget(Paragraph::new(Span::styled(empty, setup_text())).wrap(Wrap { trim: true }), Rect::new(area.x, y, area.width, rem));
        }
        return;
    }

    for (k, item) in setup.instruction_items.iter().enumerate() {
        let avail = bottom.saturating_sub(y);
        if avail == 0 {
            break;
        }
        let item_idx = k + 1;
        let prefix = if item.checked { " [✓] " } else { " [ ] " };
        let shown = util::shorten_home(&item.path);
        let suffix = if item.already_added {
            format!(" {}", i18n::tr("(déjà ajouté)"))
        } else {
            String::new()
        };
        let label = format!("{} — {shown}{suffix}", item.label);
        let selected = setup.agents_sel == item_idx;
        // Une entrée déjà ajoutée le dit dans son texte ; sélectionnée, elle n'est pas en gras.
        let style = match (selected, item.already_added) {
            (true, true) => Style::new().add_modifier(Modifier::REVERSED),
            (true, false) => Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD),
            (false, _) => setup_text(),
        };
        y += render_setup_choice(f, area.x, y, area.width, avail, prefix, &label, style, item_idx, hit);
    }
}

fn setup_editor_label(setup: &SetupState, idx: usize) -> String {
    let choice = &setup.editor_choices[idx];
    match choice.kind {
        EditorChoiceKind::Auto => {
            let sub = match setup.auto_editor.as_deref() {
                Some(cmd) => i18n::trf("actuellement : {cmd}", &[("cmd", cmd)]),
                None => i18n::tr("aucun éditeur trouvé").to_string(),
            };
            format!("{} — {sub}", i18n::tr("Automatique"))
        }
        EditorChoiceKind::Nano => {
            let status = if choice.installed {
                i18n::tr("installé")
            } else {
                i18n::tr("non installé")
            };
            let bin = choice.command.as_deref().unwrap_or("nano");
            format!("{} — {bin} · {status}", i18n::tr("nano (recommandé)"))
        }
        EditorChoiceKind::Helix => {
            let status = if choice.installed {
                i18n::tr("installé")
            } else {
                i18n::tr("non installé")
            };
            let bin = choice.command.as_deref().unwrap_or("hx");
            format!("{} — {bin} · {status}", i18n::tr("Helix (modal)"))
        }
        EditorChoiceKind::Current => {
            format!("{} — {}", i18n::tr("Garder la valeur actuelle"), choice.command.as_deref().unwrap_or(""))
        }
        EditorChoiceKind::Other(name) => {
            let status = if choice.installed {
                i18n::tr("installé")
            } else {
                i18n::tr("non installé")
            };
            let bin = choice.command.as_deref().unwrap_or("");
            format!("{name} — {bin} · {status}")
        }
    }
}

fn setup_helix_install_text(distro: Option<&str>, download: bool) -> String {
    if download {
        return i18n::trf(
            "À la fin, sidetty télécharge Helix ({size} Mo, version officielle) : rien à installer à la main.",
            &[("size", &editor::HELIX_DOWNLOAD_MB.to_string())],
        );
    }
    match editor::helix_install_hint(distro) {
        Some(cmd) => i18n::trf("À la fin, un terminal s'ouvre avec « {cmd} » déjà tapé : appuie sur Entrée pour installer Helix.", &[("cmd", cmd)]),
        None => i18n::tr("Voir https://docs.helix-editor.com/install.html").to_string(),
    }
}

fn render_setup_editor(f: &mut Frame, area: Rect, setup: &mut SetupState, hit: &mut HitMap) {
    let w = area.width as usize;
    let mut y = area.y;
    let bottom = area.bottom();

    if area.height >= 12 {
        y += 1;
    }
    if y < bottom {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(fit(i18n::tr("Éditeur"), w), Style::new().add_modifier(Modifier::BOLD)))),
            Rect::new(area.x, y, area.width, 1),
        );
        y += 1;
    }

    let hint_text = if setup.helix_install_needed() {
        Some(setup_helix_install_text(setup.distro.as_deref(), setup.helix_download))
    } else {
        setup.selected_editor_hint().map(String::from)
    };
    let hint_h: u16 = hint_text
        .as_deref()
        .map(|t| wrapped_lines(t, w).min(2))
        .unwrap_or(0);

    let desc = i18n::tr("Pour ouvrir un fichier (chemin cliqué, aperçu, panneau Git, recherche) dans un éditeur qui tourne dans un terminal de sidetty.");
    let min_list_h: u16 = 2;
    let max_desc_h = bottom.saturating_sub(y + hint_h + min_list_h).min(3);
    let desc_h = wrapped_lines(desc, w).min(max_desc_h);
    if desc_h > 0 {
        f.render_widget(Paragraph::new(Span::styled(desc, setup_text())).wrap(Wrap { trim: true }), Rect::new(area.x, y, area.width, desc_h));
        y += desc_h;
    }

    let total = setup.editor_choices.len();
    let labels: Vec<String> = (0..total).map(|i| setup_editor_label(setup, i)).collect();
    let heights: Vec<usize> = labels
        .iter()
        .map(|l| wrap_setup_choice(" ( ) ", l, w).len().max(1))
        .collect();
    let total_list_rows: u16 = heights.iter().sum::<usize>().min(u16::MAX as usize) as u16;

    let remaining = bottom.saturating_sub(y);
    let top_gap: u16 = if remaining >= total_list_rows + hint_h + 2 { 1 } else { 0 };
    y += top_gap;
    let remaining_after_top = bottom.saturating_sub(y);
    let hint_gap: u16 = if hint_h > 0 && remaining_after_top >= min_list_h + hint_h + 1 { 1 } else { 0 };
    let list_h = remaining_after_top.saturating_sub(hint_h + hint_gap) as usize;

    if list_h > 0 && total > 0 {
        if setup.editor_idx < setup.editor_scroll {
            setup.editor_scroll = setup.editor_idx;
        } else {
            while setup.editor_scroll < setup.editor_idx {
                let needed: usize = heights[setup.editor_scroll..=setup.editor_idx].iter().sum();
                if needed <= list_h {
                    break;
                }
                setup.editor_scroll += 1;
            }
        }
        if setup.editor_scroll >= total {
            setup.editor_scroll = total - 1;
        }

        let mut used_rows = 0usize;
        for idx in setup.editor_scroll..total {
            if used_rows >= list_h {
                break;
            }
            let avail = (list_h - used_rows) as u16;
            let selected = idx == setup.editor_idx;
            let prefix = if selected { " (●) " } else { " ( ) " };
            // Un Helix absent le dit dans son libellé (téléchargement proposé).
            let style = if selected { Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD) } else { setup_text() };
            let drawn = render_setup_choice(
                f,
                area.x,
                y + used_rows as u16,
                area.width,
                avail,
                prefix,
                &labels[idx],
                style,
                idx,
                hit,
            );
            used_rows += drawn as usize;
        }
        y += used_rows as u16;
    }

    if let Some(hint) = hint_text {
        let rem = bottom.saturating_sub(y);
        if rem > hint_h {
            y += 1;
        }
        let draw_h = bottom.saturating_sub(y).min(hint_h);
        if draw_h > 0 {
            f.render_widget(
                Paragraph::new(Span::styled(hint, Style::new().fg(ACCENT))).wrap(Wrap { trim: true }),
                Rect::new(area.x, y, area.width, draw_h),
            );
        }
    }
}

fn render_setup_ready(f: &mut Frame, area: Rect) {
    let w = area.width as usize;
    let mut y = area.y;
    let bottom = area.bottom();

    if area.height >= 14 {
        y += 1;
    }
    if y < bottom {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(fit(i18n::tr("Tout est prêt"), w), Style::new().add_modifier(Modifier::BOLD)))),
            Rect::new(area.x, y, area.width, 1),
        );
        y += 1;
    }

    let shortcuts = setup::essential_shortcuts();
    if bottom.saturating_sub(y) >= shortcuts.len() as u16 + 2 {
        let intro = fit(i18n::tr("Les raccourcis essentiels pour démarrer :"), w);
        f.render_widget(Paragraph::new(Line::from(Span::styled(intro, setup_text()))), Rect::new(area.x, y, area.width, 1));
        y += 1;
    }

    let max_key_w = shortcuts
        .iter()
        .map(|(k, _)| i18n::tr(k).width())
        .max()
        .unwrap_or(10)
        .min(w.saturating_sub(12).max(8));
    let key_col = max_key_w + 2;

    for (key_id, desc_id) in shortcuts {
        if y >= bottom {
            break;
        }
        let k_str = fit(i18n::tr(key_id), max_key_w);
        let pad = " ".repeat(key_col.saturating_sub(k_str.width()));
        let desc_budget = w.saturating_sub(2 + key_col);
        let d_str = fit(i18n::tr(desc_id), desc_budget);
        let line = Line::from(vec![
            Span::raw("  "),
            Span::styled(k_str, Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::raw(pad),
            Span::raw(d_str),
        ]);
        f.render_widget(Paragraph::new(line), Rect::new(area.x, y, area.width, 1));
        y += 1;
    }

    let rem = bottom.saturating_sub(y);
    if rem > 0 {
        if rem >= 3 {
            y += 1;
        }
        let note = i18n::tr("Tu peux relancer cet assistant à tout moment : palette → Réglages : assistant de configuration…");
        let note_h = bottom.saturating_sub(y);
        if note_h == 1 {
            f.render_widget(Paragraph::new(Line::from(Span::styled(fit(note, w), setup_text()))), Rect::new(area.x, y, area.width, 1));
        } else if note_h > 1 {
            f.render_widget(Paragraph::new(Span::styled(note, setup_text())).wrap(Wrap { trim: true }), Rect::new(area.x, y, area.width, note_h));
        }
    }
}

fn render_setup_footer(f: &mut Frame, area: Rect, step: Step, hit: &mut HitMap) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let buf = f.buffer_mut();
    let back_text = format!(" ← {} ", i18n::tr("Retour"));
    let next_label = if step == Step::Ready { i18n::tr("Commencer") } else { i18n::tr("Suivant") };
    let next_text = format!(" {next_label} ");
    let skip_text = format!(" {} ", i18n::tr("Passer"));

    let back_w = (back_text.width() as u16).min(area.width);
    // Couleurs fixes : le fond gris foncé garde un texte clair, quel que soit le thème.
    let back_style = if step == Step::Language {
        dim()
    } else {
        Style::new().fg(Color::Indexed(253)).bg(Color::Indexed(236))
    };
    buf.set_stringn(area.x, area.y, &back_text, back_w as usize, back_style);
    if step != Step::Language {
        hit.setup_actions.push((SetupAction::Back, Rect::new(area.x, area.y, back_w, 1)));
    }

    let skip_w = (skip_text.width() as u16).min(area.width.saturating_sub(back_w + 1));
    if skip_w > 0 {
        let skip_x = area.right() - skip_w;
        buf.set_stringn(skip_x, area.y, &skip_text, skip_w as usize, setup_text());
        hit.setup_actions.push((SetupAction::Skip, Rect::new(skip_x, area.y, skip_w, 1)));

        let next_avail = skip_x.saturating_sub(area.x + back_w + 2);
        let next_w = (next_text.width() as u16).min(next_avail);
        if next_w > 0 {
            let next_x = skip_x - 1 - next_w;
            let next_style = Style::new().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD);
            buf.set_stringn(next_x, area.y, &next_text, next_w as usize, next_style);
            hit.setup_actions.push((SetupAction::NextOrStart, Rect::new(next_x, area.y, next_w, 1)));
        }
    }
}

/// Étiquette affichée en haut à droite d'un terminal remonté dans l'historique.
fn scroll_badge_text(offset: usize, max_width: u16) -> Option<String> {
    if offset == 0 || max_width == 0 {
        return None;
    }
    let full = format!(
        " {} ",
        i18n::tr_n(
            "↑ {n} ligne · Maj+Fin pour revenir",
            "↑ {n} lignes · Maj+Fin pour revenir",
            offset as u64,
            &[],
        )
    );
    if full.width() <= max_width as usize {
        return Some(full);
    }
    let short = format!(" ↑ {offset} ");
    if short.width() <= max_width as usize {
        return Some(short);
    }
    None
}

fn render_input(f: &mut Frame, input: &TextInput, area: Rect, show_cursor: bool) {
    let before = &input.text[..input.cursor];
    let line_index = before.matches('\n').count();
    let col = before.rsplit('\n').next().unwrap_or("").width();
    let lines: Vec<&str> = input.text.split('\n').collect();
    let height = area.height as usize;
    let top = line_index.saturating_sub(height.saturating_sub(1));
    let width = area.width as usize;
    let left = col.saturating_sub(width.saturating_sub(1));
    let visible: Vec<Line> = lines
        .iter()
        .skip(top)
        .take(height)
        .map(|l| {
            let skipped: String = {
                let mut w = 0;
                l.chars()
                    .skip_while(|c| {
                        let cw = c.width().unwrap_or(0);
                        let skip = w < left;
                        w += cw;
                        skip
                    })
                    .collect()
            };
            Line::from(skipped)
        })
        .collect();
    f.render_widget(Paragraph::new(visible), area);
    if show_cursor {
        let x = area.x + col.saturating_sub(left) as u16;
        let y = area.y + line_index.saturating_sub(top) as u16;
        if x < area.right() && y < area.bottom() {
            f.set_cursor_position(Position::new(x, y));
        }
    }
}

/// Barre de recherche dans l'historique, dessinée sur la dernière ligne du panneau.
fn render_search_bar(f: &mut Frame, bar: Rect, input: &TextInput, not_found: bool) {
    if bar.width == 0 || bar.height == 0 {
        return;
    }
    f.render_widget(Clear, bar);
    let bg = Style::new().fg(Color::Reset).bg(Color::Indexed(236));
    let w = bar.width as usize;
    f.buffer_mut().set_string(bar.x, bar.y, " ".repeat(w), bg);

    let label_full = format!(" {} ", i18n::tr("Rechercher :"));
    let label_budget = w.saturating_sub(4);
    let label = if label_budget == 0 {
        String::new()
    } else if label_full.width() <= label_budget {
        label_full
    } else {
        fit(&label_full, label_budget)
    };
    let label_w = label.width();
    if label_w > 0 {
        f.buffer_mut().set_string(bar.x, bar.y, &label, bg.fg(ACCENT).add_modifier(Modifier::BOLD));
    }

    let rem = w.saturating_sub(label_w);
    let (right_full, right_style, min_field, min_right) = if not_found {
        (
            format!(" {} ", i18n::tr("Aucun résultat")),
            bg.fg(Color::Red).add_modifier(Modifier::BOLD),
            8usize,
            4usize,
        )
    } else {
        (
            format!(" {} ", i18n::tr("Entrée/↑ précédent · ↓ suivant · Échap fermer")),
            bg.fg(Color::Gray),
            12usize,
            8usize,
        )
    };
    let right_avail = rem.saturating_sub(min_field);
    let right = if right_avail >= min_right { fit(&right_full, right_avail) } else { String::new() };
    let right_w = right.width();
    if right_w > 0 {
        let rx = bar.right() - right_w as u16;
        f.buffer_mut().set_string(rx, bar.y, &right, right_style);
    }

    let field_w = rem.saturating_sub(right_w);
    if field_w > 0 {
        let field = Rect::new(bar.x + label_w as u16, bar.y, field_w as u16, 1);
        render_input(f, input, field, true);
    }
}

fn status_badge_and_hints(focus: Focus, section: Section, git_tab: GitTab, in_doc: bool, in_agent: bool) -> (&'static str, Color, &'static str) {
    if focus == Focus::Viewer {
        return (
            i18n::tr(" APERÇU "),
            ACCENT,
            i18n::tr("↑↓ PgPréc PgSuiv : défiler · q : fermer · Alt+Maj+← : terminal · Alt+Maj+X : commandes"),
        );
    }
    if focus == Focus::Sidebar {
        let hints = match section {
            Section::Projects => i18n::tr("⏎ ouvrir · espace menu · x retirer · o ajouter · Tab section · Échap terminal · Alt+Maj+X commandes"),
            Section::Agents => i18n::tr("⏎ ouvrir · Tab section · Échap terminal · Alt+Maj+A historique · Alt+Maj+X commandes"),
            Section::Changes => match git_tab {
                GitTab::Changes => i18n::tr("⏎ diff · espace indexer · x annuler · a tout indexer · c message · p push · b branches · Échap terminal"),
                GitTab::Files => i18n::tr("⏎ ouvrir/déplier · ←→ replier/déplier · t onglet · r actualiser · Échap terminal"),
                GitTab::Markdown => i18n::tr("⏎ ouvrir · t onglet · r actualiser · Tab section · Échap terminal"),
            },
            Section::Graph => i18n::tr("⏎ voir le commit · v toutes/courante · Tab section · Échap terminal · Alt+Maj+X commandes"),
        };
        return (" GIT ", Color::Magenta, hints);
    }
    if in_doc {
        (" DIFF ", Color::Blue, i18n::tr("↑↓ PgPréc PgSuiv : défiler · n p : bloc suivant, précédent · v : côte à côte · e : éditeur · q : fermer"))
    } else if in_agent {
        (" AGENT ", ACCENT, i18n::tr("↑↓ défiler · e consigne · c compact · n/N repères · x arrêter · q fermer · Alt+Maj+X commandes"))
    } else {
        (
            " TERMINAL ",
            Color::Green,
            i18n::tr("Alt+Maj+X commandes · Alt+Maj+D/E diviser · Alt+Maj+T onglet · Alt+Maj+←↑↓→ panneau · Alt+Maj+G git · Alt+Maj+H aide"),
        )
    }
}

fn palette_footer() -> String {
    format!(" {} ", i18n::tr("↑↓ choisir · Entrée exécuter · Échap fermer"))
}

fn palette_hint(kind: PaletteKind) -> &'static str {
    match kind {
        PaletteKind::Themes => i18n::tr("filtrer les thèmes"),
        PaletteKind::AgentHistory => i18n::tr("filtrer l'historique des agents"),
        PaletteKind::Commands => i18n::tr("tape pour filtrer : diviser, commit, thème, projet…"),
    }
}

fn quick_open_hint() -> &'static str {
    i18n::tr("nom ou chemin du fichier (:ligne)…")
}

fn quick_open_footer(path_links: PathLinks) -> String {
    let text = match path_links {
        PathLinks::Preview => i18n::tr("Entrée aperçu · Alt+Entrée éditeur · Échap fermer"),
        PathLinks::Editor => i18n::tr("Entrée éditeur · Alt+Entrée aperçu · Échap fermer"),
    };
    format!(" {text} ")
}

fn project_search_hint() -> &'static str {
    i18n::tr("au moins 2 caractères…")
}

fn project_search_footer(path_links: PathLinks) -> String {
    let text = match path_links {
        PathLinks::Preview => i18n::tr("Entrée aperçu · Alt+Entrée éditeur · Ctrl+R regex · Échap fermer"),
        PathLinks::Editor => i18n::tr("Entrée éditeur · Alt+Entrée aperçu · Ctrl+R regex · Échap fermer"),
    };
    format!(" {text} ")
}

fn instructions_footer() -> &'static str {
    i18n::tr("c : copier · ↑↓ choisir · Entrée : ajouter · Échap : fermer")
}

fn message_help_lines(ai_busy: bool) -> Vec<Line<'static>> {
    vec![
        Line::from(Span::styled(i18n::tr("Entrée : commit · Alt+Entrée : nouvelle ligne · Ctrl+P : commit et push"), dim())),
        Line::from(Span::styled(
            if ai_busy {
                i18n::tr("Claude rédige le message…")
            } else {
                i18n::tr("Ctrl+G : générer avec Claude · Échap : fermer (brouillon gardé)")
            },
            dim(),
        )),
    ]
}

fn pane_mode_badge_and_hints(kind: PaneModeKind) -> (&'static str, Color, &'static str) {
    let hints = match kind {
        PaneModeKind::Move => i18n::tr("Flèches : déplacer le panneau · Entrée/Échap : terminer"),
        PaneModeKind::Resize => i18n::tr("Flèches : redimensionner le panneau · Entrée/Échap : terminer"),
    };
    (i18n::tr(" PANNEAU "), ACCENT, hints)
}

fn add_project_help() -> &'static str {
    i18n::tr("Tab : compléter · Entrée : ajouter · Échap : annuler")
}

fn new_worktree_explanation() -> &'static str {
    i18n::tr("Un worktree est une deuxième copie du projet, sur une autre branche : tu y travailles (ou un agent) sans toucher à tes fichiers en cours.")
}

fn new_worktree_help() -> &'static str {
    i18n::tr("Tab : compléter / champ suivant · ↑↓ : branches · Entrée : créer · Échap")
}

fn open_worktree_help() -> &'static str {
    i18n::tr("↑↓ choisir · Entrée ouvrir · Échap fermer")
}

fn rename_tab_help() -> &'static str {
    i18n::tr("Entrée : valider · Échap : annuler · vide : nom automatique")
}

fn branches_hint() -> &'static str {
    i18n::tr("filtrer, ou nom d'une nouvelle branche")
}

fn branches_help_lines() -> Vec<Line<'static>> {
    vec![
        Line::from(Span::styled(i18n::tr("Entrée : basculer/créer · Ctrl+N : créer · Ctrl+W : worktree"), dim())),
        Line::from(Span::styled(i18n::tr("Ctrl+F : fusionner dans la branche courante · Ctrl+D : supprimer · Échap"), dim())),
    ]
}

fn help_lines() -> Vec<Line<'static>> {
    // Une ligne d'aide : titre de section, touches + description, ou ligne vide.
    enum Row {
        Head(&'static str),
        Key(&'static str, &'static str),
        Blank,
    }
    let key = Row::Key;
    let head = Row::Head;
    let rows = [
        head(i18n::tr("Partout")),
        key(i18n::tr("Ctrl+Espace · Alt+Maj+X"), i18n::tr("palette de commandes : toutes les actions, avec recherche")),
        key(i18n::tr("Alt+Maj+D · Alt+Maj+E"), i18n::tr("diviser à droite · en bas (autant de fois que voulu)")),
        key(i18n::tr("Alt+Maj+T · Alt+Maj+W"), i18n::tr("nouvel onglet · fermer le panneau")),
        key(i18n::tr("Alt+Maj+Z"), i18n::tr("plein écran du panneau (et retour)")),
        key(i18n::tr("Alt+Maj+← ↑ ↓ →"), i18n::tr("aller au panneau voisin")),
        key(i18n::tr("Alt+Maj+N · Alt+Maj+P"), i18n::tr("onglet suivant · précédent")),
        key(i18n::tr("Maj+PgPréc/Suiv · Début/Fin"), i18n::tr("remonter / redescendre dans l'historique")),
        key(i18n::tr("Alt+Maj+S"), i18n::tr("rechercher dans l'historique")),
        key(i18n::tr("Alt+Maj+PgSuiv · PgPréc"), i18n::tr("projet suivant · précédent")),
        key(i18n::tr("Alt+Maj+J · Alt+Maj+K"), i18n::tr("Agrandir / réduire le panneau Projets")),
        key(i18n::tr("Alt+Maj+O"), i18n::tr("ajouter un projet (dossier)")),
        key(i18n::tr("Alt+Maj+A"), i18n::tr("carré des agents (ou historique)")),
        key(i18n::tr("Alt+Maj+G · Alt+Maj+C"), i18n::tr("panneau git · message de commit")),
        key(i18n::tr("Alt+Maj+F · L · M"), i18n::tr("fichiers du projet · ouvrir un fichier · rechercher")),
        key(i18n::tr("Alt+Maj+B · Alt+Maj+R"), i18n::tr("barre latérale · actualiser git")),
        key(i18n::tr("Alt+Maj+H · Alt+Maj+Q"), i18n::tr("cette aide · quitter")),
        key(i18n::tr("Alt+Maj+U"), i18n::tr("étiqueter les liens, chemins et commits")),
        Row::Blank,
        head(i18n::tr("Onglet d'agent")),
        key("e", i18n::tr("déplier ou replier la consigne")),
        key("c", i18n::tr("mode compact (masquer les résultats d'outils)")),
        key("n · N", i18n::tr("repère suivant · précédent (consigne, réponse, erreur)")),
        key("x", i18n::tr("arrêter l'agent (avec confirmation)")),
        Row::Blank,
        head(i18n::tr("Panneau git (Alt+Maj+G, Échap pour revenir au terminal)")),
        key("Tab · ↑ ↓", i18n::tr("section suivante · se déplacer")),
        key("-", i18n::tr("replier ou déplier la carte")),
        key("t · T · ← →", i18n::tr("onglets Modifs/Fichiers/Markdown · replier/déplier")),
        key(i18n::tr("Entrée"), i18n::tr("ouvrir le projet / le diff / le commit (e : dans l'éditeur)")),
        key(i18n::tr("espace (ou s) · u"), i18n::tr("indexer ou retirer de l'index · retirer")),
        key("x · X", i18n::tr("annuler les modifications du fichier · de tous")),
        key("a · A", i18n::tr("tout indexer · tout retirer de l'index")),
        key("c · m · g", i18n::tr("message de commit · amend · message rédigé par Claude")),
        key("p · P · f · y", i18n::tr("push · pull · fetch · synchroniser")),
        key("b · z · Z", i18n::tr("branches · remiser (stash) · appliquer la remise")),
        key(i18n::tr("v (graphe)"), i18n::tr("toutes les branches / branche courante")),
        Row::Blank,
        head(i18n::tr("Souris")),
        key(i18n::tr("clic"), i18n::tr("projet, fichier (diff), commit, onglet, panneau, boutons ◫ ⊟ ☰")),
        key(i18n::tr("glisser une bordure"), i18n::tr("redimensionner : barre latérale, graphe, panneaux, aperçu")),
        key(i18n::tr("glisser (terminal)"), i18n::tr("sélectionner et copier · Maj+glisser : sélection native")),
        key(i18n::tr("Ctrl+clic"), i18n::tr("ouvrir un lien")),
        key(i18n::tr("double-clic · triple-clic"), i18n::tr("sélectionner un mot · une ligne")),
        key(i18n::tr("Maj+clic"), i18n::tr("étendre la sélection")),
        key(i18n::tr("clic droit"), i18n::tr("menu du terminal")),
        key(i18n::tr("clic milieu"), i18n::tr("coller la sélection")),
    ];
    // Colonne des touches assez large pour la langue active (« Shift » est plus long que
    // « Maj ») ; 26 colonnes au minimum, comme avant.
    let col = rows.iter().filter_map(|r| if let Row::Key(k, _) = r { Some(k.width()) } else { None }).max().unwrap_or(0).max(24) + 2;
    rows.into_iter()
        .map(|row| match row {
            Row::Head(t) => Line::from(Span::styled(t, Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED))),
            Row::Key(k, d) => Line::from(vec![
                Span::styled(format!("  {k}{}", " ".repeat(col - k.width())), Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
                Span::raw(d),
            ]),
            Row::Blank => Line::from(""),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_modals_fit_in_both_languages() {
        for lang in [i18n::Lang::Fr, i18n::Lang::En] {
            i18n::with_lang(lang, || {
                // Aide : cadre HELP_SIZE (bordure de 1 cellule de chaque côté).
                let help_inner_w = (HELP_SIZE.0 - 2) as usize;
                let help_inner_h = (HELP_SIZE.1 - 2) as usize;
                let lines = help_lines();
                assert!(lines.len() <= help_inner_h, "{lang:?} aide : {} lignes > {help_inner_h}", lines.len());
                for (i, line) in lines.iter().enumerate() {
                    let w = line.width();
                    assert!(w <= help_inner_w, "{lang:?} aide ligne {i} trop large ({w} > {help_inner_w}) : {line:?}");
                }

                // Palette : pied de cadre et indices de saisie (champ = inner_w - 2 pour « › »).
                let pal_inner_w = (PALETTE_SIZE.0 - 2) as usize;
                assert!(palette_footer().width() <= pal_inner_w, "{lang:?} pied de palette trop large");
                for kind in [PaletteKind::Commands, PaletteKind::Themes, PaletteKind::AgentHistory] {
                    assert!(palette_hint(kind).width() <= pal_inner_w - 2, "{lang:?} indice palette trop large");
                }
                let qo_inner_w = (QUICK_OPEN_SIZE.0 - 2) as usize;
                assert!(quick_open_hint().width() <= qo_inner_w - 2, "{lang:?} indice ouverture rapide trop large");
                for pl in [PathLinks::Preview, PathLinks::Editor] {
                    assert!(quick_open_footer(pl).width() <= qo_inner_w, "{lang:?} pied ouverture rapide trop large");
                }
                let ps_inner_w = (PROJECT_SEARCH_SIZE.0 - 2) as usize;
                assert!(project_search_hint().width() <= ps_inner_w - 2, "{lang:?} indice recherche trop large");
                for pl in [PathLinks::Preview, PathLinks::Editor] {
                    assert!(project_search_footer(pl).width() <= ps_inner_w, "{lang:?} pied recherche trop large");
                }
                let instr_inner_w = (INSTRUCTIONS_SIZE.0 - 2) as usize;
                assert!(instructions_footer().width() + 2 <= instr_inner_w, "{lang:?} pied instructions trop large");

                // Message de commit : 2 lignes d'aide sans retour à la ligne.
                let msg_inner_w = (MESSAGE_SIZE.0 - 2) as usize;
                for busy in [false, true] {
                    let h = message_help_lines(busy);
                    assert_eq!(h.len(), 2);
                    for line in h {
                        assert!(line.width() <= msg_inner_w, "{lang:?} aide commit trop large ({} > {msg_inner_w}) : {line:?}", line.width());
                    }
                }

                // Ajout de projet et renommage d'onglet : 1 ligne d'aide.
                let add_inner_w = (ADD_PROJECT_SIZE.0 - 2) as usize;
                assert!(add_project_help().width() <= add_inner_w, "{lang:?} aide ajout projet trop large");
                let wt_new_inner_w = (NEW_WORKTREE_SIZE.0 - 2) as usize;
                assert!(new_worktree_help().width() <= wt_new_inner_w, "{lang:?} aide nouveau worktree trop large");
                // Explication sur 2 lignes au plus (marge pour le retour à la ligne par mots).
                assert!(new_worktree_explanation().width() <= 2 * wt_new_inner_w - 16, "{lang:?} explication worktree trop longue");
                let wt_open_inner_w = (OPEN_WORKTREE_SIZE.0 - 2) as usize;
                assert!(open_worktree_help().width() <= wt_open_inner_w, "{lang:?} aide ouvrir worktree trop large");
                let rename_inner_w = (RENAME_TAB_SIZE.0 - 2) as usize;
                assert!(rename_tab_help().width() <= rename_inner_w, "{lang:?} aide renommage onglet trop large");

                // Mode déplacement / redimensionnement de panneau dans la barre d'état.
                for kind in [PaneModeKind::Move, PaneModeKind::Resize] {
                    let (badge, _, hints) = pane_mode_badge_and_hints(kind);
                    let total = badge.width() + 1 + hints.width();
                    assert!(total <= 110, "{lang:?} barre d'état panneau trop large ({total} > 110) : {badge}{hints}");
                }

                // Branches : indice de saisie et 2 lignes d'aide.
                let br_inner_w = (BRANCHES_SIZE.0 - 2) as usize;
                assert!(branches_hint().width() <= br_inner_w - 2, "{lang:?} indice branches trop large");
                let bh = branches_help_lines();
                assert_eq!(bh.len(), 2);
                for line in bh {
                    assert!(line.width() <= br_inner_w, "{lang:?} aide branches trop large ({} > {br_inner_w}) : {line:?}", line.width());
                }

                // Indications de la barre d'état pour l'aperçu et les nouveaux onglets (tiennent dans 120 cols).
                for (focus, tab) in [
                    (Focus::Viewer, GitTab::Changes),
                    (Focus::Sidebar, GitTab::Files),
                    (Focus::Sidebar, GitTab::Markdown),
                ] {
                    let (badge, _, hints) = status_badge_and_hints(focus, Section::Changes, tab, false, false);
                    let total = badge.width() + 1 + hints.width();
                    assert!(total <= 110, "{lang:?} barre d'état trop large ({total} > 110) : {badge}{hints}");
                }
                let (badge, _, hints) = status_badge_and_hints(Focus::Main, Section::Changes, GitTab::Changes, false, true);
                let total = badge.width() + 1 + hints.width();
                assert!(total <= 110, "{lang:?} barre d'état agent trop large ({total} > 110) : {badge}{hints}");

                // Assistant de configuration : l'étape Éditeur tient dans la taille fixe (72×30)
                // avec tous les éditeurs et la commande d'installation de Helix.
                let mut state = SetupState::new(
                    true,
                    None,
                    lang,
                    lang,
                    None,
                    true,
                    crate::config::themes::all(),
                    Vec::new(),
                    None,
                    setup::collect_editor_choices(&|p| matches!(p, "nvim" | "vim" | "micro" | "kak" | "emacs" | "nano")),
                    Some("nvim".into()),
                    Some("ubuntu".into()),
                );
                state.step = Step::Editor;
                state.editor_idx = 1; // nano (recommandé) → affiche le guide de commandes
                let mut hit = HitMap::default();
                let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(72, 30)).unwrap();
                let now = state.opened_at + setup::LOGO_ANIM_DURATION;
                let mut card_out = None;
                terminal
                    .draw(|f| {
                        card_out = render_setup(f, f.area(), &mut state, &mut hit, now);
                    })
                    .unwrap();
                let card = card_out.expect("assistant 72×30 doit dessiner la carte");
                assert_eq!(hit.setup_items.len(), state.editor_choices.len(), "{lang:?} tous les choix d'éditeur doivent tenir dans 72×30");
                let buf = terminal.backend().buffer();
                let screen: String = (card.y..card.bottom())
                    .map(|row| (card.x..card.right()).map(|col| buf[(col, row)].symbol()).collect::<String>())
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(screen.contains("Ctrl+S"), "{lang:?} le guide de commandes de nano doit apparaître : {screen}");

                state.editor_idx = 2; // Helix absent → affiche la commande d'installation
                hit = HitMap::default();
                terminal
                    .draw(|f| {
                        card_out = render_setup(f, f.area(), &mut state, &mut hit, now);
                    })
                    .unwrap();
                let card = card_out.expect("assistant 72×30 doit dessiner la carte");
                let buf = terminal.backend().buffer();
                let screen: String = (card.y..card.bottom())
                    .map(|row| (card.x..card.right()).map(|col| buf[(col, row)].symbol()).collect::<String>())
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(screen.contains("sudo apt install hx"), "{lang:?} la commande d'installation de Helix doit apparaître : {screen}");
            });
        }
    }

    #[test]
    fn agent_entries_width_invariant_and_prompt_collapse() {
        i18n::with_lang(i18n::Lang::Fr, || {
            let long_prompt = (1..=11).map(|i| format!("Ligne {i} de consigne avec **gras** et `code`")).collect::<Vec<_>>().join("\n");
            let entries = vec![
                LogEntry { kind: EntryKind::Prompt, text: long_prompt },
                LogEntry { kind: EntryKind::Thinking, text: String::new() },
                LogEntry { kind: EntryKind::Thinking, text: "Réflexion avec 漢字 et 🚀 et\tune\ttabulation et unmotextremementlongsansespacedutout".into() },
                LogEntry { kind: EntryKind::Tool, text: "update_steps\n✓ Première tâche très longue avec 🚀\n▸ En cours\n○ À faire\n… (2 tâches de plus)".into() },
                LogEntry { kind: EntryKind::Tool, text: "run_command unelignetreslonguesansespacespourforcerlerepli0123456789abcdef".into() },
                LogEntry { kind: EntryKind::Result, text: "ligne 1\n\tindented\t漢字🚀\nsansespace0123456789abcdefghijklmnopqrstuvwxyz".into() },
                LogEntry { kind: EntryKind::Error, text: "Erreur critique ⚠️ détail".into() },
                LogEntry { kind: EntryKind::Plain, text: "texte\tbrut avec unmotbeaucouptroplongsansespaces".into() },
                LogEntry { kind: EntryKind::Text, text: "## Bilan\n\n| Col A | Col B |\n|---|---|\n| 漢字 | 🚀 |\n\n```rs\nfn x() {}\n```".into() },
                LogEntry { kind: EntryKind::End, text: "✓ Terminé en 2 min".into() },
            ];

            for w in [10, 20, 40, 80] {
                for expanded in [false, true] {
                    for compact in [false, true] {
                        let lines = render_agent_entries(&entries, AgentState::Succeeded, w, expanded, compact);
                        assert!(!lines.is_empty());
                        for (i, line) in lines.iter().enumerate() {
                            assert!(
                                line.width() <= w,
                                "W={w} expanded={expanded} compact={compact} ligne {i} dépasse ({} > {w}) : {line:?}",
                                line.width()
                            );
                        }
                    }
                }
            }

            // Repli / dépli de la consigne (> 8 lignes).
            let collapsed = render_agent_entries(&entries[..1], AgentState::Running, 80, false, false);
            let collapsed_txt: Vec<String> = collapsed.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect();
            assert!(collapsed_txt.iter().any(|l| l.contains("… (3 lignes de plus · e : tout afficher)")));
            assert!(!collapsed_txt.iter().any(|l| l.contains("Ligne 11")));

            let expanded = render_agent_entries(&entries[..1], AgentState::Running, 80, true, false);
            let expanded_txt: Vec<String> = expanded.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect();
            assert!(expanded_txt.iter().any(|l| l.contains("Ligne 11")));
            assert!(expanded_txt.iter().any(|l| l.contains("e : replier")));

            // Consigne de 8 lignes ou moins : pas de ligne grisée.
            let short_prompt = LogEntry { kind: EntryKind::Prompt, text: (1..=8).map(|i| format!("L{i}")).collect::<Vec<_>>().join("\n") };
            let short_lines = render_agent_entries(&[short_prompt], AgentState::Running, 80, false, false);
            let short_txt: String = short_lines.iter().flat_map(|l| l.spans.iter().map(|s| s.content.as_ref())).collect();
            assert!(!short_txt.contains("tout afficher"));
            assert!(!short_txt.contains("replier"));
        });
    }

    #[test]
    fn agent_cache_incremental_and_anchor_preserved_on_resize() {
        i18n::with_lang(i18n::Lang::Fr, || {
            let mut entries: Vec<LogEntry> = (0..4_000)
                .map(|i| LogEntry { kind: EntryKind::Plain, text: format!("Entrée numéro {i} avec du texte assez long") })
                .collect();
            let mut cache = AgentRenderCache::default();
            let mut scroll = 0usize;
            cache.sync(&entries, AgentState::Running, 80, false, false, &mut scroll, true, 20);
            assert_eq!(cache.rendered_entries, 4_000);
            assert_eq!(cache.entry_offsets.len(), 4_000);

            // Ajout d'une nouvelle entrée : seule cette entrée est rendue (pas les 4 000 autres).
            let extra = LogEntry { kind: EntryKind::Text, text: "Nouvelle réponse".into() };
            entries.push(extra.clone());
            cache.append_entry(&extra, AgentState::Running);
            assert_eq!(cache.rendered_entries, 4_001);
            assert_eq!(cache.entry_offsets.len(), 4_001);

            // Changement de largeur hors suivi du bas : l'entrée en haut d'écran reste la même.
            let target_entry = 1_500usize;
            scroll = cache.entry_offsets[target_entry];
            cache.sync(&entries, AgentState::Running, 20, false, false, &mut scroll, false, 20);
            assert_eq!(cache.top_entry_at(scroll), target_entry);
            assert_eq!(scroll, cache.entry_offsets[target_entry]);
        });
    }

    #[test]
    fn split_main_viewer_layout() {
        let area = Rect::new(40, 0, 100, 30);
        // Sans aperçu : toute la place va à la zone principale.
        let (m, b, v) = split_main_viewer(area, false, None);
        assert_eq!(m, Some(area));
        assert!(b.is_none() && v.is_none());

        // Par défaut : 45 % pour l'aperçu, 1 bordure, reste pour la zone principale.
        let (m, b, v) = split_main_viewer(area, true, None);
        let (m, b, v) = (m.unwrap(), b.unwrap(), v.unwrap());
        assert_eq!(v.width, 45);
        assert_eq!(b.width, 1);
        assert_eq!(m.width, 54);
        assert_eq!(m.x + m.width, b.x);
        assert_eq!(b.x + b.width, v.x);
        assert_eq!(v.right(), area.right());

        // Largeur demandée bornée par les minimums (30 / 30).
        let (m, _, v) = split_main_viewer(area, true, Some(10));
        assert_eq!(v.unwrap().width, 30);
        assert_eq!(m.unwrap().width, 69);
        let (m, _, v) = split_main_viewer(area, true, Some(95));
        assert_eq!(v.unwrap().width, 69);
        assert_eq!(m.unwrap().width, 30);

        // Exactement 61 colonnes : 30 + 1 + 30.
        let exact = Rect::new(0, 0, 61, 20);
        let (m, b, v) = split_main_viewer(exact, true, None);
        assert_eq!(m.unwrap().width, 30);
        assert_eq!(b.unwrap().width, 1);
        assert_eq!(v.unwrap().width, 30);

        // Moins de 61 colonnes : l'aperçu occupe toute la zone.
        let tight = Rect::new(0, 0, 60, 20);
        let (m, b, v) = split_main_viewer(tight, true, None);
        assert!(m.is_none() && b.is_none());
        assert_eq!(v, Some(tight));
    }

    #[test]
    fn git_tab_row_fits_from_22_to_60_in_both_languages() {
        for lang in [i18n::Lang::Fr, i18n::Lang::En] {
            i18n::with_lang(lang, || {
                for w in 22..=60 {
                    for tab in [GitTab::Changes, GitTab::Files, GitTab::Markdown] {
                        let (line, hits) = git_tab_row(tab, w);
                        assert!(
                            line.width() <= w,
                            "{lang:?} onglets W={w} trop large ({} > {w}) : {line:?}",
                            line.width()
                        );
                        assert!(!hits.is_empty());
                        for (_, rx, rw) in hits {
                            assert!((rx + rw) as usize <= w);
                        }
                    }
                }
            });
        }
    }

    #[test]
    fn render_setup_all_sizes_steps_and_languages_within_bounds() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        use std::path::PathBuf;

        let sizes = [(120u16, 40u16), (80, 24), (60, 20), (40, 14), (30, 10)];
        let items = vec![
            setup::InstructionItem {
                label: "Claude Code",
                path: PathBuf::from("/home/user/.claude/CLAUDE.md"),
                already_added: true,
                checked: true,
            },
            setup::InstructionItem {
                label: "Codex",
                path: PathBuf::from("/home/user/.codex/AGENTS.md"),
                already_added: false,
                checked: false,
            },
        ];

        for lang in [i18n::Lang::Fr, i18n::Lang::En] {
            i18n::with_lang(lang, || {
                for &(w, h) in &sizes {
                    for &step in &Step::ALL {
                        for with_items in [false, true] {
                            let mut state = SetupState::new(
                                true,
                                None,
                                lang,
                                lang,
                                None,
                                true,
                                crate::config::themes::all(),
                                if with_items { items.clone() } else { Vec::new() },
                                None,
                                setup::collect_editor_choices(&|p| with_items && matches!(p, "nvim" | "vim" | "micro" | "nano")),
                                if with_items { Some("nvim".into()) } else { None },
                                if with_items { Some("ubuntu".into()) } else { None },
                            );
                            state.step = step;
                            if step == Step::Editor && with_items {
                                // nano en 1 (guide commandes), Helix absent en 2 (indice d'installation)
                                state.editor_idx = 2;
                            }
                            let mut hit = HitMap::default();
                            let backend = TestBackend::new(w, h);
                            let mut terminal = Terminal::new(backend).unwrap();
                            let mut card_out = None;
                            let now = state.opened_at + setup::LOGO_ANIM_DURATION;
                            terminal
                                .draw(|f| {
                                    card_out = render_setup(f, f.area(), &mut state, &mut hit, now);
                                })
                                .unwrap();

                            let buf = terminal.backend().buffer();
                            let area = Rect::new(0, 0, w, h);
                            if w < 40 || h < 14 {
                                assert!(card_out.is_none(), "taille {w}×{h} doit afficher le message de repli");
                                assert!(hit.setup_items.is_empty());
                                assert!(hit.setup_actions.is_empty());
                            } else {
                                let card = card_out.expect("taille suffisante doit dessiner la carte");
                                assert!(card.x >= area.x && card.y >= area.y);
                                assert!(card.right() <= area.right() && card.bottom() <= area.bottom());
                                assert!(card.width <= 72);
                                // Toutes les zones cliquables sont strictement dans la carte.
                                for (_, r) in &hit.setup_items {
                                    assert!(r.x >= card.x && r.y >= card.y && r.right() <= card.right() && r.bottom() <= card.bottom());
                                }
                                let expected_actions = if step == Step::Language { 2 } else { 3 };
                                assert_eq!(
                                    hit.setup_actions.len(),
                                    expected_actions,
                                    "{lang:?} {w}×{h} {step:?} doit avoir {expected_actions} boutons cliquables"
                                );
                                if step == Step::Language {
                                    assert!(
                                        !hit.setup_actions.iter().any(|(a, _)| *a == SetupAction::Back),
                                        "l'action Retour ne doit pas être cliquable à l'étape 1"
                                    );
                                }
                                for (_, r) in &hit.setup_actions {
                                    assert!(r.x >= card.x && r.y >= card.y && r.right() <= card.right() && r.bottom() <= card.bottom());
                                }
                                // Aucune cellule non vide en dehors de la carte.
                                for y in 0..h {
                                    for x in 0..w {
                                        let in_card = x >= card.x && x < card.right() && y >= card.y && y < card.bottom();
                                        if !in_card {
                                            assert_eq!(buf[(x, y)].symbol(), " ", "débordement hors carte à ({x},{y}) pour {w}×{h}");
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            });
        }
    }

    #[test]
    fn agent_compact_mode_hides_results_keeps_errors_and_anchors_landmarks() {
        i18n::with_lang(i18n::Lang::Fr, || {
            let entries = vec![
                LogEntry { kind: EntryKind::Prompt, text: "Consigne initiale".into() },
                LogEntry { kind: EntryKind::Tool, text: "Read a.rs".into() },
                LogEntry { kind: EntryKind::Result, text: "contenu resultat masque\nligne 2 resultat".into() },
                LogEntry { kind: EntryKind::Thinking, text: "Je réfléchis".into() },
                LogEntry { kind: EntryKind::Tool, text: "Bash cargo test".into() },
                LogEntry { kind: EntryKind::Error, text: "Erreur importante visible".into() },
                LogEntry { kind: EntryKind::Text, text: "Réponse finale".into() },
            ];

            let normal = render_agent_entries(&entries, AgentState::Running, 80, false, false);
            let normal_txt: String = normal.iter().flat_map(|l| l.spans.iter().map(|s| s.content.as_ref())).collect();
            assert!(normal_txt.contains("contenu resultat masque"));
            assert!(normal_txt.contains("Erreur importante visible"));

            let compact = render_agent_entries(&entries, AgentState::Running, 80, false, true);
            let compact_txt: String = compact.iter().flat_map(|l| l.spans.iter().map(|s| s.content.as_ref())).collect();
            assert!(!compact_txt.contains("contenu resultat masque"));
            assert!(!compact_txt.contains("ligne 2 resultat"));
            assert!(compact_txt.contains("Consigne initiale"));
            assert!(compact_txt.contains("Read a.rs"));
            assert!(compact_txt.contains("Je réfléchis"));
            assert!(compact_txt.contains("Erreur importante visible"));
            assert!(compact_txt.contains("Réponse finale"));

            // Cache : repères (prompt, error, text uniquement), ancrage lors du basculement compact,
            // et ajout incrémental en mode compact.
            let mut cache = AgentRenderCache::default();
            let mut scroll = 0usize;
            cache.sync(&entries, AgentState::Running, 80, false, false, &mut scroll, false, 4);
            assert_eq!(cache.landmark_offsets.len(), 3);
            let lm = cache.landmark_offsets.clone();
            assert_eq!(jump_landmark(&lm, lm[0], true), Some(lm[1]));
            assert_eq!(jump_landmark(&lm, lm[1], true), Some(lm[2]));
            assert_eq!(jump_landmark(&lm, lm[2], true), None);
            assert_eq!(jump_landmark(&lm, lm[2], false), Some(lm[1]));
            assert_eq!(jump_landmark(&lm, lm[1], false), Some(lm[0]));
            assert_eq!(jump_landmark(&lm, lm[0], false), None);

            // Ancrage sur l'entrée 5 (Error) lors du passage en mode compact.
            scroll = cache.entry_offsets[5];
            assert_eq!(cache.top_entry_at(scroll), 5);
            cache.sync(&entries, AgentState::Running, 80, false, true, &mut scroll, false, 2);
            assert_eq!(cache.top_entry_at(scroll), 5);
            assert_eq!(cache.landmark_offsets.len(), 3);

            // Ajout incrémental en mode compact : un Result n'ajoute aucune ligne, un Text met à jour les repères.
            let before_rendered = cache.rendered_entries;
            let before_lines = cache.lines.len();
            cache.append_entry(&LogEntry { kind: EntryKind::Result, text: "caché".into() }, AgentState::Running);
            assert_eq!(cache.rendered_entries, before_rendered + 1);
            assert_eq!(cache.lines.len(), before_lines);

            cache.append_entry(&LogEntry { kind: EntryKind::Text, text: "Suite".into() }, AgentState::Running);
            assert_eq!(cache.rendered_entries, before_rendered + 2);
            assert!(cache.lines.len() > before_lines);
            assert_eq!(cache.landmark_offsets.len(), 4);
        });
    }

    #[test]
    fn setup_choice_wraps_long_labels_and_keeps_full_hit_rect() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        i18n::with_lang(i18n::Lang::Fr, || {
            let mut state = SetupState::new(
                true,
                None,
                i18n::Lang::Fr,
                i18n::Lang::Fr,
                None,
                true,
                crate::config::themes::all(),
                Vec::new(),
                None,
                setup::collect_editor_choices(&|_| false),
                None,
                None,
            );
            state.step = Step::Agents;
            let mut hit = HitMap::default();
            let backend = TestBackend::new(120, 40);
            let mut terminal = Terminal::new(backend).unwrap();
            let now = state.opened_at + setup::LOGO_ANIM_DURATION;
            terminal
                .draw(|f| {
                    render_setup(f, f.area(), &mut state, &mut hit, now);
                })
                .unwrap();

            let (idx, rect) = hit.setup_items[0];
            assert_eq!(idx, 0);
            assert!(rect.height >= 2, "le libellé long de la case Agents doit revenir à la ligne (height={})", rect.height);

            // Aucun « … » dans le libellé de la case, et ligne de continuation alignée sous le texte (5 espaces).
            let buf = terminal.backend().buffer();
            let mut rendered_rows = Vec::new();
            for row_y in rect.y..rect.bottom() {
                let s: String = (rect.x..rect.right()).map(|x| buf[(x, row_y)].symbol()).collect();
                rendered_rows.push(s);
            }
            let joined = rendered_rows.iter().map(|s| s.trim()).collect::<Vec<_>>().join(" ");
            assert!(!joined.contains('…'), "le libellé ne doit pas être coupé : {rendered_rows:?}");
            assert!(joined.contains("(carré Agents)"), "la fin du libellé doit être visible : {rendered_rows:?}");
            assert!(
                rendered_rows[1].starts_with("     "),
                "la ligne de continuation doit être alignée sous le texte : {:?}",
                rendered_rows[1]
            );

            // Défilement de la liste des thèmes sur écran étroit : le dernier thème sélectionné reste visible.
            state.step = Step::Theme;
            state.theme_idx = state.themes.len() - 1;
            let mut hit_theme = HitMap::default();
            let mut term_small = Terminal::new(TestBackend::new(40, 14)).unwrap();
            term_small
                .draw(|f| {
                    render_setup(f, f.area(), &mut state, &mut hit_theme, now);
                })
                .unwrap();
            assert!(
                hit_theme.setup_items.iter().any(|(i, _)| *i == state.theme_idx),
                "le thème sélectionné doit rester visible après défilement"
            );
        });
    }

    #[test]
    fn sidebar_layout_thresholds_and_rail_mode() {
        // Largeur suffisante (> 60) : dépliée ou rail selon l'état mémorisé.
        assert_eq!(sidebar_layout(140, false, 42), SidebarMode::Expanded(42));
        assert_eq!(sidebar_layout(140, true, 42), SidebarMode::Rail);
        assert_eq!(sidebar_layout(61, false, 42), SidebarMode::Expanded(31));
        assert_eq!(sidebar_layout(61, true, 42), SidebarMode::Rail);

        // Fenêtre étroite (30..=60) : rail automatique même si non repliée.
        assert_eq!(sidebar_layout(60, false, 42), SidebarMode::Rail);
        assert_eq!(sidebar_layout(45, false, 42), SidebarMode::Rail);
        assert_eq!(sidebar_layout(30, false, 42), SidebarMode::Rail);

        // Très étroite (< 30) : masquée.
        assert_eq!(sidebar_layout(29, false, 42), SidebarMode::Hidden);
        assert_eq!(sidebar_layout(29, true, 42), SidebarMode::Hidden);
    }

    #[test]
    fn rail_width_invariant_and_project_clipping_keeps_active() {
        // Initiales de largeur 2 (CJK, émoji), combinantes et vides ramenées à 1 colonne.
        assert_eq!(project_initial("terminux"), 'T');
        assert_eq!(project_initial("école"), 'É');
        assert_eq!(project_initial("漢字"), '·');
        assert_eq!(project_initial("🚀rocket"), '·');
        assert_eq!(project_initial(""), '·');
        assert_eq!(project_initial("   "), '·');

        // Badges git et agents.
        assert_eq!(git_changes_badge(0), "✓");
        assert_eq!(git_changes_badge(7), "±7");
        assert_eq!(git_changes_badge(42), "±42");
        assert_eq!(git_changes_badge(99), "±99");
        assert_eq!(git_changes_badge(100), "99+");
        assert_eq!(rail_agents_badge(3), "⚙3");
        assert_eq!(rail_agents_badge(9), "⚙9");
        assert_eq!(rail_agents_badge(10), "⚙+");

        let projects: Vec<RailProject> = [
            ("alpha", Activity::Running, 0),
            ("漢字", Activity::Done, 2),
            ("🚀app", Activity::Bell, 0),
            ("delta", Activity::None, 1),
            ("epsilon", Activity::None, 0),
            ("zeta", Activity::Running, 0),
        ]
        .iter()
        .enumerate()
        .map(|(i, (name, act, ag))| RailProject {
            index: i,
            name: (*name).into(),
            active: i == 5,
            activity: *act,
            active_agents: *ag,
        })
        .collect();

        // Hauteur contrainte : 1 (») + max 3 projets + 1 (───) + 1 (agents) + 1 (git) = 7 lignes.
        for changes in [0, 7, 42, 150] {
            for running in [0, 3, 12] {
                let rows = build_rail_rows(7, &projects, 3, running, true, changes, true, true);
                assert_eq!(rows.len(), 7);
                for (r_idx, row) in rows.iter().enumerate() {
                    assert!(
                        row.line.width() <= 3,
                        "ligne rail {r_idx} dépasse 3 colonnes ({}) : {:?}",
                        row.line.width(),
                        row.line
                    );
                }
                assert_eq!(rows[0].hit, Some(RailHit::Expand));
                // Le projet actif (index 5) doit rester visible malgré la coupure à 3 projets.
                let shown_projects: Vec<usize> = rows
                    .iter()
                    .filter_map(|r| match r.hit {
                        Some(RailHit::Project(i)) => Some(i),
                        _ => None,
                    })
                    .collect();
                assert_eq!(shown_projects, vec![3, 4, 5]);
                assert_eq!(rows[4].hit, None); // séparateur
                assert_eq!(rows[5].hit, Some(RailHit::Agents));
                assert_eq!(rows[6].hit, Some(RailHit::Git));
            }
        }

        // Sans agents ni dépôt git : pas de séparateur ni d'indicateurs en bas.
        let rows_plain = build_rail_rows(20, &projects, 0, 0, false, 0, false, false);
        assert_eq!(rows_plain.len(), 1 + projects.len());
        for row in &rows_plain {
            assert!(row.line.width() <= 3);
        }
    }

    #[test]
    fn projects_height_adapts_without_hiding_neighbouring_panels() {
        let cards = HashSet::new();
        let layout = |height, preferred| {
            sidebar_card_rects(Rect::new(0, 0, 30, height), 80, 2, preferred, Some(10), &cards)
        };
        assert_eq!(layout(40, None).projects.height, 10);
        assert_eq!(layout(40, Some(0)).projects.height, 3);
        let r = layout(40, Some(u16::MAX));
        assert_eq!(r.projects.height, 25);
        assert_eq!(r.agents.unwrap().height, 4);
        assert_eq!(r.git.height, 8);
        assert_eq!(r.graph.unwrap().height, 3);
        for h in 0..40 {
            let r = layout(h, Some(20));
            assert!(r.projects.bottom() <= h && r.git.bottom() <= h);
            assert!(r.graph.is_none_or(|g| g.bottom() == h));
        }
        assert_eq!(layout(40, Some(20)).projects.height, 20);
    }

    #[test]
    fn sidebar_card_rects_redistributes_freed_height() {
        let area = Rect::new(0, 0, 42, 40);
        let mut collapsed = HashSet::new();

        // Tout déplié sans agents, hauteur graphe mémorisée = 10.
        let r = sidebar_card_rects(area, 3, 0, None, Some(10), &collapsed);
        assert_eq!(r.projects.height, 5); // 3 + 2
        assert!(r.agents.is_none());
        assert_eq!(r.git.height, 25);
        assert_eq!(r.graph.unwrap().height, 10);
        assert_eq!(r.graph.unwrap().bottom(), area.bottom());

        // Projets replié : ses 4 lignes libérées vont à Git (graphe garde 10).
        collapsed.insert(Card::Projects);
        let r = sidebar_card_rects(area, 3, 0, None, Some(10), &collapsed);
        assert_eq!(r.projects.height, 1);
        assert_eq!(r.git.height, 29);
        assert_eq!(r.graph.unwrap().height, 10);

        // Agents visible et replié : 1 ligne.
        collapsed.insert(Card::Agents);
        let r = sidebar_card_rects(area, 3, 2, None, Some(10), &collapsed);
        assert_eq!(r.projects.height, 1);
        assert_eq!(r.agents.unwrap().height, 1);
        assert_eq!(r.git.height, 28);
        assert_eq!(r.graph.unwrap().height, 10);

        // Graphe replié, Git déplié : Git prend tout le reste sauf 1 ligne pour Graphe.
        collapsed.clear();
        collapsed.insert(Card::Graph);
        let r = sidebar_card_rects(area, 3, 0, None, Some(10), &collapsed);
        assert_eq!(r.projects.height, 5);
        assert_eq!(r.git.height, 34);
        assert_eq!(r.graph.unwrap().height, 1);
        assert_eq!(r.graph.unwrap().bottom(), area.bottom());

        // Git replié, Graphe déplié : Graphe prend tout le reste sauf 1 ligne pour Git.
        collapsed.clear();
        collapsed.insert(Card::Git);
        let r = sidebar_card_rects(area, 3, 0, None, Some(10), &collapsed);
        assert_eq!(r.projects.height, 5);
        assert_eq!(r.git.height, 1);
        assert_eq!(r.graph.unwrap().height, 34);
        assert_eq!(r.graph.unwrap().bottom(), area.bottom());

        // Git et Graphe tous deux repliés : 1 ligne chacun, espace restant vide en bas.
        collapsed.insert(Card::Graph);
        let r = sidebar_card_rects(area, 3, 0, None, Some(10), &collapsed);
        assert_eq!(r.projects.height, 5);
        assert_eq!(r.git.height, 1);
        assert_eq!(r.graph.unwrap().height, 1);
        assert_eq!(r.graph.unwrap().bottom(), 7);
        assert!(r.graph.unwrap().bottom() < area.bottom());
    }

    #[test]
    fn git_change_hits_follow_scrolling_and_mixed_groups() {
        let mut app = crate::app::tests::test_app_with_projects();
        app.projects[0].repo = Some(git::Repo { root: "/tmp/alpha".into(), git_dir: "/tmp/alpha/.git".into(), worktree_of: None });
        let mut data = String::from("1 M. N... 100644 100644 100644 aaa bbb staged\0");
        for i in 0..10_000 {
            let prefix = if i % 2 == 0 { "?" } else { "1 .M N... 100644 100644 100644 aaa bbb" };
            data.push_str(&format!("{prefix} file{i:05}\0"));
        }
        app.projects[0].status = Some(git::parse_status(data.as_bytes()));
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(36, 8)).unwrap();
        for (selected, expected) in [(0, "staged"), (10_000, "file09999"), (3, "file00002")] {
            app.hit.changes.clear();
            app.sel_change = selected;
            term.draw(|f| app.render_changes_tab(f, f.area(), 0, true)).unwrap();
            assert!(app.hit.changes.len() <= 6);
            let (_, rect) = app.hit.changes.iter().find(|(i, _)| *i == selected).unwrap();
            let row: String = (0..36).map(|x| term.backend().buffer()[(x, rect.y)].symbol()).collect();
            assert!(row.contains(expected), "{row}");
        }
    }

    #[test]
    fn collapsed_cards_and_rail_render_hit_rects_cleanly() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = crate::app::tests::test_app_with_projects();
        app.sidebar_collapsed = false;
        app.collapsed_cards.clear();
        app.collapsed_cards.insert(Card::Projects);
        app.collapsed_cards.insert(Card::Graph);
        app.modal = Modal::None;

        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        // Zones cliquables des titres présentes, sans recouvrement avec « et +.
        let proj_title = app.hit.card_titles.iter().find(|(c, _)| *c == Card::Projects).map(|(_, r)| *r).unwrap();
        let collapse_btn = app.hit.collapse_sidebar.unwrap();
        let add_btn = app.hit.add_project.unwrap();
        assert_eq!(proj_title.height, 1);
        assert!(proj_title.right() <= collapse_btn.x);
        assert!(collapse_btn.right() <= add_btn.x);
        assert!(app.hit.card_titles.iter().any(|(c, _)| *c == Card::Git));
        assert!(app.hit.card_titles.iter().any(|(c, _)| *c == Card::Graph));
        // Graphe replié : pas de bordure redimensionnable.
        assert!(app.hit.graph_border.is_none());

        // En mode rail : largeur 4, pas de bordure déplaçable, bouton déplier cliquable.
        app.sidebar_collapsed = true;
        terminal.draw(|f| app.render(f)).unwrap();
        assert_eq!(app.hit.sidebar_area.width, RAIL_WIDTH);
        assert!(app.hit.sidebar_border.is_none());
        assert!(app.hit.rail_items.iter().any(|(h, _)| *h == RailHit::Expand));
        assert!(app.hit.rail_items.iter().any(|(h, _)| *h == RailHit::Project(0)));
        assert!(app.hit.rail_items.iter().any(|(h, _)| *h == RailHit::Project(1)));
    }

    #[test]
    fn context_menu_renders_within_bounds_near_screen_edge() {
        use crate::app::ContextAction;
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = crate::app::tests::test_app_with_projects();
        app.modal = Modal::ContextMenu {
            pane: Some(1),
            x: 78,
            y: 23,
            link: Some(crate::text::links::Link {
                kind: crate::text::links::LinkKind::Url,
                start: 0,
                end: 19,
                text: "https://example.com".into(),
                line: None,
                col: None,
            }),
            items: vec![
                ContextEntry::Item { label: "Copier", shortcut: "", action: ContextAction::Copy, enabled: false },
                ContextEntry::Item { label: "Coller", shortcut: "", action: ContextAction::Paste, enabled: true },
                ContextEntry::Separator,
                ContextEntry::Item { label: "Fermer ce terminal", shortcut: "Alt+Maj+W", action: ContextAction::ClosePane, enabled: true },
            ],
            selected: 1,
        };
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        let rect = app.hit.context_menu_rect.expect("boîte du menu attendue");
        assert!(rect.right() <= 80 && rect.bottom() <= 24);
        assert_eq!(app.hit.context_menu_items.len(), 3);
        for (_, r) in &app.hit.context_menu_items {
            assert!(r.x >= rect.x && r.right() <= rect.right());
            assert!(r.y >= rect.y && r.bottom() <= rect.bottom());
        }
    }

    #[test]
    fn scroll_badge_and_search_bar_fit_all_widths_in_both_languages() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        for lang in [i18n::Lang::Fr, i18n::Lang::En] {
            i18n::with_lang(lang, || {
                // Repère : absent en bas, complet si assez large, compact si étroit, absent si minuscule.
                assert_eq!(scroll_badge_text(0, 80), None);
                let one = scroll_badge_text(1, 80).unwrap();
                let many = scroll_badge_text(42, 80).unwrap();
                assert!(one.starts_with(" ↑ 1 ") && one.ends_with(' '));
                assert!(many.starts_with(" ↑ 42 ") && many.ends_with(' '));
                assert_ne!(one, many);
                assert_eq!(scroll_badge_text(42, 10), Some(" ↑ 42 ".into()));
                assert_eq!(scroll_badge_text(42, 5), None);

                // Barre de recherche : rendue sans débordement de 1 à 120 colonnes.
                let input = TextInput::new("erreur");
                for &w in &[1u16, 5, 15, 25, 40, 80, 120] {
                    for not_found in [false, true] {
                        let mut term = Terminal::new(TestBackend::new(w, 1)).unwrap();
                        term.draw(|f| render_search_bar(f, Rect::new(0, 0, w, 1), &input, not_found)).unwrap();
                        let buf = term.backend().buffer();
                        for x in 0..w {
                            assert_eq!(buf[(x, 0)].bg, Color::Indexed(236));
                        }
                        if w >= 80 {
                            let row: String = (0..w).map(|x| buf[(x, 0)].symbol()).collect();
                            assert!(row.contains(i18n::tr("Rechercher :")));
                            assert!(row.contains("erreur"));
                            if not_found {
                                assert!(row.contains(i18n::tr("Aucun résultat")));
                            } else {
                                assert!(row.contains(i18n::tr("Entrée/↑ précédent · ↓ suivant · Échap fermer")));
                            }
                        }
                    }
                }
            });
        }
    }

    fn make_viewer(rel: &str, data: PreviewData, target: Option<usize>) -> crate::app::ViewerState {
        crate::app::ViewerState {
            rel_path: rel.into(),
            full_path: std::path::PathBuf::from(format!("/tmp/alpha/{rel}")),
            data: Some(data),
            parsed: None,
            last_stamp: None,
            deleted: false,
            loading: false,
            inflight: false,
            scroll: 0,
            at_bottom: false,
            cache_width: 0,
            cache_version: 0,
            content_version: 1,
            cached_lines: Vec::new(),
            line_starts: Vec::new(),
            target_line: target,
            scroll_to_target: target.is_some(),
        }
    }

    #[test]
    fn viewer_target_line_scrolls_highlights_wraps_reloads_and_reopens() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = crate::app::tests::test_app_with_projects();
        app.sidebar_collapsed = true;
        let long_line = "x".repeat(80);
        let text = format!(
            "ligne 1\n{long_line}\nligne 3\nligne 4\nligne 5\nligne 6 cible\nligne 7\nligne 8\nligne 9\nligne 10\nligne 11\nligne 12\nligne 13\nligne 14\nligne 15\nligne 16\nligne 17\nligne 18\n"
        );

        app.projects[0].viewer = Some(make_viewer(
            "demo.rs",
            PreviewData::Text {
                text: text.clone(),
                is_markdown: false,
                stamp: files::FileStamp { mtime_ns: 0, size: text.len() as u64 },
            },
            Some(6),
        ));
        let mut terminal = Terminal::new(TestBackend::new(80, 14)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        let content_rect = app.hit.viewer_content.expect("zone d'aperçu attendue");
        let v = app.projects[0].viewer.as_ref().unwrap();
        assert!(!v.scroll_to_target, "le défilement cible ne s'applique qu'au premier rendu");
        // La ligne 2 (80 caractères) est repliée, donc la ligne source 6 démarre après l'indice 5.
        let target_display = v.line_starts[5];
        assert!(target_display > 5, "la ligne longue doit avoir été repliée");
        assert_eq!(v.scroll, target_display - 3, "la ligne visée doit être la 4e ligne visible");
        let buf = terminal.backend().buffer();
        let target_y = content_rect.y + 3;
        assert_eq!(buf[(content_rect.x + 1, target_y)].bg, Color::Indexed(237));

        // Rechargement automatique après défilement manuel : garde le défilement et le surlignage.
        {
            let v = app.projects[0].viewer.as_mut().unwrap();
            v.scroll += 1;
            v.content_version += 1;
        }
        let saved_scroll = app.projects[0].viewer.as_ref().unwrap().scroll;
        terminal.draw(|f| app.render(f)).unwrap();
        let v = app.projects[0].viewer.as_ref().unwrap();
        assert_eq!(v.scroll, saved_scroll);
        assert_eq!(v.cached_lines[target_display].style.bg, Some(Color::Indexed(237)));

        // Ligne au-delà de la fin : défile tout en bas, sans surlignage.
        {
            let v = app.projects[0].viewer.as_mut().unwrap();
            v.target_line = Some(999);
            v.scroll_to_target = true;
            v.content_version += 1;
        }
        terminal.draw(|f| app.render(f)).unwrap();
        let v = app.projects[0].viewer.as_ref().unwrap();
        let expected_bottom = v.cached_lines.len().saturating_sub(content_rect.height as usize);
        assert_eq!(v.scroll, expected_bottom);
        assert!(v.cached_lines.iter().all(|l| l.style.bg != Some(Color::Indexed(237))));

        // Fichier Markdown : la ligne cible est ignorée (ouverture en haut, sans surlignage).
        let md_text = "# Titre\n\nligne 1\n\nligne 2\n\nligne 3\n\nligne 4\n\nligne 5\n\nligne 6\n".to_string();
        let mut md_viewer = make_viewer(
            "notes.md",
            PreviewData::Text {
                text: md_text.clone(),
                is_markdown: true,
                stamp: files::FileStamp { mtime_ns: 0, size: md_text.len() as u64 },
            },
            Some(6),
        );
        md_viewer.parsed = Some(markdown::parse(&md_text));
        app.projects[0].viewer = Some(md_viewer);
        terminal.draw(|f| app.render(f)).unwrap();
        let v = app.projects[0].viewer.as_ref().unwrap();
        assert_eq!(v.scroll, 0);
        assert!(v.cached_lines.iter().all(|l| l.style.bg != Some(Color::Indexed(237))));
    }

    #[test]
    fn mouse_selects_text_in_the_markdown_preview() {
        use ratatui::backend::TestBackend;
        use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        use ratatui::Terminal;

        let mut app = crate::app::tests::test_app_with_projects();
        let filler: String = (0..60).map(|i| format!("- point {i}\n")).collect();
        let text = format!("# Titre\n\nLe **taux** est de 15 %.\n\n```sh\npython3 -m unittest\n```\n\n{filler}");
        let mut viewer = make_viewer(
            "notes.md",
            PreviewData::Text { text: text.clone(), is_markdown: true, stamp: files::FileStamp { mtime_ns: 0, size: text.len() as u64 } },
            None,
        );
        viewer.parsed = Some(markdown::parse(&text));
        app.projects[0].viewer = Some(viewer);
        let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        // Position à l'écran d'un texte de l'aperçu.
        let area = app.hit.text_views.iter().find(|v| v.surface == Surface::Viewer).expect("aperçu dessiné").area;
        let find = |terminal: &Terminal<TestBackend>, needle: &str| {
            let buf = terminal.backend().buffer();
            (area.y..area.bottom())
                .find_map(|y| {
                    let row: Vec<&str> = (area.x..area.right()).map(|x| buf[(x, y)].symbol()).collect();
                    (0..row.len()).find(|&i| row[i..].concat().starts_with(needle)).map(|i| (area.x + i as u16, y))
                })
                .unwrap_or_else(|| panic!("« {needle} » absent de l'aperçu"))
        };
        let mouse = |app: &mut App, kind, (column, row): (u16, u16)| {
            app.handle_mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE });
        };
        let (down, drag) = (MouseEventKind::Down(MouseButton::Left), MouseEventKind::Drag(MouseButton::Left));

        let start = find(&terminal, "taux");
        mouse(&mut app, down, start);
        mouse(&mut app, drag, (start.0 + 7, start.1));
        assert_eq!(app.take_dragged_text().as_deref(), Some("taux est"));
        terminal.draw(|f| app.render(f)).unwrap();
        let reversed = |terminal: &Terminal<TestBackend>, x| terminal.backend().buffer()[(x, start.1)].modifier.contains(Modifier::REVERSED);
        assert!(reversed(&terminal, start.0) && reversed(&terminal, start.0 + 7) && !reversed(&terminal, start.0 + 8));

        // Triple-clic : une ligne de code, sans remplissage à droite.
        let code = find(&terminal, "python3");
        mouse(&mut app, down, code);
        mouse(&mut app, down, code);
        mouse(&mut app, down, code);
        assert_eq!(app.take_dragged_text().as_deref().map(str::trim), Some("python3 -m unittest"));

        // Glisser sous le bord fait défiler, et la sélection reste accrochée au texte.
        mouse(&mut app, down, start);
        for _ in 0..5 {
            mouse(&mut app, drag, (area.x + 3, area.bottom()));
            terminal.draw(|f| app.render(f)).unwrap();
        }
        assert!(app.projects[0].viewer.as_ref().unwrap().scroll >= 5);
        let long = app.take_dragged_text().unwrap();
        assert!(long.starts_with("taux est de 15 %.") && long.contains("point 20"), "{long}");

        // Un simple clic ne copie rien, et un contenu relu oublie la sélection.
        mouse(&mut app, down, (area.x + 1, area.y + 3));
        assert_eq!(app.take_dragged_text(), None);
        mouse(&mut app, down, (area.x, area.y));
        mouse(&mut app, drag, (area.x + 9, area.y + 2));
        app.projects[0].viewer.as_mut().unwrap().content_version += 1;
        terminal.draw(|f| app.render(f)).unwrap();
        assert!(app.text_selection.is_none());
    }

    #[test]
    fn hints_modal_draws_badges_underlines_and_filters_by_prefix() {
        use alacritty_terminal::index::{Column, Line as GridLine, Point};
        use crate::app::Hint;
        use crate::terminal::layout::Node;
        use crate::text::links::{Link, LinkKind};
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = crate::app::tests::test_app_with_projects();
        app.projects[0].tabs.push(Tab::Term { root: Node::Leaf(1), active: 1, zoomed: false, done: false, name: None });
        app.projects[0].active_tab = 0;
        let hints = vec![
            Hint {
                label: "as".into(),
                link: Link { kind: LinkKind::Path, start: 2, end: 12, text: "src/app.rs".into(), line: None, col: None },
                start: Point::new(GridLine(0), Column(2)),
                end: Point::new(GridLine(0), Column(11)),
            },
            Hint {
                label: "df".into(),
                link: Link { kind: LinkKind::Commit, start: 0, end: 7, text: "5a3f9c2".into(), line: None, col: None },
                start: Point::new(GridLine(1), Column(0)),
                end: Point::new(GridLine(1), Column(6)),
            },
        ];
        app.modal = Modal::Hints { pane: 1, hints, typed: String::new() };
        let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        let pane_area = app.hit.panes.iter().find(|(id, _)| *id == 1).map(|(_, r)| *r).expect("panneau attendu");
        let buf = terminal.backend().buffer();
        let c0 = &buf[(pane_area.x + 2, pane_area.y)];
        let c1 = &buf[(pane_area.x + 3, pane_area.y)];
        assert_eq!(c0.symbol(), "a");
        assert_eq!((c0.fg, c0.bg), (Color::Black, Color::Yellow));
        assert!(c0.modifier.contains(Modifier::BOLD));
        assert_eq!(c1.symbol(), "s");
        assert_eq!((c1.fg, c1.bg), (Color::Black, Color::Yellow));
        assert!(buf[(pane_area.x + 6, pane_area.y)].modifier.contains(Modifier::UNDERLINED));
        assert_eq!(buf[(pane_area.x, pane_area.y + 1)].symbol(), "d");
        assert_eq!(buf[(pane_area.x, pane_area.y + 1)].bg, Color::Yellow);

        // Après saisie du préfixe « a », seule l'étiquette « as » reste affichée.
        if let Modal::Hints { typed, .. } = &mut app.modal {
            typed.push('a');
        }
        terminal.draw(|f| app.render(f)).unwrap();
        let buf = terminal.backend().buffer();
        assert_eq!(buf[(pane_area.x + 2, pane_area.y)].symbol(), "a");
        assert_eq!(buf[(pane_area.x + 2, pane_area.y)].bg, Color::Yellow);
        assert_ne!(buf[(pane_area.x, pane_area.y + 1)].bg, Color::Yellow);
        assert!(!buf[(pane_area.x + 3, pane_area.y + 1)].modifier.contains(Modifier::UNDERLINED));
    }
}
