//! Dessin de l'interface : barre latérale (projets, git, graphe), onglets, terminaux, fenêtres.

use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{filter_branches, filter_entries, Action, Activity, App, Focus, HitMap, Modal, PaletteKind, Section, Tab, TextInput};
use crate::logo::{self, Tone};
use crate::pane::PaneState;
use crate::git::{Group, RefKind};
use crate::layout::Dir;
use crate::util;

const ACCENT: Color = Color::Cyan;
const DIM: Color = Color::DarkGray;
const LANE_COLORS: [Color; 7] = [Color::Blue, Color::Yellow, Color::Green, Color::Magenta, Color::Cyan, Color::Red, Color::LightBlue];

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

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width.saturating_sub(2));
    let h = height.min(area.height.saturating_sub(2));
    Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 3, w, h)
}

fn block(title: &str, focused: bool) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(if focused { Style::new().fg(ACCENT) } else { dim() })
        .title(Span::styled(format!(" {title} "), Style::new().add_modifier(Modifier::BOLD)))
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
        let [body, status] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
        let main = if self.sidebar_visible && body.width > 60 {
            let width = self.sidebar_width.min(body.width.saturating_sub(30));
            let [side, main] = Layout::horizontal([Constraint::Length(width), Constraint::Min(20)]).areas(body);
            self.hit.sidebar_area = side;
            // Bordure droite de la barre latérale : se déplace à la souris.
            self.hit.sidebar_border = Some(Rect::new(side.right().saturating_sub(1), side.y, 1, side.height));
            self.render_sidebar(f, side);
            main
        } else {
            body
        };
        self.render_main(f, main);
        self.render_status(f, status);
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

        // Boutons à droite de la barre d'onglets.
        let mut right = tabs_row.right();
        for (label, action) in [("◫ droite", Action::SplitRight), ("⊟ bas", Action::SplitDown), ("☰ commandes", Action::OpenPalette)]
            .into_iter()
            .rev()
        {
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
                Line::from(Span::styled("Le terminal au centre, git à côté.", Style::new().add_modifier(Modifier::BOLD))),
                Line::from(Span::styled("Alt+Maj+O : ajouter un projet  ·  Ctrl+Espace : commandes", dim())),
            ];
            f.render_widget(Paragraph::new(text).centered(), Rect::new(content.x, y, content.width, 2.min(content.bottom().saturating_sub(y))));
            return;
        };

        // Barre d'onglets.
        let mut x = tabs_row.x;
        let project = &self.projects[index];
        let buf = f.buffer_mut();
        for (i, tab) in project.tabs.iter().enumerate() {
            // Contenu : numéro, état (○ repos, ● programme lancé, ⠋ au travail), nom, croix.
            let (state, name) = match tab {
                Tab::Term { active, root, zoomed } => {
                    let pane = self.panes.get(active);
                    let state = pane.map(|p| p.state()).unwrap_or(PaneState::Idle);
                    let mut name = fit(&pane.map(|p| p.display_title()).unwrap_or_default(), 22);
                    let count = root.panes().len();
                    if count > 1 {
                        name = format!("{name} ⊞{count}{}", if *zoomed { " ⛶" } else { "" });
                    }
                    (Some(state), name)
                }
                Tab::Doc { title, .. } => (None, fit(title, 28)),
            };
            let is_active = i == project.active_tab;
            let base = if is_active {
                Style::new().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(Color::Gray).bg(Color::Indexed(236))
            };
            let state_style = match state {
                _ if is_active => base,
                Some(PaneState::Idle) => base.fg(Color::DarkGray),
                Some(_) => base.fg(Color::Green),
                None => base,
            };
            let mut parts: Vec<(String, Style)> = vec![(format!(" {} ", i + 1), base)];
            if let Some(state) = state {
                parts.push((format!("{} ", state.symbol()), state_style));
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

        match project.tabs.get(project.active_tab) {
            None => {
                let logo_area = Rect::new(content.x, content.y, content.width, content.height.saturating_sub(4));
                let drawn = logo::draw(f.buffer_mut(), logo_area, Tone::Vivid, false);
                let y = drawn.map(|r| r.bottom() + 1).unwrap_or(content.y + 1);
                let text = vec![
                    Line::from(format!("Aucun terminal ouvert dans {}", project.name)),
                    Line::from(Span::styled("Entrée ou Alt+Maj+T : nouveau terminal", dim())),
                ];
                f.render_widget(Paragraph::new(text).centered(), Rect::new(content.x, y, content.width, 2.min(content.bottom().saturating_sub(y))));
            }
            Some(Tab::Doc { subtitle, lines, scroll, loading, .. }) => {
                let [head, text] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(content);
                let info = if *loading { format!("{subtitle}  (chargement…)") } else { subtitle.clone() };
                if head.width > 1 {
                    let max_w = (head.width as usize).saturating_sub(1);
                    f.buffer_mut().set_stringn(head.x + 1, head.y, fit(&info, max_w), max_w, dim());
                }
                let visible: Vec<Line> = lines.iter().skip(*scroll).take(text.height as usize).cloned().collect();
                f.render_widget(Paragraph::new(visible), text);
                self.hit.doc_area = Some(text);
            }
            Some(Tab::Term { root, active, zoomed }) => {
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
                let focused_main = self.focus == Focus::Main && matches!(self.modal, Modal::None);
                let mut cursor = None;
                for (id, rect) in panes {
                    let mut pane_area = rect;
                    if multiple && rect.height > 2 {
                        let (title, state) = self.panes.get(&id).map(|p| (p.display_title(), p.state())).unwrap_or_default();
                        let is_active = id == active;
                        let style = if is_active { Style::new().fg(ACCENT).add_modifier(Modifier::BOLD) } else { dim() };
                        let state_style = if state == PaneState::Idle { dim() } else { Style::new().fg(Color::Green) };
                        let buf = f.buffer_mut();
                        buf.set_string(rect.x, rect.y, "─".repeat(rect.width as usize), dim());
                        buf.set_string(rect.x, rect.y, " ", style);
                        buf.set_string(rect.x + 1, rect.y, state.symbol(), state_style);
                        let label = fit(&format!(" {title} "), rect.width.saturating_sub(2) as usize);
                        buf.set_string(rect.x + 2, rect.y, label, style);
                        pane_area = Rect::new(rect.x, rect.y + 1, rect.width, rect.height - 1);
                    }
                    if let Some(pane) = self.panes.get_mut(&id) {
                        pane.resize(pane_area.width, pane_area.height);
                        let info = pane.render(pane_area, f.buffer_mut(), focused_main && id == active);
                        if info.cursor.is_some() {
                            cursor = info.cursor;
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
                    }
                    self.hit.panes.push((id, pane_area));
                }
                let buf = f.buffer_mut();
                for sep in &seps {
                    let ch = if sep.dir == Dir::Horizontal { "│" } else { "─" };
                    for y in sep.rect.y..sep.rect.bottom() {
                        for x in sep.rect.x..sep.rect.right() {
                            buf[(x, y)].set_symbol(ch).set_style(dim());
                        }
                    }
                }
                self.hit.seps = seps;
                if let Some(pos) = cursor {
                    f.set_cursor_position(pos);
                }
            }
        }
    }

    // ------------------------------------------------------------------ //
    // Barre latérale
    // ------------------------------------------------------------------ //

    fn render_sidebar(&mut self, f: &mut Frame, area: Rect) {
        let projects_h = (self.projects.len().clamp(1, 8) as u16) + 2;
        let rest = area.height.saturating_sub(projects_h);
        let default_graph = (rest * 2 / 5).max(5);
        let graph_h = self.graph_height.unwrap_or(default_graph).clamp(3, rest.saturating_sub(5).max(3));
        let [projects, git_area, graph_area] =
            Layout::vertical([Constraint::Length(projects_h), Constraint::Min(4), Constraint::Length(graph_h)]).areas(area);
        self.render_projects(f, projects);
        self.render_git(f, git_area);
        if graph_area.height >= 3 {
            self.render_graph(f, graph_area);
            // Bordure haute du graphe : se déplace à la souris pour agrandir l'un ou l'autre.
            self.hit.graph_border = Some(Rect::new(graph_area.x, graph_area.y, graph_area.width.saturating_sub(1), 1));
        }
    }

    fn render_projects(&mut self, f: &mut Frame, area: Rect) {
        let focused = self.focus == Focus::Sidebar && self.section == Section::Projects;
        let b = block("Projets", focused).title(Line::from(Span::styled(" + ", Style::new().fg(ACCENT))).right_aligned());
        let inner = b.inner(area);
        f.render_widget(b, area);
        self.hit.projects_area = area;
        self.hit.add_project = Some(Rect::new(area.right().saturating_sub(4), area.y, 3, 1));
        let height = inner.height as usize;
        let offset = self.sel_project.saturating_sub(height.saturating_sub(1));
        let width = inner.width as usize;
        let blink = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0) / 500) % 2 == 0;
        let mut lines = Vec::new();
        for (i, p) in self.projects.iter().enumerate().skip(offset).take(height) {
            let is_active = Some(i) == self.active;
            let dot = match p.activity {
                Activity::Running => Span::styled(if blink { "●" } else { "○" }, Style::new().fg(Color::Blue)),
                Activity::Done => Span::styled("●", Style::new().fg(Color::Green)),
                Activity::Bell => Span::styled("●", Style::new().fg(Color::Yellow)),
                Activity::None => Span::raw(if is_active { "▸" } else { " " }),
            };
            let name_style = if is_active { Style::new().add_modifier(Modifier::BOLD) } else { Style::new() };
            let mut right = Vec::new();
            match (p.discovered, &p.repo, &p.status) {
                (false, _, _) => right.push(Span::styled("…", dim())),
                (true, None, _) => right.push(Span::styled("sans git", dim())),
                (_, _, Some(st)) => {
                    let branch = st.branch.clone().unwrap_or_else(|| "détachée".into());
                    right.push(Span::styled(fit(&branch, 14), dim()));
                    let total = st.total();
                    if total > 0 {
                        right.push(Span::styled(format!(" {total}"), Style::new().fg(Color::Yellow)));
                    }
                }
                _ => right.push(Span::styled("…", dim())),
            }
            let selected = focused && i == self.sel_project;
            lines.push(list_line(vec![dot, Span::raw(" "), Span::styled(p.name.clone(), name_style)], right, width, selected));
            self.hit.projects.push((i, Rect::new(inner.x, inner.y + (i - offset) as u16, inner.width, 1)));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn render_git(&mut self, f: &mut Frame, area: Rect) {
        let focused = self.focus == Focus::Sidebar && self.section == Section::Changes;
        self.hit.changes_area = area;
        let Some(index) = self.active else {
            f.render_widget(block("Git", focused), area);
            return;
        };
        let project = &self.projects[index];
        let mut b = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(if focused { Style::new().fg(ACCENT) } else { dim() });
        if self.busy > 0 || self.ai_busy {
            b = b.title(Line::from(Span::styled(" ⟳ ", Style::new().fg(Color::Yellow))).right_aligned());
        }
        let inner = b.inner(area);
        if !project.discovered {
            f.render_widget(b.title(Span::styled(" Git ", Style::new().add_modifier(Modifier::BOLD))), area);
            f.render_widget(Paragraph::new(Span::styled("Lecture du dépôt…", dim())), inner);
            return;
        }
        if project.repo.is_none() {
            f.render_widget(b.title(Span::styled(" Git ", Style::new().add_modifier(Modifier::BOLD))), area);
            let text = vec![
                Line::from(Span::styled("Pas de dépôt git", Style::new().add_modifier(Modifier::BOLD))),
                Line::from(Span::styled("i (dans cette zone) : initialiser", dim())),
            ];
            f.render_widget(Paragraph::new(text), inner);
            return;
        }
        let Some(st) = project.status.clone() else {
            f.render_widget(b.title(Span::styled(" Git ", Style::new().add_modifier(Modifier::BOLD))), area);
            f.render_widget(Paragraph::new(Span::styled("Lecture du dépôt…", dim())), inner);
            return;
        };
        // Branche et synchro dans le titre.
        let branch = st.branch.clone().unwrap_or_else(|| format!("détachée {}", st.oid.as_deref().unwrap_or("").chars().take(7).collect::<String>()));
        let mut title = vec![
            Span::styled(" Git ", Style::new().add_modifier(Modifier::BOLD)),
            Span::styled("· ⎇ ", Style::new().fg(ACCENT)),
            Span::styled(branch, Style::new().add_modifier(Modifier::BOLD)),
        ];
        if st.upstream.is_some() {
            if st.ahead > 0 || st.behind > 0 {
                title.push(Span::styled(format!(" ↓{} ↑{}", st.behind, st.ahead), Style::new().fg(Color::Yellow)));
            }
        } else if !st.remotes.is_empty() && st.branch.is_some() {
            title.push(Span::styled(" non publiée", dim()));
        }
        title.push(Span::raw(" "));
        let b = b.title(Line::from(title));
        f.render_widget(b, area);

        let width = inner.width as usize;
        let mut lines: Vec<Line> = Vec::new();
        // Message de commit.
        let first = project.draft.lines().next().unwrap_or("");
        let msg_line = if first.is_empty() {
            Line::from(vec![Span::styled("✎ ", Style::new().fg(ACCENT)), Span::styled("Message du commit…  (c)", dim())])
        } else {
            Line::from(vec![Span::styled("✎ ", Style::new().fg(ACCENT)), Span::raw(fit(first, width.saturating_sub(2)))])
        };
        if inner.height >= 1 {
            self.hit.commit_box = Some(Rect::new(inner.x, inner.y, inner.width, 1));
        }
        lines.push(msg_line);
        let label = if !st.staged.is_empty() {
            "✓ Commit"
        } else if !st.unstaged.is_empty() || !st.untracked.is_empty() {
            "✓ Commit (tout)"
        } else {
            "✓ Commit"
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
            Span::styled(if self.ai_available { "  g : message par Claude" } else { "" }, dim()),
        ]));
        if let Some(op) = &st.operation {
            let text = match op.as_str() {
                "merge" => "⚠ Fusion en cours : résous, indexe, commit · O abandonner",
                "rebase" => "⚠ Rebase en cours · C continuer · O abandonner",
                "cherry-pick" => "⚠ Cherry-pick en cours · C continuer · O abandonner",
                _ => "⚠ Revert en cours · C continuer · O abandonner",
            };
            lines.push(Line::from(Span::styled(fit(text, width), Style::new().fg(Color::Yellow))));
        }
        let header_rows = lines.len();

        // Liste des modifications.
        let changes = project.changes();
        let mut rows: Vec<(Option<usize>, Line)> = Vec::new();
        let mut last_group = None;
        for (i, c) in changes.iter().enumerate() {
            let group = match c.group {
                Group::Untracked => Group::Unstaged,
                g => g,
            };
            if last_group != Some(group) {
                last_group = Some(group);
                let (name, count) = match group {
                    Group::Conflict => ("Conflits", st.conflicts.len()),
                    Group::Staged => ("Indexées", st.staged.len()),
                    _ => ("Modifications", st.unstaged.len() + st.untracked.len()),
                };
                rows.push((None, Line::from(Span::styled(format!("{name} ({count})"), Style::new().fg(Color::Gray).add_modifier(Modifier::BOLD)))));
            }
            let (dir, name) = match c.path.rfind('/') {
                Some(pos) => (&c.path[..pos], &c.path[pos + 1..]),
                None => ("", c.path.as_str()),
            };
            let code_style = match (c.group, c.code) {
                (Group::Conflict, _) | (_, 'D') => Style::new().fg(Color::Red),
                (_, 'A') | (_, 'U') => Style::new().fg(Color::Green),
                (_, 'R') | (_, 'C') => Style::new().fg(Color::Blue),
                _ => Style::new().fg(Color::Yellow),
            };
            let name_style = if c.code == 'D' { Style::new().add_modifier(Modifier::CROSSED_OUT) } else { Style::new() };
            let selected = focused && i == self.sel_change;
            rows.push((
                Some(i),
                list_line(
                    vec![Span::raw("  "), Span::styled(name.to_string(), name_style), Span::raw(" "), Span::styled(dir.to_string(), dim())],
                    vec![Span::styled(c.code.to_string(), code_style.add_modifier(Modifier::BOLD))],
                    width,
                    selected,
                ),
            ));
        }
        if changes.is_empty() {
            rows.push((None, Line::from(Span::styled("Aucune modification", dim()))));
        }
        let list_height = (inner.height as usize).saturating_sub(header_rows);
        let selected_row = rows.iter().position(|(i, _)| *i == Some(self.sel_change)).unwrap_or(0);
        if selected_row < self.change_offset {
            self.change_offset = selected_row.saturating_sub(1);
        } else if selected_row >= self.change_offset + list_height {
            self.change_offset = (selected_row + 1).saturating_sub(list_height);
        }
        self.change_offset = self.change_offset.min(rows.len().saturating_sub(list_height));
        for (row, (index, line)) in rows.into_iter().enumerate().skip(self.change_offset).take(list_height) {
            if let Some(i) = index {
                let y = inner.y + (header_rows + row - self.change_offset) as u16;
                self.hit.changes.push((i, Rect::new(inner.x, y, inner.width, 1)));
            }
            lines.push(line);
        }
        f.render_widget(Paragraph::new(lines), inner);
        if changes.is_empty() {
            let top = inner.y + header_rows as u16 + 1;
            if top < inner.bottom() {
                logo::draw(f.buffer_mut(), Rect::new(inner.x, top, inner.width, inner.bottom() - top), Tone::Faded, false);
            }
        }
    }

    fn render_graph(&mut self, f: &mut Frame, area: Rect) {
        let focused = self.focus == Focus::Sidebar && self.section == Section::Graph;
        self.hit.graph_area = area;
        let scope = if self.all_branches { "toutes les branches" } else { "branche courante" };
        let b = block("Graphe", focused).title(Line::from(Span::styled(format!(" {scope} "), dim())).right_aligned());
        let inner = b.inner(area);
        f.render_widget(b, area);
        let Some(project) = self.project() else { return };
        if project.graph.is_empty() {
            let text = if project.repo.is_some() { "Aucun commit pour l'instant" } else { "" };
            f.render_widget(Paragraph::new(Span::styled(text, dim())), inner);
            if inner.height > 2 {
                logo::draw(f.buffer_mut(), Rect::new(inner.x, inner.y + 1, inner.width, inner.height - 1), Tone::Faded, false);
            }
            return;
        }
        let height = inner.height as usize;
        if self.sel_commit < self.graph_offset {
            self.graph_offset = self.sel_commit;
        } else if self.sel_commit >= self.graph_offset + height {
            self.graph_offset = (self.sel_commit + 1).saturating_sub(height);
        }
        let Some(project) = self.project() else { return };
        let head = project.status.as_ref().and_then(|s| s.oid.clone());
        let lane_cells = project.graph_lanes * 2;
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
                spans.push(Span::styled(format!("{} ", fit(name, 16)), style));
            }
            spans.push(Span::raw(row.commit.subject.clone()));
            let right = vec![Span::styled(format!(" {}", util::relative_short(row.commit.date)), dim())];
            let selected = focused && i == self.sel_commit;
            lines.push(list_line(spans, right, width, selected));
            hits.push((i, Rect::new(inner.x, inner.y + (i - self.graph_offset) as u16, inner.width, 1)));
        }
        self.hit.graph.extend(hits);
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn render_status(&mut self, f: &mut Frame, area: Rect) {
        let in_doc = self.project().is_some_and(|p| matches!(p.tabs.get(p.active_tab), Some(Tab::Doc { .. })));
        let (badge, color, hints) = if self.focus == Focus::Sidebar {
            let hints = match self.section {
                Section::Projects => "⏎ ouvrir · x retirer · o ajouter · Tab section · Échap terminal · Ctrl+Espace commandes",
                Section::Changes => "⏎ diff · espace indexer · x annuler · a tout indexer · c message · p push · b branches · Échap terminal",
                Section::Graph => "⏎ voir le commit · v toutes/courante · Tab section · Échap terminal · Ctrl+Espace commandes",
            };
            (" GIT ", Color::Magenta, hints)
        } else if in_doc {
            (" DIFF ", Color::Blue, "↑↓ PgPréc PgSuiv : défiler · q : fermer · Ctrl+Espace : commandes")
        } else {
            (
                " TERMINAL ",
                Color::Green,
                "Ctrl+Espace commandes · Alt+Maj+D/E diviser · Alt+Maj+T onglet · Alt+Maj+←↑↓→ panneau · Alt+Maj+G git · Alt+Maj+H aide",
            )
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
        match &self.modal {
            Modal::None => {}
            Modal::Palette { filter, selected, kind } => {
                let entries = filter_entries(self.palette_entries(*kind), &filter.text);
                let rect = centered(area, 78, 24);
                f.render_widget(Clear, rect);
                let title = if *kind == PaletteKind::Themes { "Thème" } else { "Commandes" };
                let b = block(title, true)
                    .title_bottom(Line::from(Span::styled(" ↑↓ choisir · Entrée exécuter · Échap fermer ", dim())).right_aligned());
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                let [field, list_area] = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(inner);
                f.buffer_mut().set_string(field.x, field.y, "› ", Style::new().fg(ACCENT));
                let field_input = Rect::new(field.x + 2, field.y, field.width.saturating_sub(2), 1);
                if filter.text.is_empty() {
                    let hint = if *kind == PaletteKind::Themes { "filtrer les thèmes" } else { "tape pour filtrer : diviser, commit, thème, projet…" };
                    f.buffer_mut().set_string(field_input.x, field_input.y, hint, dim());
                    f.set_cursor_position(Position::new(field_input.x, field_input.y));
                } else {
                    render_input(f, filter, field_input, true);
                }
                let height = list_area.height as usize;
                let width = list_area.width as usize;
                let selected = (*selected).min(entries.len().saturating_sub(1));
                let offset = selected.saturating_sub(height.saturating_sub(1));
                let mut lines = Vec::new();
                if entries.is_empty() {
                    lines.push(Line::from(Span::styled("Aucune commande ne correspond", dim())));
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
                let rect = centered(area, 76, 14);
                f.render_widget(Clear, rect);
                let title = if *amend { "Modifier le dernier commit (amend)" } else { "Message de commit" };
                let b = block(title, true);
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                let [info, text_area, help] = Layout::vertical([Constraint::Length(1), Constraint::Min(1), Constraint::Length(2)]).areas(inner);
                let st = self.project().and_then(|p| p.status.as_ref());
                let branch = st.and_then(|s| s.branch.clone()).unwrap_or_else(|| "HEAD".into());
                let scope = match st {
                    Some(s) if !s.staged.is_empty() => format!("{} fichier(s) indexé(s)", s.staged.len()),
                    Some(s) if s.has_changes() => "rien d'indexé : toutes les modifications seront incluses".to_string(),
                    _ => "aucune modification".to_string(),
                };
                f.render_widget(Paragraph::new(Span::styled(fit(&format!("Sur « {branch} » · {scope}"), info.width as usize), dim())), info);
                render_input(f, input, text_area, true);
                let hint = vec![
                    Line::from(Span::styled("Entrée : commit · Alt+Entrée : nouvelle ligne · Ctrl+P : commit et push", dim())),
                    Line::from(Span::styled(
                        if self.ai_busy { "Claude rédige le message…" } else { "Ctrl+G : générer avec Claude · Échap : fermer (brouillon gardé)" },
                        dim(),
                    )),
                ];
                f.render_widget(Paragraph::new(hint), help);
            }
            Modal::AddProject { input } => {
                let rect = centered(area, 80, 6);
                f.render_widget(Clear, rect);
                let b = block("Ajouter un projet", true);
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                let [field, help] = Layout::vertical([Constraint::Length(2), Constraint::Length(1)]).areas(inner);
                render_input(f, input, field, true);
                f.render_widget(Paragraph::new(Span::styled("Tab : compléter · Entrée : ajouter · Échap : annuler", dim())), help);
            }
            Modal::Branches { filter, list, selected, loading } => {
                let rect = centered(area, 72, 22);
                f.render_widget(Clear, rect);
                let b = block("Branches", true);
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                let [field, list_area, help] = Layout::vertical([Constraint::Length(1), Constraint::Min(1), Constraint::Length(2)]).areas(inner);
                f.buffer_mut().set_string(field.x, field.y, "› ", Style::new().fg(ACCENT));
                let field_input = Rect::new(field.x + 2, field.y, field.width.saturating_sub(2), 1);
                if filter.text.is_empty() {
                    f.buffer_mut().set_string(field_input.x, field_input.y, "filtrer, ou nom d'une nouvelle branche", dim());
                    f.set_cursor_position(Position::new(field_input.x, field_input.y));
                } else {
                    render_input(f, filter, field_input, true);
                }
                let visible = filter_branches(list, &filter.text);
                let width = list_area.width as usize;
                let height = list_area.height as usize;
                let offset = selected.saturating_sub(height.saturating_sub(1));
                let mut lines = Vec::new();
                if *loading {
                    lines.push(Line::from(Span::styled("Chargement…", dim())));
                } else if visible.is_empty() {
                    let name = filter.text.trim();
                    lines.push(Line::from(Span::styled(
                        if name.is_empty() { "Aucune branche".to_string() } else { format!("Entrée : créer la branche « {name} »") },
                        Style::new().fg(Color::Green),
                    )));
                }
                for (i, branch) in visible.iter().enumerate().skip(offset).take(height) {
                    let mark = if branch.current { Span::styled("✓ ", Style::new().fg(Color::Green)) } else { Span::raw("  ") };
                    let name_style = if branch.remote { Style::new().fg(Color::Magenta) } else { Style::new().add_modifier(Modifier::BOLD) };
                    let mut right = Vec::new();
                    if branch.merged && !branch.current && !branch.remote {
                        right.push(Span::styled("fusionnée ", Style::new().fg(Color::Green)));
                    }
                    if let Some(up) = &branch.upstream {
                        right.push(Span::styled(format!("→ {} ", fit(up, 18)), dim()));
                    }
                    right.push(Span::styled(util::relative_short(branch.date), dim()));
                    lines.push(list_line(
                        vec![mark, Span::styled(branch.name.clone(), name_style), Span::raw("  "), Span::styled(branch.subject.clone(), dim())],
                        right,
                        width,
                        i == *selected,
                    ));
                }
                f.render_widget(Paragraph::new(lines), list_area);
                let hint = vec![
                    Line::from(Span::styled("Entrée : basculer (ou créer) · Ctrl+N : créer « filtre »", dim())),
                    Line::from(Span::styled("Ctrl+F : fusionner dans la branche courante · Ctrl+D : supprimer · Échap", dim())),
                ];
                f.render_widget(Paragraph::new(hint), help);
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
                        Span::styled(" o ", Style::new().fg(Color::Black).bg(Color::Red).add_modifier(Modifier::BOLD)),
                        Span::raw(" oui    "),
                        Span::styled(" n ", Style::new().fg(Color::Black).bg(Color::Gray).add_modifier(Modifier::BOLD)),
                        Span::raw(" non"),
                    ]),
                ];
                f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), inner);
            }
            Modal::Error { title, body, scroll } => {
                let rect = centered(area, 90, 16);
                f.render_widget(Clear, rect);
                let b = Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(Style::new().fg(Color::Red))
                    .title(Span::styled(format!(" {title} "), Style::new().fg(Color::Red).add_modifier(Modifier::BOLD)))
                    .title_bottom(Line::from(Span::styled(" Échap : fermer ", dim())).right_aligned());
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                f.render_widget(Paragraph::new(body.clone()).wrap(Wrap { trim: false }).scroll((*scroll, 0)), inner);
            }
            Modal::Help => {
                let rect = centered(area, 86, 34);
                f.render_widget(Clear, rect);
                let b = block("Aide — Sidetty", true).title_bottom(Line::from(Span::styled(" Échap : fermer ", dim())).right_aligned());
                let inner = b.inner(rect);
                f.render_widget(b, rect);
                f.render_widget(Paragraph::new(help_lines()), inner);
            }
        }
    }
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

fn help_lines() -> Vec<Line<'static>> {
    let key = |k: &str, d: &str| {
        Line::from(vec![Span::styled(format!("  {k:<26}"), Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)), Span::raw(d.to_string())])
    };
    let head = |t: &str| Line::from(Span::styled(t.to_string(), Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)));
    vec![
        head("Partout"),
        key("Ctrl+Espace", "palette de commandes : toutes les actions, avec recherche"),
        key("Alt+Maj+D · Alt+Maj+E", "diviser à droite · en bas (autant de fois que voulu)"),
        key("Alt+Maj+T · Alt+Maj+W", "nouvel onglet · fermer le panneau"),
        key("Alt+Maj+Z", "plein écran du panneau (et retour)"),
        key("Alt+Maj+← ↑ ↓ →", "aller au panneau voisin"),
        key("Alt+Maj+N · Alt+Maj+P", "onglet suivant · précédent"),
        key("Alt+Maj+PgSuiv · PgPréc", "projet suivant · précédent"),
        key("Alt+Maj+O", "ajouter un projet (dossier)"),
        key("Alt+Maj+G · Alt+Maj+C", "panneau git · message de commit"),
        key("Alt+Maj+B · Alt+Maj+R", "barre latérale · actualiser git"),
        key("Alt+Maj+H · Alt+Maj+Q", "cette aide · quitter"),
        Line::from(""),
        head("Panneau git (Alt+Maj+G, Échap pour revenir au terminal)"),
        key("Tab · ↑ ↓", "section suivante · se déplacer"),
        key("Entrée", "ouvrir le projet / le diff du fichier / le commit"),
        key("espace (ou s) · u", "indexer ou retirer de l'index · retirer"),
        key("x · X", "annuler les modifications du fichier · de tous"),
        key("a · A", "tout indexer · tout retirer de l'index"),
        key("c · m · g", "message de commit · amend · message rédigé par Claude"),
        key("p · P · f · y", "push · pull · fetch · synchroniser"),
        key("b · z · Z", "branches · remiser (stash) · appliquer la remise"),
        key("v (graphe)", "toutes les branches / branche courante"),
        Line::from(""),
        head("Souris"),
        key("clic", "projet, fichier (diff), commit, onglet, panneau, boutons ◫ ⊟ ☰"),
        key("glisser une bordure", "redimensionner : barre latérale, graphe, panneaux"),
        key("glisser (terminal)", "sélectionner et copier · Maj+glisser : sélection native"),
    ]
}

/// Diff → lignes colorées avec numéros de ligne (ancien / nouveau).
pub fn render_diff(text: &str) -> Vec<Line<'static>> {
    const META: [&str; 14] = [
        "index ", "--- ", "+++ ", "new file mode", "deleted file mode", "similarity index", "dissimilarity index",
        "rename from", "rename to", "copy from", "copy to", "old mode", "new mode", "Binary files",
    ];
    let mut out = Vec::new();
    let (mut old, mut new) = (0usize, 0usize);
    let mut in_hunk = false;
    let gutter = |a: Option<usize>, b: Option<usize>| {
        let f = |n: Option<usize>| n.map(|v| format!("{v:>5}")).unwrap_or_else(|| " ".repeat(5));
        Span::styled(format!("{} {} ", f(a), f(b)), dim())
    };
    for line in text.lines().take(40_000) {
        let owned = line.replace('\t', "    ");
        if line.starts_with("diff --git") || line.starts_with("diff --cc") {
            in_hunk = false;
            out.push(Line::from(""));
            out.push(Line::from(Span::styled(owned, Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD))));
        } else if !in_hunk && META.iter().any(|m| line.starts_with(m)) {
            out.push(Line::from(Span::styled(owned, dim())));
        } else if line.starts_with("@@") {
            let nums: Vec<usize> = line
                .split(' ')
                .filter(|p| p.starts_with('-') || p.starts_with('+'))
                .filter_map(|p| p[1..].split(',').next().and_then(|n| n.parse().ok()))
                .collect();
            if nums.len() >= 2 {
                old = nums[0];
                new = nums[1];
            }
            in_hunk = true;
            out.push(Line::from(Span::styled(owned, Style::new().fg(Color::Cyan))));
        } else if in_hunk && line.starts_with('+') {
            out.push(Line::from(vec![gutter(None, Some(new)), Span::styled(owned, Style::new().fg(Color::Green))]));
            new += 1;
        } else if in_hunk && line.starts_with('-') {
            out.push(Line::from(vec![gutter(Some(old), None), Span::styled(owned, Style::new().fg(Color::Red))]));
            old += 1;
        } else if in_hunk && line.starts_with(' ') {
            out.push(Line::from(vec![gutter(Some(old), Some(new)), Span::raw(owned)]));
            old += 1;
            new += 1;
        } else if in_hunk && line.starts_with('\\') {
            out.push(Line::from(Span::styled(owned, dim())));
        } else {
            in_hunk = false;
            let style = if line.starts_with("commit ") { Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD) } else { Style::new() };
            out.push(Line::from(Span::styled(owned, style)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_diff_empty_and_styles() {
        assert!(render_diff("").is_empty());

        let diff = "\
@@ -1,3 +1,3 @@
 contexte
-ancien
+nouveau
";
        let lines = render_diff(diff);
        assert_eq!(lines.len(), 4);

        let hunk_style = lines[0].spans[0].style;
        let ctx_style = lines[1].spans.last().unwrap().style;
        let del_style = lines[2].spans.last().unwrap().style;
        let add_style = lines[3].spans.last().unwrap().style;

        assert_ne!(hunk_style, ctx_style);
        assert_ne!(del_style, ctx_style);
        assert_ne!(add_style, ctx_style);
        assert_ne!(add_style, del_style);
    }
}
