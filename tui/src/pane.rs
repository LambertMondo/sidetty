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
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color as AColor, CursorShape, NamedColor};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier};

use crate::app::AppEvent;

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
    /// Nombre de lignes occupées depuis le haut (texte ou curseur).
    pub used_rows: u16,
    /// Shell au repos et bas de l'écran visible : la place libre peut accueillir le logo.
    pub fresh: bool,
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
    fg_cache: RefCell<(Instant, Option<String>)>,
    pub start_dir: PathBuf,
    child_pid: u32,
    master_fd: i32,
    pub exited: bool,
    selecting: bool,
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
        let config = Config { scrolling_history: scrollback, ..Config::default() };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, listener.clone())));

        let mut env = HashMap::new();
        env.insert("TERM".to_string(), "xterm-256color".to_string());
        env.insert("COLORTERM".to_string(), "truecolor".to_string());
        env.insert("TERM_PROGRAM".to_string(), "sidetty".to_string());
        if agents_enabled {
            env.insert("SIDETTY".to_string(), env!("CARGO_PKG_VERSION").to_string());
            env.insert("SIDETTY_PROJECT".to_string(), project.to_string_lossy().into_owned());
            env.insert("SIDETTY_AGENTS_DIR".to_string(), crate::agents::agents_dir().to_string_lossy().into_owned());
            env.insert("SIDETTY_AGENT_CMD".to_string(), crate::agents::agent_cmd());
        }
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
            fg_cache: RefCell::new((Instant::now() - Duration::from_secs(1), None)),
            start_dir: cwd.to_path_buf(),
            child_pid,
            master_fd,
            exited: false,
            selecting: false,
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
        self.term.lock().resize(size);
        let _ = self.sender.send(Msg::Resize(window_size(size)));
    }

    pub fn scroll(&self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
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
        if pgrp <= 0 || pgrp as u32 == self.child_pid {
            return None;
        }
        std::fs::read_to_string(format!("/proc/{pgrp}/comm")).ok().map(|s| s.trim().to_string()).or(Some("?".into()))
    }

    pub fn current_dir(&self) -> PathBuf {
        std::fs::read_link(format!("/proc/{}/cwd", self.child_pid)).unwrap_or_else(|_| self.start_dir.clone())
    }

    /// Programme au premier plan, mis en cache 300 ms (appelé à chaque image).
    pub fn foreground_cached(&self) -> Option<String> {
        let mut cache = self.fg_cache.borrow_mut();
        if cache.0.elapsed() > Duration::from_millis(300) {
            *cache = (Instant::now(), self.foreground_process());
        }
        cache.1.clone()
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

    // -- sélection à la souris ------------------------------------------------ //

    fn grid_point(&self, col: u16, row: u16) -> Point {
        let term = self.term.lock();
        let offset = term.grid().display_offset() as i32;
        let col = (col as usize).min(self.size.cols.saturating_sub(1));
        Point::new(Line(row as i32 - offset), Column(col))
    }

    pub fn selection_start(&mut self, col: u16, row: u16) {
        let point = self.grid_point(col, row);
        self.term.lock().selection = Some(Selection::new(SelectionType::Simple, point, Side::Left));
        self.selecting = true;
    }

    pub fn selection_update(&mut self, col: u16, row: u16) {
        if !self.selecting {
            return;
        }
        let point = self.grid_point(col, row);
        if let Some(sel) = self.term.lock().selection.as_mut() {
            sel.update(point, Side::Right);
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
    pub fn render(&self, area: Rect, buf: &mut Buffer, focused: bool) -> RenderInfo {
        let term = self.term.lock();
        let content = term.renderable_content();
        let mut last_row: Option<u16> = None;
        let offset = content.display_offset as i32;
        let selection = content.selection;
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
            target.set_fg(map_color(cell.fg));
            target.set_bg(map_color(cell.bg));
            let mut modifier = Modifier::empty();
            let flags = cell.flags;
            if flags.contains(Flags::BOLD) {
                modifier |= Modifier::BOLD;
            }
            if flags.contains(Flags::ITALIC) {
                modifier |= Modifier::ITALIC;
            }
            if flags.intersects(Flags::ALL_UNDERLINES) {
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
            if flags.contains(Flags::INVERSE) != selected {
                modifier |= Modifier::REVERSED;
            }
            target.modifier = modifier;
        }
        let cursor = content.cursor;
        let cursor_row = cursor.point.line.0.max(0) as u16;
        let mut position = None;
        if focused && content.display_offset == 0 && cursor.shape != CursorShape::Hidden {
            let col = cursor.point.column.0 as u16;
            if cursor_row < area.height && col < area.width {
                position = Some(Position::new(area.x + col, area.y + cursor_row));
            }
        }
        let used = last_row.unwrap_or(0).max(cursor_row);
        let at_bottom = content.display_offset == 0;
        drop(term);
        // « Vide » : le shell est au repos (aucun programme lancé), on voit le bas de l'écran.
        let idle = at_bottom && self.foreground_cached().is_none();
        RenderInfo { cursor: position, used_rows: used + 1, fresh: idle }
    }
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
