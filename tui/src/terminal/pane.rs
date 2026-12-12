//! Un terminal intégré : un PTY + l'émulateur d'Alacritty, dessiné dans un rectangle.

use std::borrow::Cow;
use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Grid, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::{Cell, Flags, Hyperlink};
use alacritty_terminal::term::search::{Match, RegexSearch};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color as AColor, CursorShape, CursorStyle, NamedColor};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier};

use crate::app::AppEvent;
use crate::text::links;

pub type PaneId = u64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub cols: usize,
    pub lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

fn window_size(size: Size) -> WindowSize {
    WindowSize { num_lines: size.lines as u16, num_cols: size.cols as u16, cell_width: 8, cell_height: 16 }
}

/// Relaie les événements de l'émulateur vers la boucle principale. Les « Wakeup »
/// (nouvelle sortie) sont fusionnés : un seul en attente à la fois.
#[derive(Clone)]
pub struct Listener {
    id: PaneId,
    tx: Sender<AppEvent>,
    pending: Arc<AtomicBool>,
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        if matches!(event, TermEvent::Wakeup) && self.pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self.tx.send(AppEvent::Term(self.id, event));
    }
}

/// Délai pendant lequel un programme qui vient d'écrire est considéré « au travail ».
pub const BUSY_WINDOW: Duration = Duration::from_millis(1500);
/// Durée minimale (en secondes) d'une commande avant notification de fin hors de vue.
pub const LONG_COMMAND_SECS: u64 = 10;

/// Suit la durée de la commande au premier plan dans un terminal.
/// Un changement de nom en cours de route ne réinitialise pas le début.
#[derive(Default, Debug)]
pub struct CommandWatch {
    running: Option<(String, Instant)>,
}

impl CommandWatch {
    pub fn update(&mut self, fg: Option<&str>, now: Instant) -> Option<(String, u64)> {
        match (fg, &self.running) {
            (Some(name), None) => {
                self.running = Some((name.to_string(), now));
                None
            }
            (Some(_), Some(_)) => None,
            (None, Some(_)) => {
                let (name, started) = self.running.take()?;
                let secs = now.saturating_duration_since(started).as_secs();
                if secs >= LONG_COMMAND_SECS { Some((name, secs)) } else { None }
            }
            (None, None) => None,
        }
    }
}

/// Formate une durée de commande (« 9 s », « 1 min 15 s », « 1 h 2 min »).
pub fn format_duration(secs: u64) -> String {
    if secs < 60 {
        crate::i18n::trf("{s} s", &[("s", &secs.to_string())])
    } else if secs < 3600 {
        let m = secs / 60;
        let s = secs % 60;
        crate::i18n::trf("{m} min {s} s", &[("m", &m.to_string()), ("s", &s.to_string())])
    } else {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        crate::i18n::trf("{h} h {m} min", &[("h", &h.to_string()), ("m", &m.to_string())])
    }
}

/// État d'un terminal, affiché dans les onglets.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum PaneState {
    #[default]
    /// Le shell attend : rien ne tourne.
    Idle,
    /// Un programme est lancé mais n'écrit rien en ce moment.
    Running,
    /// Un programme est lancé et produit de la sortie.
    Busy,
}

impl PaneState {
    pub fn symbol(self) -> &'static str {
        const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        match self {
            PaneState::Idle => "○",
            PaneState::Running => "●",
            PaneState::Busy => {
                let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                SPINNER[(ms / 120) as usize % SPINNER.len()]
            }
        }
    }
}

/// Résultat du dessin d'un terminal.
pub struct RenderInfo {
    pub cursor: Option<Position>,
    pub cursor_style: Option<(CursorShape, bool)>,
    /// Nombre de lignes occupées depuis le haut (texte ou curseur).
    pub used_rows: u16,
    /// Shell au repos et bas de l'écran visible : la place libre peut accueillir le logo.
    pub fresh: bool,
    /// Nombre de lignes remontées dans l'historique (0 en bas).
    pub display_offset: usize,
}

pub struct Pane {
    #[allow(dead_code)]
    pub id: PaneId,
    pub term: Arc<FairMutex<Term<Listener>>>,
    sender: EventLoopSender,
    pub pending: Arc<AtomicBool>,
    pub size: Size,
    /// Titre posé par le programme en cours (ex. Claude Code) ; None quand le shell est au repos.
    pub program_title: Option<String>,
    /// Dernière sortie reçue : « travaille » si récente.
    pub last_output: Instant,
    fg_cache: RefCell<(Instant, bool, Option<String>)>,
    pub cmd_watch: CommandWatch,
    pub start_dir: PathBuf,
    child_pid: u32,
    shell_comms: Vec<String>,
    master_fd: i32,
    pub exited: bool,
    selecting: bool,
    /// Occurrence courante de la recherche dans l'historique.
    pub search_match: Option<Match>,
}

impl Pane {
    pub fn spawn(
        id: PaneId,
        project: &Path,
        cwd: &Path,
        size: Size,
        tx: Sender<AppEvent>,
        shell: Option<String>,
        scrollback: usize,
        agents_enabled: bool,
    ) -> std::io::Result<Pane> {
        let pending = Arc::new(AtomicBool::new(false));
        let listener = Listener { id, tx, pending: pending.clone() };
        // Style par défaut « bloc creux » : aucun programme ne peut le demander (DECSCUSR ne
        // connaît que bloc, souligné et barre), il signale donc « rien demandé » et l'hôte
        // garde le curseur réglé par l'utilisateur (voir `host_cursor_style`).
        let config = Config {
            scrolling_history: scrollback,
            default_cursor_style: CursorStyle { shape: CursorShape::HollowBlock, blinking: false },
            kitty_keyboard: true,
            ..Config::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, listener.clone())));

        let mut env = HashMap::new();
        env.insert("TERM".to_string(), "xterm-256color".to_string());
        env.insert("COLORTERM".to_string(), "truecolor".to_string());
        env.insert("TERM_PROGRAM".to_string(), "sidetty".to_string());
        if let Some(socket) = crate::launch::nested::host_socket() {
            env.insert(crate::launch::nested::ENV_VAR.to_string(), socket.to_string_lossy().into_owned());
        }
        if agents_enabled {
            env.insert("SIDETTY".to_string(), env!("CARGO_PKG_VERSION").to_string());
            env.insert("SIDETTY_PROJECT".to_string(), project.to_string_lossy().into_owned());
            env.insert("SIDETTY_AGENTS_DIR".to_string(), crate::agents::agents_dir().to_string_lossy().into_owned());
            env.insert("SIDETTY_AGENT_CMD".to_string(), crate::agents::agent_cmd());
        }
        let shell_comms = shell_comm_names(shell.as_deref());
        let options = tty::Options {
            shell: shell.map(|s| tty::Shell::new(s, Vec::new())),
            working_directory: Some(if cwd.is_dir() { cwd.to_path_buf() } else { crate::util::home_dir() }),
            drain_on_exit: false,
            env,
        };
        let pty = tty::new(&options, window_size(size), id)?;
        let child_pid = pty.child().id();
        let master_fd = pty.file().as_raw_fd();
        let event_loop = EventLoop::new(term.clone(), listener, pty, false, false)?;
        let sender = event_loop.channel();
        event_loop.spawn();
        Ok(Pane {
            id,
            term,
            sender,
            pending,
            size,
            program_title: None,
            last_output: Instant::now(),
            fg_cache: RefCell::new((Instant::now() - Duration::from_secs(1), false, None)),
            cmd_watch: CommandWatch::default(),
            start_dir: cwd.to_path_buf(),
            child_pid,
            shell_comms,
            master_fd,
            exited: false,
            selecting: false,
            search_match: None,
        })
    }

    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let _ = self.sender.send(Msg::Input(bytes.into()));
    }

    /// Frappe au clavier : revient en bas de l'historique et efface la sélection.
    pub fn send_input(&self, bytes: Vec<u8>) {
        {
            let mut term = self.term.lock();
            term.scroll_display(Scroll::Bottom);
            term.selection = None;
        }
        self.write(bytes);
    }

    pub fn paste(&self, text: &str) {
        let bracketed = self.mode().contains(TermMode::BRACKETED_PASTE);
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if bracketed {
            let cleaned = text.replace('\x1b', "");
            self.send_input(format!("\x1b[200~{cleaned}\x1b[201~").into_bytes());
        } else {
            self.send_input(text.into_bytes());
        }
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    pub fn resize(&mut self, cols: u16, lines: u16) {
        let size = Size { cols: cols.max(2) as usize, lines: lines.max(1) as usize };
        if size == self.size {
            return;
        }
        self.size = size;
        self.search_match = None;
        self.term.lock().resize(size);
        let _ = self.sender.send(Msg::Resize(window_size(size)));
    }

    pub fn scroll(&self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
    }

    /// Fait défiler l'historique sans rien envoyer au programme ni effacer la sélection.
    pub fn scroll_to(&self, scroll: Scroll) {
        self.term.lock().scroll_display(scroll);
    }

    // -- recherche dans l'historique ------------------------------------------ //

    /// Recherche incrémentale depuis le bas de la zone visible ; renvoie true si trouvé (ou vide).
    pub fn search_incremental(&mut self, query: &str) -> bool {
        if query.is_empty() {
            self.search_match = None;
            return true;
        }
        let found = search_term_incremental(&mut self.term.lock(), query);
        self.search_match = found;
        self.search_match.is_some()
    }

    /// Occurrence précédente (`previous == true`) ou suivante (`false`) ; renvoie true si trouvé.
    pub fn search_step(&mut self, query: &str, previous: bool) -> bool {
        if query.is_empty() {
            self.search_match = None;
            return true;
        }
        let found = search_term_step(&mut self.term.lock(), query, self.search_match.as_ref(), previous);
        self.search_match = found;
        self.search_match.is_some()
    }

    pub fn clear_search(&mut self) {
        self.search_match = None;
    }

    pub fn display_offset(&self) -> usize {
        self.term.lock().grid().display_offset()
    }

    pub fn shutdown(&self) {
        let _ = self.sender.send(Msg::Shutdown);
    }

    /// Nom du programme au premier plan (ex. « claude »), ou None si le shell est au repos.
    pub fn foreground_process(&self) -> Option<String> {
        if self.exited {
            return None;
        }
        let pgrp = unsafe { libc::tcgetpgrp(self.master_fd) };
        if pgrp <= 0 {
            return None;
        }
        let comm = std::fs::read_to_string(format!("/proc/{pgrp}/comm")).ok();
        resolve_foreground_process(pgrp, self.child_pid, comm.as_deref(), &self.shell_comms)
    }

    /// Arguments du programme au premier plan (`/proc/<pgrp>/cmdline`), ou None.
    pub fn foreground_argv(&self) -> Option<Vec<String>> {
        if self.exited {
            return None;
        }
        let pgrp = unsafe { libc::tcgetpgrp(self.master_fd) };
        if pgrp <= 0 {
            return None;
        }
        let raw = std::fs::read(format!("/proc/{pgrp}/cmdline")).ok()?;
        let argv: Vec<String> = raw.split(|&b| b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
        let argv = argv[..argv.len().saturating_sub(1)].to_vec();
        (!argv.is_empty()).then_some(argv)
    }

    /// Texte de la première ligne de l'écran (barre de titre d'un éditeur plein écran).
    pub fn screen_top_text(&self) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let row = &grid[Line(0)];
        let mut text = String::new();
        for col in 0..grid.columns() {
            let cell = &row[Column(col)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            text.push(cell.c);
        }
        text
    }

    pub fn current_dir(&self) -> PathBuf {
        std::fs::read_link(format!("/proc/{}/cwd", self.child_pid)).unwrap_or_else(|_| self.start_dir.clone())
    }

    /// Programme au premier plan, mis en cache 300 ms (appelé à chaque image).
    pub fn foreground_cached(&self) -> Option<String> {
        let alt = self.mode().contains(TermMode::ALT_SCREEN);
        let mut cache = self.fg_cache.borrow_mut();
        if cache.1 != alt || cache.0.elapsed() > Duration::from_millis(300) {
            *cache = (Instant::now(), alt, self.foreground_process());
        }
        cache.2.clone()
    }

    pub fn state(&self) -> PaneState {
        match self.foreground_cached() {
            None => PaneState::Idle,
            Some(_) if self.last_output.elapsed() < BUSY_WINDOW => PaneState::Busy,
            Some(_) => PaneState::Running,
        }
    }

    /// Nom affiché dans l'onglet : le dossier quand le shell est au repos (le titre
    /// « utilisateur@machine: chemin » posé par l'invite est ignoré), sinon le titre
    /// donné par le programme en cours, ou son nom.
    pub fn display_title(&self) -> String {
        match self.foreground_cached() {
            None => {
                let dir = self.current_dir();
                if dir == crate::util::home_dir() {
                    "~".into()
                } else {
                    dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into())
                }
            }
            Some(name) => match &self.program_title {
                Some(title) if !title.trim().is_empty() => title.trim().to_string(),
                _ => name,
            },
        }
    }

    /// Le programme a changé le titre du terminal.
    pub fn set_title(&mut self, title: String) {
        // Titre posé par l'invite du shell (au repos) : ignoré.
        self.fg_cache.borrow_mut().0 = Instant::now() - Duration::from_secs(1);
        self.program_title = if self.foreground_cached().is_some() { Some(title) } else { None };
    }

    // -- liens (OSC 8, URL, chemins et commits) ------------------------------- //

    /// Renvoie le lien (OSC 8 en priorité, sinon URL, chemin ou commit) sous `(col, row)`.
    pub fn link_at(&self, col: u16, row: u16) -> Option<links::Link> {
        let term = self.term.lock();
        link_info_in_term(&term, col, row).map(|(link, _, _)| link)
    }

    /// Renvoie l'empan (début et fin inclus dans la grille) du lien sous `(col, row)`.
    pub fn link_range_at(&self, col: u16, row: u16) -> Option<(Point, Point)> {
        let term = self.term.lock();
        link_info_in_term(&term, col, row).map(|(_, start, end)| (start, end))
    }

    /// Renvoie tous les liens visibles (OSC 8, URL, chemins, commits) de haut en bas, de gauche à droite.
    pub fn visible_links(&self) -> Vec<(links::Link, Point, Point)> {
        let term = self.term.lock();
        visible_links_in_term(&term)
    }

    // -- sélection à la souris ------------------------------------------------ //

    fn grid_point(&self, col: u16, row: u16) -> Point {
        let term = self.term.lock();
        let offset = term.grid().display_offset() as i32;
        let col = (col as usize).min(self.size.cols.saturating_sub(1));
        let row = (row as usize).min(self.size.lines.saturating_sub(1));
        Point::new(Line(row as i32 - offset), Column(col))
    }

    pub fn has_selection(&self) -> bool {
        self.term.lock().selection_to_string().is_some_and(|t| !t.is_empty())
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term.lock().selection_to_string().filter(|t| !t.is_empty())
    }

    /// Sélectionne tout l'historique et l'écran, et renvoie le texte sélectionné.
    pub fn select_all(&mut self) -> Option<String> {
        let mut term = self.term.lock();
        let start = Point::new(term.topmost_line(), Column(0));
        let end = Point::new(term.bottommost_line(), term.last_column());
        let mut sel = Selection::new(SelectionType::Simple, start, Side::Left);
        sel.update(end, Side::Right);
        term.selection = Some(sel);
        let text = term.selection_to_string().filter(|t| !t.is_empty());
        if text.is_none() {
            term.selection = None;
        }
        text
    }

    pub fn selection_start(&mut self, col: u16, row: u16, kind: SelectionType) {
        let point = self.grid_point(col, row);
        self.term.lock().selection = Some(Selection::new(kind, point, Side::Left));
        self.selecting = true;
    }

    /// Étend la sélection non vide existante jusqu'à `(col, row)` (Maj+clic).
    /// Renvoie `false` s'il n'y a aucune sélection non vide dans ce panneau.
    pub fn selection_extend(&mut self, col: u16, row: u16) -> bool {
        let point = self.grid_point(col, row);
        let mut term = self.term.lock();
        if !term.selection_to_string().is_some_and(|t| !t.is_empty()) {
            return false;
        }
        if let Some(sel) = term.selection.as_mut() {
            sel.update(point, Side::Right);
            sel.include_all();
            self.selecting = true;
            return true;
        }
        false
    }

    pub fn selection_update(&mut self, col: u16, row: u16) {
        if !self.selecting {
            return;
        }
        let point = self.grid_point(col, row);
        if let Some(sel) = self.term.lock().selection.as_mut() {
            sel.update(point, Side::Right);
            sel.include_all();
        }
    }

    /// Termine la sélection et renvoie le texte sélectionné (s'il n'est pas vide).
    pub fn selection_end(&mut self) -> Option<String> {
        if !self.selecting {
            return None;
        }
        self.selecting = false;
        let mut term = self.term.lock();
        let text = term.selection_to_string().filter(|t| !t.is_empty());
        if text.is_none() {
            term.selection = None;
        }
        text
    }

    // -- rendu ---------------------------------------------------------------- //

    /// Dessine le terminal dans `area` ; renvoie le curseur et l'occupation de l'écran.
    pub fn render(&self, area: Rect, buf: &mut Buffer, focused: bool, hover_link: Option<(Point, Point)>) -> RenderInfo {
        let term = self.term.lock();
        let content = term.renderable_content();
        let mut last_row: Option<u16> = None;
        let offset = content.display_offset as i32;
        let selection = content.selection;
        let search_match = self.search_match.as_ref().filter(|m| {
            match_in_bounds(m, term.topmost_line(), term.bottommost_line(), term.last_column())
        });
        let mut symbol = String::with_capacity(4);
        for indexed in content.display_iter {
            let row = indexed.point.line.0 + offset;
            let col = indexed.point.column.0;
            if row < 0 || row as u16 >= area.height || col as u16 >= area.width {
                continue;
            }
            let cell = &indexed.cell;
            let x = area.x + col as u16;
            let y = area.y + row as u16;
            let target = &mut buf[(x, y)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                target.reset();
                continue;
            }
            if cell.c != ' ' && cell.c != '\0' {
                last_row = Some(last_row.map_or(row as u16, |r| r.max(row as u16)));
            }
            symbol.clear();
            symbol.push(if cell.c == '\0' || cell.c == '\t' { ' ' } else { cell.c });
            if let Some(extra) = cell.zerowidth() {
                symbol.extend(extra);
            }
            target.set_symbol(&symbol);
            let matched = search_match.is_some_and(|m| m.contains(&indexed.point));
            if matched {
                target.set_fg(Color::Black);
                target.set_bg(Color::Yellow);
            } else {
                target.set_fg(map_color(cell.fg));
                target.set_bg(map_color(cell.bg));
            }
            let mut modifier = Modifier::empty();
            let flags = cell.flags;
            if flags.contains(Flags::BOLD) {
                modifier |= Modifier::BOLD;
            }
            if flags.contains(Flags::ITALIC) {
                modifier |= Modifier::ITALIC;
            }
            if flags.intersects(Flags::ALL_UNDERLINES)
                || hover_link.is_some_and(|(start, end)| indexed.point >= start && indexed.point <= end)
            {
                modifier |= Modifier::UNDERLINED;
            }
            if flags.contains(Flags::DIM) {
                modifier |= Modifier::DIM;
            }
            if flags.contains(Flags::HIDDEN) {
                modifier |= Modifier::HIDDEN;
            }
            if flags.contains(Flags::STRIKEOUT) {
                modifier |= Modifier::CROSSED_OUT;
            }
            let selected = selection.is_some_and(|s| s.contains(indexed.point));
            if !matched && (flags.contains(Flags::INVERSE) != selected) {
                modifier |= Modifier::REVERSED;
            }
            target.modifier = modifier;
        }
        let cursor = content.cursor;
        let cursor_row = cursor.point.line.0.max(0) as u16;
        let mut position = None;
        let mut cursor_style = None;
        if focused && content.display_offset == 0 && cursor.shape != CursorShape::Hidden {
            let col = cursor.point.column.0 as u16;
            if cursor_row < area.height && col < area.width {
                position = Some(Position::new(area.x + col, area.y + cursor_row));
                let style = term.cursor_style();
                cursor_style = Some((cursor.shape, style.blinking));
            }
        }
        let used = last_row.unwrap_or(0).max(cursor_row);
        let display_offset = content.display_offset;
        let at_bottom = display_offset == 0;
        drop(term);
        // « Vide » : le shell est au repos (aucun programme lancé), on voit le bas de l'écran.
        let idle = at_bottom && self.foreground_cached().is_none();
        RenderInfo { cursor: position, cursor_style, used_rows: used + 1, fresh: idle, display_offset }
    }
}

/// Recherche un lien (OSC 8 en priorité, sinon URL, chemin ou commit sur la ligne logique)
/// au point `(col, row)` relatif à la vue visible. Renvoie `(lien, début_inclus, fin_incluse)`.
fn link_info_in_term<T>(term: &Term<T>, col: u16, row: u16) -> Option<(links::Link, Point, Point)> {
    let grid = term.grid();
    let cols = grid.columns();
    if cols == 0 || col as usize >= cols || row as usize >= grid.screen_lines() {
        return None;
    }
    let offset = grid.display_offset() as i32;
    let line = Line(row as i32 - offset);
    let topmost = grid.topmost_line();
    let bottommost = grid.bottommost_line();
    if line < topmost || line > bottommost {
        return None;
    }

    let mut point = Point::new(line, Column(col as usize));
    if grid[point].flags.contains(Flags::WIDE_CHAR_SPACER) && point.column.0 > 0 {
        point.column -= 1;
    }

    let last_col = Column(cols - 1);
    let mut first_line = point.line;
    while first_line > topmost && grid[first_line - 1i32][last_col].flags.contains(Flags::WRAPLINE) {
        first_line -= 1;
    }
    let mut last_line = point.line;
    while last_line < bottommost && grid[last_line][last_col].flags.contains(Flags::WRAPLINE) {
        last_line += 1;
    }

    // 1. Lien OSC 8 sur la cellule : il l'emporte sur un lien repéré dans le texte.
    if let Some(hl) = grid[point].hyperlink().filter(|h| !h.uri().is_empty()) {
        let mut start = point;
        while let Some(prev) = prev_grid_point(start, first_line, last_col) {
            if cell_matches_hyperlink(grid, prev, last_line, &hl) {
                start = prev;
            } else {
                break;
            }
        }
        let mut end = point;
        while let Some(next) = next_grid_point(end, last_line, last_col) {
            if cell_matches_hyperlink(grid, next, last_line, &hl) {
                end = next;
            } else {
                break;
            }
        }
        let uri = hl.uri().to_owned();
        let len = uri.chars().count();
        let link = links::Link { kind: links::LinkKind::Url, start: 0, end: len, text: uri, line: None, col: None };
        return Some((link, start, end));
    }

    // 2. Sinon, reconstitution de la ligne logique (lignes enchaînées par WRAPLINE).
    let mut text = String::new();
    let mut char_points: Vec<Point> = Vec::new();
    let mut target_char: Option<usize> = None;

    for line_idx in first_line.0..=last_line.0 {
        let cur_line = Line(line_idx);
        let grid_row = &grid[cur_line];
        for col_idx in 0..cols {
            let cur_col = Column(col_idx);
            let cell = &grid_row[cur_col];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let p = Point::new(cur_line, cur_col);
            if p == point {
                target_char = Some(char_points.len());
            }
            let ch = if cell.c == '\0' { ' ' } else { cell.c };
            text.push(ch);
            char_points.push(p);
            if let Some(extra) = cell.zerowidth() {
                for &zw in extra {
                    text.push(zw);
                    char_points.push(p);
                }
            }
        }
    }

    let target = target_char?;
    for link in links::find_links(&text) {
        if target >= link.start && target < link.end {
            let start = char_points[link.start];
            let end = char_points[link.end - 1];
            return Some((link, start, end));
        }
    }
    None
}

/// Collecte tous les liens (OSC 8, URL, chemins, commits) sur la zone visible du terminal,
/// ordonnés de haut en bas puis de gauche à droite.
fn visible_links_in_term<T>(term: &Term<T>) -> Vec<(links::Link, Point, Point)> {
    let grid = term.grid();
    let cols = grid.columns();
    let screen_lines = grid.screen_lines();
    if cols == 0 || screen_lines == 0 {
        return Vec::new();
    }
    let offset = grid.display_offset() as i32;
    let topmost = grid.topmost_line();
    let bottommost = grid.bottommost_line();
    let vis_top = Line(-offset).max(topmost);
    let vis_bot = Line(screen_lines as i32 - 1 - offset).min(bottommost);
    if vis_top > vis_bot {
        return Vec::new();
    }

    let last_col = Column(cols - 1);
    let mut out = Vec::new();
    let mut cur = vis_top.0;

    while cur <= vis_bot.0 {
        let mut first_line = Line(cur);
        while first_line > topmost && grid[first_line - 1i32][last_col].flags.contains(Flags::WRAPLINE) {
            first_line -= 1;
        }
        let mut last_line = Line(cur);
        while last_line < bottommost && grid[last_line][last_col].flags.contains(Flags::WRAPLINE) {
            last_line += 1;
        }
        cur = last_line.0 + 1;

        let mut text = String::new();
        let mut char_points: Vec<Point> = Vec::new();
        let mut osc8: Vec<(usize, usize, String, Point, Point)> = Vec::new();
        let mut active_osc: Option<(Hyperlink, usize, usize, Point, Point)> = None;

        for line_idx in first_line.0..=last_line.0 {
            let cur_line = Line(line_idx);
            let grid_row = &grid[cur_line];
            for col_idx in 0..cols {
                let cur_col = Column(col_idx);
                let cell = &grid_row[cur_col];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                let p = Point::new(cur_line, cur_col);
                let char_start = char_points.len();
                let ch = if cell.c == '\0' { ' ' } else { cell.c };
                text.push(ch);
                char_points.push(p);
                if let Some(extra) = cell.zerowidth() {
                    for &zw in extra {
                        text.push(zw);
                        char_points.push(p);
                    }
                }
                let char_end = char_points.len();

                match cell.hyperlink().filter(|h| !h.uri().is_empty()) {
                    Some(hl) => {
                        if let Some((ref cur_hl, _, ref mut ce, _, ref mut ep)) = active_osc {
                            if *cur_hl == hl {
                                *ce = char_end;
                                *ep = p;
                                continue;
                            }
                        }
                        if let Some((old_hl, cs, ce, sp, ep)) = active_osc.take() {
                            osc8.push((cs, ce, old_hl.uri().to_owned(), sp, ep));
                        }
                        active_osc = Some((hl, char_start, char_end, p, p));
                    }
                    None => {
                        if let Some((old_hl, cs, ce, sp, ep)) = active_osc.take() {
                            osc8.push((cs, ce, old_hl.uri().to_owned(), sp, ep));
                        }
                    }
                }
            }
        }
        if let Some((old_hl, cs, ce, sp, ep)) = active_osc.take() {
            osc8.push((cs, ce, old_hl.uri().to_owned(), sp, ep));
        }

        let mut line_items: Vec<(links::Link, Point, Point)> = Vec::new();
        for &(cs, ce, ref uri, sp, ep) in &osc8 {
            let link = links::Link {
                kind: links::LinkKind::Url,
                start: cs,
                end: ce,
                text: uri.clone(),
                line: None,
                col: None,
            };
            line_items.push((link, sp, ep));
        }
        for link in links::find_links(&text) {
            if osc8.iter().any(|&(cs, ce, ..)| link.start < ce && cs < link.end) {
                continue;
            }
            let sp = char_points[link.start];
            let ep = char_points[link.end - 1];
            line_items.push((link, sp, ep));
        }
        line_items.sort_by_key(|(_, sp, _)| *sp);
        for item in line_items {
            if item.2.line >= vis_top && item.1.line <= vis_bot {
                out.push(item);
            }
        }
    }
    out
}

fn prev_grid_point(p: Point, first_line: Line, last_col: Column) -> Option<Point> {
    if p.column.0 > 0 {
        Some(Point::new(p.line, Column(p.column.0 - 1)))
    } else if p.line > first_line {
        Some(Point::new(p.line - 1i32, last_col))
    } else {
        None
    }
}

fn next_grid_point(p: Point, last_line: Line, last_col: Column) -> Option<Point> {
    if p.column < last_col {
        Some(Point::new(p.line, Column(p.column.0 + 1)))
    } else if p.line < last_line {
        Some(Point::new(p.line + 1i32, Column(0)))
    } else {
        None
    }
}

fn cell_matches_hyperlink(grid: &Grid<Cell>, point: Point, last_line: Line, hl: &Hyperlink) -> bool {
    let cell = &grid[point];
    if cell.hyperlink().as_ref() == Some(hl) {
        return true;
    }
    if cell.flags.contains(Flags::WIDE_CHAR_SPACER) && point.column.0 > 0 {
        return grid[Point::new(point.line, Column(point.column.0 - 1))].hyperlink().as_ref() == Some(hl);
    }
    if cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) && point.line < last_line {
        return grid[Point::new(point.line + 1i32, Column(0))].hyperlink().as_ref() == Some(hl);
    }
    false
}

impl Drop for Pane {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Les couleurs « nommées » restent des index ANSI : le terminal hôte applique
/// sa propre palette, donc ton thème habituel.
fn map_color(color: AColor) -> Color {
    match color {
        AColor::Spec(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
        AColor::Indexed(i) => Color::Indexed(i),
        AColor::Named(named) => match named {
            NamedColor::Black | NamedColor::DimBlack => Color::Indexed(0),
            NamedColor::Red | NamedColor::DimRed => Color::Indexed(1),
            NamedColor::Green | NamedColor::DimGreen => Color::Indexed(2),
            NamedColor::Yellow | NamedColor::DimYellow => Color::Indexed(3),
            NamedColor::Blue | NamedColor::DimBlue => Color::Indexed(4),
            NamedColor::Magenta | NamedColor::DimMagenta => Color::Indexed(5),
            NamedColor::Cyan | NamedColor::DimCyan => Color::Indexed(6),
            NamedColor::White | NamedColor::DimWhite => Color::Indexed(7),
            NamedColor::BrightBlack => Color::Indexed(8),
            NamedColor::BrightRed => Color::Indexed(9),
            NamedColor::BrightGreen => Color::Indexed(10),
            NamedColor::BrightYellow => Color::Indexed(11),
            NamedColor::BrightBlue => Color::Indexed(12),
            NamedColor::BrightMagenta => Color::Indexed(13),
            NamedColor::BrightCyan => Color::Indexed(14),
            NamedColor::BrightWhite => Color::Indexed(15),
            _ => Color::Reset,
        },
    }
}

/// Échappe les métacaractères regex pour une recherche littérale.
pub fn escape_regex(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(
            c,
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$' | '#' | '&' | '-' | '~'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Motif regex avec casse intelligente : insensible à la casse sans majuscule.
pub fn search_pattern(text: &str) -> String {
    let escaped = escape_regex(text);
    if text.chars().any(char::is_uppercase) {
        escaped
    } else {
        format!("(?i){escaped}")
    }
}

fn match_in_bounds(m: &Match, top: Line, bottom: Line, last_col: Column) -> bool {
    let (start, end) = (m.start(), m.end());
    start <= end
        && start.line >= top
        && end.line <= bottom
        && start.column <= last_col
        && end.column <= last_col
}

fn visible_bottom_origin<T>(term: &Term<T>) -> Point {
    let line = Line(term.screen_lines() as i32 - 1 - term.grid().display_offset() as i32);
    Point::new(line, term.last_column()).grid_clamp(term, Boundary::Grid)
}

fn visible_top_origin<T>(term: &Term<T>) -> Point {
    let line = Line(-(term.grid().display_offset() as i32));
    Point::new(line, Column(0)).grid_clamp(term, Boundary::Grid)
}

/// La barre de recherche couvre la dernière ligne du panneau : si l'occurrence y tombe, on
/// redescend d'autant (quand l'historique le permet) pour qu'elle reste visible au-dessus.
fn keep_above_search_bar<T: EventListener>(term: &mut Term<T>, found: &Match) {
    let offset = term.grid().display_offset() as i32;
    let bar_line = term.screen_lines() as i32 - 1 - offset;
    let overlap = found.end().line.0 - bar_line + 1;
    if overlap > 0 && offset > 0 {
        term.scroll_display(Scroll::Delta(-overlap.min(offset)));
    }
}

/// Recherche incrémentale : première occurrence en remontant depuis le bas de la zone visible.
pub fn search_term_incremental<T: EventListener>(term: &mut Term<T>, query: &str) -> Option<Match> {
    if query.is_empty() {
        return None;
    }
    let mut regex = RegexSearch::new(&search_pattern(query)).ok()?;
    let origin = visible_bottom_origin(term);
    let found = term.search_next(&mut regex, origin, Direction::Left, Side::Left, None)?;
    term.scroll_to_point(*found.start());
    keep_above_search_bar(term, &found);
    Some(found)
}

/// Occurrence précédente (`previous == true`, vers le haut) ou suivante (`false`, vers le bas).
pub fn search_term_step<T: EventListener>(
    term: &mut Term<T>,
    query: &str,
    current: Option<&Match>,
    previous: bool,
) -> Option<Match> {
    if query.is_empty() {
        return None;
    }
    let mut regex = RegexSearch::new(&search_pattern(query)).ok()?;
    let valid = current.filter(|m| match_in_bounds(m, term.topmost_line(), term.bottommost_line(), term.last_column()));
    let (origin, direction) = if previous {
        let origin = match valid {
            Some(m) => term.expand_wide(*m.start(), Direction::Left).sub(term, Boundary::None, 1),
            None => visible_bottom_origin(term),
        };
        (origin, Direction::Left)
    } else {
        let origin = match valid {
            Some(m) => term.expand_wide(*m.end(), Direction::Right).add(term, Boundary::None, 1),
            None => visible_top_origin(term),
        };
        (origin, Direction::Right)
    };
    let found = term.search_next(&mut regex, origin, direction, Side::Left, None)?;
    term.scroll_to_point(*found.start());
    keep_above_search_bar(term, &found);
    Some(found)
}

const KNOWN_SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "ash", "ksh", "tcsh", "csh", "nu", "elvish", "xonsh", "pwsh", "mksh", "oksh",
];

fn truncate_comm(name: &str) -> String {
    let mut end = name.len().min(15);
    while end > 0 && !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].to_string()
}

fn push_shell_comm(out: &mut Vec<String>, path: &Path) {
    if let Some(base) = path.file_name().and_then(|n| n.to_str()).filter(|s| !s.is_empty()) {
        let truncated = truncate_comm(base);
        if !out.contains(&truncated) {
            out.push(truncated);
        }
    }
    if let Ok(real) = path.canonicalize() {
        if let Some(base) = real.file_name().and_then(|n| n.to_str()).filter(|s| !s.is_empty()) {
            let truncated = truncate_comm(base);
            if !out.contains(&truncated) {
                out.push(truncated);
            }
        }
    }
}

fn shell_comm_names(shell: Option<&str>) -> Vec<String> {
    let mut names: Vec<String> = KNOWN_SHELLS.iter().map(|s| (*s).to_string()).collect();
    if let Some(s) = shell {
        push_shell_comm(&mut names, Path::new(s));
    }
    if let Some(s) = std::env::var_os("SHELL") {
        push_shell_comm(&mut names, Path::new(&s));
    }
    if let Ok(own) = std::fs::read_to_string("/proc/self/comm") {
        let own = own.trim();
        if !own.is_empty() && !names.iter().any(|n| n == own) {
            names.push(own.to_string());
        }
    }
    names
}

fn resolve_foreground_process(pgrp: i32, child_pid: u32, comm: Option<&str>, shell_comms: &[String]) -> Option<String> {
    if pgrp <= 0 {
        return None;
    }
    let cleaned = comm.map(str::trim).unwrap_or("");
    if pgrp as u32 == child_pid {
        if cleaned.is_empty() || shell_comms.iter().any(|s| s == cleaned) {
            return None;
        }
        return Some(cleaned.to_string());
    }
    Some(if cleaned.is_empty() { "?".to_string() } else { cleaned.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::vte::ansi::Processor;
    use ratatui::crossterm::cursor::SetCursorStyle;

    fn term_from_bytes(cols: usize, lines: usize, data: &[u8]) -> Term<VoidListener> {
        let size = Size { cols, lines };
        let config = Config { scrolling_history: 100, ..Config::default() };
        let mut term = Term::new(config, &size, VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, data);
        term
    }

    #[test]
    fn link_info_detects_wrapped_url_and_scroll_offset() {
        // Largeur 20 : l'URL dépasse sur la ligne suivante (WRAPLINE).
        let mut term = term_from_bytes(20, 4, b"L0\r\nL1\r\nL2\r\nvoir https://example.com/long/path ici\r\nL5");
        // Après L5, l'URL est sur les lignes 1 et 2 de l'écran visible (L0 est dans l'historique).
        let (link, start, end) = link_info_in_term(&term, 10, 1).expect("URL attendue ligne 1");
        assert_eq!(link.kind, links::LinkKind::Url);
        assert_eq!(link.text, "https://example.com/long/path");
        assert_eq!(start, Point::new(Line(1), Column(5)));
        assert_eq!(end, Point::new(Line(2), Column(13)));

        // Sur la suite repliée (ligne 2), même URL et même empan.
        assert_eq!(link_info_in_term(&term, 3, 2), Some((link.clone(), start, end)));
        // Avant ou après l'URL : aucun lien.
        assert!(link_info_in_term(&term, 1, 1).is_none());
        assert!(link_info_in_term(&term, 15, 2).is_none());

        // Défilement vers le haut d'une ligne : l'URL descend à la ligne visible 2/3.
        term.scroll_display(Scroll::Delta(1));
        assert_eq!(link_info_in_term(&term, 10, 2), Some((link, start, end)));
    }

    #[test]
    fn cursor_style_falls_back_to_host_until_a_program_asks() {
        let size = Size { cols: 20, lines: 2 };
        let config = Config {
            default_cursor_style: CursorStyle { shape: CursorShape::HollowBlock, blinking: false },
            ..Config::default()
        };
        let mut term = Term::new(config, &size, VoidListener);
        let mut parser: Processor = Processor::new();
        let host = |term: &Term<VoidListener>| {
            let style = term.cursor_style();
            crate::app::host_cursor_style(Some((style.shape, style.blinking)))
        };
        // Rien demandé : le curseur réglé dans le terminal hôte.
        assert_eq!(host(&term), SetCursorStyle::DefaultUserShape);
        // vim en insertion : barre fixe (DECSCUSR 6).
        parser.advance(&mut term, b"\x1b[6 q");
        assert_eq!(host(&term), SetCursorStyle::SteadyBar);
        // Retour au style par défaut (DECSCUSR 0) : de nouveau celui de l'hôte.
        parser.advance(&mut term, b"\x1b[0 q");
        assert_eq!(host(&term), SetCursorStyle::DefaultUserShape);
    }

    #[test]
    fn link_info_prefers_osc8_over_plain_url() {
        let seq = b"\x1b]8;;https://cible.example/reel\x07http://texte.example\x1b]8;;\x07";
        let term = term_from_bytes(40, 4, seq);
        let (link, start, end) = link_info_in_term(&term, 4, 0).expect("lien OSC 8 attendu");
        assert_eq!(link.kind, links::LinkKind::Url);
        assert_eq!(link.text, "https://cible.example/reel");
        assert_eq!(start, Point::new(Line(0), Column(0)));
        assert_eq!(end, Point::new(Line(0), Column(19)));
        assert!(link_info_in_term(&term, 20, 0).is_none());
    }

    #[test]
    fn link_info_handles_wide_chars_before_url() {
        let term = term_from_bytes(40, 2, "漢字 https://ok.test".as_bytes());
        // « 漢 » = cols 0-1, « 字 » = cols 2-3, espace = col 4, URL = cols 5..20.
        let (link, start, end) = link_info_in_term(&term, 7, 0).expect("URL après CJK attendue");
        assert_eq!(link.kind, links::LinkKind::Url);
        assert_eq!(link.text, "https://ok.test");
        assert_eq!(start, Point::new(Line(0), Column(5)));
        assert_eq!(end, Point::new(Line(0), Column(19)));
    }

    #[test]
    fn link_info_and_visible_links_find_paths_commits_and_urls() {
        let term = term_from_bytes(50, 4, b"voir https://ok.test\r\nerr src/app.rs:42:7 et 5a3f9c2.");
        let (path_link, ps, pe) = link_info_in_term(&term, 10, 1).expect("chemin attendu");
        assert_eq!(path_link.kind, links::LinkKind::Path);
        assert_eq!(path_link.text, "src/app.rs");
        assert_eq!(path_link.line, Some(42));
        assert_eq!(path_link.col, Some(7));
        assert_eq!(ps, Point::new(Line(1), Column(4)));
        assert_eq!(pe, Point::new(Line(1), Column(18)));

        let (commit_link, cs, ce) = link_info_in_term(&term, 25, 1).expect("commit attendu");
        assert_eq!(commit_link.kind, links::LinkKind::Commit);
        assert_eq!(commit_link.text, "5a3f9c2");
        assert_eq!(cs, Point::new(Line(1), Column(23)));
        assert_eq!(ce, Point::new(Line(1), Column(29)));

        let visible = visible_links_in_term(&term);
        assert_eq!(visible.len(), 3);
        assert_eq!(visible[0].0.text, "https://ok.test");
        assert_eq!(visible[1].0.text, "src/app.rs");
        assert_eq!(visible[2].0.text, "5a3f9c2");
    }

    #[test]
    fn selection_semantic_lines_and_extend_both_directions() {
        let mut term = term_from_bytes(30, 3, b"un deux trois\r\nquatre");
        // Double-clic sur « deux » (col 4).
        term.selection = Some(Selection::new(SelectionType::Semantic, Point::new(Line(0), Column(4)), Side::Left));
        assert_eq!(term.selection_to_string().as_deref(), Some("deux"));

        // Double-clic sur une cellule vide en fin de ligne : rien à copier.
        term.selection = Some(Selection::new(SelectionType::Semantic, Point::new(Line(0), Column(25)), Side::Left));
        assert!(term.selection_to_string().filter(|t| !t.is_empty()).is_none());

        // Triple-clic sur la ligne 0 : ligne entière.
        term.selection = Some(Selection::new(SelectionType::Lines, Point::new(Line(0), Column(4)), Side::Left));
        assert_eq!(term.selection_to_string().as_deref(), Some("un deux trois\n"));

        // Maj+clic : étendre vers la droite puis vers la gauche.
        let mut sel = Selection::new(SelectionType::Simple, Point::new(Line(0), Column(3)), Side::Left);
        sel.update(Point::new(Line(0), Column(6)), Side::Right);
        sel.include_all();
        term.selection = Some(sel);
        assert_eq!(term.selection_to_string().as_deref(), Some("deux"));

        let sel = term.selection.as_mut().unwrap();
        sel.update(Point::new(Line(0), Column(0)), Side::Right);
        sel.include_all();
        assert_eq!(term.selection_to_string().as_deref(), Some("un d"));
    }

    #[test]
    fn command_watch_transitions() {
        let t0 = Instant::now();
        let mut watch = CommandWatch::default();

        // Au repos : rien.
        assert_eq!(watch.update(None, t0), None);
        assert_eq!(watch.update(None, t0 + Duration::from_secs(20)), None);

        // Commande courte (< 10 s) : rien.
        assert_eq!(watch.update(Some("ls"), t0 + Duration::from_secs(21)), None);
        assert_eq!(watch.update(None, t0 + Duration::from_secs(30)), None);

        // Commande longue (>= 10 s) : notification avec nom et durée.
        assert_eq!(watch.update(Some("pytest"), t0 + Duration::from_secs(40)), None);
        assert_eq!(watch.update(None, t0 + Duration::from_secs(50)), Some(("pytest".into(), 10)));
        assert_eq!(watch.update(None, t0 + Duration::from_secs(70)), None);

        // Changement de nom en cours de route : le nom et l'instant de départ sont gardés.
        assert_eq!(watch.update(Some("cargo"), t0 + Duration::from_secs(100)), None);
        assert_eq!(watch.update(Some("rustc"), t0 + Duration::from_secs(108)), None);
        assert_eq!(watch.update(Some("ld"), t0 + Duration::from_secs(114)), None);
        assert_eq!(watch.update(None, t0 + Duration::from_secs(115)), Some(("cargo".into(), 15)));
    }

    #[test]
    fn format_duration_expected_strings() {
        assert_eq!(format_duration(0), "0 s");
        assert_eq!(format_duration(9), "9 s");
        assert_eq!(format_duration(59), "59 s");
        assert_eq!(format_duration(60), "1 min 0 s");
        assert_eq!(format_duration(75), "1 min 15 s");
        assert_eq!(format_duration(3599), "59 min 59 s");
        assert_eq!(format_duration(3600), "1 h 0 min");
        assert_eq!(format_duration(3725), "1 h 2 min");
    }


    struct DummyListener;
    impl EventListener for DummyListener {}

    fn term_with_lines(cols: usize, lines: usize, content: &str) -> Term<DummyListener> {
        let size = Size { cols, lines };
        let config = Config { scrolling_history: 200, ..Config::default() };
        let mut term = Term::new(config, &size, DummyListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, content.as_bytes());
        term
    }

    #[test]
    fn escape_regex_escapes_all_special_chars() {
        let specials = r"\.+*?()|[]{}^$#&-~";
        let escaped = escape_regex(specials);
        assert_eq!(escaped, r"\\\.\+\*\?\(\)\|\[\]\{\}\^\$\#\&\-\~");
        assert_eq!(escape_regex("bonjour été 123"), "bonjour été 123");
        assert_eq!(escape_regex("a.b[0]+?"), r"a\.b\[0\]\+\?");
    }

    #[test]
    fn search_pattern_smart_case() {
        assert_eq!(search_pattern("hello"), "(?i)hello");
        assert_eq!(search_pattern("été"), "(?i)été");
        assert_eq!(search_pattern("a.b[0]"), r"(?i)a\.b\[0\]");
        assert_eq!(search_pattern("Hello"), "Hello");
        assert_eq!(search_pattern("Été"), "Été");
        assert_eq!(search_pattern("Err(x)"), r"Err\(x\)");
    }

    #[test]
    fn search_term_incremental_step_wrap_smart_case_and_scroll() {
        // 10 lignes dans une fenêtre de 4 lignes → 6 lignes dans l'historique (-6..-1).
        let text = [
            "alpha top",
            "line 1 a.b[0]+?",
            "line 2 axb0",
            "ALPHA mid",
            "line 4",
            "line 5",
            "line 6",
            "Alpha near",
            "line 8",
            "alpha bottom",
        ]
        .join("\r\n");
        let mut term = term_with_lines(30, 4, &text);
        assert_eq!(term.grid().display_offset(), 0);

        // Texte vide : rien trouvé, pas de défilement.
        assert_eq!(search_term_incremental(&mut term, ""), None);
        assert_eq!(term.grid().display_offset(), 0);

        // Texte absent : rien trouvé, pas de défilement.
        assert_eq!(search_term_incremental(&mut term, "introuvable"), None);
        assert_eq!(term.grid().display_offset(), 0);

        // Caractères spéciaux échappés : trouve la ligne 1 littérale (pas « axb0 ») et fait défiler.
        let lit = search_term_incremental(&mut term, "a.b[0]+?").expect("motif littéral attendu");
        assert_eq!(lit.start().line, Line(-5));
        assert!(term.grid().display_offset() > 0);

        // Retour en bas puis casse intelligente (sans majuscule → trouve alpha / Alpha / ALPHA).
        term.scroll_display(Scroll::Bottom);
        let m1 = search_term_incremental(&mut term, "alpha").expect("occurrence bas");
        assert_eq!(m1.start().line, Line(3)); // « alpha bottom »
        let m2 = search_term_step(&mut term, "alpha", Some(&m1), true).expect("occurrence 2");
        assert_eq!(m2.start().line, Line(1)); // « Alpha near »
        let m3 = search_term_step(&mut term, "alpha", Some(&m2), true).expect("occurrence 3");
        assert_eq!(m3.start().line, Line(-3)); // « ALPHA mid »
        assert!(term.grid().display_offset() > 0);
        let m4 = search_term_step(&mut term, "alpha", Some(&m3), true).expect("occurrence 4");
        assert_eq!(m4.start().line, Line(-6)); // « alpha top » (tout en haut, colonne 0)
        assert_eq!(m4.start().column, Column(0));

        // Bouclage vers le haut : après la plus ancienne, repart de la plus récente.
        let wrapped_up = search_term_step(&mut term, "alpha", Some(&m4), true).expect("boucle haut");
        assert_eq!(wrapped_up, m1);

        // Descente (suivant) avec bouclage depuis la plus récente vers la plus ancienne.
        let wrapped_down = search_term_step(&mut term, "alpha", Some(&m1), false).expect("boucle bas");
        assert_eq!(wrapped_down, m4);
        let next = search_term_step(&mut term, "alpha", Some(&wrapped_down), false).expect("suivant");
        assert_eq!(next, m3);

        // Casse sensible dès qu'il y a une majuscule : « Alpha » ne trouve que « Alpha near ».
        term.scroll_display(Scroll::Bottom);
        let exact = search_term_incremental(&mut term, "Alpha").expect("casse sensible");
        assert_eq!(exact.start().line, Line(1));
        let same = search_term_step(&mut term, "Alpha", Some(&exact), true).expect("unique occurrence");
        assert_eq!(same, exact);

        // Occurrence trouvée en descendant : jamais sous la barre (dernière ligne du panneau).
        term.scroll_display(Scroll::Top);
        let down = search_term_step(&mut term, "line", None, false).expect("première ligne « line »");
        let mut below = down;
        for _ in 0..6 {
            below = search_term_step(&mut term, "line", Some(&below), false).expect("ligne suivante");
            let offset = term.grid().display_offset() as i32;
            let bar_line = term.screen_lines() as i32 - 1 - offset;
            assert!(below.end().line.0 < bar_line || offset == 0, "occurrence sous la barre : {below:?}");
        }

        // Bornes de sécurité pour un match obsolète.
        let oob = Point::new(Line(-999), Column(0))..=Point::new(Line(-999), Column(3));
        assert!(!match_in_bounds(&oob, term.topmost_line(), term.bottommost_line(), term.last_column()));
        // search_term_step avec un match hors bornes ne panique pas et retombe sur l'origine visible.
        let fallback = search_term_step(&mut term, "alpha", Some(&oob), true);
        assert!(fallback.is_some());
    }

    #[test]
    fn resolve_foreground_detects_exec_editor_on_child_pid() {
        let shells = shell_comm_names(Some("/bin/bash"));
        assert_eq!(resolve_foreground_process(100, 100, Some("bash\n"), &shells), None);
        assert_eq!(resolve_foreground_process(100, 100, Some("hx\n"), &shells), Some("hx".into()));
        assert_eq!(resolve_foreground_process(200, 100, Some("bash\n"), &shells), Some("bash".into()));
        assert_eq!(resolve_foreground_process(200, 100, None, &shells), Some("?".into()));
        assert_eq!(resolve_foreground_process(0, 100, Some("hx"), &shells), None);
    }
}
